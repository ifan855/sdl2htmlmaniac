// The mpv-backed media module only exists when the build found libmpv
// (cfg has_mpv, set by build.rs). On systems without libmpv this test has
// nothing to exercise — skip instead of failing to compile.
#![cfg(all(feature = "media-mpv", has_mpv))]

#[test]
fn mpv_renders_frame() {
    let Some(path) = std::env::var("MPV_TEST_VIDEO").ok().or_else(|| {
        std::path::Path::new("tests/assets/test_video.mp4")
            .canonicalize()
            .ok()
            .map(|p| p.to_string_lossy().into_owned())
    }) else {
        return; // no test video available
    };
    let player = sdl2htmlmaniac::assets::media::MpvVideo::open(&path);
    let Some(p) = player else {
        panic!("MpvVideo::open returned None");
    };
    p.set_loop(true);
    // Give the decoder a moment to load the file.
    std::thread::sleep(std::time::Duration::from_millis(2000));
    let frame = p.render_frame(320, 180);
    let Some(f) = frame else {
        panic!("render_frame returned None");
    };
    assert_eq!(f.width, 320);
    assert_eq!(f.height, 180);
    let nonblack = f
        .rgba
        .chunks_exact(4)
        .filter(|px| px[0] > 40 || px[1] > 40 || px[2] > 40)
        .count();
    println!("nonblack pixels: {} / {}", nonblack, f.rgba.len() / 4);
    assert!(
        nonblack > 5000,
        "video frame appears all black: {} nonblack",
        nonblack
    );
}
