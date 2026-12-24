//! Integration tests for the built-in UA stylesheet, replaced elements,
//! inline flow, CSS math values, and asset decoding.

use sdl2htmlmaniac::assets::{extract_urls, render_gradient, render_svg, AssetStore};
use sdl2htmlmaniac::css::parser::StyleSheet;
use sdl2htmlmaniac::css::{compute_style, CssVariables, Display, Length};
use sdl2htmlmaniac::html;
use sdl2htmlmaniac::layout::{layout_document, LayoutContext};

fn layout_of(html: &str, css: &str) -> sdl2htmlmaniac::layout::LayoutBox {
    let dom = html::parse_html(html);
    let sheets = vec![StyleSheet::parse(css)];
    let ctx = LayoutContext::default();
    layout_document(&dom.document, &sheets, &ctx)
}

fn find<'a>(
    root: &'a sdl2htmlmaniac::layout::LayoutBox,
    id: &str,
) -> &'a sdl2htmlmaniac::layout::LayoutBox {
    find_opt(root, id).unwrap_or_else(|| panic!("element '{}' not laid out", id))
}

fn find_opt<'a>(
    root: &'a sdl2htmlmaniac::layout::LayoutBox,
    id: &str,
) -> Option<&'a sdl2htmlmaniac::layout::LayoutBox> {
    fn walk<'a>(
        b: &'a sdl2htmlmaniac::layout::LayoutBox,
        id: &str,
    ) -> Option<&'a sdl2htmlmaniac::layout::LayoutBox> {
        if html::get_id(&b.element).as_deref() == Some(id) {
            return Some(b);
        }
        b.children.iter().find_map(|c| walk(c, id))
    }
    walk(root, id)
}

#[test]
fn ua_stylesheet_gives_semantic_defaults() {
    let root = layout_of(
        "<body>\
           <h1 id='h'>Title</h1>\
           <ul id='ul'><li id='li'>One</li><li>Two</li></ul>\
           <table id='t'><tr><td id='c'>Cell</td></tr></table>\
           <div id='hidden' hidden>Invisible</div>\
         </body>",
        "",
    );
    // `font-size: 2em` from the UA sheet resolves against the parent's font
    // size during the cascade (16px root), so the computed value is 32px.
    assert_eq!(find(&root, "h").style.font_size, Length::Px(32.0));
    assert_eq!(find(&root, "ul").style.list_style_type, "disc");
    assert_eq!(find(&root, "li").style.display, Display::ListItem);
    assert!(find(&root, "li").list_marker.is_some());
    assert_eq!(find(&root, "t").style.display, Display::Table);
    assert_eq!(find(&root, "c").style.display, Display::TableCell);
    // `display: none` removes the box from the tree entirely.
    assert!(find_opt(&root, "hidden").is_none());
}

#[test]
fn author_styles_override_ua_stylesheet() {
    let root = layout_of("<body><h1 id='h'>Title</h1></body>", "h1 { font-size: 12px; }");
    assert_eq!(find(&root, "h").style.font_size, Length::Px(12.0));
}

#[test]
fn img_uses_html_dimension_attributes() {
    let root = layout_of(
        "<body><img id='i' width='120' height='80' alt='x'></body>",
        "",
    );
    let img = find(&root, "i");
    assert!((img.rect.width() - 120.0).abs() < 1e-4, "got {}", img.rect.width());
    assert!((img.rect.height() - 80.0).abs() < 1e-4, "got {}", img.rect.height());
    assert!(img.replaced_image.is_some(), "placeholder rendered for missing image");
}

#[test]
fn inline_text_runs_respect_inline_elements() {
    let root = layout_of(
        "<body><p id='p'>Hello <strong id='s'>bold</strong> world</p></body>",
        "",
    );
    let p = find(&root, "p");
    let runs: Vec<&str> = p
        .children
        .iter()
        .filter_map(|c| c.text_run.as_deref())
        .collect();
    assert!(runs.iter().any(|r| r.contains("Hello")), "runs: {:?}", runs);
    assert!(runs.iter().any(|r| r.contains("world")), "runs: {:?}", runs);
    let strong = find(&root, "s");
    assert_eq!(strong.style.font_weight, sdl2htmlmaniac::css::FontWeight::Bold);
}

#[test]
fn css_math_and_border_radius() {
    let sheet = StyleSheet::parse(
        "#a { width: calc(100px + 2em); border-radius: 10px 5px; box-shadow: 2px 3px 6px rgba(0,0,0,0.5); }",
    );
    let dom = html::parse_html("<body><div id='a'></div></body>");
    let el = html::find_first_by_tag(&dom.document, "div").unwrap();
    let siblings = html::children(&html::find_first_by_tag(&dom.document, "body").unwrap());
    let (style, _) = compute_style(
        &el,
        &[StyleSheet::parse(sdl2htmlmaniac::css::ua_stylesheet()), sheet],
        None,
        &CssVariables::new(),
        0,
        &siblings,
        16.0,
        &Default::default(),
    );
    assert_eq!(style.border_radius.top, Length::Px(10.0));
    assert_eq!(style.border_radius.right, Length::Px(5.0));
    assert_eq!(style.border_radius.bottom, Length::Px(10.0));
    assert_eq!(style.border_radius.left, Length::Px(5.0));
    assert!(style.box_shadow.is_some());
    let root = layout_of("<body><div id='a'></div></body>", "#a { width: calc(100px + 2em); }");
    assert!((find(&root, "a").rect.width() - 132.0).abs() < 1e-4, "calc width");
}

#[test]
fn svg_gradient_and_url_helpers() {
    let svg = "<svg xmlns='http://www.w3.org/2000/svg' width='24' height='16'><rect width='24' height='16' fill='red'/></svg>";
    let img = render_svg(svg, None).expect("SVG renders");
    assert_eq!((img.width, img.height), (24, 16));
    assert_eq!(img.rgba.len(), 24 * 16 * 4);
    assert_eq!(img.rgba[0], 255);

    let grad = render_gradient("linear-gradient(to right, #ff0000, #0000ff)", 4, 1).unwrap();
    assert_eq!(grad.rgba[0], 255, "pixels: {:?}", grad.rgba);
    assert_eq!(grad.rgba[(3 * 4) + 2], 255);

    assert_eq!(
        extract_urls("url(a.png), linear-gradient(red, blue)"),
        vec!["a.png".to_string()]
    );

    let mut assets = AssetStore::new(None);
    let data = format!("data:image/svg+xml;base64,{}", base64_svg());
    assert!(assets.image(&data).is_some());
}

fn base64_svg() -> String {
    let s = "<svg xmlns='http://www.w3.org/2000/svg' width='8' height='8'><circle cx='4' cy='4' r='3'/></svg>";
    // Minimal base64 encoder for ASCII input.
    const CHARS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let bytes = s.as_bytes();
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(CHARS[((n >> 18) & 63) as usize] as char);
        out.push(CHARS[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 { CHARS[((n >> 6) & 63) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { CHARS[(n & 63) as usize] as char } else { '=' });
    }
    out
}
