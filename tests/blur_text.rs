//! Text-shadow blur quality: the rasterised shadow must keep visible pixels
//! after blurring, and the falloff must not collapse (a straight-alpha blur
//! used to square the falloff, making glows ~10x weaker than a browser's).

use sdl2htmlmaniac::css::FontWeight;
use sdl2htmlmaniac::render::font::{measure_line, render_text_surface, TextOptions};

#[test]
fn blurred_shadow_keeps_coverage() {
    let opts = TextOptions {
        family: "sans-serif",
        weight: FontWeight::Normal,
        style: "normal",
        size: 40.0,
        max_width: 1000.0,
        letter_spacing: 0.0,
        word_spacing: 0.0,
        text_transform: "none",
        white_space: "normal",
    };
    assert!(measure_line("glow one", &opts) > 0.0, "font available");
    let mut manager = sdl2htmlmaniac::render::font::test_lock_manager();
    let Some(face) = manager.get_list("sans-serif", FontWeight::Normal, "normal") else {
        panic!("no font face");
    };
    let mut surface = render_text_surface(
        face,
        "glow one",
        40.0,
        sdl2htmlmaniac::css::Color::rgba(255, 0, 0, 1.0),
        0.0,
        0.0,
    )
    .expect("surface");
    drop(manager);
    let sh = surface.height();
    let count_alpha = |srf: &sdl2::surface::Surface| {
        srf.with_lock(|buf: &[u8]| {
            let pitch = srf.pitch() as usize;
            let mut n = 0usize;
            for y in 0..sh as usize {
                for x in 0..srf.width() as usize {
                    let idx = y * pitch + x * 4;
                    if idx + 3 < buf.len() && buf[idx + 3] > 20 {
                        n += 1;
                    }
                }
            }
            n
        })
    };
    let before = count_alpha(&surface);
    sdl2htmlmaniac::render::test_blur_surface(&mut surface, 40.0);
    let after = count_alpha(&surface);
    assert!(before > 100, "glyph pixels rasterised");
    assert!(
        after > before * 2,
        "blur spreads coverage (before {before}, after {after})"
    );
}
