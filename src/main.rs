use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::{anyhow, Result};
use sdl2::event::{Event, WindowEvent};
use sdl2::keyboard::{Mod};
use sdl2::mouse::{Cursor, MouseButton, MouseWheelDirection, SystemCursor};

use sdl2htmlmaniac::app::App;
use sdl2htmlmaniac::html;
use sdl2htmlmaniac::ipc::{Command, IpcServer};
use sdl2htmlmaniac::render;

/// Target frame time: 60 Hz. The loop sleeps only what is left of it.
const FRAME_BUDGET: Duration = Duration::from_micros(16_667);
fn main() -> Result<()> {
    env_logger::init();
    // Marquees animate against the process-start clock; pin it before any
    // settle delays so time really elapses for them.
    sdl2htmlmaniac::layout::init_marquee_clock();

    let args: Vec<String> = std::env::args().collect();
    if args.len() < 2 {
        eprintln!("Usage: sdl2htmlmaniac <html-file> [css-file]");
        eprintln!("       sdl2htmlmaniac --demo");
        eprintln!("       sdl2htmlmaniac --demo --screenshot out.bmp");
        std::process::exit(1);
    }

    // --screenshot <path>: render one frame to a file and exit (headless).
    let screenshot_path = args
        .iter()
        .position(|a| a == "--screenshot")
        .and_then(|i| args.get(i + 1))
        .cloned();
    // --wait-ms <n>: settle time before a screenshot (lets animations and
    // video players produce a meaningful frame).
    let wait_ms: u64 = args
        .iter()
        .position(|a| a == "--wait-ms")
        .and_then(|i| args.get(i + 1))
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    // --window <WxH>: initial window size override (e.g. tall windows for
    // full-page captures).
    let window_size: Option<(u32, u32)> = args
        .iter()
        .position(|a| a == "--window")
        .and_then(|i| args.get(i + 1))
        .and_then(|v| {
            let (w, h) = v.split_once('x')?;
            Some((w.parse().ok()?, h.parse().ok()?))
        });

    let is_demo = args[1] == "--demo";
    let (html_source, base_dir) = if is_demo {
        println!("Running the built-in feature tour (assets/demo.html)...");
        (sdl2htmlmaniac::app::demo_html().to_string(), None)
    } else {
        let html_path = &args[1];
        println!("Parsing HTML from {}...", html_path);
        let source = std::fs::read_to_string(html_path)
            .map_err(|e| anyhow!("cannot read '{}': {}", html_path, e))?;
        let base_dir = Path::new(html_path)
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(|p| p.to_path_buf());
        (source, base_dir)
    };

    let extra_css = args.get(2).filter(|s| !s.starts_with("--"));

    let sdl_context = sdl2::init().map_err(|e| anyhow!("SDL2 init failed: {}", e))?;
    // The demo is a wide showcase page, so give it a window that shows the
    // three-column layout instead of the phone/tablet breakpoint.
    let (win_w, win_h) = window_size
        .or(if is_demo { Some((1180, 820)) } else { Some((800, 600)) })
        .unwrap_or((800, 600));
    let title = if is_demo {
        "sdl2htmlmaniac — feature tour"
    } else {
        "sdl2htmlmaniac"
    };
    let mut canvas = render::create_window(&sdl_context, title, win_w, win_h)
        .map_err(|e| anyhow!("Window creation failed: {}", e))?;

    // Without this SDL never emits `TextInput`, so typed characters would be
    // lost in in-page text fields.
    if let Ok(video) = sdl_context.video() {
        video.text_input().start();
    }

    let pid = std::process::id();
    let ipc_server = IpcServer::new(pid);
    let socket_path = ipc_server.socket_name().to_string();
    let cmd_receiver = ipc_server.start();
    println!("IPC socket: {}", socket_path);
    println!("Control the window with: shm-cli {} <command>", pid);

    let mut app = App::new(html_source, extra_css.cloned(), base_dir)?;
    // Browser behaviour: the window title mirrors the document's <title>.
    // ascii_title keeps the OS title bar ASCII-safe (SDL surfaces non-ASCII
    // titles mojibaked on some builds).
    if let Some(title_el) = html::find_first_by_tag(&app.dom.document, "title") {
        let text = html::direct_text(&title_el);
        if !text.trim().is_empty() {
            canvas.window_mut().set_title(&render::ascii_title(&text));
        }
    }
    let (width, height, dpr) = render::apply_device_pixel_ratio(&mut canvas)
        .map_err(|e| anyhow!("Failed to query the window size: {}", e))?;
    app.ctx.viewport_width = width as f32;
    app.ctx.viewport_height = height as f32;
    app.ctx.dpr = dpr;
    app.relayout();

    // Screenshot mode: render one frame to a file and exit.
    if let Some(path) = screenshot_path {
        if wait_ms > 0 {
            std::thread::sleep(Duration::from_millis(wait_ms));
        }
        // Apply a first animation tick so keyframed properties are visible.
        app.tick_animations();
        if app.dirty {
            app.relayout();
        }
        {
            let mut renderer = render::Renderer::new(&mut canvas);
            app.register_web_fonts(&mut renderer);
            // Paint without presenting: the framebuffer is read straight after.
            renderer.draw(&app.layout, &app.ctx, app.scroll_y);
        }
        save_screenshot(&mut canvas, &path)?;
        println!("Screenshot saved to {}", path);
        return Ok(());
    }

    let mut event_pump = sdl_context
        .event_pump()
        .map_err(|e| anyhow!("Failed to create event pump: {}", e))?;

    // `--profile <frames>`: run the live loop for N frames headless and print
    // frame-time statistics (mean / p95 / max, plus relayout counts). Used to
    // verify animation, scroll and hover performance without a debugger.
    let profile_frames: u64 = args
        .iter()
        .position(|a| a == "--profile")
        .and_then(|i| args.get(i + 1))
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);

    // One renderer for the whole session: it owns the font manager, and
    // recreating it per frame used to reload every font ~60 times a second.
    let mut renderer = render::Renderer::new(&mut canvas);

    let mut applied_cursor = String::from("default");
    // SDL keeps a pointer to the active cursor, so the last one set must
    // stay alive for the rest of the session.
    let mut _active_cursor: Option<Cursor> = None;
    let mut running = true;
    let mut profile_durations: Vec<Duration> = Vec::new();
    let mut profile_relayouts: u64 = 0;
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
                    // Re-query the logical size and the device pixel ratio:
                    // scaled/HiDPI displays change both when the window moves
                    // between monitors or resizes.
                    if let Ok((w, h, dpr)) = renderer.sync_device_pixel_ratio() {
                        app.ctx.viewport_width = w as f32;
                        app.ctx.viewport_height = h as f32;
                        app.ctx.dpr = dpr;
                    }
                    app.dirty = true;
                }
                Event::Window {
                    win_event: WindowEvent::Leave,
                    ..
                } => {
                    // Pointer left the window: nothing is hovered any more.
                    app.clear_hover();
                }
                Event::MouseButtonDown { mouse_btn, x, y, .. } => {
                    app.handle_mouse_down(mouse_btn, x, y);
                }
                Event::MouseButtonUp { mouse_btn, x, y, .. } => {
                    app.handle_mouse_up(mouse_btn, x, y);
                }
                Event::MouseMotion { x, y, .. } => {
                    app.handle_mouse_move(x, y);
                }
                Event::KeyDown {
                    keycode,
                    keymod,
                    repeat,
                    ..
                } => {
                    let shift = keymod.intersects(Mod::LSHIFTMOD | Mod::RSHIFTMOD);
                    app.handle_key_down(keycode, shift, repeat);
                }
                Event::TextInput { text, .. } => {
                    app.handle_text_input(&text);
                }
                Event::MouseWheel {
                    x,
                    y,
                    direction,
                    mouse_x,
                    mouse_y,
                    ..
                } => {
                    let (dx, dy) = match direction {
                        MouseWheelDirection::Normal => (x as f32 * 40.0, -y as f32 * 40.0),
                        MouseWheelDirection::Flipped => (-x as f32 * 40.0, y as f32 * 40.0),
                        _ => (x as f32 * 40.0, -y as f32 * 40.0),
                    };
                    app.handle_wheel(dx, dy, mouse_x, mouse_y);
                }
                _ => {}
            }
        }

        // Drain and apply IPC commands.
        while let Ok(req) = cmd_receiver.try_recv() {
            let response = app.handle_command(req.command);
            let _ = req.reply.send(response);
        }

        // Reflect the CSS `cursor` of the element under the pointer.
        if app.cursor_name != applied_cursor {
            applied_cursor = app.cursor_name.clone();
            if let Ok(cursor) = Cursor::from_system(system_cursor(&applied_cursor)) {
                cursor.set();
                _active_cursor = Some(cursor);
            }
        }

        // Advance CSS animations and transitions.
        app.tick_animations();

        if app.dirty {
            app.relayout();
            profile_relayouts += 1;
        }
        app.register_web_fonts(&mut renderer);

        renderer.render(&app.layout, &app.ctx, app.scroll_y);

        if profile_frames > 0 {
            profile_durations.push(frame_start.elapsed());
            if profile_durations.len() as u64 >= profile_frames {
                report_profile(&profile_durations, profile_relayouts);
                return Ok(());
            }
        }

        // Frame pacing. When vsync is active `present()` already blocks until
        // the display's next refresh, so only the remainder of a 60 Hz frame
        // budget is slept. Sleeping a flat 16 ms on top of that vsync wait used
        // to cap the renderer at ~30 fps and made hover transitions feel slow.
        if let Some(rest) = FRAME_BUDGET.checked_sub(frame_start.elapsed()) {
            std::thread::sleep(rest);
        }
    }

    Ok(())
}

