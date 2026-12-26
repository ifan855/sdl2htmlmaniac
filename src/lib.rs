pub mod app;
pub mod assets;
pub mod html;
pub mod css;
pub mod layout;
pub mod render;
pub mod ipc;
pub mod events;
pub mod animation;
pub mod platform;

#[cfg(any(target_os = "android", feature = "android-host-check"))]
pub mod android;

/// SDL2's Android entry point. The stock `SDLActivity` Java glue dlopens
/// this cdylib and calls `SDL_main` on its own thread once the window
/// surface is ready — the same contract a desktop binary satisfies with
/// `main`. (The crate previously exported no entry point at all, which is
/// why the app crashed immediately on launch.)
#[cfg(any(target_os = "android", feature = "android-host-check"))]
#[no_mangle]
pub extern "C" fn SDL_main(
    argc: std::os::raw::c_int,
    argv: *const *const std::os::raw::c_char,
) -> std::os::raw::c_int {
    android::sdl_main(argc as i32, argv)
}
