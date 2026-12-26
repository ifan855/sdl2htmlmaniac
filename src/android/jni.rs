//! Android entry point: `SDL_main`.
//!
//! The stock SDLActivity.java (see android/) creates the SurfaceView on
//! the UI thread, then spawns a native thread that calls libSDL2's
//! `nativeRunMain`, which dlopens libmain.so (our cdylib, staged under
//! that name by android/copy-native-libs.sh) and invokes `SDL_main`.
//! Window creation, the event loop and rendering all happen here, on
//! SDL's thread, exactly like the desktop build's `main`.
//!
//! (The previous design exported a JNI `nativeInit` that ran the whole
//! SDL loop synchronously on the UI thread with no SurfaceView present;
//! SDL then had no surface to attach to and the app died on launch.)

#![cfg(target_os = "android")]

use std::ffi::c_void;

use crate::android::AndroidApp;

// libSDL2: JNIEnv / activity accessors (since SDL 2.0.0). Both return
// void*/jobject behind an opaque pointer per SDL_system.h.
extern "C" {
    fn SDL_AndroidGetJNIEnv() -> *mut c_void;
    fn SDL_AndroidGetActivity() -> *mut c_void;
}

// libandroid: build an AAssetManager* Java-side for native asset reads.
#[link(name = "android")]
extern "C" {
    fn AAssetManager_fromJava(env: *mut c_void, activity: *mut c_void) -> *mut c_void;
}

/// Give the asset store the activity's AssetManager so APK assets
/// (images, fonts) resolve on Android. Best-effort: the demo HTML is
/// embedded at compile time, so a failure only affects external files.
fn init_android_assets() {
    unsafe {
        let env = SDL_AndroidGetJNIEnv();
        let activity = SDL_AndroidGetActivity();
        if env.is_null() || activity.is_null() {
            return;
        }
        let manager = AAssetManager_fromJava(env, activity);
        if !manager.is_null() {
            crate::platform::android_assets::init_asset_manager(manager as usize);
        }
    }
}

/// Called by libSDL2 on the SDL thread via SDLActivity.nativeRunMain.
/// Runs the touch-enabled event loop until SDL_QUIT (back button / swipe
/// away), then returns and SDLActivity finishes the activity.
#[no_mangle]
pub extern "C" fn SDL_main(
    _argc: std::os::raw::c_int,
    _argv: *mut *mut std::os::raw::c_char,
) -> std::os::raw::c_int {
    let _ = env_logger::try_init();
    init_android_assets();

    // Get the demo HTML embedded at compile time
    let demo_html = include_str!("../../assets/demo.html");

    match AndroidApp::new(demo_html.to_string()) {
        Ok(app) => {
            run_android_loop(app);
            0
        }
        Err(e) => {
            eprintln!("Failed to create Android app: {}", e);
            1
        }
    }
}

/// The main Android event loop using SDL2.
fn run_android_loop(mut app: AndroidApp) {
    use sdl2::event::Event;

    // Initialize SDL2 (on the SDL thread, with SDLActivity's surface live)
    let sdl_context = match sdl2::init() {
        Ok(ctx) => ctx,
        Err(e) => {
            eprintln!("SDL2 init failed: {}", e);
            return;
        }
    };

    let video_subsystem = match sdl_context.video() {
        Ok(v) => v,
        Err(e) => {
            eprintln!("SDL2 video init failed: {}", e);
            return;
        }
    };

    // Fullscreen window attached to SDLActivity's SurfaceView. SDL
    // Android ignores the requested size and reports the real surface
    // size via output_size() and WindowEvent::Resized (rotation flips
    // it — the layout follows instead of being locked to one aspect).
    let mut canvas = match video_subsystem
        .window("sdl2htmlmaniac", 1024, 768)
        .fullscreen()
        .build()
    {
        Ok(window_builder) => match window_builder.into_canvas().build() {
            Ok(canvas) => canvas,
            Err(e) => {
                eprintln!("Canvas creation failed: {}", e);
                return;
            }
        },
        Err(e) => {
            eprintln!("Window creation failed: {}", e);
            return;
        }
    };

    let mut event_pump = match sdl_context.event_pump() {
        Ok(pump) => pump,
        Err(e) => {
            eprintln!("Event pump creation failed: {}", e);
            return;
        }
    };

    // First layout at the REAL surface size (never a hardcoded portrait
    // 1080x1920).
    let (mut window_width, mut window_height) =
        canvas.output_size().unwrap_or((1024, 768));
    app.set_viewport(window_width as f32, window_height as f32);
    app.relayout();

    let mut renderer = crate::render::Renderer::new(&mut canvas);
    let mut running = true;

    while running {
        let frame_start = std::time::Instant::now();

        for event in event_pump.poll_iter() {
            match event {
                Event::Quit { .. } => {
                    running = false;
                }
                Event::FingerDown {
                    touch_id: _,
                    finger_id,
                    x,
                    y,
                    ..
                } => {
                    // Convert normalized coordinates (0.0-1.0) to pixels
                    app.handle_touch_down(
                        finger_id,
                        x * window_width as f32,
                        y * window_height as f32,
                    );
                }
                Event::FingerMotion {
                    touch_id: _,
                    finger_id,
                    x,
                    y,
                    ..
                } => {
                    app.handle_touch_move(
                        finger_id,
                        x * window_width as f32,
                        y * window_height as f32,
                    );
                }
                Event::FingerUp {
                    touch_id: _,
                    finger_id,
                    ..
                } => {
                    app.handle_touch_up(finger_id);
                }
                Event::Window {
                    win_event: sdl2::event::WindowEvent::Resized(w, h),
                    ..
                } => {
                    window_width = w as u32;
                    window_height = h as u32;
                    app.set_viewport(w as f32, h as f32);
                    app.relayout();
                }
                _ => {}
            }
        }

        // Tick the app (long press detection, transitions/@keyframes, FPS)
        app.tick();

        // Relayout if dirty
        if app.dirty() {
            app.relayout();
            app.clear_dirty();
        }

        // Render
        renderer.render(app.layout(), app.ctx(), app.scroll_y());

        // Draw FPS overlay if enabled
        app.render_fps_overlay(&mut renderer);

        // Frame pacing
        let elapsed = frame_start.elapsed();
        app.record_frame_time(elapsed.as_secs_f64());
        const FRAME_BUDGET: std::time::Duration = std::time::Duration::from_micros(16_667);
        if let Some(rest) = FRAME_BUDGET.checked_sub(elapsed) {
            std::thread::sleep(rest);
        }
    }
}
