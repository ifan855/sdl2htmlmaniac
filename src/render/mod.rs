// SDL2 renderer — draws the layout tree to an SDL2 window.
// Includes text rendering via system fonts (fontdue), CSS paint features
// (border-radius, backgrounds/gradients, shadows, outlines, decorations),
// replaced content (images, SVG, video), and transform/opacity compositing.

pub mod font;

use std::collections::HashMap as StdHashMap;

use sdl2::pixels::{Color as SdlColor, PixelFormatEnum};
use sdl2::rect::Rect as SdlRect;
use sdl2::render::{BlendMode, Canvas, ClippingRect, Texture, TextureCreator};
use sdl2::surface::Surface;
use sdl2::video::{Window, WindowContext};

use crate::assets::{extract_urls, render_gradient, DecodedImage};
use crate::css::{
    BackgroundSize, BorderStyle, Color, Display, Length, Overflow, Position, Transform,
    Visibility,
};
use crate::html;
use crate::layout::replaced::current_video_frame;
use crate::layout::{LayoutBox, LayoutContext, PixelRect};
use crate::render::font::{FontManager, TextCache, TextKey};

/// The renderer draws a LayoutBox tree onto an SDL2 canvas.
///
/// Create one renderer and reuse it across frames: the font manager (and its
/// glyph caches) lives inside, and recreating it per frame used to reload
/// every font from disk ~60 times per second.
pub struct Renderer<'a> {
    canvas: &'a mut Canvas<Window>,
    fonts: FontManager,
    texture_creator: TextureCreator<WindowContext>,
    /// Rasterised text lines reused across frames; without it every line was
    /// re-rasterised and re-uploaded on every frame.
    text_cache: TextCache,
    /// GPU texture caches: images, masks, gradients, shadows, effect
    /// composites, backdrop samples and video frames.
    gpu: GpuCache,
}

impl<'a> Renderer<'a> {
    pub fn new(canvas: &'a mut Canvas<Window>) -> Self {
        let texture_creator = canvas.texture_creator();
        Self {
            canvas,
            fonts: FontManager::new(),
            texture_creator,
            text_cache: TextCache::new(),
            gpu: GpuCache::new(),
        }
    }

    /// Register an `@font-face` source for the document's fonts.
    pub fn register_font_face(&mut self, family: &str, data: Vec<u8>) {
        self.fonts.register_font(family, data);
        // A different face may now sit behind the same family name, so any text
        // rasterised with the previous one is stale.
        self.text_cache.clear();
    }

    /// Render the entire layout tree and show it.
    pub fn render(&mut self, root: &LayoutBox, ctx: &LayoutContext, scroll_y: f32) {
        self.draw(root, ctx, scroll_y);
        self.canvas.present();
    }

    /// Re-apply the device pixel ratio after a window resize / display change
    /// (see [`apply_device_pixel_ratio`]). Returns the logical size and dpr.
    pub fn sync_device_pixel_ratio(&mut self) -> Result<(u32, u32, f32), String> {
        apply_device_pixel_ratio(&mut self.canvas)
    }

    /// Paint a frame without presenting it.
    ///
    /// `--screenshot` reads the backbuffer right after this: presenting first
    /// would hand the finished frame to the display and leave the buffer we can
    /// still read in an undefined state on accelerated backends.
    pub fn draw(&mut self, root: &LayoutBox, ctx: &LayoutContext, scroll_y: f32) {
        self.gpu.next_frame(ctx.frame_epoch);
        let bg = root.style.background_color;
        if bg.a > 0.0 {
            self.canvas.set_draw_color(bg.to_sdl2_color());
        } else {
            self.canvas.set_draw_color(SdlColor::RGB(255, 255, 255));
        }
        self.canvas.clear();
        // Alpha-blended primitive drawing for the whole frame; individual
        // paths that need "replace" semantics set BlendMode::None explicitly.
        self.canvas.set_blend_mode(BlendMode::Blend);
        render_box(
            self.canvas,
            &self.texture_creator,
            &mut self.gpu,
            &mut self.fonts,
            &mut self.text_cache,
            root,
            ctx,
            0.0,
            -scroll_y,
            scroll_y,
        );

        // Paint a scrollbar when the document overflows the viewport.
        let content_height = root.rect.max_y();
        if content_height > ctx.viewport_height + 1.0 && ctx.viewport_width > 24.0 {
            let track_w = 13.0f32;
            let track_x = ctx.viewport_width - track_w;
            self.canvas.set_blend_mode(BlendMode::Blend);
            self.canvas.set_draw_color(SdlColor::RGBA(0, 0, 0, 16));
            let _ = self.canvas.fill_rect(SdlRect::new(
                track_x as i32,
                0,
                track_w as u32,
                ctx.viewport_height as u32,
            ));
            let max_scroll = (content_height - ctx.viewport_height).max(1.0);
            let thumb_h = (ctx.viewport_height / content_height * ctx.viewport_height)
                .max(28.0)
                .min(ctx.viewport_height);
            let thumb_y = (scroll_y.clamp(0.0, max_scroll) / max_scroll)
                * (ctx.viewport_height - thumb_h).max(0.0);
            self.canvas.set_draw_color(SdlColor::RGBA(0, 0, 0, 90));
            let _ = self.canvas.fill_rect(SdlRect::new(
                (track_x + 3.0) as i32,
                thumb_y as i32,
                (track_w - 6.0).max(1.0) as u32,
                thumb_h as u32,
            ));
        }
    }
}

// ---------------------------------------------------------------------------
// GPU texture caches
// ---------------------------------------------------------------------------

