// SDL2 renderer — draws the layout tree to an SDL2 window.
// Includes text rendering via system fonts (fontdue), CSS paint features
// (border-radius, backgrounds/gradients, shadows, outlines, decorations),
// replaced content (images, SVG, video), and transform/opacity compositing.

pub mod font;

use sdl2::pixels::{Color as SdlColor, PixelFormatEnum};
use sdl2::rect::Rect as SdlRect;
use sdl2::render::{BlendMode, Canvas, ClippingRect, TextureCreator};
use sdl2::surface::Surface;
use sdl2::video::{Window, WindowContext};

use crate::assets::{extract_urls, render_gradient, DecodedImage};
use crate::css::{
    BackgroundSize, Color, Display, Length, Overflow, Transform, Visibility,
};
use crate::html;
use crate::layout::replaced::current_video_frame;
use crate::layout::{LayoutBox, LayoutContext, PixelRect};
use crate::render::font::FontManager;

/// The renderer draws a LayoutBox tree onto an SDL2 canvas.
///
/// Create one renderer and reuse it across frames: the font manager (and its
/// glyph caches) lives inside, and recreating it per frame used to reload
/// every font from disk ~60 times per second.
pub struct Renderer<'a> {
    canvas: &'a mut Canvas<Window>,
    fonts: FontManager,
    texture_creator: TextureCreator<WindowContext>,
}

impl<'a> Renderer<'a> {
    pub fn new(canvas: &'a mut Canvas<Window>) -> Self {
        let texture_creator = canvas.texture_creator();
        Self {
            canvas,
            fonts: FontManager::new(),
            texture_creator,
        }
    }

    /// Render the entire layout tree.
    pub fn render(&mut self, root: &LayoutBox, ctx: &LayoutContext, scroll_y: f32) {
        let bg = root.style.background_color;
        if bg.a > 0.0 {
            self.canvas.set_draw_color(bg.to_sdl2_color());
        } else {
            self.canvas.set_draw_color(SdlColor::RGB(30, 30, 30));
        }
        self.canvas.clear();
        render_box(
            self.canvas,
            &self.texture_creator,
            &mut self.fonts,
            root,
            ctx,
            0.0,
            -scroll_y,
        );
        self.canvas.present();
    }
}

