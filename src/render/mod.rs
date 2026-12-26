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
    gradients: StdHashMap<(String, u32, u32, [i32; 4]), OwnedTexture>,
    shadows: StdHashMap<ShadowKey, OwnedTexture>,
    /// Padding margin for each baked shadow texture.
    shadow_margins: StdHashMap<ShadowKey, i32>,
    effects: StdHashMap<EffectKey, OwnedTexture>,
    backdrops: StdHashMap<BackdropKey, OwnedTexture>,
    videos: StdHashMap<usize, VideoEntry>,
    /// Document epoch from the app: bumped on every relayout, it separates
    /// cached effect composites of stale content from current ones.
    epoch: u64,
    /// Set when this frame painted content that animates every frame (video,
    /// marquee). Effect captures containing such content are not cached.
    animated: bool,
    /// Scratch render target for CPU `mix-blend-mode` readback (created
    /// lazily at the blended element's size).
    blend_scratch: Option<OwnedTexture>,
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
            shadow_margins: StdHashMap::new(),
            effects: StdHashMap::new(),
            backdrops: StdHashMap::new(),
            videos: StdHashMap::new(),
            epoch: 0,
            animated: false,
            blend_scratch: None,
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
/// Extra pixels around the border box an offscreen composite needs so
/// shadows and blur edges are not clipped at the box boundary (a transformed
/// hover card's glow used to guillotine exactly at the card edge).
fn offscreen_margin(style: &crate::css::ComputedStyle) -> i32 {
    let mut m = 0.0f32;
    if let Some(shadow) = &style.box_shadow {
        for layer in parse_shadow_list(shadow) {
            if layer.inset {
                continue;
            }
            let reach = layer.blur * 1.5
                + layer.spread.max(0.0)
                + layer.dx.abs().max(layer.dy.abs());
            m = m.max(reach);
        }
    }
    for f in parse_filter_functions(&style.filter) {
        if f.name == "blur" {
            if let Some(r) = f.args.first() {
                m = m.max(*r * 2.0);
            }
        }
    }
    m.ceil().clamp(0.0, 256.0) as i32
}