/// A texture detached from its creator's lifetime.
///
/// SAFETY (same discipline as `TextCache`): every entry is owned by this
/// cache, which lives inside the `Renderer` and is dropped before the canvas
/// it borrows from — a texture never outlives its renderer, and it is only
/// drawn through that renderer.
struct OwnedTexture(Texture<'static>);

impl OwnedTexture {
    fn from_texture(texture: Texture<'_>) -> Self {
        // SAFETY: see the struct docs.
        Self(unsafe { std::mem::transmute::<Texture<'_>, Texture<'static>>(texture) })
    }
}

/// Key for a scaled / rounded raster image: source identity plus every
/// parameter that changes the produced pixels.
#[derive(Clone, PartialEq, Eq, Hash)]
struct ImageKey {
    img: usize,
    sx: u32,
    sy: u32,
    sw: u32,
    sh: u32,
    dw: u32,
    dh: u32,
    fit: u8,
    radii: [u32; 4],
    posx: u8,
    posy: u8,
}

/// Key for a rounded-rect coverage mask.
#[derive(Clone, PartialEq, Eq, Hash)]
struct MaskKey {
    w: u32,
    h: u32,
    r: [u32; 4],
}

/// Key for a baked box shadow.
#[derive(Clone, PartialEq, Eq, Hash)]
struct ShadowKey {
    w: u32,
    h: u32,
    r: [u32; 4],
    dx: i32,
    dy: i32,
    blur: i32,
    spread: i32,
    rgba: [u8; 4],
    inset: bool,
}

/// Key for an offscreen effect (filter / clip-path / mask) composite.
#[derive(Clone, PartialEq, Eq, Hash)]
struct EffectKey {
    el: usize,
    w: u32,
    h: u32,
    filter: String,
    clip: String,
    mask: String,
    epoch: u64,
}

/// Key for a cached `backdrop-filter` sample: the backdrop depends on what
/// was painted before it, so the scroll position is part of the identity.
#[derive(Clone, PartialEq, Eq, Hash)]
struct BackdropKey {
    el: usize,
    x: i32,
    y: i32,
    w: u32,
    h: u32,
    filter: String,
    epoch: u64,
    scroll: i32,
}

/// One `<video>` element's streaming texture (updated in place, never
/// reallocated while the size is stable).
struct VideoEntry {
    texture: Texture<'static>,
    w: u32,
    h: u32,
    /// Identity of the frame last uploaded; skipping no-op uploads keeps
    /// paused video at a single GPU blit per frame.
    frame: usize,
}

/// Per-renderer GPU texture caches.
///
/// Everything here exists so the steady-state frame is pure GPU work:
/// textures are uploaded once on first use (or when their inputs change) and
/// afterwards composited with single blits. CPU pixel loops only run on
/// cache misses.
pub(crate) struct GpuCache {
    images: StdHashMap<ImageKey, OwnedTexture>,
    masks: StdHashMap<MaskKey, OwnedTexture>,
    gradients: StdHashMap<(String, u32, u32), OwnedTexture>,
    shadows: StdHashMap<ShadowKey, OwnedTexture>,
    /// Padding margin for each baked shadow texture.
    shadow_margins: StdHashMap<ShadowKey, i32>,
    /// Rounded border ring coverage masks, one per (shape, side).
    border_rings: StdHashMap<(RingKeyShape, usize), OwnedTexture>,
    effects: StdHashMap<EffectKey, OwnedTexture>,
    backdrops: StdHashMap<BackdropKey, OwnedTexture>,
    videos: StdHashMap<usize, VideoEntry>,
    /// Document epoch from the app: bumped on every relayout, it separates
    /// cached effect composites of stale content from current ones.
    epoch: u64,
    /// Set when this frame painted content that animates every frame (video,
    /// marquee). Effect captures containing such content are not cached.
    animated: bool,
}

impl Default for GpuCache {
    fn default() -> Self {
        Self::new()
    }
}

impl GpuCache {
    pub fn new() -> Self {
        Self {
            images: StdHashMap::new(),
            masks: StdHashMap::new(),
            gradients: StdHashMap::new(),
            shadows: StdHashMap::new(),
            border_rings: StdHashMap::new(),
            shadow_margins: StdHashMap::new(),
            effects: StdHashMap::new(),
            backdrops: StdHashMap::new(),
            videos: StdHashMap::new(),
            epoch: 0,
            animated: false,
        }
    }

    /// Start of frame: adopt the document epoch and bound the caches so
    /// pathological pages (an animation resizing a box every frame, say)
    /// cannot grow them without limit.
    pub fn next_frame(&mut self, epoch: u64) {
        self.epoch = epoch;
        self.animated = false;
        if self.images.len() > 512 {
            self.images.clear();
        }
        if self.masks.len() > 1024 {
            self.masks.clear();
        }
        if self.gradients.len() > 256 {
            self.gradients.clear();
        }
        if self.shadows.len() > 256 {
            self.shadows.clear();
            self.shadow_margins.clear();
        }
        if self.effects.len() > 128 {
            self.effects.clear();
        }
        if self.backdrops.len() > 64 {
            self.backdrops.clear();
        }
        if self.videos.len() > 16 {
            self.videos.clear();
        }
    }

}

/// Paint the tick/dot of a checked checkbox or radio button.
fn draw_check_indicator(
    canvas: &mut Canvas<Window>,
    layout_box: &LayoutBox,
    ctx: &LayoutContext,
    ox: f32,
    oy: f32,
) {
    if html::get_attribute(&layout_box.element, "checked").is_none() {
        return;
    }
    if html::tag_name(&layout_box.element).as_deref() != Some("input") {
        return;
    }
    let kind = html::get_attribute(&layout_box.element, "type")
        .unwrap_or_default()
        .to_lowercase();
    if kind != "checkbox" && kind != "radio" {
        return;
    }
    let content = layout_box.content_rect(ctx);
    let (w, h) = (content.width(), content.height());
    if w <= 2.0 || h <= 2.0 {
        return;
    }
    let x0 = content.origin.x + ox;
    let y0 = content.origin.y + oy;
    canvas.set_blend_mode(BlendMode::Blend);
    canvas.set_draw_color(SdlColor::RGBA(24, 24, 24, 255));
    if kind == "radio" {
        let cx = x0 + w / 2.0;
        let cy = y0 + h / 2.0;
        let r = (w.min(h) / 2.0 - 1.0).max(1.0);
        let steps = r.max(1.0) as i32;
        for i in -steps..=steps {
            let dy = i as f32;
            let half = (r * r - dy * dy).max(0.0).sqrt();
            let _ = canvas.fill_rect(SdlRect::new(
                (cx - half) as i32,
                (cy + dy) as i32,
                (half * 2.0).max(1.0) as u32,
                1,
            ));
        }
        return;
    }
    // Checkmark drawn as two thick strokes.
    let thickness = (w / 7.0).max(1.0);
    let mut stroke = |x1: f32, y1: f32, x2: f32, y2: f32| {
        let steps = (((x2 - x1).abs() + (y2 - y1).abs()) as i32).max(1);
        for i in 0..=steps {
            let t = i as f32 / steps as f32;
            let px = x1 + (x2 - x1) * t;
            let py = y1 + (y2 - y1) * t;
            let _ = canvas.fill_rect(SdlRect::new(
                px as i32,
                py as i32,
                thickness.max(1.0) as u32,
                thickness.max(1.0) as u32,
            ));
        }
    };
    stroke(x0 + w * 0.2, y0 + h * 0.52, x0 + w * 0.42, y0 + h * 0.78);
    stroke(x0 + w * 0.42, y0 + h * 0.78, x0 + w * 0.8, y0 + h * 0.24);
}

/// Fill fraction for `<progress>` / `<meter>`, plus a colour hint.
fn progress_fraction(element: &html::Handle) -> Option<(f32, &'static str)> {
    let tag = html::tag_name(element)?;
    if tag != "progress" && tag != "meter" {
        return None;
    }
    let number = |name: &str| -> Option<f32> {
        html::get_attribute(element, name).and_then(|v| v.trim().parse::<f32>().ok())
    };
    let value = number("value");
    let min = number("min").unwrap_or(0.0);
    let max = number("max").unwrap_or(1.0);
    let span = (max - min).abs().max(f32::EPSILON);
    match tag.as_str() {
        "progress" => {
            let fraction = match value {
                Some(v) => ((v - min) / span).clamp(0.0, 1.0),
                // Indeterminate progress: show a partial bar.
                None => 0.3,
            };
            Some((fraction, "progress"))
        }
        _ => {
            let fraction = ((value.unwrap_or(min) - min) / span).clamp(0.0, 1.0);
            let low = number("low");
            let high = number("high");
            let kind = if let Some(low) = low {
                if fraction * span + min < low {
                    "meter-low"
                } else if let Some(high) = high {
                    if fraction * span + min > high {
                        "meter-high"
                    } else {
                        "meter"
                    }
                } else {
                    "meter"
                }
            } else {
                "meter"
            };
            Some((fraction, kind))
        }
    }
}

/// Vertical displacement for a `position: sticky` box at the current scroll
/// offset, in document pixels (positive moves down).
fn sticky_shift(layout_box: &LayoutBox, ctx: &LayoutContext, scroll_y: f32) -> f32 {
    let style = &layout_box.style;
    let font_px = layout_box.font_px(ctx);
    let viewport = PixelRect::new(
        crate::layout::PixelPoint::new(0.0, 0.0),
        crate::layout::PixelSize::new(ctx.viewport_width, ctx.viewport_height),
    );
    let container = layout_box.sticky_container.unwrap_or(viewport);
    let box_top = layout_box.rect.origin.y;
    let box_h = layout_box.rect.height();

    let resolve_offset = |len: &Length| -> Option<f32> {
        match len {
            Length::Auto | Length::None => None,
            other => Some(other.clone().to_px(
                font_px,
                ctx.root_font_size,
                ctx.viewport_width,
                ctx.viewport_height,
                container.width(),
            )),
        }
    };

    let mut shift = 0.0f32;
    if let Some(top) = resolve_offset(&style.top) {
        // Viewport-space top edge of the box (without any shift).
        let viewport_top = box_top - scroll_y;
        if viewport_top < top {
            shift = top - viewport_top;
        }
    } else if let Some(bottom) = resolve_offset(&style.bottom) {
        let viewport_bottom = box_top - scroll_y + box_h;
        let limit = ctx.viewport_height - bottom;
        if viewport_bottom > limit {
            shift = limit - viewport_bottom;
        }
    }
    if shift == 0.0 {
        return 0.0;
    }
    // Never escape the containing block.
    let max_down = container.max_y() - box_top - box_h;
    shift.clamp(0.0, max_down.max(0.0))
}

/// Paint one layout box and its children (including text runs and markers).
fn render_box(
    canvas: &mut Canvas<Window>,
    textures: &TextureCreator<WindowContext>,
    gpu: &mut GpuCache,
    fonts: &mut FontManager,
    text_cache: &mut TextCache,
    layout_box: &LayoutBox,
    ctx: &LayoutContext,
    ox: f32,
    oy: f32,
    scroll_y: f32,
) {
    let style = &layout_box.style;
    if layout_box.anonymous {
        if style.visibility == Visibility::Hidden {
            return;
        }
        if let Some(ref text) = layout_box.text_run {
            let rect = layout_box.rect;
            let x = rect.origin.x + ox;
            let y = rect.origin.y + oy;
            draw_text_run(
                canvas, textures, fonts, text_cache, text, style, rect.width(), rect.height(),
                x, y, 1.0, ctx, true,
            );
        }
        return;
    }
    if style.display == Display::None || style.visibility == Visibility::Hidden {
        return;
    }
    let opacity = style.opacity.clamp(0.0, 1.0);
    if opacity <= 0.0 {
        return;
    }

    // Transform, subtree opacity, filters, clip-path, masks and blend modes:
    // render into an offscreen target, optionally post-process its pixels,
    // then composite with the element's blend mode.
    let has_transform = !matches!(style.transform, Transform::None);
    let has_effects = !style.filter.trim().is_empty()
        || !style.clip_path.trim().is_empty()
        || !style.mask_image.trim().is_empty();
    let has_blend = !style.mix_blend_mode.trim().is_empty()
        && !style.mix_blend_mode.eq_ignore_ascii_case("normal");

    // Border-radius + clipping content (overflow hidden/scroll/auto, or a
    // table, which browsers clip at its rounded corners): descendants' square
    // backgrounds must not paint over the rounded corner. SDL can only clip
    // rectangles, so the children are rendered into an offscreen target and
    // masked with the rounded padding-box coverage (like a browser's rounded
    // overflow clip). Without this, a `.table-wrap { border-radius: 14px;
    // overflow: hidden }` shows square header corners poking past the curve.
    let overflow_hidden = matches!(
        style.overflow,
        Overflow::Hidden | Overflow::Scroll | Overflow::Auto
    ) || matches!(
        style.overflow_x,
        Overflow::Hidden | Overflow::Scroll | Overflow::Auto
    )
        || matches!(
            style.overflow_y,
            Overflow::Hidden | Overflow::Scroll | Overflow::Auto
        );
    let is_table = matches!(
        style.display,
        Display::Table | Display::InlineTable
    );
    let rect = layout_box.rect;
    let font_px_clip = layout_box.font_px(ctx);
    let clip_radii = border_radii(style, font_px_clip, ctx, rect.width(), rect.height());
    let needs_rounded_clip =
        !layout_box.children.is_empty()
            && any_positive(clip_radii)
            && (overflow_hidden || is_table);
    if needs_rounded_clip && !has_transform && opacity >= 0.999 && !has_effects && !has_blend {
        // The box's own background/border/shadows first (rounded already),
        // then the children composited through the rounded clip on top.
        render_box_flat(
            canvas, textures, gpu, fonts, text_cache, layout_box, ctx, ox, oy, scroll_y, true,
        );
        if render_children_rounded_clipped(
            canvas, textures, gpu, fonts, text_cache, layout_box, ctx, ox, oy, scroll_y,
            clip_radii,
        ) {
            return;
        }
    }

    if has_transform || opacity < 0.999 || has_effects || has_blend {
        if canvas.render_target_supported() {
            let rect = layout_box.rect;
            let w = rect.width().ceil().max(1.0) as u32;
            let h = rect.height().ceil().max(1.0) as u32;
            // A box-shadow on the element (or its subtree) reaches past the
            // border box; capturing only the border rect used to clip the
            // shadow hard at the box edge (a hovered card's glow died at its
            // border). Pad the capture by the shadow's outward extent —
            // except when a filter/clip/mask post-process runs, whose
            // coordinates are relative to the unpadded box.
            let pad = if has_effects {
                0
            } else {
                style
                    .box_shadow
                    .as_deref()
                    .map(box_shadow_margin)
                    .unwrap_or(0)
            };
            let cw = (w as i32 + 2 * pad).max(1) as u32;
            let ch = (h as i32 + 2 * pad).max(1) as u32;
            // Cached composite of a filter/clip-path/mask: while the element,
            // its size, its effects and the document epoch are unchanged, the
            // expensive capture + CPU filter + re-upload is skipped and the
            // frame is a single blit instead.
            let effect_key = has_effects.then(|| EffectKey {
                el: std::rc::Rc::as_ptr(&layout_box.element) as usize,
                w,
                h,
                filter: style.filter.trim().to_string(),
                clip: style.clip_path.trim().to_string(),
                mask: style.mask_image.trim().to_string(),
                epoch: gpu.epoch,
            });
            if let Some(key) = effect_key.as_ref() {
                if let Some(entry) = gpu.effects.get_mut(key) {
                    blit_effect_texture(
                        canvas, &mut entry.0, layout_box, ctx, ox, oy, opacity, has_blend,
                    );
                    return;
                }
            }
            if let Ok(mut target) = textures.create_texture_target(PixelFormatEnum::ARGB8888, cw, ch) {
                let local_ox = -rect.origin.x + pad as f32;
                let local_oy = -rect.origin.y + pad as f32;
                let mut captured: Option<Vec<u8>> = None;
                let volatile = std::cell::Cell::new(false);
                let target_result = canvas.with_texture_canvas(&mut target, |tc| {
                    tc.set_draw_color(SdlColor::RGBA(0, 0, 0, 0));
                    tc.clear();
                    // Alpha blending inside the target too.
                    tc.set_blend_mode(BlendMode::Blend);
                    render_box_flat(
                        tc, textures, gpu, fonts, text_cache, layout_box, ctx, local_ox, local_oy,
                        scroll_y, false,
                    );
                    // Video or marquee content inside the subtree changes every
                    // frame; its composite must not be served from cache.
                    volatile.set(gpu.animated);
                    if has_effects {
                        if let Ok(buffer) = tc.read_pixels(
                            Some(SdlRect::new(0, 0, cw, ch)),
                            PixelFormatEnum::ABGR8888,
                        ) {
                            captured = Some(buffer);
                        }
                    }
                });
                if target_result.is_ok() {
                    // Filter / clip-path / mask: post-process the rendered pixels.
                    if let Some(mut buffer) = captured {
                        let (bw, bh) = (cw as usize, ch as usize);
                        apply_filter_buffer(&mut buffer, bw, bh, &style.filter);
                        apply_clip_path_mask(&mut buffer, bw, bh, &style.clip_path);
                        apply_mask_image(&mut buffer, bw, bh, &style.mask_image, layout_box, ctx);
                        if let Ok(mut processed) =
                            textures.create_texture_static(PixelFormatEnum::ABGR8888, cw, ch)
                        {
                            if processed.update(None, &buffer, bw * 4).is_ok() {
                                if let Some(key) = effect_key.as_ref() {
                                    if !volatile.get() {
                                        // Cache the composite; a later frame with
                                        // the same element/size/effects/epoch is
                                        // one blit.
                                        gpu.effects.insert(
                                            key.clone(),
                                            OwnedTexture::from_texture(processed),
                                        );
                                        if let Some(entry) = gpu.effects.get_mut(key) {
                                            blit_effect_texture(
                                                canvas, &mut entry.0, layout_box, ctx, ox, oy,
                                                opacity, has_blend,
                                            );
                                            return;
                                        }
                                    } else {
                                        // Volatile subtree (video/marquee): blit
                                        // the freshly processed texture.
                                        blit_effect_texture(
                                            canvas, &mut processed, layout_box, ctx, ox, oy,
                                            opacity, has_blend,
                                        );
                                        return;
                                    }
                                }
                            }
                        }
                    }
                    let (tx, ty, sx, sy, angle) = decompose_transform(style, ctx, layout_box);
                    let dest_w = ((cw as f32) * sx).max(1.0) as i32;
                    let dest_h = ((ch as f32) * sy).max(1.0) as i32;
                    // The capture's centre stays the box centre (the pad is
                    // symmetric), so position the scaled capture so its centre
                    // lands on the translated box centre.
                    let dest_x = rect.origin.x + ox + tx + w as f32 / 2.0 - dest_w as f32 / 2.0;
                    let dest_y = rect.origin.y + oy + ty + h as f32 / 2.0 - dest_h as f32 / 2.0;
                    let dest = SdlRect::new(
                        dest_x as i32,
                        dest_y as i32,
                        dest_w as u32,
                        dest_h as u32,
                    );
                    target.set_blend_mode(blend_mode_for(&style.mix_blend_mode));
                    if opacity < 0.999 {
                        target.set_alpha_mod((opacity * 255.0).clamp(0.0, 255.0) as u8);
                    }
                    let _ = canvas.copy_ex(
                        &target, None, dest, angle, None, false, false,
                    );
                    return;
                }
            }
        }
    }

    render_box_flat(
        canvas, textures, gpu, fonts, text_cache, layout_box, ctx, ox, oy, scroll_y, false,
    );
}

/// Render the children of `layout_box` clipped to its rounded padding box
/// (the browser's rounded overflow clip), then blit the result over the
/// already-painted background/border of the box on the main canvas.
///
/// This is what makes `border-radius` on tables and on `overflow: hidden`
/// wrappers behave like a browser: square cell/background corners at the
/// corners are cut off along the curve instead of painting over the rounded
/// border. Returns false when render targets are unavailable, in which case
/// the caller falls back to the normal rectangular clipping.
#[allow(clippy::too_many_arguments)]
fn render_children_rounded_clipped(
    canvas: &mut Canvas<Window>,
    textures: &TextureCreator<WindowContext>,
    gpu: &mut GpuCache,
    fonts: &mut FontManager,
    text_cache: &mut TextCache,
    layout_box: &LayoutBox,
    ctx: &LayoutContext,
    ox: f32,
    oy: f32,
    scroll_y: f32,
    radii: [f32; 4],
) -> bool {
    let style = &layout_box.style;
    let rect = layout_box.rect;
    let w = rect.width().ceil().max(1.0) as u32;
    let h = rect.height().ceil().max(1.0) as u32;
    if !canvas.render_target_supported() {
        return false;
    }
    let font_px = layout_box.font_px(ctx);
    // Browsers clip the content of a rounded box to the padding box, with
    // the inner radius reduced by the border widths (CSS backgrounds §5.5).
    let bw = [
        resolve_len(style.border_width.top.clone(), font_px, ctx, rect.width()),
        resolve_len(style.border_width.right.clone(), font_px, ctx, rect.width()),
        resolve_len(style.border_width.bottom.clone(), font_px, ctx, rect.width()),
        resolve_len(style.border_width.left.clone(), font_px, ctx, rect.width()),
    ];
    let inset = rect.width().min(rect.height()) / 2.0;
    let clip_rect = SdlRect::new(
        (bw[3].round()) as i32,
        (bw[0].round()) as i32,
        ((rect.width() - bw[3] - bw[1]).max(0.0)) as u32,
        ((rect.height() - bw[0] - bw[2]).max(0.0)) as u32,
    );
    let clip_radii = [
        (radii[0] - bw[0].max(bw[3])).max(0.0).min(inset),
        (radii[1] - bw[0].max(bw[1])).max(0.0).min(inset),
        (radii[2] - bw[2].max(bw[1])).max(0.0).min(inset),
        (radii[3] - bw[2].max(bw[3])).max(0.0).min(inset),
    ];

    let mut target = match textures.create_texture_target(PixelFormatEnum::ARGB8888, w, h) {
        Ok(t) => t,
        Err(_) => return false,
    };
    // Same child translation as the normal pass: inner scroll offset and the
    // live `<marquee>` animation.
    let (mq_dx, mq_dy) = layout_box
        .marquee
        .as_ref()
        .map(|m| crate::layout::marquee_offset(m, std::time::Instant::now()))
        .unwrap_or((0.0, 0.0));
    let local_ox = -rect.origin.x + mq_dx;
    let local_oy = -rect.origin.y - layout_box.scroll_top + mq_dy;
    let mut captured: Option<Vec<u8>> = None;
    let ok = canvas
        .with_texture_canvas(&mut target, |tc| {
            tc.set_draw_color(SdlColor::RGBA(0, 0, 0, 0));
            tc.clear();
            tc.set_blend_mode(BlendMode::Blend);
            // Children in the box's local coordinate space, z-index ordered
            // exactly like the normal child pass.
            let mut children: Vec<&LayoutBox> = layout_box.children.iter().collect();
            children.sort_by_key(|c| c.style.z_index);
            for child in &children {
                if child.style.z_index < 0 {
                    render_box(
                        tc, textures, gpu, fonts, text_cache, child, ctx,
                        local_ox, local_oy, scroll_y,
                    );
                }
            }
            for child in &children {
                if child.style.z_index >= 0 {
                    render_box(
                        tc, textures, gpu, fonts, text_cache, child, ctx,
                        local_ox, local_oy, scroll_y,
                    );
                }
            }
            if let Ok(buffer) = tc.read_pixels(
                Some(SdlRect::new(0, 0, w, h)),
                PixelFormatEnum::ABGR8888,
            ) {
                captured = Some(buffer);
            }
        })
        .is_ok();
    if !ok {
        return false;
    }
    let Some(mut buffer) = captured else {
        return false;
    };
    apply_rounded_clip_mask(&mut buffer, w as usize, h as usize, clip_rect, clip_radii);
    let Ok(mut processed) = textures.create_texture_static(PixelFormatEnum::ABGR8888, w, h) else {
        return false;
    };
    if processed.update(None, &buffer, w as usize * 4).is_err() {
        return false;
    }
    processed.set_blend_mode(BlendMode::Blend);
    let _ = canvas.copy(
        &processed,
        None,
        SdlRect::new(
            (rect.origin.x + ox) as i32,
            (rect.origin.y + oy) as i32,
            w,
            h,
        ),
    );
    true
}

/// Multiply the alpha of every pixel outside the rounded clip rect by zero
/// (straight-alpha buffer: RGB stays, alpha carries the coverage).
fn apply_rounded_clip_mask(
    buffer: &mut [u8],
    width: usize,
    height: usize,
    clip: SdlRect,
    radii: [f32; 4],
) {
    let rect = (
        clip.x() as f32,
        clip.y() as f32,
        clip.width() as f32,
        clip.height() as f32,
    );
    for y in 0..height {
        for x in 0..width {
            let cov = rounded_rect_coverage(
                x as f32,
                y as f32,
                rect,
                radii,
                SAMPLES_PER_PIXEL_EDGE,
            );
            if cov >= 1.0 {
                continue;
            }
            let idx = (y * width + x) * 4 + 3;
            if idx < buffer.len() {
                buffer[idx] = (buffer[idx] as f32 * cov) as u8;
            }
        }
    }
}

/// Blit an offscreen composite (`filter`/`clip-path`/`mask` or the raw
/// capture) with the element's transform, opacity and blend mode applied.
#[allow(clippy::too_many_arguments)]
fn blit_effect_texture(
    canvas: &mut Canvas<Window>,
    texture: &mut Texture<'_>,
    layout_box: &LayoutBox,
    ctx: &LayoutContext,
    ox: f32,
    oy: f32,
    opacity: f32,
    has_blend: bool,
) {
    let style = &layout_box.style;
    let rect = layout_box.rect;
    let (w, h) = (rect.width().ceil().max(1.0) as u32, rect.height().ceil().max(1.0) as u32);
    let (tx, ty, sx, sy, angle) = decompose_transform(style, ctx, layout_box);
    let dest_w = (w as f32 * sx).max(1.0) as i32;
    let dest_h = (h as f32 * sy).max(1.0) as i32;
    let cx_offset = ((w as f32 * (sx - 1.0)) / 2.0) as i32;
    let cy_offset = ((h as f32 * (sy - 1.0)) / 2.0) as i32;
    let dest = SdlRect::new(
        (rect.origin.x + ox + tx) as i32 - cx_offset,
        (rect.origin.y + oy + ty) as i32 - cy_offset,
        dest_w as u32,
        dest_h as u32,
    );
    let _ = has_blend;
    texture.set_blend_mode(if has_blend {
        blend_mode_for(&style.mix_blend_mode)
    } else {
        BlendMode::Blend
    });
    if opacity < 0.999 {
        let _ = texture.set_alpha_mod((opacity * 255.0).clamp(0.0, 255.0) as u8);
    } else {
        let _ = texture.set_alpha_mod(255);
    }
    let _ = canvas.copy_ex(texture, None, dest, angle, None, false, false);
}

/// Paint the box without additional transform/opacity compositing.
fn render_box_flat(
    canvas: &mut Canvas<Window>,
    textures: &TextureCreator<WindowContext>,
    gpu: &mut GpuCache,
    fonts: &mut FontManager,
    text_cache: &mut TextCache,
    layout_box: &LayoutBox,
    ctx: &LayoutContext,
    ox: f32,
    oy: f32,
    scroll_y: f32,
    skip_children: bool,
) {
    let style = &layout_box.style;
    let opacity = style.opacity.clamp(0.0, 1.0);
    // Primitive fills must alpha-blend (semi-transparent backgrounds,
    // borders and shadows); reset per box in case an effect pass left a
    // different mode behind.
    canvas.set_blend_mode(BlendMode::Blend);
    // `<marquee>` content scrolls: derive this frame's offset from the clock
    // and translate the children by it (the box itself stays in place).
    let (mq_dx, mq_dy) = layout_box
        .marquee
        .as_ref()
        .map(|m| crate::layout::marquee_offset(m, std::time::Instant::now()))
        .unwrap_or((0.0, 0.0));
    if mq_dx != 0.0 || mq_dy != 0.0 {
        // The subtree repaints every frame; effect composites containing it
        // must not be cached.
        gpu.animated = true;
    }
    let rect = layout_box.rect;
    // `position: fixed` stays put while the document scrolls; `sticky` is
    // clamped between its static position and its containing block.
    let oy = if style.position == Position::Fixed {
        oy + scroll_y
    } else if style.position == Position::Sticky {
        oy - sticky_shift(layout_box, ctx, scroll_y)
    } else {
        oy
    };
    let draw_x = rect.origin.x + ox;
    let draw_y = rect.origin.y + oy;
    let sdl_rect = SdlRect::new(
        draw_x as i32,
        draw_y as i32,
        rect.width().max(0.0) as u32,
        rect.height().max(0.0) as u32,
    );
    let font_px = layout_box.font_px(ctx);
    let radii = border_radii(style, font_px, ctx, rect.width(), rect.height());

    // `backdrop-filter`: blur/tint whatever is already on screen behind the box.
    if !style.backdrop_filter.trim().is_empty() {
        paint_backdrop_filter(canvas, textures, gpu, layout_box, ctx, sdl_rect, scroll_y);
    }

    // Outset box shadows are drawn behind the box; inset ones paint on top of
    // the background (like browsers: background < inset shadow < border <
    // content). Drawing inset shadows first used to hide them completely
    // under the background fill.
    let inset_shadow = style
        .box_shadow
        .as_ref()
        .map(|s| split_shadow_tokens(s).first().map(|t| t.eq_ignore_ascii_case("inset")) == Some(true))
        .unwrap_or(false);
    if let Some(ref shadow) = style.box_shadow {
        if !inset_shadow {
            draw_box_shadow(canvas, textures, gpu, sdl_rect, radii, shadow, opacity);
        }
    }

    // Background and border (with rounded corners).
    paint_background_and_border(
        canvas, textures, gpu, layout_box, ctx, sdl_rect, radii, opacity,
    );

    if let Some(ref shadow) = style.box_shadow {
        if inset_shadow {
            draw_box_shadow(canvas, textures, gpu, sdl_rect, radii, shadow, opacity);
        }
    }

    // Multi-column rules (`column-rule`).
    draw_column_rules(canvas, layout_box, ctx, ox, oy, opacity);

    // `<progress>` / `<meter>` value fills.
    if let Some((fraction, kind)) = progress_fraction(&layout_box.element) {
        let content = layout_box.content_rect(ctx);
        let bar_x = content.origin.x + ox + 2.0;
        let bar_y = content.origin.y + oy + 2.0;
        let bar_w = (content.width() - 4.0).max(0.0);
        let bar_h = (content.height() - 4.0).max(0.0);
        if bar_w > 0.0 && bar_h > 0.0 {
            canvas.set_blend_mode(BlendMode::Blend);
            canvas.set_draw_color(SdlColor::RGBA(228, 228, 228, 255));
            let _ = canvas.fill_rect(SdlRect::new(
                bar_x as i32,
                bar_y as i32,
                bar_w as u32,
                bar_h as u32,
            ));
            let fill = fraction.clamp(0.0, 1.0);
            if fill > 0.0 {
                let color = match kind {
                    "meter-low" => SdlColor::RGBA(214, 120, 60, 255),
                    "meter-high" => SdlColor::RGBA(214, 60, 60, 255),
                    "progress" => SdlColor::RGBA(46, 140, 230, 255),
                    _ => SdlColor::RGBA(80, 170, 90, 255),
                };
                canvas.set_draw_color(color);
                let _ = canvas.fill_rect(SdlRect::new(
                    bar_x as i32,
                    bar_y as i32,
                    (bar_w * fill) as u32,
                    bar_h as u32,
                ));
            }
        }
    }

    // Checkbox ticks / radio dots (the `checked` attribute drives them).
    draw_check_indicator(canvas, layout_box, ctx, ox, oy);

    // Outline (outside the border box).
    draw_outline(canvas, layout_box, ctx, draw_x, draw_y, opacity);

    // List marker before the content.
    if let Some(ref marker) = layout_box.list_marker {
        let content = layout_box.content_rect(ctx);
        let marker_x = match style.list_style_position.as_str() {
            "inside" => content.origin.x + ox,
            _ => content.origin.x + ox - 24.0,
        };
        draw_text_run(
            canvas, textures, fonts, text_cache, marker, style, 30.0,
            rect.height().max(font_px * 1.2), marker_x, content.origin.y + oy, opacity, ctx,
            false,
        );
    }

    // Replaced content (images, inline SVG, video frames).
    if let Some(ref image) = layout_box.replaced_image {
        let content = layout_box.content_rect(ctx);
        let dest = PixelRect::new(
            crate::layout::PixelPoint::new(content.origin.x + ox, content.origin.y + oy),
            crate::layout::PixelSize::new(content.width(), content.height()),
        );
        let inner_radii = inset_radii(radii, 0.0);
        draw_fitted_image(
            canvas, textures, gpu, image, dest, &style.object_fit, &style.object_position,
            inner_radii, opacity, None,
        );
    }

    let is_video = html::tag_name(&layout_box.element).as_deref() == Some("video");
    if is_video {
        let content = layout_box.content_rect(ctx);
        let dest = PixelRect::new(
            crate::layout::PixelPoint::new(content.origin.x + ox, content.origin.y + oy),
            crate::layout::PixelSize::new(content.width(), content.height()),
        );
        if let Some(frame) = current_video_frame(
            &layout_box.element,
            content.width().max(1.0) as u32,
            content.height().max(1.0) as u32,
            ctx,
        ) {
            draw_video_frame(
                canvas, textures, gpu, &layout_box.element, &frame, dest,
                &style.object_fit, &style.object_position, inset_radii(radii, 0.0), opacity,
            );
        }
    }

    // Generated content (::before / ::after), form-control values and any
    // other text owned by the box itself rather than by an anonymous child.
    if let Some(ref text) = layout_box.text_run {
        let content = layout_box.content_rect(ctx);
        let mut text_style = style.clone();
        if layout_box.placeholder {
            text_style.color = Color::rgba(117, 117, 117, 1.0);
        }
        draw_text_run(
            canvas,
            textures,
            fonts,
            text_cache,
            text,
            &text_style,
            content.width(),
            content.height(),
            content.origin.x + ox,
            content.origin.y + oy,
            opacity,
            ctx,
            false,
        );
    }

    // Fallback for boxes whose text never became an anonymous inline run.
    // Only paint it when the box has no children at all, otherwise the text
    // belongs to those children and would be drawn twice (over itself).
    // Pseudo-element boxes (::before / ::after) never inherit their origin
    // element's text: a `content: ""` bar would otherwise re-paint the whole
    // heading wrapped into the bar's narrow width.
    if layout_box.text_run.is_none()
        && layout_box.children.is_empty()
        && layout_box.pseudo.is_none()
    {
        let text = html::direct_text(&layout_box.element);
        if !text.trim().is_empty() {
            draw_text_run(
                canvas, textures, fonts, text_cache, &text, style,
                layout_box.content_rect(ctx).width(),
                layout_box.content_rect(ctx).height(),
                layout_box.content_rect(ctx).origin.x + ox,
                layout_box.content_rect(ctx).origin.y + oy,
                opacity, ctx,
                false,
            );
        }
    }

    // Paint negative z-index children behind the remaining children.
    let mut children: Vec<&LayoutBox> = layout_box.children.iter().collect();
    children.sort_by_key(|c| c.style.z_index);

    // Children of a scrolled container are translated by its offset; a
    // marquee additionally shifts them by the live scroll animation.
    let child_ox = ox + mq_dx;
    let child_oy = oy - layout_box.scroll_top + mq_dy;
    let clip = clip_rect_for_style(style, sdl_rect, ctx, font_px, layout_box);
    let previous_clip = canvas.clip_rect();
    if !skip_children {
        if let Some(clip) = clip {
            canvas.set_clip_rect(clip);
        }
        for child in &children {
            if child.style.z_index < 0 {
                render_box(
                    canvas, textures, gpu, fonts, text_cache, child, ctx, child_ox, child_oy,
                    scroll_y,
                );
            }
        }
        for child in &children {
            if child.style.z_index >= 0 {
                render_box(
                    canvas, textures, gpu, fonts, text_cache, child, ctx, child_ox, child_oy,
                    scroll_y,
                );
            }
        }
        canvas.set_clip_rect(previous_clip);
    }
}

/// Corner radii [top-left, top-right, bottom-right, bottom-left] in pixels.
fn border_radii(
    style: &crate::css::ComputedStyle,
    font_px: f32,
    ctx: &LayoutContext,
    width: f32,
    height: f32,
) -> [f32; 4] {
    let w = resolve_len(style.border_radius.top.clone(), font_px, ctx, width);
    let x = resolve_len(style.border_radius.right.clone(), font_px, ctx, width);
    let y = resolve_len(style.border_radius.bottom.clone(), font_px, ctx, width);
    let z = resolve_len(style.border_radius.left.clone(), font_px, ctx, width);
    let r = [w.max(0.0), x.max(0.0), y.max(0.0), z.max(0.0)];
    let max_r = (width.min(height) / 2.0).max(0.0);
    r.map(|v| v.min(max_r))
}

fn inset_radii(radii: [f32; 4], inset: f32) -> [f32; 4] {
    radii.map(|v| (v - inset).max(0.0))
}

/// Horizontal spans of a rounded rectangle, one per scanline.
fn rounded_rect_spans(rect: SdlRect, radii: [f32; 4]) -> Vec<(i32, i32, i32)> {
    let w = rect.width() as i32;
    let h = rect.height() as i32;
    if w <= 0 || h <= 0 {
        return Vec::new();
    }
    let [tl, tr, br, bl] = radii;
    if tl <= 0.0 && tr <= 0.0 && br <= 0.0 && bl <= 0.0 {
        return vec![(rect.y(), rect.x(), rect.x() + w)];
    }
    let mut spans = Vec::with_capacity(h as usize);
    for row in 0..h {
        let yc = row as f32 + 0.5;
        let mut left = 0.0f32;
        let mut right = 0.0f32;
        if tl > 0.0 && yc < tl {
            let dy = tl - yc;
            left = left.max(tl - (tl * tl - dy * dy).max(0.0).sqrt());
        }
        if bl > 0.0 && yc > h as f32 - bl {
            let dy = yc - (h as f32 - bl);
            left = left.max(bl - (bl * bl - dy * dy).max(0.0).sqrt());
        }
        if tr > 0.0 && yc < tr {
            let dy = tr - yc;
            right = right.max(tr - (tr * tr - dy * dy).max(0.0).sqrt());
        }
        if br > 0.0 && yc > h as f32 - br {
            let dy = yc - (h as f32 - br);
            right = right.max(br - (br * br - dy * dy).max(0.0).sqrt());
        }
        let x1 = rect.x() + left.ceil() as i32;
        let x2 = rect.x() + w - right.ceil() as i32;
        if x2 > x1 {
            spans.push((rect.y() + row, x1, x2));
        }
    }
    spans
}

fn fill_rounded(
    canvas: &mut Canvas<Window>,
    textures: &TextureCreator<WindowContext>,
    gpu: &mut GpuCache,
    rect: SdlRect,
    radii: [f32; 4],
    color: SdlColor,
    dpr: f32,
) {
    if rect.width() == 0 || rect.height() == 0 {
        return;
    }
    let dpr = dpr.max(1.0);
    if !any_positive(radii) {
        // Square corners: a plain GPU rect fill is all it takes.
        canvas.set_draw_color(color);
        let _ = canvas.fill_rect(rect);
        return;
    }
    // The coverage mask is rasterised at device resolution and blitted at
    // the logical rect: with the renderer scaled by dpr the device dest size
    // equals the texture size, so the antialiased curve lands 1:1 on screen
    // instead of being stretched (which is what made corners look soft).
    let key = MaskKey {
        w: (rect.width() as f32 * dpr).round().max(1.0) as u32,
        h: (rect.height() as f32 * dpr).round().max(1.0) as u32,
        r: [
            (radii[0] * dpr).round().max(0.0) as u32,
            (radii[1] * dpr).round().max(0.0) as u32,
            (radii[2] * dpr).round().max(0.0) as u32,
            (radii[3] * dpr).round().max(0.0) as u32,
        ],
    };
    // White rounded-rect coverage mask, rendered once and reused for every
    // tint. Drawing a rounded box becomes a single color-modulated blit.
    if gpu.masks.get(&key).is_none() {
        let surface = match make_mask_surface(key.w, key.h, key.r) {
            Some(s) => s,
            None => return,
        };
        if let Ok(tex) = textures.create_texture_from_surface(&surface) {
            gpu.masks.insert(key.clone(), OwnedTexture::from_texture(tex));
        } else {
            return;
        }
    }
    let Some(entry) = gpu.masks.get_mut(&key) else {
        return;
    };
    let texture = &mut entry.0;
    texture.set_blend_mode(BlendMode::Blend);
    texture.set_color_mod(color.r, color.g, color.b);
    let _ = texture.set_alpha_mod(color.a);
    let _ = canvas.copy(texture, None, rect);
    // Restore neutral state for later users of the same mask.
    texture.set_color_mod(255, 255, 255);
    texture.set_alpha_mod(255);
}

/// Build the rounded-rect coverage mask as a white-on-transparent surface.
///
/// Corners are antialiased with 4×4 per-pixel supersampling: a browser draws
/// smooth curves, and the previous hard 0/255 coverage made every rounded
/// corner of every card, pill and table stair-step.
fn make_mask_surface(w: u32, h: u32, r: [u32; 4]) -> Option<Surface<'static>> {
    let mut surface = Surface::new(w, h, PixelFormatEnum::ARGB8888).ok()?;
    let pitch = surface.pitch() as usize;
    let radii_f = [r[0] as f32, r[1] as f32, r[2] as f32, r[3] as f32];
    let rect = (0.0f32, 0.0f32, w as f32, h as f32);
    surface.with_lock_mut(|buf| {
        for y in 0..h {
            for x in 0..w {
                let cov = rounded_rect_coverage(
                    x as f32,
                    y as f32,
                    rect,
                    radii_f,
                    SAMPLES_PER_PIXEL_EDGE,
                );
                if cov > 0.0 {
                    let idx = y as usize * pitch + x as usize * 4;
                    if idx + 3 < buf.len() {
                        buf[idx] = 255;                     // B
                        buf[idx + 1] = 255;                 // G
                        buf[idx + 2] = 255;                 // R
                        buf[idx + 3] = (cov * 255.0) as u8; // A
                    }
                }
            }
        }
    });
    Some(surface)
}

