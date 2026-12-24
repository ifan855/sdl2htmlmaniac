//! Diagnostic layout checks vs browser expectations (temporary).

use sdl2htmlmaniac::css::parser::StyleSheet;
use sdl2htmlmaniac::html;
use sdl2htmlmaniac::layout::{layout_document, LayoutContext};

fn layout_of(html: &str, css: &str) -> sdl2htmlmaniac::layout::LayoutBox {
    let dom = html::parse_html(html);
    let sheets = vec![StyleSheet::parse(css)];
    let ctx = LayoutContext {
        viewport_width: 800.0,
        viewport_height: 600.0,
        root_font_size: 16.0,
        ..Default::default()
    };
    layout_document(&dom.document, &sheets, &ctx)
}

fn find<'a>(
    root: &'a sdl2htmlmaniac::layout::LayoutBox,
    id: &str,
) -> &'a sdl2htmlmaniac::layout::LayoutBox {
    fn walk<'a>(
        b: &'a sdl2htmlmaniac::layout::LayoutBox,
        id: &str,
    ) -> Option<&'a sdl2htmlmaniac::layout::LayoutBox> {
        if html::get_id(&b.element).as_deref() == Some(id) {
            return Some(b);
        }
        b.children.iter().find_map(|c| walk(c, id))
    }
    walk(root, id).expect("element with id not laid out")
}

#[test]
fn diag_ua_margins() {
    // body margin 8px (html UA in browsers: body 8px), h1 margins 0.67em*32
    let root = layout_of(
        "<body><h1 id='h'>Title</h1><p id='p1'>One</p><p id='p2'>Two</p></body>",
        "",
    );
    let h = find(&root, "h");
    let p1 = find(&root, "p1");
    let p2 = find(&root, "p2");
    println!("h1 y={} h={}", h.rect.origin.y, h.rect.height());
    println!("p1 y={}", p1.rect.origin.y);
    println!("p2 y={}", p2.rect.origin.y);
    // Firefox: body margin 8, h1 margin-top 21.44 => h1 y = 29.44 (plus its content)
    // p1 margin 16 collapses with h1 margin-bottom 21.44 => gap 21.44
    // p2 same => y diff 16+16 = 32? no: p margins collapse between siblings -> 16
    let gap_h_to_p1 = p1.rect.origin.y - (h.rect.origin.y + h.rect.height());
    println!("gap h1->p1 = {}", gap_h_to_p1);
    let gap_p1_p2 = p2.rect.origin.y - (p1.rect.origin.y + p1.rect.height());
    println!("gap p1->p2 = {}", gap_p1_p2);
    let h1_y = h.rect.origin.y;
    println!("body->h1 offset = {}", h1_y);
}

#[test]
fn diag_parent_child_collapse() {
    // Parent with no border/padding: child's margin collapses through parent.
    let root = layout_of(
        "<body><div id='wrap'><p id='p'>text</p></div><div id='next'>after</div></body>",
        "div#wrap { margin: 30px 0; background: #eee; } div#next { margin: 20px 0; }",
    );
    let wrap = find(&root, "wrap");
    let next = find(&root, "next");
    println!("wrap y={} h={}", wrap.rect.origin.y, wrap.rect.height());
    println!("next y={}", next.rect.origin.y);
    // Firefox: p margin-top 16 collapses with wrap margin-top 30 -> wrap starts at 30
    // wrap height = p height (text 1 line ~19px), no extra.
    // between wrap and next: max(30, 20)=30
    let gap = next.rect.origin.y - (wrap.rect.origin.y + wrap.rect.height());
    println!("gap wrap->next = {}", gap);
}

#[test]
fn diag_width_auto_block() {
    // A block div in body: width = viewport - 2*body margin.
    let root = layout_of("<body><div id='a'>x</div></body>", "");
    let a = find(&root, "a");
    println!("a x={} w={}", a.rect.origin.x, a.rect.width());
    // Firefox body margin 8 -> x=8, w=784
}

#[test]
fn diag_text_font() {
    // Check which family gets picked and measured width for a known string.
    use sdl2htmlmaniac::render::font::{measure_line, TextOptions};
    let opts = TextOptions {
        family: "sans-serif",
        weight: sdl2htmlmaniac::css::FontWeight::Normal,
        style: "normal",
        size: 16.0,
        max_width: 800.0,
        letter_spacing: 0.0,
        word_spacing: 0.0,
        text_transform: "none",
        white_space: "normal",
    };
    let w = measure_line("Hello World", &opts);
    println!("measured 'Hello World' at 16px sans-serif = {}", w);
    // Which file did the loader pick?
    let opts2 = TextOptions { family: "monospace", ..opts };
    let w2 = measure_line("Hello World", &opts2);
    println!("measured 'Hello World' at 16px monospace = {}", w2);
    // DejaVu Sans 16px: approx 86-88px. DejaVu Sans Mono: ~106px.
}