/// Print frame-time statistics for `--profile <frames>` runs.
fn report_profile(durations: &[Duration], relayouts: u64) {
    if durations.is_empty() {
        return;
    }
    let mut millis: Vec<f64> = durations
        .iter()
        .map(|d| d.as_secs_f64() * 1000.0)
        .collect();
    millis.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let mean = millis.iter().sum::<f64>() / millis.len() as f64;
    let p95 = millis[(millis.len() as f32 * 0.95) as usize % millis.len()];
    let max = millis[millis.len() - 1];
    let fps_budget = 1000.0 / 16.667;
    let achieved = if mean > 0.0 { 1000.0 / mean } else { 0.0 };
    println!(
        "profile: {} frames | mean {:.2} ms ({:.0} fps equivalent) | p95 {:.2} ms | max {:.2} ms | relayouts {} ({:.0} per 60 frames)",
        millis.len(),
        mean,
        achieved,
        p95,
        max,
        relayouts,
        relayouts as f64 / millis.len() as f64 * 60.0,
    );
    let over_budget = millis.iter().filter(|m| **m > 16.667).count();
    println!(
        "profile: frames over 16.7 ms budget: {} / {} ({:.1}%) — vsync targets {:.0} fps",
        over_budget,
        millis.len(),
        over_budget as f64 * 100.0 / millis.len() as f64,
        fps_budget,
    );
}