/// Sub-pixel samples per axis when antialiasing rounded corners.
const SAMPLES_PER_PIXEL_EDGE: u32 = 4;

/// Fractional coverage of the pixel whose top-left corner sits at (px, py)
/// for a rounded rectangle, by supersampling `n × n` points per pixel.
fn rounded_rect_coverage(
    px: f32,
    py: f32,
    rect: (f32, f32, f32, f32),
    radii: [f32; 4],
    n: u32,
) -> f32 {
    let (rx, ry, rw, rh) = rect;
    if rw <= 0.0 || rh <= 0.0 {
        return 0.0;
    }
    let [tl, tr, br, bl] = radii;
    if tl <= 0.0 && tr <= 0.0 && br <= 0.0 && bl <= 0.0 {
        return 1.0; // straight edges: every pixel of the fill is fully covered
    }
    let step = 1.0 / n as f32;
    let mut inside = 0u32;
    let total = n * n;
    for j in 0..n {
        for i in 0..n {
            let sx = px + (i as f32 + 0.5) * step;
            let sy = py + (j as f32 + 0.5) * step;
            if rounded_rect_contains(sx, sy, rx, ry, rw, rh, tl, tr, br, bl) {
                inside += 1;
            }
        }
    }
    inside as f32 / total as f32
}

/// Point-in-rounded-rectangle test with per-corner radii.
#[allow(clippy::too_many_arguments)]
fn rounded_rect_contains(
    x: f32,
    y: f32,
    rx: f32,
    ry: f32,
    rw: f32,
    rh: f32,
    tl: f32,
    tr: f32,
    br: f32,
    bl: f32,
) -> bool {
    if x < rx || y < ry || x >= rx + rw || y >= ry + rh {
        return false;
    }
    // Distance to each corner's circle centre when inside its corner zone.
    let corners = [
        (rx + tl, ry + tl, tl, x < rx + tl && y < ry + tl),
        (rx + rw - tr, ry + tr, tr, x >= rx + rw - tr && y < ry + tr),
        (rx + rw - br, ry + rh - br, br, x >= rx + rw - br && y >= ry + rh - br),
        (rx + bl, ry + rh - bl, bl, x < rx + bl && y >= ry + rh - bl),
    ];
    for (cx, cy, r, in_zone) in corners {
        if in_zone {
            let dx = x - cx;
            let dy = y - cy;
            return dx * dx + dy * dy <= r * r;
        }
    }
    true
}

/// Paint the background color, background image/gradient, and border.
fn paint_background_and_border(
    canvas: &mut Canvas<Window>,
    textures: &TextureCreator<WindowContext>,
    gpu: &mut GpuCache,
    layout_box: &LayoutBox,
    ctx: &LayoutContext,
    rect: SdlRect,
    radii: [f32; 4],
    opacity: f32,
) {
    let style = &layout_box.style;
    let font_px = layout_box.font_px(ctx);
    let bw = layout_box.rect.width();
    let widths = [
        resolve_len(style.border_width.top.clone(), font_px, ctx, bw),
        resolve_len(style.border_width.right.clone(), font_px, ctx, bw),
        resolve_len(style.border_width.bottom.clone(), font_px, ctx, bw),
        resolve_len(style.border_width.left.clone(), font_px, ctx, bw),
    ];
    let styles = [
        style.border_style_at(0),
        style.border_style_at(1),
        style.border_style_at(2),
        style.border_style_at(3),
    ];
    let colors = [
        style.border_color_at(0),
        style.border_color_at(1),
        style.border_color_at(2),
        style.border_color_at(3),
    ];
    let has_border = widths.iter().any(|w| *w > 0.0) && styles.iter().any(|s| s.is_visible());
    let radii_zero = !any_positive(radii);

    let (top_w, right_w, bottom_w, left_w) = (widths[0], widths[1], widths[2], widths[3]);
    let inner = SdlRect::new(
        rect.x() + left_w as i32,
        rect.y() + top_w as i32,
        (rect.width() as i32 - left_w as i32 - right_w as i32).max(0) as u32,
        (rect.height() as i32 - top_w as i32 - bottom_w as i32).max(0) as u32,
    );
    let inner_radii = [
        (radii[0] - top_w.max(left_w)).max(0.0),
        (radii[1] - top_w.max(right_w)).max(0.0),
        (radii[2] - bottom_w.max(right_w)).max(0.0),
        (radii[3] - bottom_w.max(left_w)).max(0.0),
    ];
    let bg_color = apply_opacity(style.background_color, opacity);

    // `background-clip` decides how far the background color spreads.
    let pad_t = resolve_len(style.padding.top.clone(), font_px, ctx, bw);
    let pad_r = resolve_len(style.padding.right.clone(), font_px, ctx, bw);
    let pad_b = resolve_len(style.padding.bottom.clone(), font_px, ctx, bw);
    let pad_l = resolve_len(style.padding.left.clone(), font_px, ctx, bw);
    let bg_rect = match style.background_clip.as_str() {
        "padding-box" => inner,
        "content-box" => SdlRect::new(
            inner.x() + pad_l as i32,
            inner.y() + pad_t as i32,
            (inner.width() as i32 - pad_l as i32 - pad_r as i32).max(0) as u32,
            (inner.height() as i32 - pad_t as i32 - pad_b as i32).max(0) as u32,
        ),
        _ => rect,
    };
    let bg_radii = if bg_rect.width() == rect.width() && bg_rect.height() == rect.height() {
        radii
    } else {
        inner_radii
    };

    // Background first, then the border. Rounded corners go through the
    // masked ring painter, which handles uniform *and* per-side border
    // colours correctly (a `border-radius: 50%` spinner with a different
    // `border-top-color` used to fall back to straight edges — a diamond).
    if bg_color.a > 0.0 {
        fill_rounded(canvas, textures, gpu, bg_rect, bg_radii, bg_color.to_sdl2_color(), ctx.dpr);
    }
    paint_background_image(canvas, textures, gpu, layout_box, ctx, inner, inner_radii, opacity);
    if has_border {
        if !radii_zero {
            paint_border_rounded(canvas, textures, gpu, rect, radii, widths, styles, colors, opacity, ctx.dpr);
        } else {
            paint_border_sides(canvas, rect, widths, styles, colors, opacity);
        }
    }
}

/// Paint a rounded border ring with per-side colours: each edge is a masked
/// GPU blit of the side's trapezoid clipped to the ring between the rounded
/// outer rect and the rounded inner rect. This is what makes things like the
/// classic spinner (`border-radius: 50%` with a different `border-top-color`)
/// render as a circle instead of a rotated square.
#[allow(clippy::too_many_arguments)]
fn paint_border_rounded(
    canvas: &mut Canvas<Window>,
    textures: &TextureCreator<WindowContext>,
    gpu: &mut GpuCache,
    rect: SdlRect,
    radii: [f32; 4],
    widths: [f32; 4],
    styles: [BorderStyle; 4],
    colors: [Color; 4],
    opacity: f32,
    dpr: f32,
) {
    // Dashed/dotted/double edges keep the square-corner painter (rare with
    // rounded corners, and segments would need arc-aware clipping anyway).
    let solid = styles.iter().all(|s| *s == BorderStyle::Solid || !s.is_visible());
    if !solid {
        paint_border_sides(canvas, rect, widths, styles, colors, opacity);
        return;
    }
    let dpr = dpr.max(1.0);
    let (top_w, right_w, bottom_w, left_w) = (
        widths[0].round().max(0.0),
        widths[1].round().max(0.0),
        widths[2].round().max(0.0),
        widths[3].round().max(0.0),
    );
    let w = rect.width() as i32;
    let h = rect.height() as i32;
    if w <= 0 || h <= 0 {
        return;
    }
    // Ring coverage is rasterised at device resolution (see fill_rounded)
    // and blitted at the logical rect for a 1:1 landing on screen.
    let key = BorderRingKey {
        w: (w as f32 * dpr).round().max(1.0) as u32,
        h: (h as f32 * dpr).round().max(1.0) as u32,
        r: [
            (radii[0] * dpr).round().max(0.0) as u32,
            (radii[1] * dpr).round().max(0.0) as u32,
            (radii[2] * dpr).round().max(0.0) as u32,
            (radii[3] * dpr).round().max(0.0) as u32,
        ],
        t: (top_w * dpr).round().max(0.0) as u32,
        rr: (right_w * dpr).round().max(0.0) as u32,
        b: (bottom_w * dpr).round().max(0.0) as u32,
        l: (left_w * dpr).round().max(0.0) as u32,
    };
    for (side, color) in [(0usize, colors[0]), (1, colors[1]), (2, colors[2]), (3, colors[3])] {
        let width = [top_w, right_w, bottom_w, left_w][side];
        if width <= 0.0 || !styles[side].is_visible() {
            continue;
        }
        if gpu.border_rings.get(&(key.clone(), side)).is_none() {
            let Some(surface) = make_border_ring_surface(key.w, key.h, key.r, key.t, key.rr, key.b, key.l, side)
            else {
                continue;
            };
            if let Ok(tex) = textures.create_texture_from_surface(&surface) {
                gpu.border_rings.insert((key.clone(), side), OwnedTexture::from_texture(tex));
            } else {
                continue;
            }
        }
        let Some(entry) = gpu.border_rings.get_mut(&(key.clone(), side)) else {
            continue;
        };
        let texture = &mut entry.0;
        let c = apply_opacity(color, opacity).to_sdl2_color();
        texture.set_blend_mode(BlendMode::Blend);
        texture.set_color_mod(c.r, c.g, c.b);
        let _ = texture.set_alpha_mod(c.a);
        let _ = canvas.copy(texture, None, rect);
        texture.set_color_mod(255, 255, 255);
        texture.set_alpha_mod(255);
    }
}

/// One cached rounded-border ring (per side).
type BorderRingKey = RingKeyShape;

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
struct RingKeyShape {
    w: u32,
    h: u32,
    r: [u32; 4],
    t: u32,
    rr: u32,
    b: u32,
    l: u32,
}

