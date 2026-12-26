//! Regression tests for the hover / paint-override fast path.

use sdl2htmlmaniac::css::{apply_override_list_to_style, CssVariables, ComputedStyle, Transform};

/// The paint-override path restores base values by re-applying them as
/// declarations. `transform: none` used to be ignored there (the value parser
/// maps `none` to `Length::None`, which the transform branch skipped), so a
/// hovered card that lifted and scaled kept its hover transform forever.
#[test]
fn override_reset_transform_none() {
    let mut style = ComputedStyle::default();
    let vars = CssVariables::new();
    let hover = vec![(
        "transform".to_string(),
        "translateY(-7px) scale(1.015)".to_string(),
    )];
    apply_override_list_to_style(&mut style, &hover, &vars, 16.0, 16.0);
    assert_ne!(style.transform, Transform::None, "hover override applied");

    let reset = vec![("transform".to_string(), "none".to_string())];
    apply_override_list_to_style(&mut style, &reset, &vars, 16.0, 16.0);
    assert_eq!(
        style.transform,
        Transform::None,
        "transform: none must reset the transform (stuck hover regression)"
    );
}
