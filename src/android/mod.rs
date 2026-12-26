//! Android entry point.
//!
//! SDL2's Java glue (`org.libsdl.app.SDLActivity`, the stock upstream file)
//! loads `libSDL2.so` and `libsdl2htmlmaniac.so`, waits for the window
//! surface, then dlopens the app library and calls `SDL_main` on its own
//! "SDLThread" — exactly the contract a desktop binary satisfies with `main`.
//!
//! The runtime below drives the same [`App`] the desktop loop uses, with
//! finger events mapped to pointer semantics (tap = click, drag = scroll) and
//! Android's back button wired to focus/exit behaviour.

use std::time::{Duration, Instant};

use sdl2::event::{Event, WindowEvent};
use sdl2::keyboard::Keycode;
use sdl2::mouse::MouseButton;

use crate::app::{is_text_input, App};
use crate::render;

/// Target frame time: 60 Hz, same budget as the desktop loop.
const FRAME_BUDGET: Duration = Duration::from_micros(16_667);

/// SDL2's Android entry point (exported by `lib.rs` as `SDL_main`).
pub fn sdl_main(_argc: i32, _argv: *const *const std::os::raw::c_char) -> i32 {
    env_logger::init();
    // Marquees animate against the process-start clock; pin it first.
    crate::layout::init_marquee_clock();

    // The demo page is embedded at compile time: an APK has no filesystem
    // path the desktop CLI would accept, so Android always boots into the
    // feature tour.
    let html_source = crate::app::demo_html().to_string();

    let sdl_context = match sdl2::init() {
        Ok(ctx) => ctx,
        Err(e) => {
            eprintln!("SDL2 init failed: {}", e);
            return 1;
        }
    };

    let mut app = match App::new(html_source, None, None) {
        Ok(app) => app,
        Err(e) => {
            eprintln!("Failed to parse the demo document: {}", e);
            return 1;
        }
    };

    let mut canvas = match render::create_window(&sdl_context, "sdl2htmlmaniac", 1080, 1920) {
        Ok(canvas) => canvas,
        Err(e) => {
            eprintln!("Window creation failed: {}", e);
            return 1;
        }
    };

    let (width, height, dpr) = match render::apply_device_pixel_ratio(&mut canvas) {
        Ok((w, h, dpr)) => (w, h, dpr),
        Err(e) => {
            eprintln!("Failed to query the window size: {}", e);
            return 1;
        }
    };
    app.ctx.viewport_width = width as f32;
    app.ctx.viewport_height = height as f32;
    app.ctx.dpr = dpr;
    app.relayout();

    let mut event_pump = match sdl_context.event_pump() {
        Ok(pump) => pump,
        Err(e) => {
            eprintln!("Failed to create event pump: {}", e);
            return 1;
        }
    };

    // One renderer for the whole session (owns the font manager).
    let mut renderer = render::Renderer::new(&mut canvas);

    // Single-finger pointer state: (finger id, last x, last y) while a drag
    // scroll is in progress. Multi-touch gestures beyond one finger are
    // ignored, like a basic mobile browser.
    let mut finger: Option<(i64, i32, i32)> = None;
    let mut text_input_active = false;
    let mut running = true;

    while running {
        let frame_start = Instant::now();
        for event in event_pump.poll_iter() {
            match event {
                Event::Quit { .. } => {
                    running = false;
                }
                Event::Window {
                    win_event: WindowEvent::Resized(_, _),
                    ..
                }
                | Event::Window {
                    win_event: WindowEvent::SizeChanged(_, _),
                    ..
                } => {
                    // Rotation / split-screen: re-query the logical size and
                    // the device pixel ratio instead of trusting the event
                    // values (they are device pixels, the layout runs in
                    // logical CSS pixels).
                    if let Ok((w, h, dpr)) = renderer.sync_device_pixel_ratio() {
                        app.ctx.viewport_width = w as f32;
                        app.ctx.viewport_height = h as f32;
                        app.ctx.dpr = dpr;
                    }
                    app.dirty = true;
                }
                Event::FingerDown { finger_id, x, y, .. } => {
                    // Finger coordinates are normalised 0–1; convert with the
                    // CURRENT viewport (rotation changes it mid-session).
                    let (vw, vh) = (
                        app.ctx.viewport_width as u32,
                        app.ctx.viewport_height as u32,
                    );
                    let (px, py) = to_pixels(x, y, vw, vh);
                    // Taps hover and press like a mouse click: the app's
                    // pointer pipeline handles :hover/:active, drag
                    // detection and click activation on release.
                    app.handle_mouse_move(px, py);
                    app.handle_mouse_down(MouseButton::Left, px, py);
                    finger = Some((finger_id, px, py));
                }
                Event::FingerMotion { finger_id, x, y, .. } => {
                    let Some((id, _, last_y)) = finger else {
                        continue;
                    };
                    if id != finger_id {
                        continue;
                    }
                    let (vw, vh) = (
                        app.ctx.viewport_width as u32,
                        app.ctx.viewport_height as u32,
                    );
                    let (px, py) = to_pixels(x, y, vw, vh);
                    // Keep drag detection alive so releasing after a scroll
                    // does not click through (the app cancels the click when
                    // a drag started).
                    app.handle_mouse_move(px, py);
                    let dy = py - last_y;
                    if dy != 0 {
                        app.scroll_by(-(dy as f32));
                    }
                    finger = Some((id, px, py));
                }
                Event::FingerUp { finger_id, x, y, .. } => {
                    let (vw, vh) = (
                        app.ctx.viewport_width as u32,
                        app.ctx.viewport_height as u32,
                    );
                    let (px, py) = to_pixels(x, y, vw, vh);
                    if finger.map(|(id, _, _)| id) == Some(finger_id) {
                        app.handle_mouse_up(MouseButton::Left, px, py);
                        finger = None;
                    }
                    app.refresh_hover_at(px, py);
                }
                Event::KeyDown {
                    keycode,
                    keymod,
                    repeat,
                    ..
                } => {
                    // Android's back button surfaces as AC_BACK, which the
                    // sdl2 crate reports as Escape.
                    if keycode == Some(Keycode::Escape) {
                        let focused_input = app
                            .focused_element
                            .as_ref()
                            .map(is_text_input)
                            .unwrap_or(false);
                        if focused_input {
                            app.focus_element(None);
                            text_input_active = false;
                            let _ = sdl_context
                                .video()
                                .map(|v| v.text_input().stop());
                        } else {
                            running = false;
                        }
                    } else {
                        let shift = keymod.intersects(
                            sdl2::keyboard::Mod::LSHIFTMOD | sdl2::keyboard::Mod::RSHIFTMOD,
                        );
                        app.handle_key_down(keycode, shift, repeat);
                    }
                }
                Event::TextInput { text, .. } => {
                    app.handle_text_input(&text);
                }
                _ => {}
            }
        }

        // Open/close the soft keyboard with the focused element.
        let focused_input = app
            .focused_element
            .as_ref()
            .map(is_text_input)
            .unwrap_or(false);
        if focused_input != text_input_active {
            text_input_active = focused_input;
            if let Ok(video) = sdl_context.video() {
                if focused_input {
                    video.text_input().start();
                } else {
                    video.text_input().stop();
                }
            }
        }

        app.tick_animations();
        if app.dirty {
            app.relayout();
        }
        app.register_web_fonts(&mut renderer);
        renderer.render(&app.layout, &app.ctx, app.scroll_y);

        // Frame pacing. When vsync is active `present()` already blocks, so
        // only the remainder of the 60 Hz budget is slept.
        if let Some(rest) = FRAME_BUDGET.checked_sub(frame_start.elapsed()) {
            std::thread::sleep(rest);
        }
    }
    0
}

/// SDL finger coordinates are normalised (0.0–1.0); convert to window pixels.
fn to_pixels(x: f32, y: f32, width: u32, height: u32) -> (i32, i32) {
    (
        (x * width as f32).round().clamp(0.0, width.saturating_sub(1) as f32) as i32,
        (y * height as f32).round().clamp(0.0, height.saturating_sub(1) as f32) as i32,
    )
}