/// Build the coverage surface for one side of a rounded border ring.
/// `side`: 0=top, 1=right, 2=bottom, 3=left. Corner pixels are split along
/// the diagonal between the outer and inner corners, like browsers do, and
/// the ring edges are antialiased with 4×4 per-pixel supersampling (the old
/// hard 0/255 rings made border curves look stair-stepped and ragged).
fn make_border_ring_surface(
    w: u32,
    h: u32,
    radii: [u32; 4],
    top: u32,
    right: u32,
    bottom: u32,
    left: u32,
    side: usize,
) -> Option<Surface<'static>> {
    let mut surface = Surface::new(w.max(1), h.max(1), PixelFormatEnum::ARGB8888).ok()?;
    let pitch = surface.pitch() as usize;
    let radii_f = [
        radii[0] as f32,
        radii[1] as f32,
        radii[2] as f32,
        radii[3] as f32,
    ];
    let outer = (0.0f32, 0.0f32, w.max(1) as f32, h.max(1) as f32);
    let inner = (
        left as f32,
        top as f32,
        ((w as i32 - left as i32 - right as i32).max(0)) as f32,
        ((h as i32 - top as i32 - bottom as i32).max(0)) as f32,
    );
    let inner_radii = [
        (radii[0] as f32 - top.max(left) as f32).max(0.0),
        (radii[1] as f32 - top.max(right) as f32).max(0.0),
        (radii[2] as f32 - bottom.max(right) as f32).max(0.0),
        (radii[3] as f32 - bottom.max(left) as f32).max(0.0),
    ];
    let iw = inner.2 as i32;
    let ih = inner.3 as i32;
    let inner_rect = SdlRect::new(inner.0 as i32, inner.1 as i32, iw.max(0) as u32, ih.max(0) as u32);

    surface.with_lock_mut(|buf| {
        for y in 0..h.max(1) {
            for x in 0..w.max(1) {
                // Supersample: coverage = (inside outer) − (inside inner).
                let mut cov = 0u32;
                let n = SAMPLES_PER_PIXEL_EDGE;
                let step = 1.0 / n as f32;
                let mut outer_hits = 0u32;
                let mut inner_hits = 0u32;
                for j in 0..n {
                    for i in 0..n {
                        let sx = x as f32 + (i as f32 + 0.5) * step;
                        let sy = y as f32 + (j as f32 + 0.5) * step;
                        let in_outer =
                            rounded_rect_contains(sx, sy, outer.0, outer.1, outer.2, outer.3,
                                radii_f[0], radii_f[1], radii_f[2], radii_f[3]);
                        if in_outer {
                            outer_hits += 1;
                        }
                        let in_inner = rounded_rect_contains(sx, sy, inner.0, inner.1, inner.2,
                            inner.3, inner_radii[0], inner_radii[1], inner_radii[2], inner_radii[3]);
                        if in_inner {
                            inner_hits += 1;
                        }
                    }
                }
                if outer_hits <= inner_hits {
                    continue;
                }
                cov = outer_hits - inner_hits;
                let alpha = cov as f32 / (n * n) as f32;
                // Assign the pixel to a side (centre sample decides, matching
                // browsers' diagonal corner split).
                let s = side_of_pixel(
                    x as i32,
                    y as i32,
                    w.max(1) as i32,
                    h.max(1) as i32,
                    inner_rect,
                    radii_f,
                    top as i32,
                    right as i32,
                    bottom as i32,
                    left as i32,
                );
                if s != side {
                    continue;
                }
                let idx = y as usize * pitch + x as usize * 4;
                if idx + 3 < buf.len() {
                    let a = (alpha * 255.0).round() as u8;
                    buf[idx] = 255;     // B
                    buf[idx + 1] = 255; // G
                    buf[idx + 2] = 255; // R
                    buf[idx + 3] = a;   // A
                }
            }
        }
    });
    Some(surface)
}

/// Decide which border side owns a ring pixel. Corner regions split along the
/// 45-degree diagonal between the outer and inner corners, like browsers do.
#[allow(clippy::too_many_arguments)]
fn side_of_pixel(
    x: i32,
    y: i32,
    _w: i32,
    _h: i32,
    inner: SdlRect,
    _radii: [f32; 4],
    _top: i32,
    _right: i32,
    _bottom: i32,
    _left: i32,
) -> usize {
    let ix = inner.x();
    let iy = inner.y();
    let ix2 = ix + inner.width() as i32;
    let iy2 = iy + inner.height() as i32;
    let dx_left = ix - x; // > 0 when the pixel is left of the inner rect
    let dx_right = x - ix2; // > 0 when right of it
    let dy_up = iy - y; // > 0 when above it
    let dy_down = y - iy2; // > 0 when below it
    if dx_left > 0 && dy_up > 0 {
        // Top-left corner region.
        return if dy_up >= dx_left { 0 } else { 3 };
    }
    if dx_right > 0 && dy_up > 0 {
        // Top-right corner region.
        return if dy_up >= dx_right { 0 } else { 1 };
    }
    if dx_left > 0 && dy_down > 0 {
        // Bottom-left corner region.
        return if dy_down >= dx_left { 2 } else { 3 };
    }
    if dx_right > 0 && dy_down > 0 {
        // Bottom-right corner region.
        return if dy_down >= dx_right { 2 } else { 1 };
    }
    // Pure edge bands.
    if dy_up > 0 {
        0
    } else if dy_down > 0 {
        2
    } else if dx_left > 0 {
        3
    } else {
        1
    }
}

/// Paint each border edge separately so per-side widths, colors and line
/// styles (dashed, dotted, double, groove, …) are honoured.
fn paint_border_sides(
    canvas: &mut Canvas<Window>,
    rect: SdlRect,
    widths: [f32; 4],
    styles: [BorderStyle; 4],
    colors: [Color; 4],
    opacity: f32,
) {
    let px = |v: f32| v.round().max(0.0) as i32;
    let x = rect.x();
    let y = rect.y();
    let w = rect.width() as i32;
    let h = rect.height() as i32;
    let (top, right, bottom, left) = (px(widths[0]), px(widths[1]), px(widths[2]), px(widths[3]));
    let inner_h = (h - top - bottom).max(0);
    let inner_w = (w - left - right).max(0);

    if top > 0 {
        draw_border_edge(
            canvas, x, y, w.max(0) as u32, top as u32, styles[0], colors[0], opacity, true,
        );
    }
    if bottom > 0 {
        draw_border_edge(
            canvas, x, y + h - bottom, w.max(0) as u32, bottom as u32, styles[2], colors[2],
            opacity, true,
        );
    }
    if left > 0 {
        draw_border_edge(
            canvas, x, y + top, left as u32, inner_h as u32, styles[3], colors[3], opacity, false,
        );
    }
    if right > 0 {
        draw_border_edge(
            canvas, x + w - right, y + top, right as u32, inner_h as u32, styles[1], colors[1],
            opacity, false,
        );
    }
    let _ = inner_w;
}

/// Lighten (`factor > 1`) or darken (`factor < 1`) a color.
fn shade(color: Color, factor: f32) -> Color {
    let f = |v: u8| (v as f32 * factor).clamp(0.0, 255.0) as u8;
    Color::rgba(f(color.r), f(color.g), f(color.b), color.a)
}

/// Fill a rectangular segment of a border edge.
fn border_segment(
    canvas: &mut Canvas<Window>,
    x: i32,
    y: i32,
    w: u32,
    h: u32,
    offset: i32,
    size: i32,
    horizontal: bool,
) {
    if size <= 0 {
        return;
    }
    if horizontal {
        let _ = canvas.fill_rect(SdlRect::new(x + offset, y, size as u32, h));
    } else {
        let _ = canvas.fill_rect(SdlRect::new(x, y + offset, w, size as u32));
    }
}

/// Draw one border edge, honouring its line style.
#[allow(clippy::too_many_arguments)]
fn draw_border_edge(
    canvas: &mut Canvas<Window>,
    x: i32,
    y: i32,
    w: u32,
    h: u32,
    style: BorderStyle,
    color: Color,
    opacity: f32,
    horizontal: bool,
) {
    if w == 0 || h == 0 || !style.is_visible() {
        return;
    }
    let thickness = if horizontal { h as i32 } else { w as i32 };
    let length = if horizontal { w as i32 } else { h as i32 };
    canvas.set_draw_color(apply_opacity(color, opacity).to_sdl2_color());
    match style {
        BorderStyle::Dashed => {
            let dash = (thickness * 2).max(3);
            let gap = (thickness * 2).max(3);
            let mut pos = 0;
            while pos < length {
                border_segment(
                    canvas, x, y, w, h, pos, dash.min(length - pos), horizontal,
                );
                pos += dash + gap;
            }
        }
        BorderStyle::Dotted => {
            let step = (thickness * 2).max(3);
            let mut pos = 0;
            while pos < length {
                border_segment(
                    canvas, x, y, w, h, pos, thickness.min(length - pos), horizontal,
                );
                pos += step;
            }
        }
        BorderStyle::Double => {
            let third = (thickness / 3).max(1);
            border_segment(canvas, x, y, w, h, 0, third, horizontal);
            border_segment(
                canvas, x, y, w, h, thickness - third, third, horizontal,
            );
        }
        BorderStyle::Groove | BorderStyle::Inset => {
            canvas.set_draw_color(apply_opacity(shade(color, 0.72), opacity).to_sdl2_color());
            let _ = canvas.fill_rect(SdlRect::new(x, y, w, h));
        }
        BorderStyle::Ridge | BorderStyle::Outset => {
            canvas.set_draw_color(apply_opacity(shade(color, 1.25), opacity).to_sdl2_color());
            let _ = canvas.fill_rect(SdlRect::new(x, y, w, h));
        }
        _ => {
            let _ = canvas.fill_rect(SdlRect::new(x, y, w, h));
        }
    }
}

fn any_positive(r: [f32; 4]) -> bool {
    r.iter().any(|v| *v > 0.0)
}

/// Draw CSS `background-image` (url or gradient) with size/position/repeat.
fn paint_background_image(
    canvas: &mut Canvas<Window>,
    textures: &TextureCreator<WindowContext>,
    gpu: &mut GpuCache,
    layout_box: &LayoutBox,
    ctx: &LayoutContext,
    area: SdlRect,
    radii: [f32; 4],
    opacity: f32,
) -> Option<()> {
    let style = &layout_box.style;
    let value = style.background_image.as_deref()?;
    let base: std::rc::Rc<DecodedImage> = if value.contains("gradient(") {
        // Gradients are cached as textures: rasterising the stops for every
        // tile on every frame was pure CPU churn. A gradient's intrinsic
        // size is the painting area, so one blit covers it.
        let gkey = (value.to_string(), area.width().max(1), area.height().max(1));
        if gpu.gradients.get(&gkey).is_none() {
            let img = render_gradient(value, gkey.1, gkey.2)?;
            let surface = surface_from_image(&img);
            if let Ok(tex) = textures.create_texture_from_surface(&surface) {
                gpu.gradients
                    .insert(gkey.clone(), OwnedTexture::from_texture(tex));
            } else {
                return None;
            }
        }
        let entry = gpu.gradients.get_mut(&gkey)?;
        entry.0.set_blend_mode(BlendMode::Blend);
        let _ = entry.0.set_alpha_mod((opacity.clamp(0.0, 1.0) * 255.0) as u8);
        let prev_clip = canvas.clip_rect();
        canvas.set_clip_rect(intersect_clip(prev_clip, area));
        let _ = canvas.copy(&entry.0, None, area);
        canvas.set_clip_rect(prev_clip);
        return Some(());
    } else {
        layout_box.background_image.clone().or_else(|| {
            extract_urls(value)
                .into_iter()
                .next()
                .and_then(|url| ctx.assets.borrow_mut().image(&url))
        })?
    };

    let (tile_w, tile_h) = background_tile_size(style, ctx, layout_box, &base, area);
    if tile_w <= 0.0 || tile_h <= 0.0 {
        return None;
    }

    let (pos_x, pos_y) = background_position(
        style,
        area.width() as f32,
        area.height() as f32,
        tile_w,
        tile_h,
    );
    let repeat = style.background_repeat.to_lowercase();
    let rep_x = repeat.contains("repeat") && !repeat.contains("no-repeat");
    let rep_y = rep_x;

    let mut xs: Vec<i32> = vec![area.x() + pos_x as i32];
    if rep_x {
        xs.clear();
        let mut x = area.x() + pos_x as i32 - tile_w.ceil() as i32;
        while x < area.x() + area.width() as i32 {
            xs.push(x);
            x += tile_w.ceil() as i32;
        }
    }
    let mut ys: Vec<i32> = vec![area.y() + pos_y as i32];
    if rep_y {
        ys.clear();
        let mut y = area.y() + pos_y as i32 - tile_h.ceil() as i32;
        while y < area.y() + area.height() as i32 {
            ys.push(y);
            y += tile_h.ceil() as i32;
        }
    }

    let prev_clip = canvas.clip_rect();
    canvas.set_clip_rect(intersect_clip(prev_clip, area));
    for y in &ys {
        for x in &xs {
            let dst = PixelRect::new(
                crate::layout::PixelPoint::new(*x as f32, *y as f32),
                crate::layout::PixelSize::new(tile_w, tile_h),
            );
            draw_fitted_image(
                canvas, textures, gpu, &base, dst, "fill", "center", radii, opacity, Some(area),
            );
        }
    }
    canvas.set_clip_rect(prev_clip);
    Some(())
}

fn background_tile_size(
    style: &crate::css::ComputedStyle,
    ctx: &LayoutContext,
    layout_box: &LayoutBox,
    image: &DecodedImage,
    area: SdlRect,
) -> (f32, f32) {
    let font_px = layout_box.font_px(ctx);
    let aw = area.width() as f32;
    let ah = area.height() as f32;
    match &style.background_size {
        BackgroundSize::Cover => {
            let s = (aw / image.width.max(1) as f32).max(ah / image.height.max(1) as f32);
            (image.width as f32 * s, image.height as f32 * s)
        }
        BackgroundSize::Contain => {
            let s = (aw / image.width.max(1) as f32).min(ah / image.height.max(1) as f32);
            (image.width as f32 * s, image.height as f32 * s)
        }
        BackgroundSize::Lengths(w, h) => {
            let rw = if matches!(w, Length::Auto | Length::None) {
                image.width as f32
            } else {
                resolve_len(w.clone(), font_px, ctx, aw)
            };
            let rh = if matches!(h, Length::Auto | Length::None) {
                image.height as f32
            } else {
                resolve_len(h.clone(), font_px, ctx, ah)
            };
            (rw.max(1.0), rh.max(1.0))
        }
        BackgroundSize::Auto => (image.width as f32, image.height as f32),
    }
}

fn background_position(
    style: &crate::css::ComputedStyle,
    area_w: f32,
    area_h: f32,
    tile_w: f32,
    tile_h: f32,
) -> (f32, f32) {
    let mut parts = style.background_position.split_whitespace();
    let parse = |s: Option<&str>, area: f32, tile: f32| -> f32 {
        match s {
            Some(v) if v.ends_with('%') => {
                (area - tile) * v.trim_end_matches('%').parse::<f32>().unwrap_or(0.0) / 100.0
            }
            Some(v) if v == "center" => (area - tile) / 2.0,
            Some(v) if v == "right" || v == "bottom" => area - tile,
            Some(v) if v == "left" || v == "top" => 0.0,
            Some(v) => v.trim_end_matches("px").parse::<f32>().unwrap_or(0.0),
            None => 0.0,
        }
    };
    let x = parse(parts.next(), area_w, tile_w);
    let y = parse(parts.next(), area_h, tile_h);
    (x, y)
}

