//! JNI entry point for Android.
//!
//! This module provides the `nativeInit` function called from Java
//! `SDLActivity.onStart()`. It initializes SDL2 and starts the Rust
//! application with touch event handling.

#![cfg(target_os = "android")]

use std::sync::Once;

use jni::objects::{JClass, JObject};
use jni::sys::{jint, jstring};
use jni::JNIEnv;

use crate::android::AndroidApp;

static INIT: Once = Once::new();

/// Called from Java: org.libsdl.app.SDLActivity.nativeInit(Object activity)
///
/// This is the entry point for the Android app. It:
/// 1. Initializes the SDL2 library
/// 2. Loads the built-in demo HTML
/// 3. Starts the touch-enabled event loop
#[no_mangle]
pub extern "C" fn Java_org_libsdl_app_SDLActivity_nativeInit(
    env: JNIEnv,
    _class: JClass,
    activity: JObject,
) -> jint {
    INIT.call_once(|| {
        // Initialize the Android asset manager via JNI
        init_android_assets(&env, &activity);

        // Initialize logging
        env_logger::init();

        // Get the demo HTML embedded at compile time
        let demo_html = include_str!("../../assets/demo.html");

        // Create the Android app
        match AndroidApp::new(demo_html.to_string()) {
            Ok(mut app) => {
                // Set viewport size (will be updated by SDL window events)
                app.ctx.viewport_width = 1080.0;
                app.ctx.viewport_height = 1920.0;
                app.relayout();

                // Run the SDL2 event loop with touch support
                run_android_loop(app, env, activity);
            }
            Err(e) => {
                eprintln!("Failed to create Android app: {}", e);
            }
        }
    });
    0
}

/// Initialize the Android asset manager so we can read files from assets.
fn init_android_assets(env: &JNIEnv, activity: &JObject) {
    // Get the AssetManager from the activity
    let result = env
        .call_method(activity, "getAssets", "()Landroid/content/res/AssetManager;", &[])
        .and_then(|obj| obj.l().map_err(|e| e.into()));

    if let Ok(asset_manager) = result {
        let manager_ptr = asset_manager.as_raw() as usize;
        crate::platform::android_assets::init_asset_manager(manager_ptr);
    }
}

/// The main Android event loop using SDL2.
fn run_android_loop(mut app: AndroidApp, env: JNIEnv, activity: JObject) {
    use sdl2::event::Event;
    use sdl2::touch::{FingerId, TouchId};

    // Initialize SDL2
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

    // Create window (fullscreen on Android)
    let mut canvas = match video_subsystem
        .window("sdl2htmlmaniac", 1080, 1920)
        .position_centered()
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

    let mut renderer = render::Renderer::new(&mut canvas);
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
                    let (w, h) = canvas.output_size().unwrap_or((1080, 1920));
                    app.handle_touch_down(finger_id, x * w as f32, y * h as f32);
                }
                Event::FingerMotion {
                    touch_id: _,
                    finger_id,
                    x,
                    y,
                    ..
                } => {
                    let (w, h) = canvas.output_size().unwrap_or((1080, 1920));
                    app.handle_touch_move(finger_id, x * w as f32, y * h as f32);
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
                    app.ctx.viewport_width = w as f32;
                    app.ctx.viewport_height = h as f32;
                    app.relayout();
                }
                _ => {}
            }
        }

        // Tick the app (long press detection, FPS counter)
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