/// Multiply buffer alpha by rounded-corner coverage. The box sits at
/// (margin, margin) inside the enlarged offscreen buffer. This is a safety
/// net for processed composites (filter/clip/mask): when the box already
/// painted rounded, outside pixels are already transparent.
fn apply_corner_alpha(
    buffer: &mut [u8],
    width: usize,
    height: usize,
    margin: i32,
    box_w: u32,
    box_h: u32,
    radii: [f32; 4],
) {
    if !any_positive(radii) {
        return;
    }
    let rect = SdlRect::new(margin, margin, box_w, box_h);
    for y in 0..height {
        for x in 0..width {
            let a = corner_alpha(x as i32, y as i32, rect, radii);
            if a < 1.0 {
                let idx = (y * width + x) * 4 + 3;
                if idx < buffer.len() {
                    buffer[idx] = (buffer[idx] as f32 * a) as u8;
                }
            }
        }
    }
}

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
    if has_transform || opacity < 0.999 || has_effects || has_blend {
        if canvas.render_target_supported() {
            let rect = layout_box.rect;
            let margin = offscreen_margin(style);
            let box_w = rect.width().ceil().max(1.0) as u32;
            let box_h = rect.height().ceil().max(1.0) as u32;
            let w = box_w + 2 * margin as u32;
            let h = box_h + 2 * margin as u32;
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
                if gpu.effects.contains_key(key) {
                    // Temporarily take the texture out so the blit can use
                    // the cache's blend scratch without a borrow clash.
                    let mut entry = gpu.effects.remove(key).expect("cache hit checked");
                    blit_effect_texture(
                        canvas, textures, gpu, &mut entry.0, layout_box, ctx, ox, oy,
                        opacity, has_blend,
                    );
                    gpu.effects.insert(key.clone(), entry);
                    return;
                }
            }
            if let Ok(mut target) = textures.create_texture_target(PixelFormatEnum::ARGB8888, w, h) {
                let local_ox = -rect.origin.x + margin as f32;
                let local_oy = -rect.origin.y + margin as f32;
                let mut captured: Option<Vec<u8>> = None;
                let volatile = std::cell::Cell::new(false);
                let target_result = canvas.with_texture_canvas(&mut target, |tc| {
                    tc.set_draw_color(SdlColor::RGBA(0, 0, 0, 0));
                    tc.clear();
                    // Alpha blending inside the target too.
                    tc.set_blend_mode(BlendMode::Blend);
                    render_box_flat(
                        tc, textures, gpu, fonts, text_cache, layout_box, ctx, local_ox, local_oy,
                        scroll_y,
                    );
                    // Video or marquee content inside the subtree changes every
                    // frame; its composite must not be served from cache.
                    volatile.set(gpu.animated);
                    if has_effects {
                        if let Ok(buffer) = tc.read_pixels(
                            Some(SdlRect::new(0, 0, w, h)),
                            PixelFormatEnum::ABGR8888,
                        ) {
                            captured = Some(buffer);
                        }
                    }
                });
                if target_result.is_ok() {
                    // Filter / clip-path / mask: post-process the rendered pixels.
                    if let Some(mut buffer) = captured {
                        let (bw, bh) = (w as usize, h as usize);
                        apply_filter_buffer(&mut buffer, bw, bh, &style.filter);
                        apply_clip_path_mask(&mut buffer, bw, bh, &style.clip_path, margin as f32);
                        apply_mask_image(
                            &mut buffer,
                            bw,
                            bh,
                            &style.mask_image,
                            layout_box,
                            ctx,
                            margin,
                        );
                        let radii = border_radii(
                            style,
                            layout_box.font_px(ctx),
                            ctx,
                            rect.width(),
                            rect.height(),
                        );
                        apply_corner_alpha(&mut buffer, bw, bh, margin, box_w, box_h, radii);
                        if let Ok(mut processed) =
                            textures.create_texture_static(PixelFormatEnum::ABGR8888, w, h)
                        {
                            if processed.update(None, &buffer, bw * 4).is_ok() {
                                blit_effect_texture(
                                    canvas, textures, gpu, &mut processed, layout_box, ctx,
                                    ox, oy, opacity, has_blend,
                                );
                                if let Some(key) = effect_key.as_ref() {
                                    if !volatile.get() {
                                        // Cache the composite; a later frame with
                                        // the same element/size/effects/epoch is
                                        // one blit.
                                        gpu.effects.insert(
                                            key.clone(),
                                            OwnedTexture::from_texture(processed),
                                        );
                                    }
                                }
                                return;
                            }
                        }
                    }
                    let (tx, ty, sx, sy, angle) = decompose_transform(style, ctx, layout_box);
                    let dest_w = (w as f32 * sx).max(1.0) as i32;
                    let dest_h = (h as f32 * sy).max(1.0) as i32;
                    let cx_offset = ((box_w as f32 * (sx - 1.0)) / 2.0) as i32;
                    let cy_offset = ((box_h as f32 * (sy - 1.0)) / 2.0) as i32;
                    let dest = SdlRect::new(
                        (rect.origin.x + ox + tx) as i32 - cx_offset - (margin as f32 * sx) as i32,
                        (rect.origin.y + oy + ty) as i32 - cy_offset - (margin as f32 * sy) as i32,
                        dest_w as u32,
                        dest_h as u32,
                    );
                    if has_blend
                        && sx == 1.0
                        && sy == 1.0
                        && angle == 0.0
                        && cpu_blend_texture(
                            canvas,
                            textures,
                            gpu,
                            &target,
                            dest,
                            &style.mix_blend_mode,
                            opacity,
                        )
                    {
                        return;
                    }
                    target.set_blend_mode(if has_blend {
                        blend_mode_for(&style.mix_blend_mode)
                    } else {
                        BlendMode::Blend
                    });
                    if opacity < 0.999 {
                        let _ = target.set_alpha_mod(
                            (opacity * 255.0).clamp(0.0, 255.0) as u8,
                        );
                    } else {
                        let _ = target.set_alpha_mod(255);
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
        canvas, textures, gpu, fonts, text_cache, layout_box, ctx, ox, oy, scroll_y,
    );
}

/// Blit an offscreen composite (`filter`/`clip-path`/`mask` or the raw
/// capture) with the element's transform, opacity and blend mode applied.
#[allow(clippy::too_many_arguments)]
fn blit_effect_texture(
    canvas: &mut Canvas<Window>,
    textures: &TextureCreator<WindowContext>,
    gpu: &mut GpuCache,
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
    let margin = offscreen_margin(style);
    let box_w = rect.width().ceil().max(1.0);
    let box_h = rect.height().ceil().max(1.0);
    let query = texture.query();
    let (w, h) = (query.width, query.height);
    let (tx, ty, sx, sy, angle) = decompose_transform(style, ctx, layout_box);
    let dest_w = (w as f32 * sx).max(1.0) as i32;
    let dest_h = (h as f32 * sy).max(1.0) as i32;
    let cx_offset = ((box_w * (sx - 1.0)) / 2.0) as i32;
    let cy_offset = ((box_h * (sy - 1.0)) / 2.0) as i32;
    let dest = SdlRect::new(
        (rect.origin.x + ox + tx) as i32 - cx_offset - (margin as f32 * sx) as i32,
        (rect.origin.y + oy + ty) as i32 - cy_offset - (margin as f32 * sy) as i32,
        dest_w as u32,
        dest_h as u32,
    );
    if has_blend
        && sx == 1.0
        && sy == 1.0
        && angle == 0.0
        && cpu_blend_texture(canvas, textures, gpu, texture, dest, &style.mix_blend_mode, opacity)
    {
        return;
    }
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

/// Composite `src` over the current canvas contents with a true CSS
/// `mix-blend-mode` formula (per-pixel, on readback buffers) instead of the
/// SDL blend-mode approximations (`screen` was an additive glow, `difference`
/// a multiply, …). Only used for axis-aligned, unscaled blits fully inside
/// the canvas; returns false when the caller should fall back to SDL modes.
fn cpu_blend_texture(
    canvas: &mut Canvas<Window>,
    textures: &TextureCreator<WindowContext>,
    gpu: &mut GpuCache,
    src: &Texture<'_>,
    dest: SdlRect,
    mode: &str,
    opacity: f32,
) -> bool {
    let (sw, sh) = (dest.width(), dest.height());
    if sw == 0 || sh == 0 {
        return false;
    }
    let (cw, ch) = canvas.output_size();
    if dest.x() < 0
        || dest.y() < 0
        || dest.x() + sw as i32 > cw as i32
        || dest.y() + sh as i32 > ch as i32
    {
        return false;
    }
    // Src must be read back neutrally (no leftover mods/modes from earlier
    // blits of the same cached texture).
    src.set_blend_mode(BlendMode::None);
    let _ = src.set_color_mod(255, 255, 255);
    let _ = src.set_alpha_mod(255);

    let needs_new = match &gpu.blend_scratch {
        Some(entry) => {
            let q = entry.0.query();
            q.width != sw || q.height != sh
        }
        None => true,
    };
    if needs_new {
        match textures.create_texture_target(PixelFormatEnum::ABGR8888, sw, sh) {
            Ok(t) => gpu.blend_scratch = Some(OwnedTexture::from_texture(t)),
            Err(_) => return false,
        }
    }
    let mut src_pixels: Vec<u8> = Vec::new();
    {
        let scratch = &mut gpu.blend_scratch.as_mut().expect("scratch").0;
        let copied = canvas.with_texture_canvas(scratch, |tc| {
            tc.set_draw_color(SdlColor::RGBA(0, 0, 0, 0));
            tc.clear();
            tc.set_blend_mode(BlendMode::None);
            let _ = tc.copy(src, None, None);
            if let Ok(buf) = tc.read_pixels(None, PixelFormatEnum::ABGR8888) {
                src_pixels = buf;
            }
        });
        if copied.is_err() {
            return false;
        }
    }
    if src_pixels.len() < (sw * sh * 4) as usize {
        return false;
    }
    let Ok(mut backdrop) = canvas.read_pixels(Some(dest), PixelFormatEnum::ABGR8888) else {
        return false;
    };
    let mode_l = mode.trim().to_lowercase();
    let nonseparable = matches!(
        mode_l.as_str(),
        "hue" | "saturation" | "color" | "luminosity"
    );
    let count = (sw * sh) as usize;
    for i in 0..count {
        let idx = i * 4;
        if idx + 3 >= src_pixels.len() || idx + 3 >= backdrop.len() {
            break;
        }
        // ABGR8888 byte order.
        let sb = src_pixels[idx] as f32 / 255.0;
        let sg = src_pixels[idx + 1] as f32 / 255.0;
        let sr = src_pixels[idx + 2] as f32 / 255.0;
        let sa = (src_pixels[idx + 3] as f32 / 255.0) * opacity;
        if sa <= 0.0 {
            continue;
        }
        let bb = backdrop[idx] as f32 / 255.0;
        let bg = backdrop[idx + 1] as f32 / 255.0;
        let br = backdrop[idx + 2] as f32 / 255.0;
        let ba = backdrop[idx + 3] as f32 / 255.0;
        let ao = sa + ba * (1.0 - sa);
        if ao <= 0.0 {
            continue;
        }
        let (bl_r, bl_g, bl_b) = if nonseparable {
            blend_nonseparable(&mode_l, (br, bg, bb), (sr, sg, sb))
        } else {
            (
                blend_channel(&mode_l, br, sr),
                blend_channel(&mode_l, bg, sg),
                blend_channel(&mode_l, bb, sb),
            )
        };
        // CSS compositing: αo·Co = αs·((1−αb)·Cs + αb·B) + (1−αs)·αb·Cb.
        let co = |cb: f32, cs: f32, b: f32| {
            ((1.0 - sa) * cb * ba + sa * ((1.0 - ba) * cs + ba * b)) / ao
        };
        backdrop[idx] = clamp_u8(co(bb, sb, bl_b) * 255.0);
        backdrop[idx + 1] = clamp_u8(co(bg, sg, bl_g) * 255.0);
        backdrop[idx + 2] = clamp_u8(co(br, sr, bl_r) * 255.0);
        backdrop[idx + 3] = clamp_u8(ao * 255.0);
    }
    let scratch = &mut gpu.blend_scratch.as_mut().expect("scratch").0;
    scratch.set_blend_mode(BlendMode::None);
    let _ = scratch.set_alpha_mod(255);
    if scratch.update(None, &backdrop, sw as usize * 4).is_err() {
        return false;
    }
    canvas.copy(scratch, None, dest).is_ok()
}

/// Separable CSS blend functions, per channel (0..1 floats).
fn blend_channel(mode: &str, cb: f32, cs: f32) -> f32 {
    match mode {
        "multiply" => cb * cs,
        "screen" => 1.0 - (1.0 - cb) * (1.0 - cs),
        "overlay" => {
            if cb <= 0.5 {
                2.0 * cb * cs
            } else {
                1.0 - 2.0 * (1.0 - cb) * (1.0 - cs)
            }
        }
        "darken" => cb.min(cs),
        "lighten" => cb.max(cs),
        "color-dodge" => {
            if cs >= 1.0 {
                1.0
            } else {
                (cb / (1.0 - cs)).min(1.0)
            }
        }
        "color-burn" => {
            if cs <= 0.0 {
                0.0
            } else {
                (1.0 - (1.0 - cb) / cs).max(0.0)
            }
        }
        "hard-light" => {
            if cs <= 0.5 {
                2.0 * cb * cs
            } else {
                1.0 - 2.0 * (1.0 - cb) * (1.0 - cs)
            }
        }
        "soft-light" => {
            let d = |x: f32| {
                if x <= 0.25 {
                    ((16.0 * x - 12.0) * x + 4.0) * x
                } else {
                    x.sqrt()
                }
            };
            if cs <= 0.5 {
                cb - (1.0 - 2.0 * cs) * cb * (1.0 - cb)
            } else {
                cb + (2.0 * cs - 1.0) * (d(cb) - cb)
            }
        }
        "difference" => (cb - cs).abs(),
        "exclusion" => cb + cs - 2.0 * cb * cs,
        _ => cs,
    }
}

fn blend_lum(c: (f32, f32, f32)) -> f32 {
    0.3 * c.0 + 0.59 * c.1 + 0.11 * c.2
}

fn blend_clip_color(c: (f32, f32, f32)) -> (f32, f32, f32) {
    let l = blend_lum(c);
    let mn = c.0.min(c.1).min(c.2);
    let mx = c.0.max(c.1).max(c.2);
    let fix = |v: f32| {
        let mut v = v;
        if mn < 0.0 && l > mn {
            v = l + (v - l) * l / (l - mn);
        }
        if mx > 1.0 && mx > l {
            v = l + (v - l) * (1.0 - l) / (mx - l);
        }
        v
    };
    (fix(c.0), fix(c.1), fix(c.2))
}

fn blend_set_lum(c: (f32, f32, f32), l: f32) -> (f32, f32, f32) {
    let d = l - blend_lum(c);
    blend_clip_color((c.0 + d, c.1 + d, c.2 + d))
}

fn blend_set_sat(c: (f32, f32, f32), s: f32) -> (f32, f32, f32) {
    let arr = [c.0, c.1, c.2];
    let mut idx = [0usize, 1, 2];
    idx.sort_by(|&a, &b| arr[a].partial_cmp(&arr[b]).unwrap_or(std::cmp::Ordering::Equal));
    let (mn, md, mx) = (arr[idx[0]], arr[idx[1]], arr[idx[2]]);
    let md2 = if mx > mn { (md - mn) * s / (mx - mn) } else { 0.0 };
    let mut out = [0.0f32; 3];
    out[idx[0]] = 0.0;
    out[idx[1]] = md2;
    out[idx[2]] = s;
    (out[0], out[1], out[2])
}

/// Non-separable CSS blend modes (hue / saturation / color / luminosity).
fn blend_nonseparable(
    mode: &str,
    cb: (f32, f32, f32),
    cs: (f32, f32, f32),
) -> (f32, f32, f32) {
    let sat = |c: (f32, f32, f32)| c.0.max(c.1).max(c.2) - c.0.min(c.1).min(c.2);
    match mode {
        "hue" => blend_set_lum(blend_set_sat(cs, sat(cb)), blend_lum(cb)),
        "saturation" => blend_set_lum(blend_set_sat(cb, sat(cs)), blend_lum(cb)),
        "color" => blend_set_lum(cs, blend_lum(cb)),
        "luminosity" => blend_set_lum(cb, blend_lum(cs)),
        _ => cs,
    }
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

    // Box shadow (drawn behind the box).
    if let Some(ref shadow) = style.box_shadow {
        draw_box_shadow(canvas, textures, gpu, sdl_rect, radii, shadow, opacity);
    }

    // Background and border (with rounded corners).
    paint_background_and_border(
        canvas, textures, gpu, layout_box, ctx, sdl_rect, radii, opacity,
    );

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

/// Corner radii [top-left, top-right, bottom-right, bottom-left] in pixels.
fn border_radii(
    style: &crate::css::ComputedStyle,
    font_px: f32,
    ctx: &LayoutContext,
    width: f32,
    height: f32,
) -> [f32; 4] {
    // Percentages resolve against the width (the horizontal radius
    // component; this engine stores one radius per corner).
    let w = resolve_len(style.border_radius.top.clone(), font_px, ctx, width);
    let x = resolve_len(style.border_radius.right.clone(), font_px, ctx, width);
    let y = resolve_len(style.border_radius.bottom.clone(), font_px, ctx, width);
    let z = resolve_len(style.border_radius.left.clone(), font_px, ctx, width);
    let mut r = [w.max(0.0), x.max(0.0), y.max(0.0), z.max(0.0)];
    // CSS Backgrounds 3 §5.5: when adjacent corner radii sums exceed the
    // box dimensions, scale ALL radii down by the smallest factor that
    // makes them fit (instead of clamping corners independently, which
    // distorts unequal corners: TL=90px/TR=30px on a 100px box must become
    // 75/25, not 50/30).
    let mut f = 1.0f32;
    let ratio = |sum: f32, len: f32| if sum > 0.0 { len / sum } else { 1.0 };
    f = f.min(ratio(r[0] + r[1], width)); // TL + TR vs width
    f = f.min(ratio(r[3] + r[2], width)); // BL + BR vs width
    f = f.min(ratio(r[0] + r[3], height)); // TL + BL vs height
    f = f.min(ratio(r[1] + r[2], height)); // TR + BR vs height
    if f < 1.0 {
        for v in &mut r {
            *v *= f;
        }
    }
    r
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
) {
    if rect.width() == 0 || rect.height() == 0 {
        return;
    }
    if !any_positive(radii) {
        // Square corners: a plain GPU rect fill is all it takes.
        canvas.set_draw_color(color);
        let _ = canvas.fill_rect(rect);
        return;
    }
    let key = MaskKey {
        w: rect.width().max(1),
        h: rect.height().max(1),
        r: [
            radii[0] as u32,
            radii[1] as u32,
            radii[2] as u32,
            radii[3] as u32,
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
fn make_mask_surface(w: u32, h: u32, r: [u32; 4]) -> Option<Surface<'static>> {
    let mut surface = Surface::new(w, h, PixelFormatEnum::ARGB8888).ok()?;
    let pitch = surface.pitch() as usize;
    surface.with_lock_mut(|buf| {
        let radii_f = [r[0] as f32, r[1] as f32, r[2] as f32, r[3] as f32];
        let rect = SdlRect::new(0, 0, w, h);
        for (y, x1, x2) in rounded_rect_spans(rect, radii_f) {
            if y < 0 || y as usize >= h as usize {
                continue;
            }
            for x in x1.max(0)..x2.min(w as i32).max(0) {
                let idx = y as usize * pitch + x as usize * 4;
                if idx + 3 < buf.len() {
                    buf[idx] = 255;     // B
                    buf[idx + 1] = 255; // G
                    buf[idx + 2] = 255; // R
                    buf[idx + 3] = 255; // A
                }
            }
        }
    });
    Some(surface)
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
    let uniform_solid = styles.iter().all(|s| *s == BorderStyle::Solid)
        && colors.windows(2).all(|w| w[0] == w[1]);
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

    if !radii_zero && (uniform_solid || !has_border) {
        // Rounded box: paint the border ring, then the padding box over it.
        // The ring is only painted when a border is actually visible:
        // borderless boxes (`border: 0`, the demo's gradient buttons) take
        // this path too so their backgrounds round with the box instead of
        // falling back to square per-side painting.
        if has_border {
            let border = apply_opacity(colors[0], opacity);
            fill_rounded(canvas, textures, gpu, rect, radii, border.to_sdl2_color());
        }
        if bg_color.a > 0.0 {
            fill_rounded(canvas, textures, gpu, inner, inner_radii, bg_color.to_sdl2_color());
        }
        paint_background_image(canvas, textures, gpu, layout_box, ctx, inner, inner_radii, opacity);
        return;
    }

    // Square corners, or per-side / dashed borders: background first, then
    // each edge painted independently (inset by the corner radii so the
    // edges never poke square through a rounded corner).
    if bg_color.a > 0.0 {
        fill_rounded(canvas, textures, gpu, bg_rect, bg_radii, bg_color.to_sdl2_color());
    }
    paint_background_image(canvas, textures, gpu, layout_box, ctx, inner, inner_radii, opacity);
    if has_border {
        if radii_zero {
            paint_border_sides(canvas, rect, widths, styles, colors, opacity);
        } else {
            paint_border_sides_rounded(canvas, rect, widths, styles, colors, opacity, radii);
        }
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

/// Border sides for a rounded box with non-uniform edges: straight segments
/// stop short of the corners (inset by the corner radii) and the arcs are
/// filled per-pixel in the band between the outer radius and the inner
/// radius. The old square-cornered `paint_border_sides` poked straight
/// through every rounded corner on dashed/per-side borders.
#[allow(clippy::too_many_arguments)]
fn paint_border_sides_rounded(
    canvas: &mut Canvas<Window>,
    rect: SdlRect,
    widths: [f32; 4],
    styles: [BorderStyle; 4],
    colors: [Color; 4],
    opacity: f32,
    radii: [f32; 4],
) {
    let px = |v: f32| v.round().max(0.0) as i32;
    let x = rect.x();
    let y = rect.y();
    let w = rect.width() as i32;
    let h = rect.height() as i32;
    let (top, right, bottom, left) = (px(widths[0]), px(widths[1]), px(widths[2]), px(widths[3]));
    let [tl, tr, br, bl] = radii;
    let (tl_i, tr_i, br_i, bl_i) = (
        tl.round() as i32,
        tr.round() as i32,
        br.round() as i32,
        bl.round() as i32,
    );

    // Straight segments between the corners.
    if top > 0 && w - tl_i - tr_i > 0 {
        draw_border_edge(
            canvas,
            x + tl_i,
            y,
            (w - tl_i - tr_i) as u32,
            top as u32,
            styles[0],
            colors[0],
            opacity,
            true,
        );
    }
    if bottom > 0 && w - bl_i - br_i > 0 {
        draw_border_edge(
            canvas,
            x + bl_i,
            y + h - bottom,
            (w - bl_i - br_i) as u32,
            bottom as u32,
            styles[2],
            colors[2],
            opacity,
            true,
        );
    }
    if left > 0 && h - tl_i - bl_i > 0 {
        draw_border_edge(
            canvas,
            x,
            y + tl_i,
            left as u32,
            (h - tl_i - bl_i) as u32,
            styles[3],
            colors[3],
            opacity,
            false,
        );
    }
    if right > 0 && h - tr_i - br_i > 0 {
        draw_border_edge(
            canvas,
            x + w - right,
            y + tr_i,
            right as u32,
            (h - tr_i - br_i) as u32,
            styles[1],
            colors[1],
            opacity,
            false,
        );
    }

    // Corner arcs. (origin = corner square's top-left in canvas coords,
    // centre = arc centre, bw = band width, hc/vc = horizontal/vertical
    // side colours split by the 45° miter.)
    #[allow(clippy::too_many_arguments)]
    fn corner_arc(
        canvas: &mut Canvas<Window>,
        ox: i32,
        oy: i32,
        cx: f32,
        cy: f32,
        r: f32,
        bw: f32,
        hc: Color,
        vc: Color,
        opacity: f32,
    ) {
        let ri = r.round() as i32;
        if ri <= 0 || bw <= 0.0 {
            return;
        }
        canvas.set_blend_mode(BlendMode::Blend);
        let mut last: Option<SdlColor> = None;
        for ly in 0..ri {
            for lx in 0..ri {
                let px_c = ox + lx;
                let py_c = oy + ly;
                let dx = px_c as f32 + 0.5 - cx;
                let dy = py_c as f32 + 0.5 - cy;
                let d = (dx * dx + dy * dy).sqrt();
                if d > r || d <= (r - bw).max(0.0) {
                    continue;
                }
                let c = if dy.abs() < dx.abs() { hc } else { vc };
                let sc = apply_opacity(c, opacity).to_sdl2_color();
                if last != Some(sc) {
                    canvas.set_draw_color(sc);
                    last = Some(sc);
                }
                let _ = canvas.fill_rect(SdlRect::new(px_c, py_c, 1, 1));
            }
        }
    }

    // Only solid corners get arcs; dashed/dotted corners stay open (the
    // straight segments already stop at the radius).
    let solid = |s: BorderStyle| s == BorderStyle::Solid;
    if tl_i > 0 && (solid(styles[0]) || solid(styles[3])) {
        let hc = if solid(styles[0]) { colors[0] } else { colors[3] };
        let vc = if solid(styles[3]) { colors[3] } else { colors[0] };
        corner_arc(
            canvas,
            x,
            y,
            x as f32 + tl,
            y as f32 + tl,
            tl,
            top.max(left) as f32,
            hc,
            vc,
            opacity,
        );
    }
    if tr_i > 0 && (solid(styles[0]) || solid(styles[1])) {
        let hc = if solid(styles[0]) { colors[0] } else { colors[1] };
        let vc = if solid(styles[1]) { colors[1] } else { colors[0] };
        corner_arc(
            canvas,
            x + w - tr_i,
            y,
            x as f32 + w as f32 - tr,
            y as f32 + tr,
            tr,
            top.max(right) as f32,
            hc,
            vc,
            opacity,
        );
    }
    if br_i > 0 && (solid(styles[2]) || solid(styles[1])) {
        let hc = if solid(styles[2]) { colors[2] } else { colors[1] };
        let vc = if solid(styles[1]) { colors[1] } else { colors[2] };
        corner_arc(
            canvas,
            x + w - br_i,
            y + h - br_i,
            x as f32 + w as f32 - br,
            y as f32 + h as f32 - br,
            br,
            bottom.max(right) as f32,
            hc,
            vc,
            opacity,
        );
    }
    if bl_i > 0 && (solid(styles[2]) || solid(styles[3])) {
        let hc = if solid(styles[2]) { colors[2] } else { colors[3] };
        let vc = if solid(styles[3]) { colors[3] } else { colors[2] };
        corner_arc(
            canvas,
            x,
            y + h - bl_i,
            x as f32 + bl,
            y as f32 + h as f32 - bl,
            bl,
            bottom.max(left) as f32,
            hc,
            vc,
            opacity,
        );
    }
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
        // size is the painting area, so one blit covers it. The corner
        // radii join the cache key (quantised to half pixels) and are
        // baked into the texture's alpha, so a rounded gradient button
        // does not paint square corners over its border/background.
        let radii_q: [i32; 4] = radii.map(|r| (r * 2.0).round() as i32);
        let gkey = (
            value.to_string(),
            area.width().max(1),
            area.height().max(1),
            radii_q,
        );
        if gpu.gradients.get(&gkey).is_none() {
            let mut img = render_gradient(value, gkey.1, gkey.2)?;
            if any_positive(radii) {
                let radii_f: [f32; 4] = radii_q.map(|q| q as f32 / 2.0);
                let rect = SdlRect::new(0, 0, gkey.1, gkey.2);
                let (iw, ih) = (gkey.1 as usize, gkey.2 as usize);
                for yy in 0..ih {
                    for xx in 0..iw {
                        let a = corner_alpha(xx as i32, yy as i32, rect, radii_f);
                        if a < 1.0 {
                            let idx = (yy * iw + xx) * 4 + 3;
                            if idx < img.rgba.len() {
                                img.rgba[idx] = (img.rgba[idx] as f32 * a) as u8;
                            }
                        }
                    }
                }
            }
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

/// One parsed `box-shadow` layer.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ShadowLayer {
    pub inset: bool,
    pub dx: f32,
    pub dy: f32,
    pub blur: f32,
    pub spread: f32,
    pub color: Color,
}

/// Split a shadow value into whitespace-separated tokens, keeping
/// parenthesised groups (`rgba(108, 140, 255, 0.32)`) whole. The old
/// `split_whitespace` parsing ate the colour's first token as the spread
/// length, so every `rgba()` shadow rendered black.
fn split_shadow_tokens(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut depth = 0i32;
    for ch in s.chars() {
        match ch {
            '(' => {
                depth += 1;
                cur.push(ch);
            }
            ')' => {
                depth -= 1;
                cur.push(ch);
            }
            c if c.is_whitespace() && depth == 0 => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn parse_shadow_length(token: &str) -> Option<f32> {
    let t = token.trim();
    if let Some(v) = t.strip_suffix("rem") {
        v.parse::<f32>().ok().map(|v| v * 16.0)
    } else if let Some(v) = t.strip_suffix("em") {
        v.parse::<f32>().ok().map(|v| v * 16.0)
    } else if let Some(v) = t.strip_suffix("px") {
        v.parse().ok()
    } else if let Some(v) = t.strip_suffix('%') {
        // Percentages are invalid in shadows; accept leniently as px.
        v.parse().ok()
    } else {
        t.parse().ok()
    }
}

/// Parse a full `box-shadow` value into layers (comma-separated at the top
/// level, so `rgba()` commas never split a layer).
pub(crate) fn parse_shadow_list(value: &str) -> Vec<ShadowLayer> {
    crate::css::parser::split_top_level(value, ',')
        .iter()
        .filter_map(|layer| {
            let tokens = split_shadow_tokens(layer);
            if tokens.is_empty() {
                return None;
            }
            let mut inset = false;
            let mut lengths: Vec<f32> = Vec::new();
            let mut color: Option<Color> = None;
            for tok in &tokens {
                if tok.eq_ignore_ascii_case("inset") {
                    inset = true;
                    continue;
                }
                if lengths.len() < 4 {
                    if let Some(v) = parse_shadow_length(tok) {
                        lengths.push(v);
                        continue;
                    }
                }
                if color.is_none() {
                    if let Some(c) = Color::parse(tok) {
                        color = Some(c);
                    }
                }
            }
            Some(ShadowLayer {
                inset,
                dx: lengths.get(0).copied().unwrap_or(0.0),
                dy: lengths.get(1).copied().unwrap_or(0.0),
                blur: lengths.get(2).copied().unwrap_or(0.0).max(0.0),
                spread: lengths.get(3).copied().unwrap_or(0.0),
                // CSS defaults the shadow colour to currentColor; black is
                // the closest context-free value (fully-specified shadows,
                // the norm, always carry their colour).
                color: color.unwrap_or(Color::rgba(0, 0, 0, 1.0)),
            })
        })
        .collect()
}

/// One baked `box-shadow`: layered rounded rects composited on the CPU the
/// first time this exact shadow is seen, then a single GPU blit forever
/// after. `inset` shadows are drawn as rings inside the box.
#[allow(clippy::too_many_arguments)]
fn draw_box_shadow(
    canvas: &mut Canvas<Window>,
    textures: &TextureCreator<WindowContext>,
    gpu: &mut GpuCache,
    rect: SdlRect,
    radii: [f32; 4],
    shadow: &str,
    opacity: f32,
) {
    // CSS paints the FIRST shadow layer on top: iterate in reverse so
    // later layers land underneath earlier ones.
    for layer in parse_shadow_list(shadow).iter().rev() {
        let mut spread = layer.spread;
        // Authors often write `inset 0 0 2px` meaning a crisp 2px ring;
        // per spec the third length is the blur, but the established demo
        // look treats it as the ring width when offsets/spread are zero.
        if layer.inset && layer.blur > 0.0 && layer.dx == 0.0 && layer.dy == 0.0 && spread == 0.0 {
            spread = layer.blur;
        }
        let color = layer.color;
        let key = ShadowKey {
            w: rect.width().max(1),
            h: rect.height().max(1),
            r: [
                radii[0] as u32,
                radii[1] as u32,
                radii[2] as u32,
                radii[3] as u32,
            ],
            dx: layer.dx as i32,
            dy: layer.dy as i32,
            blur: layer.blur as i32,
            spread: spread as i32,
            rgba: [color.r, color.g, color.b, (color.a * 255.0) as u8],
            inset: layer.inset,
        };
        if gpu.shadows.get(&key).is_none() {
            let (surface, margin) = match bake_shadow_surface(&key) {
                Some(v) => v,
                None => continue,
            };
            if let Ok(tex) = textures.create_texture_from_surface(&surface) {
                gpu.shadows.insert(key.clone(), OwnedTexture::from_texture(tex));
                gpu.shadow_margins.insert(key.clone(), margin);
            } else {
                continue;
            }
        }
        let margin = match gpu.shadow_margins.get(&key) {
            Some(m) => *m,
            None => continue,
        };
        let Some(entry) = gpu.shadows.get_mut(&key) else {
            continue;
        };
        let texture = &mut entry.0;
        texture.set_blend_mode(BlendMode::Blend);
        let _ = texture.set_alpha_mod((opacity.clamp(0.0, 1.0) * 255.0) as u8);
        let dest = if layer.inset {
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
}

/// Bake one shadow's layered coverage into a surface. Returns the surface
/// plus the padding margin used around the box.
fn bake_shadow_surface(key: &ShadowKey) -> Option<(Surface<'static>, i32)> {
    let (r, g, b, a) = (
        key.rgba[0],
        key.rgba[1],
        key.rgba[2],
        key.rgba[3] as f32 / 255.0,
    );
    let blur = key.blur.max(0) as f32;
    let spread = key.spread.max(0) as f32;
    let steps = ((blur.max(spread) / 2.0).ceil() as i32).clamp(1, 20) as f32;
    let margin = (blur.max(0.0) + spread.max(0.0) + key.dx.abs() as f32 + key.dy.abs() as f32
        + 4.0) as i32;
    let w = key.w as usize + 2 * margin as usize;
    let h = key.h as usize + 2 * margin as usize;
    let mut cov = vec![0f32; w * h];
    let radii = [
        key.r[0] as f32,
        key.r[1] as f32,
        key.r[2] as f32,
        key.r[3] as f32,
    ];
    // Peak coverage at the box edge sums to the shadow's own alpha (like a
    // browser's gaussian); the old 0.65 factor washed every glow out.
    let layer_alpha = a / steps;
    if key.inset {
        // Inset: layered rings between the box edge and an inner edge.
        for i in (0..steps as i32).rev() {
            let t = spread + blur * (i as f32 / steps);
            let t = if t <= 0.0 { 1.5 } else { t };
            let outer = SdlRect::new(
                margin,
                margin,
                key.w.max(1),
                key.h.max(1),
            );
            let inner = SdlRect::new(
                margin + t as i32,
                margin + t as i32,
                key.w.saturating_sub(2 * t as u32).max(1),
                key.h.saturating_sub(2 * t as u32).max(1),
            );
            add_rounded_over(&mut cov, w, outer, radii, layer_alpha);
            subtract_rounded(&mut cov, w, inner, [
                (radii[0] - t).max(0.0),
                (radii[1] - t).max(0.0),
                (radii[2] - t).max(0.0),
                (radii[3] - t).max(0.0),
            ]);
        }
    } else {
        // Outset: layered, gradually smaller rounded rects.
        for i in (0..steps as i32).rev() {
            let expand = spread + blur * (i as f32 / steps);
            let sr = SdlRect::new(
                margin + key.dx - expand as i32,
                margin + key.dy - expand as i32,
                (key.w as f32 + expand * 2.0).max(1.0) as u32,
                (key.h as f32 + expand * 2.0).max(1.0) as u32,
            );
            add_rounded_over(
                &mut cov,
                w,
                sr,
                radii.map(|v| v + expand.max(0.0)),
                layer_alpha,
            );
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
    let _ = a;
    Some((surface, margin))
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
    // Opacity rides on the texture's alpha modulation instead of being baked
    // into the rasterised pixels, so a fading element keeps hitting the same
    // cached texture instead of creating a new one every frame.
    let ink_color = style.color;
    let sdl_color = apply_opacity(style.color, opacity).to_sdl2_color();
    let alpha_mod = (opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
    // Leading compensation. Anonymous line boxes sit with their em box
    // (declared line-height incl. half-leading) at the box top, so centring
    // the ink in the box height reproduces the layout baseline for ANY
    // declared line-height — including the `line-height: 84px` centring
    // trick, which the old `<= 3em` cap excluded (labels hugged the top).
    // Block-owned text leads with the declared line-height instead of the
    // whole content height.
    let half_leading = if lines.len() == 1 && preserve_spaces {
        ((box_height - ink_height) / 2.0).max(0.0)
    } else {
        ((line_height - ink_height) / 2.0).max(0.0)
    };
    for (i, line) in lines.iter().enumerate() {
        if line.is_empty() {
            continue;
        }
        let line_y = y + half_leading + i as f32 * line_height;
        let key = if blur > 0.0 {
            TextKey::with_blur(
                line, style, font_size_px, ink_color, letter_spacing, word_spacing, blur,
            )
        } else {
            TextKey::new(
                line, style, font_size_px, ink_color, letter_spacing, word_spacing,
            )
        };
        // Rasterise + upload only on a miss; repeat frames are a single blit.
        if text_cache.get(&key).is_none() {
            if let Some(face) = fonts.get_list(&style.font_family, style.font_weight, &style.font_style) {
                if let Some(mut surface) = font::render_text_surface(
                    face, line, font_size_px, ink_color, letter_spacing, word_spacing,
                ) {
                    if blur > 0.5 {
                        blur_surface(&mut surface, blur);
                    }
                    text_cache.insert(textures, key.clone(), &surface);
                }
            }
        }
        if let Some(texture) = text_cache.get(&key) {
            let query = texture.query();
            texture.set_blend_mode(BlendMode::Blend);
            let _ = texture.set_alpha_mod(alpha_mod);
            let dest = SdlRect::new(x as i32, line_y as i32, query.width, query.height);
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
    // Paren-aware tokens: `rgba(255, 0, 128, 0.6)` must stay one token or
    // the colour never parses and the glow falls back to translucent black.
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

/// Blur a text surface's alpha in place (an approximate Gaussian via two
/// box-blur passes). Runs once per rasterised shadow layer, not per frame.
fn blur_surface(surface: &mut Surface<'_>, blur: f32) {
    let w = surface.width() as usize;
    let h = surface.height() as usize;
    if w == 0 || h == 0 {
        return;
    }
    let radius = (blur / 2.0).round().clamp(1.0, 24.0) as i32;
    surface.with_lock_mut(|buf| {
        box_blur_rgba(buf, w, h, radius);
        box_blur_rgba(buf, w, h, radius);
    });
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

/// Create an SDL2 window and canvas (with render targets enabled for
/// transform/opacity compositing).
pub fn create_window(
    sdl_context: &sdl2::Sdl,
    title: &str,
    width: u32,
    height: u32,
) -> Result<Canvas<Window>, String> {
    let video = sdl_context.video()?;
    let make_window = || -> Result<Window, String> {
        video
            .window(title, width, height)
            .position_centered()
            .resizable()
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
            "blur" => box_blur_rgba(buffer, width, height, amount.max(0.0) as i32),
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
            let _ = round;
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
fn apply_clip_path_mask(
    buffer: &mut [u8],
    width: usize,
    height: usize,
    clip_path: &str,
    margin: f32,
) {
    if clip_path.trim().is_empty() {
        return;
    }
    // Buffer coordinates are offset by the offscreen margin; the clip shape
    // is defined against the border box at (margin, margin).
    let (w, h) = (
        (width as f32 - 2.0 * margin).max(0.0),
        (height as f32 - 2.0 * margin).max(0.0),
    );
    let shape = parse_clip_shape(clip_path, w, h);
    if matches!(shape, ClipShape::None) {
        return;
    }
    for y in 0..height {
        for x in 0..width {
            let lx = x as f32 + 0.5 - margin;
            let ly = y as f32 + 0.5 - margin;
            let inside = lx >= 0.0
                && ly >= 0.0
                && lx < w
                && ly < h
                && shape_contains(&shape, lx, ly, w, h);
            if !inside {
                let idx = (y * width + x) * 4;
                buffer[idx + 3] = 0;
            }
        }
    }
}

/// Multiply the alpha channel by a `mask-image` (raster mask only).
#[allow(clippy::too_many_arguments)]
fn apply_mask_image(
    buffer: &mut [u8],
    width: usize,
    height: usize,
    mask: &str,
    layout_box: &LayoutBox,
    ctx: &LayoutContext,
    margin: i32,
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
    let inner_w = (width as i32 - 2 * margin).max(0) as usize;
    let inner_h = (height as i32 - 2 * margin).max(0) as usize;
    if inner_w == 0 || inner_h == 0 {
        return;
    }
    let sx = mw / inner_w as f32;
    let sy = mh / inner_h as f32;
    let (mx0, my0) = (margin.max(0) as usize, margin.max(0) as usize);
    for y in 0..height {
        for x in 0..width {
            let mut mask_alpha = 0.0f32;
            if x >= mx0 && y >= my0 && x < mx0 + inner_w && y < my0 + inner_h {
                let mx = (((x - mx0) as f32 * sx) as usize)
                    .min(image.width.saturating_sub(1) as usize);
                let my = (((y - my0) as f32 * sy) as usize)
                    .min(image.height.saturating_sub(1) as usize);
                mask_alpha = image.rgba[my * image_stride + mx * 4 + 3] as f32 / 255.0;
            }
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
    let backdrop = buffer.clone();
    apply_filter_buffer(
        &mut buffer,
        rect.width() as usize,
        rect.height() as usize,
        &layout_box.style.backdrop_filter,
    );
    // Mask the frosted result to the rounded border box. The texture is
    // opaque (readback alpha 255), so corner pixels outside the shape must
    // become the unfiltered backdrop again; blend filtered-over-original by
    // the corner coverage `a`.
    let radii = border_radii(
        &layout_box.style,
        layout_box.font_px(ctx),
        ctx,
        rect.width() as f32,
        rect.height() as f32,
    );
    if any_positive(radii) {
        let (w, h) = (rect.width() as usize, rect.height() as usize);
        for y in 0..h {
            for x in 0..w {
                let a = corner_alpha(x as i32, y as i32, rect, radii);
                if a < 1.0 {
                    let idx = (y * w + x) * 4;
                    if idx + 3 < buffer.len() && idx + 3 < backdrop.len() {
                        for c in 0..4 {
                            let orig = backdrop[idx + c] as f32;
                            let filt = buffer[idx + c] as f32;
                            buffer[idx + c] = clamp_u8(orig + a * (filt - orig));
                        }
                    }
                }
            }
        }
    }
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
layout::multicol_columns(style, content, ctx, font_px) else {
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