/// One baked `box-shadow`: layered rounded rects composited on the CPU the
/// first time this exact shadow is seen, then a single GPU blit forever
/// after. `inset` shadows are drawn as rings inside the box.
#[allow(clippy::too_many_arguments)]
/// Tokenize a shadow string on whitespace, keeping colour functions like
/// `rgba(108, 140, 255, 0.45)` and `rgb(0 0 0 / 50%)` as one token. Splitting
/// naively used to shatter the colour across four tokens, so every shadow
/// with a spaced `rgba(...)` fell back to default black.
fn split_shadow_tokens(shadow: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut depth = 0i32;
    for ch in shadow.chars() {
        match ch {
            '(' => {
                depth += 1;
                current.push(ch);
            }
            ')' => {
                depth -= 1;
                current.push(ch);
            }
            c if c.is_whitespace() && depth == 0 => {
                if !current.is_empty() {
                    out.push(std::mem::take(&mut current));
                }
            }
            _ => current.push(ch),
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

fn draw_box_shadow(
    canvas: &mut Canvas<Window>,
    textures: &TextureCreator<WindowContext>,
    gpu: &mut GpuCache,
    rect: SdlRect,
    radii: [f32; 4],
    shadow: &str,
    opacity: f32,
) {
    let tokens = split_shadow_tokens(shadow);
    let mut iter = tokens.iter();
    let inset = matches!(iter.clone().next(), Some(t) if t.eq_ignore_ascii_case("inset"));
    if inset {
        iter.next();
    }
    let num = |s: Option<&String>| s.and_then(|v| v.trim_end_matches("px").parse::<f32>().ok());
    let off_x = num(iter.next()).unwrap_or(0.0);
    let off_y = num(iter.next()).unwrap_or(0.0);
    let blur = num(iter.next()).unwrap_or(0.0).max(0.0);
    let mut spread = num(iter.next()).unwrap_or(0.0);
    if inset {
        // The demo authors inset rings with `0 0 0 2px` style values, where
        // the blur slot actually carries the ring width; treat blur as
        // spread for crisp rings (the classic look) and keep the soft
        // layering for larger blurs.
        if blur > 0.0 && off_x == 0.0 && off_y == 0.0 && spread == 0.0 {
            spread = blur;
        }
    }
    // Everything that remains is the colour (may be several joined tokens if
    // it uses the space-separated `rgb(0 0 0 / 50%)` form).
    let color_str = iter.cloned().collect::<Vec<_>>().join(" ");
    let color = Color::parse(&color_str).unwrap_or(Color::rgba(0, 0, 0, 0.5));
    let key = ShadowKey {
        w: rect.width().max(1),
        h: rect.height().max(1),
        r: [
            radii[0] as u32,
            radii[1] as u32,
            radii[2] as u32,
            radii[3] as u32,
        ],
        dx: off_x as i32,
        dy: off_y as i32,
        blur: blur as i32,
        spread: spread as i32,
        rgba: [color.r, color.g, color.b, (color.a * 255.0) as u8],
        inset,
    };
    if gpu.shadows.get(&key).is_none() {
        let (surface, margin) = match bake_shadow_surface(&key) {
            Some(v) => v,
            None => return,
        };
        if let Ok(tex) = textures.create_texture_from_surface(&surface) {
            gpu.shadows.insert(key.clone(), OwnedTexture::from_texture(tex));
            gpu.shadow_margins.insert(key.clone(), margin);
        } else {
            return;
        }
    }
    let margin = match gpu.shadow_margins.get(&key) {
        Some(m) => *m,
        None => return,
    };
    let Some(entry) = gpu.shadows.get_mut(&key) else {
        return;
    };
    let texture = &mut entry.0;
    texture.set_blend_mode(BlendMode::Blend);
    let _ = texture.set_alpha_mod((opacity.clamp(0.0, 1.0) * 255.0) as u8);
    let dest = if inset {
        SdlRect::new(
            rect.x(),
            rect.y(),
            rect.width().max(1),
            rect.height().max(1),
        )
    } else {
        SdlRect::new(
            rect.x() + key.dx - margin,
            rect.y() + key.dy - margin,
            (rect.width() as i32 + 2 * margin).max(1) as u32,
            (rect.height() as i32 + 2 * margin).max(1) as u32,
        )
    };
    let _ = canvas.copy(texture, None, dest);
    texture.set_alpha_mod(255);
}

/// Outward extent of one box-shadow layer in pixels (how far its ink can
/// reach past the border box). Used to size offscreen effect captures so a
/// transformed/filtered element keeps its full shadow, like a browser does.
pub(crate) fn box_shadow_margin(shadow: &str) -> i32 {
    let tokens = split_shadow_tokens(shadow);
    let mut iter = tokens.iter();
    let inset = matches!(iter.clone().next(), Some(t) if t.eq_ignore_ascii_case("inset"));
    if inset {
        iter.next();
    }
    let num = |s: Option<&String>| s.and_then(|v| v.trim_end_matches("px").parse::<f32>().ok());
    let off_x = num(iter.next()).unwrap_or(0.0);
    let off_y = num(iter.next()).unwrap_or(0.0);
    let blur = num(iter.next()).unwrap_or(0.0).max(0.0);
    let spread = num(iter.next()).unwrap_or(0.0).max(0.0);
    (blur + spread + off_x.abs() + off_y.abs() + 4.0).ceil() as i32
}

/// Bake one shadow's coverage into a surface. Returns the surface
/// plus the padding margin used around the box.
///
/// The coverage is a rounded rect blurred with two box-blur passes
/// (approximating the Gaussian blur browsers use), so a `0 0 30px` glow
/// reaches the full blur radius at roughly half strength like Firefox
/// instead of fading to near-nothing after a few pixels.
fn bake_shadow_surface(key: &ShadowKey) -> Option<(Surface<'static>, i32)> {
    let (r, g, b, a) = (
        key.rgba[0],
        key.rgba[1],
        key.rgba[2],
        key.rgba[3] as f32 / 255.0,
    );
    let blur = key.blur.max(0) as f32;
    let spread = key.spread.max(0) as f32;
    let margin = (blur + spread + key.dx.abs() as f32 + key.dy.abs() as f32 + 4.0) as i32;
    let w = key.w as usize + 2 * margin as usize;
    let h = key.h as usize + 2 * margin as usize;
    let radii = [
        key.r[0] as f32,
        key.r[1] as f32,
        key.r[2] as f32,
        key.r[3] as f32,
    ];
    let mut cov = vec![0f32; w * h];
    if key.inset {
        // Inset: box filled at 1.0, minus the (spread + blur)-softened inner
        // rect. The ring is strongest at the box edge and feathers inward,
        // matching a browser's inset shadow.
        let inner_inset = (spread + blur).max(0.0);
        let outer = SdlRect::new(margin, margin, key.w.max(1), key.h.max(1));
        add_rounded_over(&mut cov, w, outer, radii, 1.0);
        let inner_radii = [
            (radii[0] - inner_inset).max(0.0),
            (radii[1] - inner_inset).max(0.0),
            (radii[2] - inner_inset).max(0.0),
            (radii[3] - inner_inset).max(0.0),
        ];
        let mut soft = vec![0f32; w * h];
        if blur > 0.0 && inner_inset as i32 * 2 < key.w as i32 && inner_inset as i32 * 2 < key.h as i32 {
            let inner = SdlRect::new(
                margin + inner_inset as i32,
                margin + inner_inset as i32,
                (key.w as f32 - inner_inset * 2.0).max(1.0) as u32,
                (key.h as f32 - inner_inset * 2.0).max(1.0) as u32,
            );
            add_rounded_over(&mut soft, w, inner, inner_radii, 1.0);
            let radius = (blur / 2.0).round().clamp(1.0, 40.0) as i32;
            box_blur_f32(&mut soft, w, h, radius);
            box_blur_f32(&mut soft, w, h, radius);
        } else if inner_inset > 0.0 && inner_inset as i32 * 2 < key.w as i32 && inner_inset as i32 * 2 < key.h as i32 {
            let inner = SdlRect::new(
                margin + inner_inset as i32,
                margin + inner_inset as i32,
                (key.w as f32 - inner_inset * 2.0).max(1.0) as u32,
                (key.h as f32 - inner_inset * 2.0).max(1.0) as u32,
            );
            add_rounded_over(&mut soft, w, inner, inner_radii, 1.0);
        }
        for (c, s) in cov.iter_mut().zip(soft.iter()) {
            *c *= 1.0 - s;
        }
        for c in cov.iter_mut() {
            *c *= a;
        }
    } else {
        // Outset: solid rounded rect (offset by dx/dy, grown by spread),
        // blurred by the blur radius.
        let sr = SdlRect::new(
            margin + key.dx - spread as i32,
            margin + key.dy - spread as i32,
            (key.w as f32 + spread * 2.0).max(1.0) as u32,
            (key.h as f32 + spread * 2.0).max(1.0) as u32,
        );
        add_rounded_over(
            &mut cov,
            w,
            sr,
            radii.map(|v| v + spread.max(0.0)),
            1.0,
        );
        if blur > 0.0 {
            let radius = (blur / 2.0).round().clamp(1.0, 40.0) as i32;
            box_blur_f32(&mut cov, w, h, radius);
            box_blur_f32(&mut cov, w, h, radius);
        }
        for c in cov.iter_mut() {
            *c = (*c * a).clamp(0.0, 1.0);
        }
    }
    // Coverage map -> surface.
    let mut surface = Surface::new(w as u32, h as u32, PixelFormatEnum::ARGB8888).ok()?;
    surface.with_lock_mut(|buf| {
        for (i, c) in cov.iter().enumerate() {
            let idx = i * 4;
            if idx + 3 >= buf.len() {
                break;
            }
            buf[idx] = b;
            buf[idx + 1] = g;
            buf[idx + 2] = r;
            buf[idx + 3] = (c.clamp(0.0, 1.0) * 255.0) as u8;
        }
    });
    Some((surface, margin))
}

/// Separable box blur over an f32 coverage map (one axis pass).
fn box_blur_f32(cov: &mut [f32], width: usize, height: usize, radius: i32) {
    let radius = radius.clamp(0, 64) as usize;
    if radius == 0 || width == 0 || height == 0 || cov.len() < width * height {
        return;
    }
    let mut temp = cov.to_vec();
    // Horizontal pass with a sliding window sum.
    for y in 0..height {
        let row = y * width;
        let mut sum: f32 = temp[row..row + radius.min(width)].iter().sum();
        let mut count = radius.min(width) as f32;
        for x in 0..width {
            let lo = x.saturating_sub(radius);
            let hi = (x + radius).min(width - 1);
            if x > 0 {
                let out_idx = lo.wrapping_sub(1);
                if out_idx < width {
                    sum -= temp[row + out_idx];
                    count -= 1.0;
                }
                let in_idx = hi;
                if !temp.is_empty() {
                    sum += temp[row + in_idx];
                    count += 1.0;
                }
            }
            let _ = count;
            let n = (hi - lo + 1) as f32;
            cov[row + x] = sum / n;
        }
    }
    temp.copy_from_slice(cov);
    // Vertical pass.
    for x in 0..width {
        let mut sum: f32 = (0..radius.min(height)).map(|y| temp[y * width + x]).sum();
        for y in 0..height {
            let lo = y.saturating_sub(radius);
            let hi = (y + radius).min(height - 1);
            if y > 0 {
                if lo >= 1 {
                    sum -= temp[(lo - 1) * width + x];
                }
                sum += temp[hi * width + x];
            }
            let n = (hi - lo + 1) as f32;
            cov[y * width + x] = sum / n;
        }
    }
}

/// Composite a rounded rect of uniform alpha onto a coverage map (over).
fn add_rounded_over(
    cov: &mut [f32],
    width: usize,
    rect: SdlRect,
    radii: [f32; 4],
    alpha: f32,
) {
    for (y, x1, x2) in rounded_rect_spans(rect, radii) {
        if y < 0 {
            continue;
        }
        let row = y as usize;
        for x in x1.max(0)..x2.max(0) {
            let idx = row * width + x as usize;
            if let Some(slot) = cov.get_mut(idx) {
                *slot = *slot + (1.0 - *slot) * alpha;
            }
        }
    }
}

/// Zero the coverage inside a rounded rect.
fn subtract_rounded(cov: &mut [f32], width: usize, rect: SdlRect, radii: [f32; 4]) {
    for (y, x1, x2) in rounded_rect_spans(rect, radii) {
        if y < 0 {
            continue;
        }
        let row = y as usize;
        for x in x1.max(0)..x2.max(0) {
            let idx = row * width + x as usize;
            if let Some(slot) = cov.get_mut(idx) {
                *slot = 0.0;
            }
        }
    }
}

fn draw_outline(
    canvas: &mut Canvas<Window>,
    layout_box: &LayoutBox,
    ctx: &LayoutContext,
    draw_x: f32,
    draw_y: f32,
    opacity: f32,
) {
    let style = &layout_box.style;
    if style.outline_style == "none" {
        return;
    }
    let font_px = layout_box.font_px(ctx);
    let w = resolve_len(style.outline_width.clone(), font_px, ctx, layout_box.rect.width());
    let off = resolve_len(style.outline_offset.clone(), font_px, ctx, layout_box.rect.width());
    if w <= 0.0 {
        return;
    }
    let r = SdlRect::new(
        (draw_x - w - off) as i32,
        (draw_y - w - off) as i32,
        (layout_box.rect.width() + 2.0 * (w + off)).max(1.0) as u32,
        (layout_box.rect.height() + 2.0 * (w + off)).max(1.0) as u32,
    );
    let c = apply_opacity(style.outline_color, opacity).to_sdl2_color();
    canvas.set_draw_color(c);
    let top = w as i32;
    let _ = canvas.fill_rect(SdlRect::new(r.x(), r.y(), r.width(), top.max(1) as u32));
    let _ = canvas.fill_rect(SdlRect::new(r.x(), r.y() + r.height() as i32 - top, r.width(), top.max(1) as u32));
    let _ = canvas.fill_rect(SdlRect::new(r.x(), r.y(), top.max(1) as u32, r.height()));
    let _ = canvas.fill_rect(SdlRect::new(r.x() + r.width() as i32 - top, r.y(), top.max(1) as u32, r.height()));
}

fn clip_rect_for_style(
    style: &crate::css::ComputedStyle,
    rect: SdlRect,
    ctx: &LayoutContext,
    font_px: f32,
    layout_box: &LayoutBox,
) -> Option<SdlRect> {
    let clip_x = matches!(style.overflow_x, Overflow::Hidden | Overflow::Scroll | Overflow::Auto)
        || matches!(style.overflow, Overflow::Hidden | Overflow::Scroll | Overflow::Auto);
    let clip_y = matches!(style.overflow_y, Overflow::Hidden | Overflow::Scroll | Overflow::Auto)
        || matches!(style.overflow, Overflow::Hidden | Overflow::Scroll | Overflow::Auto);
    if !clip_x && !clip_y {
        return None;
    }
    let _ = ctx;
    let pad_l = resolve_len(style.padding.left.clone(), font_px, ctx, layout_box.rect.width());
    let pad_r = resolve_len(style.padding.right.clone(), font_px, ctx, layout_box.rect.width());
    let pad_t = resolve_len(style.padding.top.clone(), font_px, ctx, layout_box.rect.width());
    let pad_b = resolve_len(style.padding.bottom.clone(), font_px, ctx, layout_box.rect.width());
    Some(SdlRect::new(
        rect.x() + if clip_x { pad_l as i32 } else { -100000 },
        rect.y() + if clip_y { pad_t as i32 } else { -100000 },
        (rect.width() as i32 - if clip_x { pad_l as i32 + pad_r as i32 } else { 0 }).max(0) as u32 + if clip_x { 0 } else { 200000 },
        (rect.height() as i32 - if clip_y { pad_t as i32 + pad_b as i32 } else { 0 }).max(0) as u32 + if clip_y { 0 } else { 200000 },
    ))
}

fn intersect_clip(a: ClippingRect, b: SdlRect) -> ClippingRect {
    a.intersection(b.into())
}

/// Draw an RGBA bitmap into `dest` honoring `object-fit`, rounded corners and
/// opacity.
///
/// The scaled/rounded pixels are produced once per unique (image, crop,
/// destination size, radii) combination and cached as a GPU texture; repeat
/// frames — including every frame of an animation repainting the same image —
/// are a single blit.
#[allow(clippy::too_many_arguments)]
fn draw_fitted_image(
    canvas: &mut Canvas<Window>,
    textures: &TextureCreator<WindowContext>,
    gpu: &mut GpuCache,
    image: &DecodedImage,
    dest: PixelRect,
    object_fit: &str,
    object_position: &str,
    radii: [f32; 4],
    opacity: f32,
    clip_area: Option<SdlRect>,
) {
    if image.width == 0 || image.height == 0 || dest.width() <= 0.0 || dest.height() <= 0.0 {
        return;
    }
    let dw = dest.width().ceil().max(1.0) as u32;
    let dh = dest.height().ceil().max(1.0) as u32;
    let dest_rect = SdlRect::new(dest.origin.x as i32, dest.origin.y as i32, dw, dh);
    let mask_rect = clip_area.unwrap_or(dest_rect);
    let has_round = any_positive(radii);

    // Determine source crop for object-fit (cover / contain / none / scale-down).
    let fit = object_fit.trim().to_lowercase();
    let (src_x0, src_y0, src_w, src_h) = if fit == "cover" || fit == "none" || fit == "scale-down" {
        let iw = image.width as f32;
        let ih = image.height as f32;
        let scale = if fit == "cover" {
            (dw as f32 / iw).max(dh as f32 / ih)
        } else if fit == "scale-down" {
            (dw as f32 / iw).min(dh as f32 / ih).min(1.0)
        } else {
            1.0
        };
        let cw = (dw as f32 / scale).min(iw).max(1.0);
        let ch = (dh as f32 / scale).min(ih).max(1.0);
        let fx = position_factor(object_position, 0);
        let fy = position_factor(object_position, 1);
        ((iw - cw) * fx, (ih - ch) * fy, cw, ch)
    } else {
        (0.0, 0.0, image.width as f32, image.height as f32)
    };

    // Cache identity: the image contents' address (stable for assets cached
    // by URL in the AssetStore) plus every draw parameter that changes the
    // produced pixels.
    let img_key = ImageKey {
        img: image as *const DecodedImage as usize,
        sx: src_x0 as u32,
        sy: src_y0 as u32,
        sw: src_w as u32,
        sh: src_h as u32,
        dw,
        dh,
        fit: match fit.as_str() {
            "cover" => 1,
            "contain" => 2,
            "none" => 3,
            "scale-down" => 4,
            _ => 0,
        },
        radii: [
            radii[0] as u32,
            radii[1] as u32,
            radii[2] as u32,
            radii[3] as u32,
        ],
        posx: (position_factor(object_position, 0) * 100.0).round() as u8,
        posy: (position_factor(object_position, 1) * 100.0).round() as u8,
    };

    if gpu.images.get(&img_key).is_none() {
        let surface = match scale_image_to(
            image,
            src_x0,
            src_y0,
            src_w,
            src_h,
            dw,
            dh,
            has_round,
            mask_rect,
            radii,
        ) {
            Some(s) => s,
            None => return,
        };
        if let Ok(tex) = textures.create_texture_from_surface(&surface) {
            gpu.images.insert(img_key.clone(), OwnedTexture::from_texture(tex));
        } else {
            return;
        }
    }

    let prev_clip = canvas.clip_rect();
    let clip = intersect_clip(prev_clip, mask_rect);
    canvas.set_clip_rect(clip);
    if let Some(entry) = gpu.images.get_mut(&img_key) {
        let texture = &mut entry.0;
        texture.set_blend_mode(BlendMode::Blend);
        let _ = texture.set_alpha_mod((opacity.clamp(0.0, 1.0) * 255.0) as u8);
        let _ = canvas.copy(texture, None, dest_rect);
        texture.set_alpha_mod(255);
    }
    canvas.set_clip_rect(prev_clip);
}

/// Wrap a [`DecodedImage`] as an ARGB8888 surface for a one-time texture
/// upload.
fn surface_from_image(image: &DecodedImage) -> Surface<'static> {
    let mut surface = Surface::new(
        image.width.max(1),
        image.height.max(1),
        PixelFormatEnum::ARGB8888,
    )
    .unwrap_or_else(|_| {
        Surface::new(1, 1, PixelFormatEnum::ARGB8888).expect("1x1 surface")
    });
    let pitch = surface.pitch() as usize;
    let _ = surface.with_lock_mut(|buf| {
        for y in 0..image.height as usize {
            for x in 0..image.width as usize {
                let si = (y * image.width as usize + x) * 4;
                let di = y * pitch + x * 4;
                if di + 3 < buf.len() && si + 3 < image.rgba.len() {
                    buf[di] = image.rgba[si + 2];     // B
                    buf[di + 1] = image.rgba[si + 1]; // G
                    buf[di + 2] = image.rgba[si];     // R
                    buf[di + 3] = image.rgba[si + 3]; // A
                }
            }
        }
    });
    surface
}

/// Sample `image` into a `dw x dh` ARGB surface, applying rounded-corner
/// alpha. Runs once per unique image draw; afterwards the cached texture is
/// a single GPU blit.
#[allow(clippy::too_many_arguments)]
fn scale_image_to(
    image: &DecodedImage,
    src_x0: f32,
    src_y0: f32,
    src_w: f32,
    src_h: f32,
    dw: u32,
    dh: u32,
    has_round: bool,
    mask_rect: SdlRect,
    radii: [f32; 4],
) -> Option<Surface<'static>> {
    let mut surface = Surface::new(dw, dh, PixelFormatEnum::ARGB8888).ok()?;
    let pitch = surface.pitch() as usize;
    let _ = surface.with_lock_mut(|buf| {
        for y in 0..dh {
            let sy = src_y0 + (y as f32 + 0.5) / dh as f32 * src_h;
            let sy = sy.clamp(0.0, image.height as f32 - 1.0) as usize;
            let row = mask_rect.y() + y as i32;
            for x in 0..dw {
                let sx = src_x0 + (x as f32 + 0.5) / dw as f32 * src_w;
                let sx = sx.clamp(0.0, image.width as f32 - 1.0) as usize;
                let mut a = image.rgba[(sy * image.width as usize + sx) * 4 + 3] as u32;
                if has_round {
                    let abs_x = mask_rect.x() + x as i32;
                    a = (a as f32 * corner_alpha(abs_x, row, mask_rect, radii)) as u32;
                }
                let idx = (y as usize) * pitch + (x as usize) * 4;
                if idx + 3 < buf.len() {
                    let si = (sy * image.width as usize + sx) * 4;
                    buf[idx] = image.rgba[si + 2];     // B
                    buf[idx + 1] = image.rgba[si + 1]; // G
                    buf[idx + 2] = image.rgba[si];     // R
                    buf[idx + 3] = a.min(255) as u8;
                }
            }
        }
    });
    Some(surface)
}

/// Resolve one axis of `object-position` / `background-position` to 0..1.
fn position_factor(position: &str, axis: usize) -> f32 {
    let tokens: Vec<&str> = position.split_whitespace().collect();
    let token = tokens
        .get(axis)
        .copied()
        .or_else(|| tokens.first().copied())
        .unwrap_or("center");
    match token.to_lowercase().as_str() {
        "left" | "top" => 0.0,
        "right" | "bottom" => 1.0,
        "center" => 0.5,
        other => {
            if let Some(percent) = other.strip_suffix('%') {
                percent
                    .trim()
                    .parse::<f32>()
                    .map(|v| (v / 100.0).clamp(0.0, 1.0))
                    .unwrap_or(0.5)
            } else if let Some(px) = other.strip_suffix("px") {
                // Pixel offsets are relative to the top-left; approximate.
                px.trim()
                    .parse::<f32>()
                    .map(|v| (v / 100.0).clamp(0.0, 1.0))
                    .unwrap_or(0.5)
            } else {
                0.5
            }
        }
    }
}

/// 0..1 alpha multiplier for rounded corners at an absolute pixel.
fn corner_alpha(x: i32, y: i32, rect: SdlRect, radii: [f32; 4]) -> f32 {
    let [tl, tr, br, bl] = radii;
    if tl <= 0.0 && tr <= 0.0 && br <= 0.0 && bl <= 0.0 {
        return 1.0;
    }
    let px = x as f32 + 0.5 - rect.x() as f32;
    let py = y as f32 + 0.5 - rect.y() as f32;
    let w = rect.width() as f32;
    let h = rect.height() as f32;
    let (r, cx, cy) = if px < w / 2.0 && py < h / 2.0 {
        (tl, tl, tl)
    } else if px >= w / 2.0 && py < h / 2.0 {
        (tr, w - tr, tr)
    } else if px >= w / 2.0 && py >= h / 2.0 {
        (br, w - br, h - br)
    } else {
        (bl, bl, h - bl)
    };
    if r <= 0.0 {
        return 1.0;
    }
    let dx = (cx - px).max(0.0);
    let dy = (cy - py).max(0.0);
    if dx <= 0.0 || dy <= 0.0 {
        return 1.0;
    }
    let dist = (dx * dx + dy * dy).sqrt();
    ((r - dist) + 0.5).clamp(0.0, 1.0)
}

/// Render a line of text with font styling and text-decoration.
#[allow(clippy::too_many_arguments)]
#[allow(clippy::too_many_arguments)]
fn draw_text_run(
    canvas: &mut Canvas<Window>,
    textures: &TextureCreator<WindowContext>,
    fonts: &mut FontManager,
    text_cache: &mut TextCache,
    text: &str,
    style: &crate::css::ComputedStyle,
    max_width: f32,
    box_height: f32,
    x: f32,
    y: f32,
    opacity: f32,
    ctx: &LayoutContext,
    preserve_spaces: bool,
) {
    draw_text_run_blur(
        canvas, textures, fonts, text_cache, text, style, max_width, box_height, x, y, opacity,
        ctx, 0.0, preserve_spaces,
    )
}

/// `draw_text_run` with a baked-in shadow blur radius (0 for regular text).
#[allow(clippy::too_many_arguments)]
#[allow(clippy::too_many_arguments)]
fn draw_text_run_blur(
    canvas: &mut Canvas<Window>,
    textures: &TextureCreator<WindowContext>,
    fonts: &mut FontManager,
    text_cache: &mut TextCache,
    text: &str,
    style: &crate::css::ComputedStyle,
    max_width: f32,
    box_height: f32,
    x: f32,
    y: f32,
    opacity: f32,
    ctx: &LayoutContext,
    blur: f32,
    preserve_spaces: bool,
) {
    if text.is_empty() || opacity <= 0.0 {
        return;
    }
    // `text-shadow`: paint offset, blurred copies under the real text first.
    if let Some(ref shadow) = style.text_shadow {
        let mut shadow_style = style.clone();
        shadow_style.text_shadow = None;
        for layer in crate::css::parser::split_top_level(shadow, ',') {
            let (dx, dy, shadow_blur, color) = parse_text_shadow(&layer);
            shadow_style.color = color;
            draw_text_run_blur(
                canvas,
                textures,
                fonts,
                text_cache,
                text,
                &shadow_style,
                max_width,
                box_height,
                x + dx,
                y + dy,
                opacity,
                ctx,
                shadow_blur,
                preserve_spaces,
            );
        }
    }
    let font_size_px = style.font_size.to_px(
        ctx.root_font_size, ctx.root_font_size, ctx.viewport_width, ctx.viewport_height, max_width,
    );
    if font_size_px <= 0.0 {
        return;
    }
    let letter_spacing = resolve_len(style.letter_spacing.clone(), font_size_px, ctx, 0.0);
    let word_spacing = resolve_len(style.word_spacing.clone(), font_size_px, ctx, 0.0);
    let opts = font::TextOptions {
        family: &style.font_family,
        weight: style.font_weight,
        style: &style.font_style,
        size: font_size_px,
        max_width,
        letter_spacing,
        word_spacing,
        text_transform: &style.text_transform,
        white_space: &style.white_space,
    };
    // Anonymous runs are pre-broken line fragments the layout already
    // measured: re-wrapping them with whitespace collapsing would eat the
    // significant spaces between inline boxes (`<span>x</span> y` used to
    // paint "xy"). Block text still wraps normally.
    let mut lines = if preserve_spaces {
        vec![font::apply_text_transform(text, &style.text_transform)]
    } else {
        font::wrap_text(text, &opts)
    };

    // `line-clamp` truncates after N lines; `text-overflow: ellipsis` marks the
    // cut with an ellipsis (works for `nowrap` lines that overflow).
    let mut clamped = false;
    if let Some(clamp) = style.line_clamp {
        if lines.len() > clamp && clamp > 0 {
            lines.truncate(clamp);
            clamped = true;
        }
    }
    if clamped || style.text_overflow.eq_ignore_ascii_case("ellipsis") {
        if let Some(last) = lines.last_mut() {
            ellipsize_line(last, &opts, max_width);
        }
    }

    let line_height = match &style.line_height {
        Length::Px(v) if *v > 0.0 => *v,
        Length::Em(v) if *v > 0.0 => *v * font_size_px,
        Length::Percent(v) if *v > 0.0 => *v * font_size_px / 100.0,
        // Same metrics-based `normal` the layout engine used, so a multi-line
        // run here wraps onto the same rhythm the boxes were measured with.
        _ => font::normal_line_height(
            &style.font_family,
            style.font_weight,
            &style.font_style,
            font_size_px,
        ),
    };
    // The face decides how tall the ink really is: its own ascent/descent, not a
    // hardcoded 1.2em. That keeps tall system fonts from drawing over each
    // other, and positions the `line-height` leading consistently.
    let Some(ink_height) = fonts
        .get(&style.font_family, style.font_weight, &style.font_style)
        .map(|face| {
            face.font
                .horizontal_line_metrics(font_size_px)
                .map(|m| (m.ascent - m.descent).max(font_size_px * 1.2))
                .unwrap_or(font_size_px * 1.2)
        })
    else {
        return;
    };
    // HiDPI: rasterise glyphs at device resolution and blit them at the
    // logical size, so with the renderer scaled by `dpr` the device rect
    // matches the texture exactly (1:1) — text stays as sharp as a browser's
    // on Retina / fractional-scaled displays instead of being upscaled.
    let dpr = ctx.dpr.max(1.0);
    let raster_px = font_size_px * dpr;
    let raster_letter_spacing = letter_spacing * dpr;
    let raster_word_spacing = word_spacing * dpr;
    let ink_color = style.color;
    let sdl_color = apply_opacity(style.color, opacity).to_sdl2_color();
    let alpha_mod = (opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
    // CSS line boxes: every line of the run occupies one `line-height` slot
    // and the glyph ink is centred inside its slot. With `line-height: 84px`
    // on a 12px font the text used to hug the top edge because centring was
    // capped at 3× the font size.
    let explicit_line_height = matches!(
        style.line_height,
        Length::Px(_) | Length::Em(_) | Length::Percent(_)
    );
    let per_line_leading = if explicit_line_height {
        Some(((line_height - ink_height) / 2.0).max(0.0))
    } else {
        None
    };
    // When the line box is taller than the glyphs but the run was measured
    // with `line-height: normal` (form control values, fixed-height single
    // line boxes), centre the line in the given height instead.
    let line_shaped = box_height > font_size_px && box_height <= font_size_px * 3.0;
    let box_leading = if per_line_leading.is_none() && lines.len() == 1 && line_shaped {
        ((box_height - ink_height) / 2.0).max(0.0)
    } else {
        0.0
    };
    for (i, line) in lines.iter().enumerate() {
        if line.is_empty() {
            continue;
        }
        let line_y = y + per_line_leading.unwrap_or(0.0)
            + box_leading
            + i as f32 * line_height;
        let key = if blur > 0.0 {
            TextKey::with_blur(
                line, style, raster_px, ink_color, raster_letter_spacing, raster_word_spacing,
                blur * dpr,
            )
        } else {
            TextKey::new(
                line, style, raster_px, ink_color, raster_letter_spacing, raster_word_spacing,
            )
        };
        // Rasterise + upload only on a miss; repeat frames are a single blit.
        if text_cache.get(&key).is_none() {
            if let Some(face) = fonts.get_list(&style.font_family, style.font_weight, &style.font_style) {
                if let Some(mut surface) = font::render_text_surface(
                    face, line, raster_px, ink_color, raster_letter_spacing, raster_word_spacing,
                ) {
                    if blur * dpr > 0.5 {
                        blur_surface(&mut surface, blur * dpr);
                    }
                    text_cache.insert(textures, key.clone(), &surface);
                }
            }
        }
        if let Some(texture) = text_cache.get(&key) {
            let query = texture.query();
            texture.set_blend_mode(BlendMode::Blend);
            let _ = texture.set_alpha_mod(alpha_mod);
            let dest = SdlRect::new(
                x as i32,
                line_y as i32,
                (query.width as f32 / dpr).round().max(1.0) as u32,
                (query.height as f32 / dpr).round().max(1.0) as u32,
            );
            let _ = canvas.copy(texture, None, dest);
        }
        let w = font::measure_line(line, &opts);
        draw_text_decoration(
            canvas, style, x, line_y, w, font_size_px, box_height, sdl_color,
        );
    }
}

/// Trim `line` until it plus an ellipsis fits `max_width`.
fn ellipsize_line(line: &mut String, opts: &font::TextOptions, max_width: f32) {
    if max_width <= 0.0 || font::measure_line(line.as_str(), opts) <= max_width {
        return;
    }
    while !line.is_empty() {
        let candidate = format!("{}…", line);
        if font::measure_line(&candidate, opts) <= max_width {
            *line = candidate;
            return;
        }
        line.pop();
    }
    line.push('…');
}

/// Parse one `text-shadow` layer into (dx, dy, blur, color).
fn parse_text_shadow(layer: &str) -> (f32, f32, f32, Color) {
    let mut dx = 0.0;
    let mut dy = 0.0;
    let mut blur = 0.0;
    let mut color = Color::rgba(0, 0, 0, 0.35);
    let mut lengths = 0;
    // Whitespace splitting shatters `rgba(255, 95, 158, 0.75)` into pieces;
    // keep colour functions whole like the box-shadow path does.
    for token in split_shadow_tokens(layer) {
        if let Some(c) = Color::parse(&token) {
            color = c;
            continue;
        }
        if let Some(length) = Length::parse(&token) {
            let px = match length {
                Length::Px(v) => v,
                Length::Em(v) => v * 16.0,
                Length::Rem(v) => v * 16.0,
                _ => 0.0,
            };
            match lengths {
                0 => dx = px,
                1 => dy = px,
                2 => blur = px,
                _ => {}
            }
            lengths += 1;
        }
    }
    (dx, dy, blur, color)
}

/// Test hook for the text-shadow blur path.
#[doc(hidden)]
pub fn test_blur_surface(surface: &mut Surface<'_>, blur: f32) {
    blur_surface(surface, blur);
}

/// Blur an ARGB surface's alpha in place (an approximate Gaussian via two
/// box-blur passes). Runs once per rasterised shadow layer, not per frame.
///
/// SDL surfaces hold *straight* alpha, but blurring the colour channels
/// alongside alpha dilutes both (the falloff squares: a pixel half covered by
/// the glyph came out at a quarter of its colour). Premultiplying before the
/// blur and un-premultiplying after keeps the shadow at the strength browsers
/// produce, which is what makes the hero glow read at all.
fn blur_surface(surface: &mut Surface<'_>, blur: f32) {
    let w = surface.width() as usize;
    let h = surface.height() as usize;
    if w == 0 || h == 0 {
        return;
    }
    let radius = (blur / 2.0).round().clamp(1.0, 64.0) as i32;
    surface.with_lock_mut(|buf| {
        premultiply_rgba(buf);
        box_blur_rgba(buf, w, h, radius);
        box_blur_rgba(buf, w, h, radius);
        unpremultiply_rgba(buf);
    });
}

/// Convert ARGB8888 pixels from straight alpha to premultiplied alpha.
fn premultiply_rgba(buf: &mut [u8]) {
    for px in buf.chunks_exact_mut(4) {
        let a = px[3] as u32;
        if a == 255 {
            continue;
        }
        px[0] = ((px[0] as u32 * a + 127) / 255) as u8;
        px[1] = ((px[1] as u32 * a + 127) / 255) as u8;
        px[2] = ((px[2] as u32 * a + 127) / 255) as u8;
    }
}

/// Convert premultiplied ARGB8888 pixels back to straight alpha.
fn unpremultiply_rgba(buf: &mut [u8]) {
    for px in buf.chunks_exact_mut(4) {
        let a = px[3] as u32;
        if a == 0 || a == 255 {
            continue;
        }
        px[0] = (((px[0] as u32 * 255 + a / 2) / a) as u32).min(255) as u8;
        px[1] = (((px[1] as u32 * 255 + a / 2) / a) as u32).min(255) as u8;
        px[2] = (((px[2] as u32 * 255 + a / 2) / a) as u32).min(255) as u8;
    }
}

/// Paint one underline / overline / strike-through line honouring
/// `text-decoration-style` and `-thickness`.
fn paint_decoration_line(
    canvas: &mut Canvas<Window>,
    x: f32,
    ly: f32,
    width: f32,
    thickness: u32,
    kind: &str,
    color: SdlColor,
) {
    canvas.set_draw_color(color);
    let total = width.ceil().max(0.0) as i32;
    let x0 = x as i32;
    match kind {
        "dashed" => {
            let dash = (thickness as i32 * 3).max(4);
            let mut cursor = 0;
            while cursor < total {
                let seg = dash.min(total - cursor);
                let _ = canvas.fill_rect(SdlRect::new(
                    x0 + cursor,
                    ly as i32,
                    seg as u32,
                    thickness,
                ));
                cursor += dash * 2;
            }
        }
        "dotted" => {
            let step = (thickness as i32).max(2) * 2;
            let mut cursor = 0;
            while cursor < total {
                let _ = canvas.fill_rect(SdlRect::new(
                    x0 + cursor,
                    ly as i32,
                    thickness.min((total - cursor).max(1) as u32),
                    thickness,
                ));
                cursor += step;
            }
        }
        "double" => {
            let gap = thickness.max(1);
            let _ = canvas.fill_rect(SdlRect::new(x0, ly as i32, total.max(0) as u32, thickness));
            let _ = canvas.fill_rect(SdlRect::new(
                x0,
                (ly + gap as f32 + thickness as f32) as i32,
                total.max(0) as u32,
                thickness,
            ));
        }
        "wavy" => {
            // Approximate a wave with short vertical jitters.
            let step = (thickness as i32).max(2) * 2;
            let mut cursor = 0;
            let mut up = true;
            while cursor < total {
                let dy = if up { 0 } else { thickness as i32 };
                up = !up;
                let _ = canvas.fill_rect(SdlRect::new(
                    x0 + cursor,
                    ly as i32 + dy,
                    (step as u32).min((total - cursor).max(1) as u32),
                    thickness,
                ));
                cursor += step;
            }
        }
        _ => {
            let _ = canvas.fill_rect(SdlRect::new(x0, ly as i32, total.max(0) as u32, thickness));
        }
    }
}

fn draw_text_decoration(
    canvas: &mut Canvas<Window>,
    style: &crate::css::ComputedStyle,
    x: f32,
    y: f32,
    width: f32,
    font_size_px: f32,
    box_height: f32,
    color: SdlColor,
) {
    let deco = style.text_decoration.to_lowercase();
    if deco.is_empty() || deco == "none" || width <= 0.0 {
        return;
    }
    let kind = style.text_decoration_style.trim().to_lowercase();
    if kind == "none" {
        return;
    }
    let resolve = |length: &Length| -> Option<f32> {
        match length {
            Length::Px(v) => Some(*v),
            Length::Em(v) => Some(v * font_size_px),
            Length::Rem(v) => Some(v * 16.0),
            Length::Percent(v) => Some(v / 100.0 * font_size_px),
            _ => None,
        }
    };
    let thickness = resolve(&style.text_decoration_thickness)
        .map(|v| (v.round().max(1.0)) as u32)
        .unwrap_or_else(|| if font_size_px >= 28.0 { 2 } else { 1 });
    let offset = resolve(&style.text_underline_offset).unwrap_or(0.0);
    let deco_color = style
        .text_decoration_color
        .map(|c| c.to_sdl2_color())
        .unwrap_or(color);

    if deco.contains("underline") {
        let ly = y + font_size_px * 1.02 + offset;
        paint_decoration_line(canvas, x, ly, width, thickness, &kind, deco_color);
    }
    if deco.contains("line-through") {
        let ly = y + font_size_px * 0.62;
        paint_decoration_line(canvas, x, ly, width, thickness, &kind, deco_color);
    }
    if deco.contains("overline") {
        paint_decoration_line(canvas, x, y + offset, width, thickness, &kind, deco_color);
    }
    let _ = box_height;
}

/// Extract translate / scale / rotation from a CSS `transform` value.
fn decompose_transform(
    style: &crate::css::ComputedStyle,
    ctx: &LayoutContext,
    layout_box: &LayoutBox,
) -> (f32, f32, f32, f32, f64) {
    let font_px = layout_box.font_px(ctx);
    let w = layout_box.rect.width();
    let h = layout_box.rect.height();
    let mut tx = 0.0;
    let mut ty = 0.0;
    let mut sx = 1.0;
    let mut sy = 1.0;
    let mut angle = 0.0;
    fn walk(t: &Transform, font_px: f32, ctx: &LayoutContext, w: f32, h: f32,
            tx: &mut f32, ty: &mut f32, sx: &mut f32, sy: &mut f32, angle: &mut f64) {
        match t {
            Transform::None => {}
            Transform::Translate { x, y } => {
                *tx += resolve_len(x.clone(), font_px, ctx, w);
                *ty += resolve_len(y.clone(), font_px, ctx, h);
            }
            Transform::TranslateX(x) => *tx += resolve_len(x.clone(), font_px, ctx, w),
            Transform::TranslateY(y) => *ty += resolve_len(y.clone(), font_px, ctx, h),
            Transform::Scale { x, y } => { *sx *= *x; *sy *= *y; }
            Transform::ScaleX(x) => *sx *= *x,
            Transform::ScaleY(y) => *sy *= *y,
            Transform::Rotate(a) => *angle += a.0 as f64,
            Transform::List(list) => {
                for t in list {
                    walk(t, font_px, ctx, w, h, tx, ty, sx, sy, angle);
                }
            }
            _ => {}
        }
    }
    walk(&style.transform, font_px, ctx, w, h, &mut tx, &mut ty, &mut sx, &mut sy, &mut angle);
    (tx, ty, sx.max(0.01), sy.max(0.01), angle)
}

fn resolve_len(length: Length, font_px: f32, ctx: &LayoutContext, parent: f32) -> f32 {
    length.to_px(
        font_px,
        ctx.root_font_size,
        ctx.viewport_width,
        ctx.viewport_height,
        parent,
    )
}

fn apply_opacity(color: Color, opacity: f32) -> Color {
    Color {
        r: color.r,
        g: color.g,
        b: color.b,
        a: color.a * opacity,
    }
}

/// Map a document title to window-title-safe ASCII (typographic punctuation
/// becomes its ASCII equivalent, anything else exotic is dropped).
pub fn ascii_title(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '—' | '–' | '‒' | '―' => out.push('-'),
            '‘' | '’' => out.push('\''),
            '“' | '”' => out.push('"'),
            '…' => out.push_str("..."),
            '·' | '•' => out.push('.'),
            c if (c as u32) < 128 => out.push(c),
            _ => {}
        }
    }
    out.trim().to_string()
}