/// Paint one layout box and its children (including text runs and markers).
fn render_box(
    canvas: &mut Canvas<Window>,
    textures: &TextureCreator<WindowContext>,
    fonts: &mut FontManager,
    layout_box: &LayoutBox,
    ctx: &LayoutContext,
    ox: f32,
    oy: f32,
) {
    let style = &layout_box.style;
    if layout_box.anonymous {
        if let Some(ref text) = layout_box.text_run {
            let rect = layout_box.rect;
            let x = rect.origin.x + ox;
            let y = rect.origin.y + oy;
            draw_text_run(
                canvas, textures, fonts, text, style, rect.width(), rect.height(),
                x, y, 1.0, ctx,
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

    // Transform & subtree opacity: render into an offscreen target texture,
    // then composite it with scaling/rotation and alpha modulation.
    let has_transform = !matches!(style.transform, Transform::None);
    if has_transform || opacity < 0.999 {
        if canvas.render_target_supported() {
            let rect = layout_box.rect;
            let w = rect.width().ceil().max(1.0) as u32;
            let h = rect.height().ceil().max(1.0) as u32;
            if let Ok(mut target) = textures.create_texture_target(PixelFormatEnum::ARGB8888, w, h) {
                let local_ox = -rect.origin.x;
                let local_oy = -rect.origin.y;
                let target_result = canvas.with_texture_canvas(&mut target, |tc| {
                    tc.set_draw_color(SdlColor::RGBA(0, 0, 0, 0));
                    tc.clear();
                    render_box_flat(
                        tc, textures, fonts, layout_box, ctx, local_ox, local_oy,
                    );
                });
                if target_result.is_ok() {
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
                    target.set_blend_mode(BlendMode::Blend);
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

    render_box_flat(canvas, textures, fonts, layout_box, ctx, ox, oy);
}

/// Paint the box without additional transform/opacity compositing.
fn render_box_flat(
    canvas: &mut Canvas<Window>,
    textures: &TextureCreator<WindowContext>,
    fonts: &mut FontManager,
    layout_box: &LayoutBox,
    ctx: &LayoutContext,
    ox: f32,
    oy: f32,
) {
    let style = &layout_box.style;
    let opacity = style.opacity.clamp(0.0, 1.0);
    let rect = layout_box.rect;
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

    // Box shadow (drawn behind the box).
    if let Some(ref shadow) = style.box_shadow {
        draw_box_shadow(canvas, sdl_rect, radii, shadow, opacity);
    }

    // Background and border (with rounded corners).
    paint_background_and_border(
        canvas, textures, layout_box, ctx, sdl_rect, radii, opacity,
    );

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
            canvas, textures, fonts, marker, style, 30.0, rect.height().max(font_px * 1.2),
            marker_x, content.origin.y + oy, opacity, ctx,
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
            canvas, textures, image, dest, &style.object_fit,
            inner_radii, opacity, None,
        );
    }

    let is_video = html::tag_name(&layout_box.element).as_deref() == Some("video");
    let frame = if is_video {
        current_video_frame(
        &layout_box.element,
        rect.width().max(1.0) as u32,
        rect.height().max(1.0) as u32,
        ctx,
    )
    } else { None };
    if let Some(ref frame) = frame {
        let content = layout_box.content_rect(ctx);
        let dest = PixelRect::new(
            crate::layout::PixelPoint::new(content.origin.x + ox, content.origin.y + oy),
            crate::layout::PixelSize::new(content.width(), content.height()),
        );
        draw_fitted_image(
            canvas, textures, &frame, dest, &style.object_fit,
            inset_radii(radii, 0.0), opacity, None,
        );
    }

    // Direct text of flex/grid containers, and anonymous inline text runs.
    if layout_box.text_run.is_none() {
        let text = html::direct_text(&layout_box.element);
        if !text.trim().is_empty() && !layout_box.children.iter().any(|c| c.anonymous) {
            draw_text_run(
                canvas, textures, fonts, &text, style,
                layout_box.content_rect(ctx).width(),
                layout_box.content_rect(ctx).height(),
                layout_box.content_rect(ctx).origin.x + ox,
                layout_box.content_rect(ctx).origin.y + oy,
                opacity, ctx,
            );
        }
    }

    // Paint negative z-index children behind the remaining children.
    let mut children: Vec<&LayoutBox> = layout_box.children.iter().collect();
    children.sort_by_key(|c| c.style.z_index);

    let clip = clip_rect_for_style(style, sdl_rect, ctx, font_px, layout_box);
    let previous_clip = canvas.clip_rect();
    if let Some(clip) = clip {
        canvas.set_clip_rect(clip);
    }
    for child in &children {
        if child.style.z_index < 0 {
            render_box(canvas, textures, fonts, child, ctx, ox, oy);
        }
    }
    for child in &children {
        if child.style.z_index >= 0 {
            render_box(canvas, textures, fonts, child, ctx, ox, oy);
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
    rect: SdlRect,
    radii: [f32; 4],
    color: SdlColor,
) {
    canvas.set_draw_color(color);
    for (y, x1, x2) in rounded_rect_spans(rect, radii) {
        let _ = canvas.fill_rect(SdlRect::new(x1, y, (x2 - x1).max(0) as u32, 1));
    }
}

/// Paint the background color, background image/gradient, and border.
fn paint_background_and_border(
    canvas: &mut Canvas<Window>,
    textures: &TextureCreator<WindowContext>,
    layout_box: &LayoutBox,
    ctx: &LayoutContext,
    rect: SdlRect,
    radii: [f32; 4],
    opacity: f32,
) {
    let style = &layout_box.style;
    let font_px = layout_box.font_px(ctx);
    let bw = layout_box.rect.width();
    let top_w = resolve_len(style.border_width.top.clone(), font_px, ctx, bw);
    let right_w = resolve_len(style.border_width.right.clone(), font_px, ctx, bw);
    let bottom_w = resolve_len(style.border_width.bottom.clone(), font_px, ctx, bw);
    let left_w = resolve_len(style.border_width.left.clone(), font_px, ctx, bw);
    let has_border = (top_w > 0.0 || right_w > 0.0 || bottom_w > 0.0 || left_w > 0.0)
        && style.border_style != "none";
    let has_bg = style.background_color.a > 0.0 || style.background_image.is_some() || layout_box.background_image.is_some();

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
    if has_border {
        let border = apply_opacity(style.border_color, opacity);
        fill_rounded(canvas, rect, radii, border.to_sdl2_color());
        if has_bg {
            let inner_rect = if any_positive(inner_radii) { inner } else { rect };
            if bg_color.a > 0.0 {
                fill_rounded(canvas, inner_rect, inner_radii, bg_color.to_sdl2_color());
            }
        }
    } else if has_bg && bg_color.a > 0.0 {
        fill_rounded(canvas, rect, radii, bg_color.to_sdl2_color());
    }

    // Background image / gradient inside the padding box (or border box).
    if let Some(image) = paint_background_image(canvas, textures, layout_box, ctx, inner, inner_radii, opacity) {
        let _ = image;
    }
}

fn any_positive(r: [f32; 4]) -> bool {
    r.iter().any(|v| *v > 0.0)
}

/// Draw CSS `background-image` (url or gradient) with size/position/repeat.
fn paint_background_image(
    canvas: &mut Canvas<Window>,
    textures: &TextureCreator<WindowContext>,
    layout_box: &LayoutBox,
    ctx: &LayoutContext,
    area: SdlRect,
    radii: [f32; 4],
    opacity: f32,
) -> Option<()> {
    let style = &layout_box.style;
    let value = style.background_image.as_deref()?;
    let box_size = PixelRect::new(
        crate::layout::PixelPoint::new(area.x() as f32, area.y() as f32),
        crate::layout::PixelSize::new(area.width() as f32, area.height() as f32),
    );
    let base: std::rc::Rc<DecodedImage> = if value.contains("gradient(") {
        render_gradient(value, area.width().max(1), area.height().max(1))?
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
    let mut scaled: std::rc::Rc<DecodedImage> = base;
    if (tile_w - area.width() as f32).abs() > 1.0
        || (tile_h - area.height() as f32).abs() > 1.0
        || (tile_w as u32 != scaled.width || tile_h as u32 != scaled.height)
    {
        scaled = std::rc::Rc::new(scale_image(&scaled, tile_w.max(1.0) as u32, tile_h.max(1.0) as u32));
    }

    let (pos_x, pos_y) = background_position(style, area.width() as f32, area.height() as f32, tile_w, tile_h);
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
    let _ = box_size;
    for y in ys {
        for x in &xs {
            let dst = PixelRect::new(
                crate::layout::PixelPoint::new(*x as f32, y as f32),
                crate::layout::PixelSize::new(tile_w, tile_h),
            );
            draw_fitted_image(canvas, textures, &scaled, dst, "fill", radii, opacity, Some(area));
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

/// Approximate `box-shadow` with layered, slightly expanded rounded rects.
fn draw_box_shadow(
    canvas: &mut Canvas<Window>,
    rect: SdlRect,
    radii: [f32; 4],
    shadow: &str,
    opacity: f32,
) {
    let mut parts = shadow.split_whitespace();
    let num = |s: Option<&str>| s.and_then(|v| v.trim_end_matches("px").parse::<f32>().ok());
    let off_x = num(parts.next()).unwrap_or(0.0);
    let off_y = num(parts.next()).unwrap_or(0.0);
    let blur = num(parts.next()).unwrap_or(0.0).max(0.0);
    let spread = num(parts.next()).unwrap_or(0.0);
    let color = parts
        .fold(String::new(), |mut acc, s| { acc.push_str(s); acc });
    let color = Color::parse(&color).unwrap_or(Color::rgba(0, 0, 0, 0.5));
    let steps = ((blur / 3.0).ceil() as i32).clamp(1, 12);
    for i in (0..steps).rev() {
        let expand = spread + blur * (i as f32 / steps as f32);
        let sr = SdlRect::new(
            rect.x() + (off_x - expand) as i32,
            rect.y() + (off_y - expand) as i32,
            (rect.width() as f32 + expand * 2.0).max(1.0) as u32,
            (rect.height() as f32 + expand * 2.0).max(1.0) as u32,
        );
        let a = color.a * opacity * (0.65 / steps as f32);
        let c = Color::rgba(color.r, color.g, color.b, a.clamp(0.0, 1.0));
        fill_rounded(canvas, sr, radii.map(|r| r + expand.max(0.0)), c.to_sdl2_color());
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

/// Draw an RGBA bitmap into `dest` honoring `object-fit`, rounded corners and opacity.
fn draw_fitted_image(
    canvas: &mut Canvas<Window>,
    textures: &TextureCreator<WindowContext>,
    image: &DecodedImage,
    dest: PixelRect,
    object_fit: &str,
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
        ((iw - cw) / 2.0, (ih - ch) / 2.0, cw, ch)
    } else {
        (0.0, 0.0, image.width as f32, image.height as f32)
    };

    let mut surface = match Surface::new(dw, dh, PixelFormatEnum::ARGB8888) {
        Ok(s) => s,
        Err(_) => return,
    };
    let pitch = surface.pitch() as usize;
    let alpha_mod = (opacity * 255.0).clamp(0.0, 255.0) as u32;
    let _ = surface.with_lock_mut(|buf| {
        for y in 0..dh {
            let sy = src_y0 + (y as f32 + 0.5) / dh as f32 * src_h;
            let sy = sy.clamp(0.0, image.height as f32 - 1.0) as usize;
            let row = dest_rect.y() + y as i32;
            for x in 0..dw {
                let sx = src_x0 + (x as f32 + 0.5) / dw as f32 * src_w;
                let sx = sx.clamp(0.0, image.width as f32 - 1.0) as usize;
                let mut a = image.rgba[(sy * image.width as usize + sx) * 4 + 3] as u32;
                a = (a * alpha_mod) / 255;
                if has_round {
                    let abs_x = dest_rect.x() + x as i32;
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

    let prev_clip = canvas.clip_rect();
    let clip = intersect_clip(prev_clip, mask_rect);
    canvas.set_clip_rect(clip);
    if let Ok(texture) = textures.create_texture_from_surface(&surface) {
        let mut texture = texture;
        texture.set_blend_mode(BlendMode::Blend);
        let _ = canvas.copy(&texture, None, dest_rect);
    }
    canvas.set_clip_rect(prev_clip);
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

/// Nearest-neighbor image scaling (used for `background-size`).
fn scale_image(image: &DecodedImage, w: u32, h: u32) -> DecodedImage {
    let mut rgba = vec![0u8; w as usize * h as usize * 4];
    for y in 0..h {
        let sy = ((y as f32 + 0.5) / h as f32 * image.height as f32) as usize;
        let sy = sy.min(image.height as usize - 1);
        for x in 0..w {
            let sx = ((x as f32 + 0.5) / w as f32 * image.width as f32) as usize;
            let sx = sx.min(image.width as usize - 1);
            let si = (sy * image.width as usize + sx) * 4;
            let di = (y as usize * w as usize + x as usize) * 4;
            rgba[di..di + 4].copy_from_slice(&image.rgba[si..si + 4]);
        }
    }
    DecodedImage { width: w, height: h, rgba }
}

/// Render a line of text with font styling and text-decoration.
fn draw_text_run(
    canvas: &mut Canvas<Window>,
    textures: &TextureCreator<WindowContext>,
    fonts: &mut FontManager,
    text: &str,
    style: &crate::css::ComputedStyle,
    max_width: f32,
    box_height: f32,
    x: f32,
    y: f32,
    opacity: f32,
    ctx: &LayoutContext,
) {
    if text.is_empty() || opacity <= 0.0 {
        return;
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
    let lines = font::wrap_text(text, &opts);
    let line_height = match &style.line_height {
        Length::Px(v) if *v > 0.0 => *v,
        Length::Em(v) if *v > 0.0 => *v * font_size_px,
        Length::Percent(v) if *v > 0.0 => *v * font_size_px / 100.0,
        _ => font_size_px * 1.2,
    };
    let Some(font_face) = fonts.get(&style.font_family, style.font_weight, &style.font_style) else {
        return;
    };
    let color = apply_opacity(style.color, opacity);
    let sdl_color = color.to_sdl2_color();
    for (i, line) in lines.iter().enumerate() {
        if line.is_empty() {
            continue;
        }
        let line_y = y + i as f32 * line_height;
        if let Some(surface) = font::render_text_surface(
            font_face, line, font_size_px, color, letter_spacing, word_spacing,
        ) {
            let dest = SdlRect::new(x as i32, line_y as i32, surface.width(), surface.height());
            if let Ok(mut texture) = textures.create_texture_from_surface(&surface) {
                texture.set_blend_mode(BlendMode::Blend);
                let _ = canvas.copy(&texture, None, dest);
            }
        }
        let w = font::measure_line(line, &opts);
        draw_text_decoration(
            canvas, &style.text_decoration, x, line_y, w, font_size_px,
            box_height, sdl_color,
        );
    }
}

fn draw_text_decoration(
    canvas: &mut Canvas<Window>,
    decoration: &str,
    x: f32,
    y: f32,
    width: f32,
    font_size_px: f32,
    box_height: f32,
    color: SdlColor,
) {
    let deco = decoration.to_lowercase();
    if deco == "none" || width <= 0.0 {
        return;
    }
    canvas.set_draw_color(color);
    if deco.contains("underline") {
        let ly = y + font_size_px * 1.1;
        let _ = canvas.fill_rect(SdlRect::new(x as i32, ly as i32, width.ceil() as u32, 1));
    }
    if deco.contains("line-through") {
        let ly = y + font_size_px * 0.62;
        let _ = canvas.fill_rect(SdlRect::new(x as i32, ly as i32, width.ceil() as u32, 1));
    }
    if deco.contains("overline") {
        let _ = canvas.fill_rect(SdlRect::new(x as i32, y as i32, width.ceil() as u32, 1));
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
    let window = video
        .window(title, width, height)
        .position_centered()
        .resizable()
        .build()
        .map_err(|e| e.to_string())?;
    let canvas = window
        .into_canvas()
        .target_texture()
        .build()
        .map_err(|e| e.to_string())?;
    Ok(canvas)
}
