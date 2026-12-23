// SDL2 renderer — draws the layout tree to an SDL2 window.

use sdl2::pixels::Color as SdlColor;
use sdl2::rect::Rect as SdlRect;
use sdl2::render::Canvas;
use sdl2::video::Window;

use crate::css::{BackgroundSize, Color, Display, Visibility};
use crate::layout::{LayoutBox, PixelRect};

/// The renderer draws a LayoutBox tree onto an SDL2 canvas.
pub struct Renderer<'a> {
    canvas: &'a mut Canvas<Window>,
}

impl<'a> Renderer<'a> {
    pub fn new(canvas: &'a mut Canvas<Window>) -> Self {
        Self { canvas }
    }

    /// Render the entire layout tree.
    pub fn render(&mut self, root: &LayoutBox) {
        self.canvas.set_draw_color(SdlColor::RGB(30, 30, 30));
        self.canvas.clear();
        self.render_box(root);
        self.canvas.present();
    }

    /// Render a single box and its children (depth-first, parents before children).
    fn render_box(&mut self, layout_box: &LayoutBox) {
        let style = &layout_box.style;

        if style.display == Display::None || style.visibility == Visibility::Hidden {
            return;
        }

        let rect = layout_box.rect;
        let sdl_rect = SdlRect::new(
            rect.origin.x as i32,
            rect.origin.y as i32,
            rect.width() as u32,
            rect.height() as u32,
        );

        // Apply opacity
        let opacity = style.opacity.clamp(0.0, 1.0);

        // Draw background color
        if style.background_color.a > 0.0 {
            let c = apply_opacity(style.background_color, opacity);
            self.canvas.set_draw_color(c.to_sdl2_color());
            let _ = self.canvas.fill_rect(sdl_rect);
        }

        // Draw borders
        if style.border_width.top.to_px(16.0, 800.0, 600.0, rect.width()) > 0.0
            && style.border_style != "none"
        {
            let c = apply_opacity(style.border_color, opacity);
            self.canvas.set_draw_color(c.to_sdl2_color());
            draw_border(
                self.canvas,
                sdl_rect,
                &style.border_width,
                style.border_style.as_str(),
            );
        }

        // Render children
        for child in &layout_box.children {
            self.render_box(child);
        }

        // TODO: Render text content
        // TODO: Render background images
        // TODO: Apply transforms
    }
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
    style: &str,
) {
    // For now, draw solid borders. Dashed/dotted TODO.
    let _ = style;
    let top = widths.top.to_px(16.0, 800.0, 600.0, rect.width() as f32) as i32;
    let right = widths.right.to_px(16.0, 800.0, 600.0, rect.width() as f32) as i32;
    let bottom = widths.bottom.to_px(16.0, 800.0, 600.0, rect.width() as f32) as i32;
    let left = widths.left.to_px(16.0, 800.0, 600.0, rect.width() as f32) as i32;

    if top > 0 {
        let r = SdlRect::new(rect.x(), rect.y(), rect.width(), top as u32);
        let _ = canvas.fill_rect(r);
    }
    if bottom > 0 {
        let r = SdlRect::new(
            rect.x(),
            rect.y() + rect.height() as i32 - bottom,
            rect.width(),
            bottom as u32,
        );
        let _ = canvas.fill_rect(r);
    }
    if left > 0 {
        let r = SdlRect::new(rect.x(), rect.y(), left as u32, rect.height());
        let _ = canvas.fill_rect(r);
    }
    if right > 0 {
        let r = SdlRect::new(
            rect.x() + rect.width() as i32 - right,
            rect.y(),
            right as u32,
            rect.height(),
        );
        let _ = canvas.fill_rect(r);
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
