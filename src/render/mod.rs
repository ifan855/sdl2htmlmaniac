// SDL2 renderer — draws the layout tree to an SDL2 window.
// Includes text rendering via system fonts (fontdue).

pub mod font;

use sdl2::pixels::Color as SdlColor;
use sdl2::rect::Rect as SdlRect;
use sdl2::render::Canvas;
use sdl2::surface::Surface;
use sdl2::video::Window;

use crate::css::{Color, Display, Visibility};
use crate::layout::{LayoutBox, LayoutContext};
use crate::html;
use font::{FontFace, FontManager};

/// The renderer draws a LayoutBox tree onto an SDL2 canvas.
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

        // Draw borders
        let font_px = style.font_size.to_px(
            ctx.root_font_size,
            ctx.viewport_width,
            ctx.viewport_height,
            rect.width(),
        );
        if style.border_width.top.to_px(font_px, ctx.viewport_width, ctx.viewport_height, rect.width()) > 0.0
            && style.border_style != "none"
        {
            let c = apply_opacity(style.border_color, opacity);
            self.canvas.set_draw_color(c.to_sdl2_color());
            draw_border(self.canvas, sdl_rect, &style.border_width, font_px, ctx);
        }

        // Render text content
        self.render_text_content(layout_box, ctx, opacity);

        // Render children
        for child in &layout_box.children {
            self.render_box(child, ctx);
        }
    }

    /// Render text nodes that are direct children of this element.
    fn render_text_content(&mut self, layout_box: &LayoutBox, ctx: &LayoutContext, opacity: f32) {
        let element = &layout_box.element;
        let children = html::children(element);

        let mut text_parts: Vec<String> = Vec::new();
        for child in &children {
            if let Some(text) = html::get_text(child) {
                let trimmed = text.trim();
                if !trimmed.is_empty() {
                    text_parts.push(trimmed.to_string());
                }
            }
        }

        if text_parts.is_empty() {
            return;
        }

        let text = text_parts.join(" ");
        let style = &layout_box.style;
        let content_rect = layout_box.content_rect(ctx);

        let font_size_px = style
            .font_size
            .to_px(ctx.root_font_size, ctx.viewport_width, ctx.viewport_height, content_rect.width());

        if font_size_px <= 0.0 {
            return;
        }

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

        // Render text to a surface and blit it
        if let Some(surface) = render_text_surface(font_face, &text, font_size_px, color) {
            let dest = SdlRect::new(
                content_rect.origin.x as i32,
                content_rect.origin.y as i32,
                surface.width(),
                surface.height(),
            );
            let texture_creator = self.canvas.texture_creator();
            let texture_result = texture_creator.create_texture_from_surface(&surface);
            match texture_result {
                Ok(texture) => {
                    let _ = self.canvas.copy(&texture, None, dest);
                }
                Err(_) => {}
            }
        }
    }
}

/// Render text to an SDL2 ARGB surface using fontdue glyph bitmaps.
fn render_text_surface<'a>(
    font: &mut FontFace,
    text: &str,
    px_size: f32,
    color: Color,
) -> Option<Surface<'a>> {
    let text_width = font.measure(text, px_size);
    let width = (text_width.ceil() as u32).max(1);
    let height = ((px_size * 1.5).ceil() as u32).max(1);

    let mut surface = Surface::new(width, height, sdl2::pixels::PixelFormatEnum::ARGB8888).ok()?;

    // Fill with transparent black
    surface.fill_rect(None, SdlColor::RGBA(0, 0, 0, 0));

    let r = color.r;
    let g = color.g;
    let b = color.b;
    let base_a = (color.a * 255.0) as u8;

    let mut pen_x = 0.0f32;
    let baseline = px_size * 1.1;
    let pitch = surface.pitch() as usize;

    // Lock the surface for direct pixel access
    surface.with_lock_mut(|buffer| {
        for ch in text.chars() {
            if ch == ' ' {
                pen_x += px_size * 0.3;
                continue;
            }

            let (bitmap, metrics) = font.get_glyph(ch, px_size);

            let glyph_x = (pen_x + metrics.xmin as f32) as i32;
            let glyph_y = (baseline - metrics.height as f32 - metrics.ymin as f32) as i32;

            for (gy, row) in bitmap.chunks(metrics.width.max(1)).enumerate() {
                for (gx, &alpha) in row.iter().enumerate() {
                    if alpha == 0 {
                        continue;
                    }
                    let px_x = glyph_x + gx as i32;
                    let px_y = glyph_y + gy as i32;
                    if px_x >= 0 && px_x < width as i32 && px_y >= 0 && px_y < height as i32 {
                        let offset = (px_y as usize) * pitch + (px_x as usize) * 4;
                        if offset + 3 < buffer.len() {
                            let a = ((alpha as u16 * base_a as u16) / 255) as u8;
                            // ARGB8888 little-endian: B, G, R, A
                            buffer[offset] = b;
                            buffer[offset + 1] = g;
                            buffer[offset + 2] = r;
                            buffer[offset + 3] = a;
                        }
                    }
                }
            }

            pen_x += metrics.advance_width;
        }
    });

    Some(surface)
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
    widths: &crate::css::BoxSides,
    font_px: f32,
    ctx: &LayoutContext,
) {
    let w = rect.width() as f32;
    let top = widths.top.to_px(font_px, ctx.viewport_width, ctx.viewport_height, w) as i32;
    let right = widths.right.to_px(font_px, ctx.viewport_width, ctx.viewport_height, w) as i32;
    let bottom = widths.bottom.to_px(font_px, ctx.viewport_width, ctx.viewport_height, w) as i32;
    let left = widths.left.to_px(font_px, ctx.viewport_width, ctx.viewport_height, w) as i32;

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
        .build()
        .map_err(|e| e.to_string())?;
    let canvas = window.into_canvas().build().map_err(|e| e.to_string())?;
    Ok(canvas)
}