/// Synchronise the renderer with the window's device pixel ratio.
///
/// Returns the logical window size plus the device pixel ratio, and applies
/// `SDL_RenderSetScale(dpr, dpr)` so the renderer can keep drawing in
/// logical (CSS) pixels while the framebuffer runs at native resolution.
/// Call this once after window creation and again on every resize.
///
/// On an unscaled display `dpr` is 1.0 and nothing changes; on a HiDPI /
/// fractional-scaled display this is what keeps text and edges crisp.
pub fn apply_device_pixel_ratio(
    canvas: &mut Canvas<Window>,
) -> Result<(u32, u32, f32), String> {
    let (logical_w, logical_h) = canvas.window().size();
    let (device_w, device_h) = canvas.output_size()?;
    // Use the raw ratio (no rounding): 1.25 / 1.5 fractional scales are real
    // and must scale exactly, or the frame would be cropped (round(1.5) = 2
    // draws 2× into a 1.5× framebuffer). Clamp at 1.0 against the odd 0-size
    // frames some drivers emit at startup.
    let dpr = if logical_w > 0 && logical_h > 0 {
        let x = device_w as f32 / logical_w as f32;
        let y = device_h as f32 / logical_h as f32;
        let dpr = x.max(y).max(1.0);
        if dpr.is_finite() { dpr } else { 1.0 }
    } else {
        1.0
    };
    canvas
        .set_scale(dpr, dpr)
        .map_err(|e| format!("cannot set the renderer scale: {}", e))?;
    Ok((logical_w, logical_h, dpr))
}

