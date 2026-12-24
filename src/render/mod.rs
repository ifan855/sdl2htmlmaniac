// SDL2 renderer — draws the layout tree to an SDL2 window.
// Includes text rendering via system fonts (fontdue).

pub mod font;

use sdl2::pixels::Color as SdlColor;
use sdl2::rect::Rect as SdlRect;
use sdl2::render::Canvas;
use sdl2::video::Window;

use crate::css::{Color, Display, Length, Visibility};
use crate::layout::{LayoutBox, LayoutContext};
use crate::html;
use font::FontManager;

/// The renderer draws a LayoutBox tree onto an SDL2 canvas.
///
/// Create one renderer and reuse it across frames: the font manager (and its
/// glyph caches) lives inside, and recreating it per frame used to reload
/// every font from disk ~60 times per second.
pub struct Renderer<'a> {
    canvas: &'a mut Canvas<Window>,
    font_manager: FontManager,
}

impl<'a> Renderer<'a> {
    pub fn new(canvas: &'a mut Canvas<Window>) -> Self {
        Self {
            canvas,
            font_manager: FontManager::new(),
        }
    }

    /// Render the entire layout tree.
    pub fn render(&mut self, root: &LayoutBox, ctx: &LayoutContext) {
        self.canvas.set_draw_color(SdlColor::RGB(30, 30, 30));
        self.canvas.clear();
        self.render_box(root, ctx);
        self.canvas.present();
    }

    /// Render a single box and its children.
    fn render_box(&mut self, layout_box: &LayoutBox, ctx: &LayoutContext) {
        let style = &layout_box.style;

        if style.display == Display::None || style.visibility == Visibility::Hidden {
            return;
        }

        let rect = layout_box.rect;
        let sdl_rect = SdlRect::new(
            rect.origin.x as i32,
            rect.origin.y as i32,
            rect.width().max(0.0) as u32,
            rect.height().max(0.0) as u32,
        );

        let opacity = style.opacity.clamp(0.0, 1.0);

        // Draw background color
        if style.background_color.a > 0.0 {
            let c = apply_opacity(style.background_color, opacity);
            self.canvas.set_draw_color(c.to_sdl2_color());
            let _ = self.canvas.fill_rect(sdl_rect);
        }

        // Draw borders — any side with a positive width, not just the top.
        let font_px = layout_box.font_px(ctx);
        let top_w = resolve_border(style.border_width.top, font_px, ctx, rect.width());
        let right_w = resolve_border(style.border_width.right, font_px, ctx, rect.width());
        let bottom_w = resolve_border(style.border_width.bottom, font_px, ctx, rect.width());
        let left_w = resolve_border(style.border_width.left, font_px, ctx, rect.width());
        if (top_w > 0.0 || right_w > 0.0 || bottom_w > 0.0 || left_w > 0.0)
            && style.border_style != "none"
        {
            let c = apply_opacity(style.border_color, opacity);
            self.canvas.set_draw_color(c.to_sdl2_color());
            draw_border(self.canvas, sdl_rect, top_w, right_w, bottom_w, left_w);
        }

        // Render text content
        self.render_text_content(layout_box, ctx, opacity);

        // Render children, clipping to the box when overflow is hidden.
        let clip = style.overflow == crate::css::Overflow::Hidden
            || style.overflow == crate::css::Overflow::Scroll
            || style.overflow == crate::css::Overflow::Auto;
        if clip && !layout_box.children.is_empty() {
            let previous = self.canvas.clip_rect();
            self.canvas.set_clip_rect(sdl_rect);
            for child in &layout_box.children {
                self.render_box(child, ctx);
            }
            self.canvas.set_clip_rect(previous);
        } else {
            for child in &layout_box.children {
                self.render_box(child, ctx);
            }
        }
    }

