use sdl2htmlmaniac::css::parser::{parse_declaration_value, Declaration};
use sdl2htmlmaniac::css::Transform;
use std::collections::HashMap;
use std::rc::Rc;

#[test]
fn transform_override_applies() {
    let v = parse_declaration_value("rotate(196.358deg)");
    let decl = Declaration {
        property: "transform".to_string(),
        value: v,
        important: false,
    };
    // Keyframe and transition interpolation works on strings: the value must
    // round-trip through `declaration_to_string` into valid CSS that
    // `Transform::parse` accepts (this used to emit the Rust Debug form
    // `Rotate(Angle(...))`, which froze every transform animation).
    let s = sdl2htmlmaniac::css::declaration_to_string(&decl.value);
    assert_eq!(s, "rotate(196.358deg)");
    assert!(Transform::parse(&s).is_some(), "transform value must round-trip");
}

#[test]
fn animation_override_reaches_layout() {
    // Layout a document with an animation override for a spinner and confirm
    // the layout box's style carries the animated transform.
    let src = r#"<html><head><style>
    .spinner { width: 22px; height: 22px; border-radius: 50%;
        border: 3px solid #24314c; border-top-color: #6c8cff;
        animation: spin 1.1s linear infinite; }
    @keyframes spin { from { transform: rotate(0deg); } to { transform: rotate(360deg); } }
    </style></head><body><div class="spinner"></div></body></html>"#;
    let dom = sdl2htmlmaniac::html::parse_html(src);
    let mut sheets = Vec::new();
    for el in sdl2htmlmaniac::html::find_all(
        &dom.document,
        &|h| sdl2htmlmaniac::html::tag_name(h).as_deref() == Some("style"),
    ) {
        let css_text = sdl2htmlmaniac::html::text_content(&el);
        sheets.push(sdl2htmlmaniac::css::parser::StyleSheet::parse(&css_text));
    }
    // Find the spinner element pointer and craft the override map.
    let spinner = sdl2htmlmaniac::html::find_all(&dom.document, &|h| {
        sdl2htmlmaniac::html::tag_name(h).as_deref() == Some("div")
    })
    .into_iter()
    .next()
    .expect("spinner div");
    let key = Rc::as_ptr(&spinner) as usize;
    let mut overrides: HashMap<usize, Vec<(String, String)>> = HashMap::new();
    overrides.insert(
        key,
        vec![("transform".to_string(), "rotate(196.358deg)".to_string())],
    );
    let mut ctx = sdl2htmlmaniac::layout::LayoutContext::default();
    ctx.viewport_width = 800.0;
    ctx.viewport_height = 600.0;
    ctx.assets = Rc::new(std::cell::RefCell::new(sdl2htmlmaniac::assets::AssetStore::new(None)));
    ctx.style_overrides = overrides;
    let layout = sdl2htmlmaniac::layout::layout_document(&dom.document, &sheets, &ctx);
    let spinner_box = sdl2htmlmaniac::layout::find_box_by_element(&layout, &spinner)
        .expect("spinner box");
    match &spinner_box.style.transform {
        Transform::Rotate(_) => {
            println!("transform override applied: {:?}", spinner_box.style.transform)
        }
        other => panic!("expected Rotate, got {:?}", other),
    }
}