/// Create an SDL2 window and canvas (with render targets enabled for
/// transform/opacity compositing).
pub fn create_window(
    sdl_context: &sdl2::Sdl,
    title: &str,
    width: u32,
    height: u32,
) -> Result<Canvas<Window>, String> {
    // Some SDL2 builds/window managers surface non-ASCII titles mojibaked
    // (`—` stored as UTF-8 but shown as `â€“`). Transliterate the window
    // title to ASCII; the page itself still renders full Unicode text.
    let title = ascii_title(title);
    let title = title.as_str();
    let video = sdl_context.video()?;
    let make_window = || -> Result<Window, String> {
        video
            .window(title, width, height)
            .position_centered()
            .resizable()
            // Declare HiDPI awareness: on scaled Wayland/macOS/Windows setups
            // SDL then hands us the real device-pixel framebuffer, and the
            // renderer scales drawing by the device pixel ratio instead of
            // letting the OS stretch the window (which is what made the page
            // look blurry next to a browser).
            .allow_highdpi()
            .build()
            .map_err(|e| e.to_string())
    };

    // GPU-side scaling quality and batched draw calls for accelerated
    // backends (both are hints; software backends ignore them).
    let _ = sdl2::hint::set("SDL_RENDER_SCALE_QUALITY", "1");
    let _ = sdl2::hint::set("SDL_RENDER_BATCHING", "1");

    // Preferred path: an explicitly accelerated backend (OpenGL / Direct3D /
    // Metal underneath SDL) presenting in step with the display refresh. Vsync
    // is what makes hover transitions look smooth instead of torn and juddery.
    let window = make_window()?;
    match window
        .into_canvas()
        .accelerated()
        .present_vsync()
        .target_texture()
        .build()
    {
        Ok(canvas) => {
            let info = canvas.info();
            println!(
                "Renderer backend: {} (hardware accelerated, vsync)",
                info.name
            );
            return Ok(canvas);
        }
        Err(err) => {
            // `into_canvas` consumed the window, so it has to be rebuilt.
            eprintln!(
                "warning: hardware-accelerated renderer unavailable ({}); falling back to SDL's default backend — the page will still render, but all compositing may run on the CPU",
                err
            );
        }
    }

    // Fallback: whatever backend SDL picks by default, still with
    // `target_texture` for the transform/opacity/effect compositing passes.
    let window = make_window()?;
    let canvas = window
        .into_canvas()
        .target_texture()
        .build()
        .map_err(|e| e.to_string())?;
    let info = canvas.info();
    let software = info.name.eq_ignore_ascii_case("software");
    println!(
        "Renderer backend: {}{}",
        info.name,
        if software { " (SOFTWARE FALLBACK — no GPU)" } else { "" }
    );
    Ok(canvas)
}

// ---------------------------------------------------------------------------
// CSS effects: filter, clip-path, mask-image, mix-blend-mode, backdrop-filter
// ---------------------------------------------------------------------------

/// SDL blend mode for a `mix-blend-mode` keyword.
fn blend_mode_for(name: &str) -> BlendMode {
    match name.trim().to_lowercase().as_str() {
        "multiply" => BlendMode::Mul,
        "screen" | "plus-lighter" | "lighten" => BlendMode::Add,
        "difference" | "exclusion" | "overlay" | "darken" => BlendMode::Mod,
        _ => BlendMode::Blend,
    }
}

/// One parsed filter function: its name and numeric arguments.
struct FilterFn {
    name: String,
    args: Vec<f32>,
}

/// Parse `blur(4px) grayscale(0.5)` into individual functions.
fn parse_filter_functions(value: &str) -> Vec<FilterFn> {
    let mut out = Vec::new();
    let bytes: Vec<char> = value.chars().collect();
    let mut i = 0;
    while i < bytes.len() {
        // Function name.
        let start = i;
        while i < bytes.len() && !bytes[i].is_whitespace() && bytes[i] != '(' {
            i += 1;
        }
        let name: String = bytes[start..i].iter().collect::<String>().to_lowercase();
        if i >= bytes.len() {
            // Bare keyword such as `none`.
            if !name.is_empty() && name != "none" {
                out.push(FilterFn { name, args: Vec::new() });
            }
            break;
        }
        if bytes[i] != '(' {
            i += 1;
            continue;
        }
        i += 1;
        let arg_start = i;
        while i < bytes.len() && bytes[i] != ')' {
            i += 1;
        }
        let raw: String = bytes[arg_start..i.min(bytes.len())].iter().collect();
        i += 1;
        let args: Vec<f32> = raw
            .split(|c: char| c == ',' || c.is_whitespace())
            .filter(|part| !part.trim().is_empty())
            .map(|part| {
                let part = part.trim();
                if let Some(deg) = part.strip_suffix("deg") {
                    deg.trim().parse::<f32>().unwrap_or(0.0).to_radians()
                } else if let Some(px) = part.strip_suffix("px") {
                    px.trim().parse::<f32>().unwrap_or(0.0)
                } else if let Some(pct) = part.strip_suffix('%') {
                    pct.trim().parse::<f32>().unwrap_or(0.0) / 100.0
                } else {
                    part.parse::<f32>().unwrap_or(0.0)
                }
            })
            .collect();
        out.push(FilterFn { name, args });
    }
    out
}

fn clamp_u8(value: f32) -> u8 {
    value.clamp(0.0, 255.0) as u8
}

/// Apply a `filter` list to an RGBA buffer in place.
fn apply_filter_buffer(buffer: &mut [u8], width: usize, height: usize, filter: &str) {
    if filter.trim().is_empty() || width == 0 || height == 0 {
        return;
    }
    for func in parse_filter_functions(filter) {
        let amount = func.args.first().copied().unwrap_or(1.0);
        match func.name.as_str() {
            "blur" => {
                // The blur amount maps to a box-blur radius (two passes
                // approximate a Gaussian). `blur(0)` — CSS's identity blur —
                // must be a no-op: forcing a minimum radius rendered
                // `blur(0)` exactly like `blur(2px)`, so the demo's
                // `.fx-blur { filter: blur(2px) }` + `:hover { filter:
                // blur(0) }` tile could never unblur on hover.
                let blur = amount.max(0.0);
                let radius = (blur / 2.0).round() as i32;
                if radius < 1 {
                    // Sub-pixel amounts fade a 1px blur by the fractional
                    // radius, so a transition towards blur(0) sharpens
                    // continuously instead of snapping from radius 1 to
                    // nothing.
                    let frac = blur / 2.0;
                    if frac <= 0.0 {
                        continue;
                    }
                    let original = buffer.to_vec();
                    premultiply_rgba(buffer);
                    box_blur_rgba(buffer, width, height, 1);
                    box_blur_rgba(buffer, width, height, 1);
                    unpremultiply_rgba(buffer);
                    for (px, orig) in buffer.chunks_exact_mut(4).zip(original.chunks_exact(4)) {
                        for c in 0..4 {
                            px[c] = clamp_u8(
                                orig[c] as f32 + (px[c] as f32 - orig[c] as f32) * frac,
                            );
                        }
                    }
                } else {
                    // Premultiplied blur keeps semi-transparent edges from
                    // producing dark halos (the same straight-alpha issue the
                    // text-shadow blur had).
                    let radius = radius.min(64);
                    premultiply_rgba(buffer);
                    box_blur_rgba(buffer, width, height, radius);
                    box_blur_rgba(buffer, width, height, radius);
                    unpremultiply_rgba(buffer);
                }
            }
            "brightness" => {
                let k = amount.max(0.0);
                for px in buffer.chunks_exact_mut(4) {
                    px[0] = clamp_u8(px[0] as f32 * k);
                    px[1] = clamp_u8(px[1] as f32 * k);
                    px[2] = clamp_u8(px[2] as f32 * k);
                }
            }
            "contrast" => {
                let k = amount.max(0.0);
                for px in buffer.chunks_exact_mut(4) {
                    for channel in px.iter_mut().take(3) {
                        let v = (*channel as f32 / 255.0 - 0.5) * k + 0.5;
                        *channel = clamp_u8(v * 255.0);
                    }
                }
            }
            "grayscale" => {
                let t = amount.clamp(0.0, 1.0);
                for px in buffer.chunks_exact_mut(4) {
                    let lum = 0.2126 * px[0] as f32 + 0.7152 * px[1] as f32 + 0.0722 * px[2] as f32;
                    for channel in px.iter_mut().take(3) {
                        *channel = clamp_u8(*channel as f32 + (lum - *channel as f32) * t);
                    }
                }
            }
            "sepia" => {
                let t = amount.clamp(0.0, 1.0);
                for px in buffer.chunks_exact_mut(4) {
                    let (r, g, b) = (px[0] as f32, px[1] as f32, px[2] as f32);
                    let sr = 0.393 * r + 0.769 * g + 0.189 * b;
                    let sg = 0.349 * r + 0.686 * g + 0.168 * b;
                    let sb = 0.272 * r + 0.534 * g + 0.131 * b;
                    px[0] = clamp_u8(r + (sr - r) * t);
                    px[1] = clamp_u8(g + (sg - g) * t);
                    px[2] = clamp_u8(b + (sb - b) * t);
                }
            }
            "invert" => {
                let t = amount.clamp(0.0, 1.0);
                for px in buffer.chunks_exact_mut(4) {
                    for channel in px.iter_mut().take(3) {
                        let inverted = 255.0 - *channel as f32;
                        *channel = clamp_u8(*channel as f32 + (inverted - *channel as f32) * t);
                    }
                }
            }
            "opacity" => {
                let t = amount.clamp(0.0, 1.0);
                for px in buffer.chunks_exact_mut(4) {
                    px[3] = clamp_u8(px[3] as f32 * t);
                }
            }
            "saturate" => {
                let k = amount.max(0.0);
                for px in buffer.chunks_exact_mut(4) {
                    let r = px[0] as f32;
                    let g = px[1] as f32;
                    let b = px[2] as f32;
                    let lum = 0.2126 * r + 0.7152 * g + 0.0722 * b;
                    px[0] = clamp_u8(lum + (r - lum) * k);
                    px[1] = clamp_u8(lum + (g - lum) * k);
                    px[2] = clamp_u8(lum + (b - lum) * k);
                }
            }
            "hue-rotate" => {
                let angle = func.args.first().copied().unwrap_or(0.0);
                let (sin_a, cos_a) = angle.sin_cos();
                for px in buffer.chunks_exact_mut(4) {
                    let r = px[0] as f32;
                    let g = px[1] as f32;
                    let b = px[2] as f32;
                    let m00 = 0.213 + cos_a * 0.787 - sin_a * 0.213;
                    let m01 = 0.715 - cos_a * 0.715 - sin_a * 0.715;
                    let m02 = 0.072 - cos_a * 0.072 + sin_a * 0.928;
                    let m10 = 0.213 - cos_a * 0.213 + sin_a * 0.143;
                    let m11 = 0.715 + cos_a * 0.285 + sin_a * 0.140;
                    let m12 = 0.072 - cos_a * 0.072 - sin_a * 0.283;
                    let m20 = 0.213 - cos_a * 0.213 - sin_a * 0.787;
                    let m21 = 0.715 - cos_a * 0.715 + sin_a * 0.715;
                    let m22 = 0.072 + cos_a * 0.928 + sin_a * 0.072;
                    px[0] = clamp_u8(m00 * r + m01 * g + m02 * b);
                    px[1] = clamp_u8(m10 * r + m11 * g + m12 * b);
                    px[2] = clamp_u8(m20 * r + m21 * g + m22 * b);
                }
            }
            "drop-shadow" => {
                // args: offset-x, offset-y, blur (colour is ignored: use alpha).
                let dx = func.args.first().copied().unwrap_or(0.0) as i32;
                let dy = func.args.get(1).copied().unwrap_or(0.0) as i32;
                let blur = func.args.get(2).copied().unwrap_or(0.0);
                let mut shadow = vec![0u8; buffer.len()];
                for (dst, src) in shadow.chunks_exact_mut(4).zip(buffer.chunks_exact(4)) {
                    dst[0] = 0;
                    dst[1] = 0;
                    dst[2] = 0;
                    dst[3] = (src[3] as f32 * 0.55) as u8;
                }
                box_blur_rgba(&mut shadow, width, height, blur.max(0.0) as i32);
                let mut shifted = vec![0u8; buffer.len()];
                for y in 0..height {
                    for x in 0..width {
                        let sx = x as i32 - dx;
                        let sy = y as i32 - dy;
                        if sx < 0 || sy < 0 || sx >= width as i32 || sy >= height as i32 {
                            continue;
                        }
                        let src = (sy as usize * width + sx as usize) * 4;
                        let dst = (y * width + x) * 4;
                        shifted[dst..dst + 4].copy_from_slice(&shadow[src..src + 4]);
                    }
                }
                // Composite the shadow under the original pixels.
                for (dst, shadow) in buffer.chunks_exact_mut(4).zip(shifted.chunks_exact(4)) {
                    let sa = shadow[3] as f32 / 255.0;
                    if sa <= 0.0 {
                        continue;
                    }
                    let da = dst[3] as f32 / 255.0;
                    let out_a = sa + da * (1.0 - sa);
                    if out_a <= 0.0 {
                        continue;
                    }
                    for c in 0..3 {
                        let v = (shadow[c] as f32 * sa + dst[c] as f32 * da * (1.0 - sa)) / out_a;
                        dst[c] = clamp_u8(v);
                    }
                    dst[3] = clamp_u8(out_a * 255.0);
                }
            }
            _ => {}
        }
    }
}

/// Separable box blur (two passes) over an RGBA buffer.
fn box_blur_rgba(buffer: &mut [u8], width: usize, height: usize, radius: i32) {
    let radius = radius.clamp(0, 64) as usize;
    if radius == 0 || width == 0 || height == 0 {
        return;
    }
    let mut temp = buffer.to_vec();
    // Horizontal pass.
    for y in 0..height {
        for x in 0..width {
            let lo = x.saturating_sub(radius);
            let hi = (x + radius).min(width - 1);
            let count = (hi - lo + 1) as f32;
            let mut sums = [0f32; 4];
            for sx in lo..=hi {
                let idx = (y * width + sx) * 4;
                for c in 0..4 {
                    sums[c] += temp[idx + c] as f32;
                }
            }
            let dst = (y * width + x) * 4;
            for c in 0..4 {
                buffer[dst + c] = clamp_u8(sums[c] / count);
            }
        }
    }
    // Vertical pass.
    temp.copy_from_slice(buffer);
    for y in 0..height {
        for x in 0..width {
            let lo = y.saturating_sub(radius);
            let hi = (y + radius).min(height - 1);
            let count = (hi - lo + 1) as f32;
            let mut sums = [0f32; 4];
            for sy in lo..=hi {
                let idx = (sy * width + x) * 4;
                for c in 0..4 {
                    sums[c] += temp[idx + c] as f32;
                }
            }
            let dst = (y * width + x) * 4;
            for c in 0..4 {
                buffer[dst + c] = clamp_u8(sums[c] / count);
            }
        }
    }
}

/// One clip-path primitive.
enum ClipShape {
    Inset(f32, f32, f32, f32, f32),
    Circle(f32, f32, f32),
    Ellipse(f32, f32, f32, f32),
    Polygon(Vec<(f32, f32)>),
    None,
}

fn clip_point(value: &str, axis: usize, width: f32, height: f32) -> f32 {
    let value = value.trim();
    let reference = if axis == 0 { width } else { height };
    if let Some(pct) = value.strip_suffix('%') {
        pct.trim().parse::<f32>().unwrap_or(0.0) / 100.0 * reference
    } else if let Some(px) = value.strip_suffix("px") {
        px.trim().parse::<f32>().unwrap_or(0.0)
    } else {
        match value {
            "left" | "top" => 0.0,
            "right" | "bottom" | "center" => {
                if value == "center" {
                    reference / 2.0
                } else {
                    reference
                }
            }
            _ => 0.0,
        }
    }
}

/// Parse a `clip-path` value into a shape (percentages resolved against the box).
fn parse_clip_shape(value: &str, width: f32, height: f32) -> ClipShape {
    let value = value.trim();
    let lower = value.to_lowercase();
    if let Some(inner) = lower.strip_prefix("inset(").and_then(|v| v.strip_suffix(')')) {
        let (lengths, radius) = match inner.split_once(" round ") {
            Some((l, r)) => (l, crate::css::Length::parse(r.trim())),
            None => (inner, None),
        };
        let parts: Vec<&str> = lengths.split_whitespace().collect();
        let mut offsets = [0f32; 4];
        let resolve = |token: &str, axis: usize| -> f32 {
            let reference = if axis == 0 { width } else { height };
            if let Some(pct) = token.trim().strip_suffix('%') {
                pct.trim().parse::<f32>().unwrap_or(0.0) / 100.0 * reference
            } else if let Some(px) = token.trim().strip_suffix("px") {
                px.trim().parse::<f32>().unwrap_or(0.0)
            } else {
                token.trim().parse::<f32>().unwrap_or(0.0)
            }
        };
        match parts.len() {
            1 => {
                offsets[0] = resolve(parts[0], 1);
                offsets[1] = resolve(parts[0], 0);
                offsets[2] = resolve(parts[0], 1);
                offsets[3] = resolve(parts[0], 0);
            }
            2 => {
                offsets[0] = resolve(parts[0], 1);
                offsets[2] = resolve(parts[0], 1);
                offsets[1] = resolve(parts[1], 0);
                offsets[3] = resolve(parts[1], 0);
            }
            3 => {
                offsets[0] = resolve(parts[0], 1);
                offsets[1] = resolve(parts[1], 0);
                offsets[2] = resolve(parts[2], 1);
                offsets[3] = resolve(parts[1], 0);
            }
            _ if parts.len() >= 4 => {
                offsets[0] = resolve(parts[0], 1);
                offsets[1] = resolve(parts[1], 0);
                offsets[2] = resolve(parts[2], 1);
                offsets[3] = resolve(parts[3], 0);
            }
            _ => {}
        }
        let round = radius
            .and_then(|l| match l {
                crate::css::Length::Px(px) => Some(px),
                crate::css::Length::Percent(p) => Some(p / 100.0 * width.min(height)),
                _ => None,
            })
            .unwrap_or(0.0);
        return ClipShape::Inset(offsets[0], offsets[1], offsets[2], offsets[3], round);
    }
    if let Some(inner) = lower.strip_prefix("circle(").and_then(|v| v.strip_suffix(')')) {
        let (radius_part, center_part) = match inner.split_once(" at ") {
            Some((r, c)) => (r.trim(), c.trim()),
            None => (inner.trim(), ""),
        };
        let mut cx = width / 2.0;
        let mut cy = height / 2.0;
        if !center_part.is_empty() {
            let parts: Vec<&str> = center_part.split_whitespace().collect();
            if let Some(x) = parts.first() {
                cx = clip_point(x, 0, width, height);
            }
            if let Some(y) = parts.get(1) {
                cy = clip_point(y, 1, width, height);
            }
        }
        let mut radius = width.min(height) / 2.0;
        if !radius_part.is_empty() && radius_part != "closest-side" {
            radius = match radius_part {
                "farthest-side" => width.max(height) / 2.0,
                other => {
                    if let Some(pct) = other.strip_suffix('%') {
                        // Percent radius resolves against sqrt(w²+h²)/sqrt(2).
                        let reference = ((width * width + height * height) / 2.0).sqrt();
                        pct.trim().parse::<f32>().unwrap_or(50.0) / 100.0 * reference
                    } else if let Some(px) = other.strip_suffix("px") {
                        px.trim().parse::<f32>().unwrap_or(0.0)
                    } else {
                        width.min(height) / 2.0
                    }
                }
            };
        }
        return ClipShape::Circle(cx, cy, radius.max(0.0));
    }
    if let Some(inner) = lower.strip_prefix("ellipse(").and_then(|v| v.strip_suffix(')')) {
        let (radius_part, center_part) = match inner.split_once(" at ") {
            Some((r, c)) => (r.trim(), c.trim()),
            None => (inner.trim(), ""),
        };
        let mut cx = width / 2.0;
        let mut cy = height / 2.0;
        if !center_part.is_empty() {
            let parts: Vec<&str> = center_part.split_whitespace().collect();
            if let Some(x) = parts.first() {
                cx = clip_point(x, 0, width, height);
            }
            if let Some(y) = parts.get(1) {
                cy = clip_point(y, 1, width, height);
            }
        }
        let mut rx = width / 2.0;
        let mut ry = height / 2.0;
        let parts: Vec<&str> = radius_part.split_whitespace().collect();
        if let Some(rx_part) = parts.first() {
            if *rx_part != "closest-side" && !rx_part.is_empty() {
                rx = clip_point(rx_part, 0, width, height).max(0.5);
            }
        }
        if let Some(ry_part) = parts.get(1) {
            if *ry_part != "closest-side" && !ry_part.is_empty() {
                ry = clip_point(ry_part, 1, width, height).max(0.5);
            }
        }
        return ClipShape::Ellipse(cx, cy, rx.max(0.5), ry.max(0.5));
    }
    if let Some(inner) = lower.strip_prefix("polygon(").and_then(|v| v.strip_suffix(')')) {
        let mut points: Vec<(f32, f32)> = Vec::new();
        for part in inner.split(',') {
            let part = part.trim();
            if part.is_empty() {
                continue;
            }
            let coords: Vec<&str> = part
                .trim_start_matches(|c: char| c.is_alphabetic() || c == ' ')
                .split_whitespace()
                .collect();
            if coords.len() < 2 {
                continue;
            }
            points.push((
                clip_point(coords[0], 0, width, height),
                clip_point(coords[1], 1, width, height),
            ));
        }
        if points.len() >= 3 {
            return ClipShape::Polygon(points);
        }
    }
    ClipShape::None
}