/// Read the canvas framebuffer and save it as a BMP image.
fn save_screenshot(canvas: &mut sdl2::render::Canvas<sdl2::video::Window>, path: &str) -> Result<()> {
    use sdl2::pixels::PixelFormatEnum;
    use sdl2::rect::Rect as SdlRect;
    use sdl2::surface::Surface;

    let (width, height) = canvas
        .output_size()
        .map_err(|e| anyhow!("cannot query window size: {}", e))?;
    let pixels = canvas
        .read_pixels(
            SdlRect::new(0, 0, width, height),
            PixelFormatEnum::ABGR8888,
        )
        .map_err(|e| anyhow!("cannot read framebuffer: {}", e))?;

    let lower = path.to_lowercase();
    if lower.ends_with(".png") || lower.ends_with(".jpg") || lower.ends_with(".jpeg") {
        // ABGR8888 in little-endian memory is already R,G,B,A byte order.
        image::save_buffer(path, &pixels, width, height, image::ExtendedColorType::Rgba8)
            .map_err(|e| anyhow!("cannot save screenshot: {}", e))?;
        return Ok(());
    }

    let mut surface = Surface::new(width, height, PixelFormatEnum::ABGR8888)
        .map_err(|e| anyhow!("cannot create surface: {}", e))?;
    surface.with_lock_mut(|buffer| {
        buffer.copy_from_slice(&pixels);
    });
    surface
        .save_bmp(path)
        .map_err(|e| anyhow!("cannot save screenshot: {}", e))?;
    Ok(())
}

/// Map a CSS `cursor` keyword to an SDL system cursor.
fn system_cursor(name: &str) -> SystemCursor {
    match name.trim().to_lowercase().as_str() {
        "pointer" | "hand" => SystemCursor::Hand,
        "text" | "vertical-text" => SystemCursor::IBeam,
        "move" | "all-scroll" | "grab" | "grabbing" => SystemCursor::SizeAll,
        "wait" | "progress" => SystemCursor::Wait,
        "not-allowed" | "no-drop" => SystemCursor::No,
        "crosshair" => SystemCursor::Crosshair,
        "n-resize" | "s-resize" | "ns-resize" | "row-resize" => SystemCursor::SizeNS,
        "e-resize" | "w-resize" | "ew-resize" | "col-resize" => SystemCursor::SizeWE,
        "nw-resize" | "se-resize" | "nwse-resize" => SystemCursor::SizeNWSE,
        "ne-resize" | "sw-resize" | "nesw-resize" => SystemCursor::SizeNESW,
        _ => SystemCursor::Arrow,
    }
}