    /// Render the direct text of an element, word-wrapped at the content width.
    fn render_text_content(&mut self, layout_box: &LayoutBox, ctx: &LayoutContext, opacity: f32) {
        let element = &layout_box.element;
        let text = html::direct_text(element);
        if text.trim().is_empty() {
            return;
        }

        let style = &layout_box.style;
        let content_rect = layout_box.content_rect(ctx);

        let font_size_px = layout_box.font_px(ctx);
        if font_size_px <= 0.0 {
            return;
        }

        let letter_spacing = style
            .letter_spacing
            .to_px(font_size_px, ctx.root_font_size, ctx.viewport_width, ctx.viewport_height, 0.0);
        let word_spacing = style
            .word_spacing
            .to_px(font_size_px, ctx.root_font_size, ctx.viewport_width, ctx.viewport_height, 0.0);

        // Wrap exactly like the layout estimator does.
        let opts = font::TextOptions {
            family: &style.font_family,
            weight: style.font_weight,
            style: &style.font_style,
            size: font_size_px,
            max_width: content_rect.width(),
            letter_spacing,
            word_spacing,
            text_transform: &style.text_transform,
            white_space: &style.white_space,
        };
        let lines = font::wrap_text(&text, &opts);
        if lines.is_empty() {
            return;
        }

        let line_height = match style.line_height {
            Length::Px(v) if v > 0.0 => v,
            Length::Em(v) if v > 0.0 => v * font_size_px,
            Length::Percent(v) if v > 0.0 => v * font_size_px / 100.0,
            _ => font_size_px * 1.2,
        };

        let font_family = style.font_family.clone();
        let font_weight = style.font_weight;
        let font_style = style.font_style.clone();

        let Some(font_face) = self
            .font_manager
            .get(&font_family, font_weight, &font_style)
        else {
            return;
        };

        let color = apply_opacity(style.color, opacity);

        // Created once per element: reusing it avoids re-initializing a
        // texture factory for every wrapped line.
        let texture_creator = self.canvas.texture_creator();
        let mut y = content_rect.origin.y;
        for line in &lines {
            if !line.is_empty() {
                if let Some(surface) = font::render_text_surface(
                    font_face,
                    line,
                    font_size_px,
                    color,
                    letter_spacing,
                    word_spacing,
                ) {
                    let dest = SdlRect::new(
                        content_rect.origin.x as i32,
                        y as i32,
                        surface.width(),
                        surface.height(),
                    );
                    if let Ok(texture) = texture_creator.create_texture_from_surface(&surface) {
                        let _ = self.canvas.copy(&texture, None, dest);
                    }
                }
            }
            y += line_height;
        }
    }
}

fn resolve_border(length: Length, font_px: f32, ctx: &LayoutContext, width: f32) -> f32 {
    length.to_px(
        font_px,
        ctx.root_font_size,
        ctx.viewport_width,
        ctx.viewport_height,
        width,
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

fn draw_border(
    canvas: &mut Canvas<Window>,
    rect: SdlRect,
    top_w: f32,
    right_w: f32,
    bottom_w: f32,
    left_w: f32,
) {
    let top = top_w as i32;
    let right = right_w as i32;
    let bottom = bottom_w as i32;
    let left = left_w as i32;

    if top > 0 {
        let _ = canvas.fill_rect(SdlRect::new(rect.x(), rect.y(), rect.width(), top as u32));
    }
    if bottom > 0 {
        let _ = canvas.fill_rect(SdlRect::new(
            rect.x(),
            rect.y() + rect.height() as i32 - bottom,
            rect.width(),
            bottom as u32,
        ));
    }
    if left > 0 {
        let _ = canvas.fill_rect(SdlRect::new(rect.x(), rect.y(), left as u32, rect.height()));
    }
    if right > 0 {
        let _ = canvas.fill_rect(SdlRect::new(
            rect.x() + rect.width() as i32 - right,
            rect.y(),
            right as u32,
            rect.height(),
        ));
    }
}

/// Create an SDL2 window and canvas.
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
    let canvas = window.into_canvas().build().map_err(|e| e.to_string())?;
    Ok(canvas)
}