fn shape_contains(shape: &ClipShape, x: f32, y: f32, width: f32, height: f32) -> bool {
    match shape {
        ClipShape::None => true,
        ClipShape::Inset(top, right, bottom, left, round) => {
            // A rounded inset clips along rounded corners, like a browser.
            if *round > 0.0 {
                let rw = width - *left - *right;
                let rh = height - *top - *bottom;
                let r = (*round).min(rw.min(rh) / 2.0).max(0.0);
                return rounded_rect_contains(x, y, *left, *top, rw, rh, r, r, r, r);
            }
            x >= *left && x <= width - *right && y >= *top && y <= height - *bottom
        }
        ClipShape::Circle(cx, cy, r) => {
            let dx = x - cx;
            let dy = y - cy;
            dx * dx + dy * dy <= r * r
        }
        ClipShape::Ellipse(cx, cy, rx, ry) => {
            let dx = (x - cx) / rx;
            let dy = (y - cy) / ry;
            dx * dx + dy * dy <= 1.0
        }
        ClipShape::Polygon(points) => {
            let mut inside = false;
            let mut j = points.len() - 1;
            for i in 0..points.len() {
                let (xi, yi) = points[i];
                let (xj, yj) = points[j];
                if (yi > y) != (yj > y) && x < (xj - xi) * (y - yi) / (yj - yi) + xi {
                    inside = !inside;
                }
                j = i;
            }
            inside
        }
    }
}

/// Zero the alpha of pixels outside a `clip-path`.
///
/// Coverage is antialiased: boundary pixels get fractional alpha (4×4
/// supersampling, the same technique as the rounded-rect masks) instead of a
/// hard keep/drop at the pixel centre. With a hard edge, a shallow polygon
/// diagonal stair-stepped at one full pixel per row — the demo's
/// `polygon(0 0, 100% 12%, 100% 100%, 0 88%)` tile looked jagged and its
/// diagonal did not read as a straight line.
fn apply_clip_path_mask(buffer: &mut [u8], width: usize, height: usize, clip_path: &str) {
    if clip_path.trim().is_empty() {
        return;
    }
    let (w, h) = (width as f32, height as f32);
    let shape = parse_clip_shape(clip_path, w, h);
    if matches!(shape, ClipShape::None) {
        return;
    }
    // The five-point fast path in `clip_shape_coverage` is exact only for
    // convex shapes; a non-convex polygon always supersamples.
    let convex = clip_shape_is_convex(&shape);
    for y in 0..height {
        for x in 0..width {
            let cov = clip_shape_coverage(&shape, convex, x as f32, y as f32, w, h);
            if cov < 1.0 {
                let idx = (y * width + x) * 4;
                buffer[idx + 3] = clamp_u8(buffer[idx + 3] as f32 * cov);
            }
        }
    }
}

/// Is the clip shape convex? Rect, circle and ellipse are convex by
/// construction; a polygon is checked with a sign-consistent cross-product
/// walk (collinear vertices skipped).
fn clip_shape_is_convex(shape: &ClipShape) -> bool {
    match shape {
        ClipShape::None | ClipShape::Inset(..) | ClipShape::Circle(..)
        | ClipShape::Ellipse(..) => true,
        ClipShape::Polygon(points) => {
            let n = points.len();
            if n < 3 {
                return true;
            }
            let mut sign = 0i8;
            for i in 0..n {
                let a = points[i];
                let b = points[(i + 1) % n];
                let c = points[(i + 2) % n];
                let cross = (b.0 - a.0) * (c.1 - b.1) - (b.1 - a.1) * (c.0 - b.0);
                if cross.abs() <= f32::EPSILON {
                    continue;
                }
                let s = if cross > 0.0 { 1i8 } else { -1i8 };
                if sign == 0 {
                    sign = s;
                } else if sign != s {
                    return false;
                }
            }
            true
        }
    }
}

/// Fractional coverage of the pixel whose top-left corner sits at (px, py).
///
/// A five-point probe (centre + corners) classifies deep-in / deep-out
/// pixels without supersampling — for a convex shape, a pixel whose corners
/// and centre are all inside is fully covered. Boundary pixels supersample
/// `n × n` points per pixel, matching `rounded_rect_coverage`.
fn clip_shape_coverage(
    shape: &ClipShape,
    convex: bool,
    px: f32,
    py: f32,
    width: f32,
    height: f32,
) -> f32 {
    const SUB: u32 = 4;
    let mut any_in = false;
    let mut all_in = true;
    for (sx, sy) in [
        (px + 0.5, py + 0.5),
        (px, py),
        (px + 1.0, py),
        (px, py + 1.0),
        (px + 1.0, py + 1.0),
    ] {
        if shape_contains(shape, sx, sy, width, height) {
            any_in = true;
        } else {
            all_in = false;
        }
    }
    if convex {
        if all_in {
            return 1.0;
        }
        if !any_in {
            return 0.0;
        }
    }
    let step = 1.0 / SUB as f32;
    let mut inside = 0u32;
    for j in 0..SUB {
        for i in 0..SUB {
            let sx = px + (i as f32 + 0.5) * step;
            let sy = py + (j as f32 + 0.5) * step;
            if shape_contains(shape, sx, sy, width, height) {
                inside += 1;
            }
        }
    }
    inside as f32 / (SUB * SUB) as f32
}

/// Multiply the alpha channel by a `mask-image` (raster mask only).
fn apply_mask_image(
    buffer: &mut [u8],
    width: usize,
    height: usize,
    mask: &str,
    layout_box: &LayoutBox,
    ctx: &LayoutContext,
) {
    if mask.trim().is_empty() || width == 0 || height == 0 {
        return;
    }
    let Some(url) = extract_urls(mask).into_iter().next() else {
        return;
    };
    let Some(image) = ctx.assets.borrow_mut().image(&url) else {
        return;
    };
    let (mw, mh) = (image.width as f32, image.height as f32);
    if mw <= 0.0 || mh <= 0.0 {
        return;
    }
    let _ = layout_box;
    let image_stride = image.width as usize * 4;
    let sx = mw / width as f32;
    let sy = mh / height as f32;
    for y in 0..height {
        for x in 0..width {
            let mx = ((x as f32 * sx) as usize).min(image.width.saturating_sub(1) as usize);
            let my = ((y as f32 * sy) as usize).min(image.height.saturating_sub(1) as usize);
            let mask_alpha = image.rgba[my * image_stride + mx * 4 + 3] as f32 / 255.0;
            let idx = (y * width + x) * 4;
            buffer[idx + 3] = clamp_u8(buffer[idx + 3] as f32 * mask_alpha);
        }
    }
}

/// `backdrop-filter`: filter what is already on screen behind the box.
///
/// The GPU readback + CPU filter + re-upload ran on every frame; now the
/// result is cached per element/position/epoch/scroll and re-blitted while
/// nothing behind the box changes. Anything animated (video, marquee) painted
/// earlier in the frame disables the cache for that frame.
fn paint_backdrop_filter(
    canvas: &mut Canvas<Window>,
    textures: &TextureCreator<WindowContext>,
    gpu: &mut GpuCache,
    layout_box: &LayoutBox,
    ctx: &LayoutContext,
    rect: SdlRect,
    scroll_y: f32,
) {
    if rect.width() == 0 || rect.height() == 0 {
        return;
    }
    let key = BackdropKey {
        el: std::rc::Rc::as_ptr(&layout_box.element) as usize,
        x: rect.x(),
        y: rect.y(),
        w: rect.width(),
        h: rect.height(),
        filter: layout_box.style.backdrop_filter.trim().to_string(),
        epoch: gpu.epoch,
        scroll: (scroll_y / 8.0) as i32,
    };
    let volatile = gpu.animated;
    if !volatile {
        if let Some(entry) = gpu.backdrops.get_mut(&key) {
            entry.0.set_blend_mode(BlendMode::None);
            let _ = canvas.copy(&entry.0, None, rect);
            return;
        }
    }
    let Ok(mut buffer) = canvas.read_pixels(Some(rect), PixelFormatEnum::ABGR8888) else {
        return;
    };
    apply_filter_buffer(
        &mut buffer,
        rect.width() as usize,
        rect.height() as usize,
        &layout_box.style.backdrop_filter,
    );
    let _ = ctx;
    if let Ok(mut texture) =
        textures.create_texture_static(PixelFormatEnum::ABGR8888, rect.width(), rect.height())
    {
        if texture
            .update(None, &buffer, rect.width() as usize * 4)
            .is_ok()
        {
            texture.set_blend_mode(BlendMode::None);
            let _ = canvas.copy(&texture, None, rect);
            if !volatile {
                gpu.backdrops
                    .insert(key, OwnedTexture::from_texture(texture));
            }
        }
    }
}

/// Paint one `<video>` frame through a per-element streaming texture: the
/// frame upload is a plain `Texture::update` (no per-frame allocation), and
/// paused video costs exactly one blit per frame. Rounded corners fall back
/// to the cached fitted-image path (rare, and then re-baked per frame size).
#[allow(clippy::too_many_arguments)]
fn draw_video_frame(
    canvas: &mut Canvas<Window>,
    textures: &TextureCreator<WindowContext>,
    gpu: &mut GpuCache,
    element: &html::Handle,
    frame: &DecodedImage,
    dest: PixelRect,
    object_fit: &str,
    object_position: &str,
    radii: [f32; 4],
    opacity: f32,
) {
    // Video content changes every frame: any enclosing effect composite must
    // not be served from a stale cache.
    gpu.animated = true;
    if any_positive(radii) {
        draw_fitted_image(
            canvas, textures, gpu, frame, dest, object_fit, object_position, radii, opacity,
            None,
        );
        return;
    }
    let dw = dest.width().ceil().max(1.0) as u32;
    let dh = dest.height().ceil().max(1.0) as u32;
    if frame.width != dw || frame.height != dh {
        // The player renders at the box size; mismatch only when the layout
        // resized between the frame grab and now — stretch once.
        draw_fitted_image(
            canvas, textures, gpu, frame, dest, object_fit, object_position, radii, opacity,
            None,
        );
        return;
    }
    let key = std::rc::Rc::as_ptr(element) as usize;
    let need_new = match gpu.videos.get(&key) {
        None => true,
        Some(v) => v.w != dw || v.h != dh,
    };
    if need_new {
        let Ok(texture) = textures.create_texture_streaming(PixelFormatEnum::ABGR8888, dw, dh)
        else {
            return;
        };
        gpu.videos.insert(
            key,
            VideoEntry {
                // SAFETY: same ownership discipline as TextCache/GpuCache.
                texture: unsafe {
                    std::mem::transmute::<Texture<'_>, Texture<'static>>(texture)
                },
                w: dw,
                h: dh,
                frame: 0,
            },
        );
    }
    let entry = gpu.videos.get_mut(&key).expect("just inserted");
    let frame_id = frame as *const DecodedImage as usize;
    if entry.frame != frame_id {
        if entry.texture.update(None, &frame.rgba, dw as usize * 4).is_ok() {
            entry.frame = frame_id;
        }
    }
    let dest_rect = SdlRect::new(
        dest.origin.x as i32,
        dest.origin.y as i32,
        dw,
        dh,
    );
    entry.texture.set_blend_mode(BlendMode::Blend);
    let _ = entry.texture.set_alpha_mod((opacity.clamp(0.0, 1.0) * 255.0) as u8);
    let _ = canvas.copy(&entry.texture, None, dest_rect);
}

/// Draw `column-rule` lines between the columns of a multicol container.
fn draw_column_rules(
    canvas: &mut Canvas<Window>,
    layout_box: &LayoutBox,
    ctx: &LayoutContext,
    ox: f32,
    oy: f32,
    opacity: f32,
) {
    let style = &layout_box.style;
    if style.column_count < 2 && matches!(style.column_width, Length::Auto | Length::None) {
        return;
    }
    if style.column_rule_style == "none" || style.column_rule_style.is_empty() {
        return;
    }
    let font_px = layout_box.font_px(ctx);
    let content = layout_box.content_rect(ctx);
    let Some(multicol) = crate::layout::multicol_columns(style, content, ctx, font_px) else {
        return;
    };
    let width = match &style.column_rule_width {
        Length::Auto | Length::None => 1.0,
        length => resolve_len(length.clone(), font_px, ctx, content.width()),
    };
    if width <= 0.0 {
        return;
    }
    let color = Color::rgba(
        style.column_rule_color.r,
        style.column_rule_color.g,
        style.column_rule_color.b,
        style.column_rule_color.a * opacity,
    );
    canvas.set_draw_color(color.to_sdl2_color());
    let top = content.origin.y + oy;
    let height = content.height().max(0.0) as u32;
    for i in 1..multicol.count {
        let x = content.origin.x + ox + i as f32 * (multicol.width + multicol.gap) - multicol.gap / 2.0;
        let _ = canvas.fill_rect(SdlRect::new(
            (x - width / 2.0) as i32,
            top as i32,
            width.max(1.0) as u32,
            height,
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // `blur(0)` is CSS's identity blur. The renderer used to clamp the box
    // radius to a minimum of 1, so `blur(0)` rendered exactly like
    // `blur(2px)` and the demo's `.fx-blur:hover { filter: blur(0) }` tile
    // could never unblur. The buffer is a vertical step edge so the blur has
    // something to spread (a uniform image is a box-blur fixed point).
    #[test]
    fn blur_zero_is_a_no_op() {
        let (w, h) = (16usize, 16usize);
        let step = || -> Vec<u8> {
            let mut buf = vec![0u8; w * h * 4];
            for y in 0..h {
                for x in 0..w {
                    let idx = (y * w + x) * 4;
                    buf[idx] = 30;
                    buf[idx + 1] = 90;
                    buf[idx + 2] = 200;
                    buf[idx + 3] = if x < 8 { 255 } else { 0 };
                }
            }
            buf
        };
        let original = step();

        let mut zero = original.clone();
        apply_filter_buffer(&mut zero, w, h, "blur(0)");
        assert_eq!(zero, original, "blur(0) must not change the buffer");

        let mut zero_px = original.clone();
        apply_filter_buffer(&mut zero_px, w, h, "blur(0px)");
        assert_eq!(zero_px, original, "blur(0px) must not change the buffer");

        let mut none = original.clone();
        apply_filter_buffer(&mut none, w, h, "none");
        assert_eq!(none, original, "filter: none must not change the buffer");

        // A real blur still blurs: the opaque pixel next to the edge picks up
        // transparency from its neighbourhood.
        let mut blurred = original.clone();
        apply_filter_buffer(&mut blurred, w, h, "blur(2px)");
        assert_ne!(blurred, original, "blur(2px) must blur");
        let edge_alpha = blurred[(0 * w + 7) * 4 + 3];
        assert!(edge_alpha < 255, "edge pixel softened, got {edge_alpha}");
    }

    // Sub-pixel blur amounts fade continuously towards blur(0) instead of
    // snapping: 0.6px is weaker than 0.9px, and both are weaker than 1px.
    #[test]
    fn sub_pixel_blur_fades_smoothly() {
        let (w, h) = (16usize, 16usize);
        let mut buf = vec![0u8; w * h * 4];
        for y in 0..h {
            for x in 0..w {
                let idx = (y * w + x) * 4;
                buf[idx] = 30;
                buf[idx + 1] = 90;
                buf[idx + 2] = 200;
                buf[idx + 3] = if x < 8 { 255 } else { 0 };
            }
        }
        let alpha_after = |filter: &str| {
            let mut buf = buf.clone();
            apply_filter_buffer(&mut buf, w, h, filter);
            // The opaque pixel adjacent to the edge loses more alpha the
            // stronger the blur is.
            buf[(0 * w + 7) * 4 + 3]
        };
        let none = alpha_after("blur(0)");
        let weak = alpha_after("blur(0.6px)");
        let strong = alpha_after("blur(0.9px)");
        let full = alpha_after("blur(1px)");
        assert_eq!(none, 255, "blur(0) keeps the edge pixel opaque");
        assert!(weak < none, "0.6px blurs a little");
        assert!(strong < weak, "0.9px blurs more than 0.6px");
        assert!(full < strong, "1px blurs more than 0.9px");
        assert!(full > 0, "1px blur does not erase the pixel");
    }

    // The demo's `.fx-clip-poly` tile: a shallow diagonal must land on the
    // analytic line (straight), and the boundary must be antialiased
    // (fractional coverage), not a hard 0/255 stair-step.
    #[test]
    fn polygon_clip_diagonal_is_straight_and_antialiased() {
        let (w, h) = (300usize, 200usize);
        // polygon(0 0, 100% 12%, 100% 100%, 0 88%): top edge runs from
        // (0, 0) to (300, 24).
        let shape = parse_clip_shape("polygon(0 0, 100% 12%, 100% 100%, 0 88%)", w as f32, h as f32);
        let ClipShape::Polygon(points) = &shape else {
            panic!("polygon did not parse");
        };
        assert_eq!(points[1], (300.0, 24.0), "12% height resolves to 24px");
        let convex = clip_shape_is_convex(&shape);
        assert!(convex, "the demo polygon is convex");

        // For every column, the row where coverage crosses 50% must sit
        // within one pixel of the analytic edge y = 0.08 * x.
        for x in [10usize, 60, 120, 180, 240, 290] {
            let analytic = 0.08 * (x as f32 + 0.5);
            let mut crossing = None;
            for y in 0..40usize.min(h) {
                let cov = clip_shape_coverage(&shape, convex, x as f32, y as f32, w as f32, h as f32);
                if cov >= 0.5 {
                    crossing = Some(y as f32);
                    break;
                }
            }
            let Some(crossing) = crossing else {
                panic!("column {x}: no 50% crossing found near the top edge");
            };
            assert!(
                (crossing - analytic).abs() <= 1.0,
                "column {x}: 50% crossing at row {crossing}, analytic edge at {analytic}"
            );
        }

        // The boundary pixel itself must have partial coverage: the edge is
        // antialiased, not a hard stair-step.
        let mut partial = 0usize;
        for y in 20..32usize {
            for x in 0..w {
                let cov = clip_shape_coverage(&shape, convex, x as f32, y as f32, w as f32, h as f32);
                if cov > 0.0 && cov < 1.0 {
                    partial += 1;
                }
            }
        }
        assert!(partial >= 10, "expected antialiased boundary pixels, got {partial}");
    }

    // `inset(… round r)` must clip along rounded corners (the radius used to
    // be parsed and then ignored).
    #[test]
    fn inset_round_clips_corners() {
        let (w, h) = (100.0f32, 100.0f32);
        let shape = parse_clip_shape("inset(10px round 20px)", w, h);
        let convex = clip_shape_is_convex(&shape);
        // Centre stays inside.
        assert!(clip_shape_coverage(&shape, convex, 45.0, 45.0, w, h) == 1.0);
        // The sharp corner of the inset rect (10,10) is outside the rounded
        // corner; the point 10px along the diagonal from the corner centre
        // stays inside.
        let corner_cut = clip_shape_coverage(&shape, convex, 13.0, 13.0, w, h);
        assert!(corner_cut < 1.0, "sharp inset corner must be cut by round");
        // A pixel fully inside the rounded corner circle stays full.
        assert_eq!(clip_shape_coverage(&shape, convex, 26.0, 26.0, w, h), 1.0);
    }
}
