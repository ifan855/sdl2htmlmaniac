//! Integration tests for the layout engine.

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
fn block_layout_stacks_children() {
    let root = layout_of(
        "<body><div id='a' style='height: 50px'></div><div id='b' style='height: 30px'></div></body>",
        "",
    );
    let a = find(&root, "a");
    let b = find(&root, "b");
    // The UA stylesheet gives <body> the browser-default 8px margin.
    assert_eq!(a.rect.origin.y, 8.0);
    assert!((b.rect.origin.y - 58.0).abs() < 1e-4, "b starts below a");
    assert!((a.rect.width() - 784.0).abs() < 1e-4, "auto width fills viewport minus body margins");
}

#[test]
fn block_margins_and_padding() {
    let root = layout_of(
        "<body><div id='a' style='margin: 10px; padding: 5px; height: 40px'></div></body>",
        "",
    );
    let a = find(&root, "a");
    // body's default 8px margin shifts the 10px element margin to 18px.
    assert!((a.rect.origin.x - 18.0).abs() < 1e-4);
    // Vertically the child's 10px margin-top collapses through body's 8px:
    // the collapsed margin is the max (10px), like every browser.
    assert!((a.rect.origin.y - 10.0).abs() < 1e-4, "got {}", a.rect.origin.y);
    assert!((a.rect.width() - 764.0).abs() < 1e-4, "width = viewport - 2*body margin - 2*margin");
    // Content-box: 40px of content height plus 2*5px padding.
    assert!((a.rect.height() - 50.0).abs() < 1e-4, "got {}", a.rect.height());
}

#[test]
fn min_max_width_clamping() {
    let root = layout_of(
        "<body><div id='a' style='max-width: 300px'></div><div id='b' style='min-width: 900px'></div></body>",
        "",
    );
    let a = find(&root, "a");
    let b = find(&root, "b");
    assert!((a.rect.width() - 300.0).abs() < 1e-4, "max-width clamps");
    assert!((b.rect.width() - 900.0).abs() < 1e-4, "min-width raises");
}

#[test]
fn flex_row_grows_items() {
    let root = layout_of(
        "<body><div id='row' style='display: flex'><div id='x' style='flex: 1'></div><div id='y' style='flex: 3'></div></div></body>",
        "",
    );
    let x = find(&root, "x");
    let y = find(&root, "y");
    // 784px of content (viewport minus body's default 8px margins) split 1:3
    let content = 784.0;
    assert!((x.rect.width() - content / 4.0).abs() < 1.0, "x width {}", x.rect.width());
    assert!((y.rect.width() - content * 3.0 / 4.0).abs() < 1.0, "y width {}", y.rect.width());
    assert!((y.rect.origin.x - (8.0 + content / 4.0)).abs() < 1.0);
    // Same row.
    assert!((x.rect.origin.y - y.rect.origin.y).abs() < 1e-4);
}

#[test]
fn grid_implicit_rows_place_all_items() {
    // Regression: items beyond the number of explicit rows used to be
    // silently dropped (the demo's 6-item grid only showed 3).
    let html = "<body><div id='grid' style='display: grid; grid-template-columns: 1fr 1fr 1fr; gap: 10px'>"
        .to_string()
        + &"<div class='i'>1</div>".repeat(6)
        + "</div></body>";
    let root = layout_of(&html, "");

    let items: Vec<&sdl2htmlmaniac::layout::LayoutBox> = root
        .children
        .iter()
        .flat_map(|c| c.children.iter())
        .filter(|c| html::get_classes(&c.element).contains(&"i".to_string()))
        .collect();
    assert_eq!(items.len(), 6, "all six items laid out");

    let row0: Vec<f32> = items.iter().take(3).map(|b| b.rect.origin.y).collect();
    let row1: Vec<f32> = items.iter().skip(3).map(|b| b.rect.origin.y).collect();
    let (min0, max0) = (row0.iter().cloned().fold(f32::MAX, f32::min), row0.iter().cloned().fold(f32::MIN, f32::max));
    let (min1, max1) = (row1.iter().cloned().fold(f32::MAX, f32::min), row1.iter().cloned().fold(f32::MIN, f32::max));
    assert!((max0 - min0).abs() < 1e-4, "row 0 aligned");
    assert!((max1 - min1).abs() < 1e-4, "row 1 aligned");
    assert!(min1 > max0, "row 1 below row 0");
    assert!(items.iter().all(|b| b.rect.height() > 0.0), "implicit rows are content-sized, not zero");
}

#[test]
fn grid_column_gap() {
    let root = layout_of(
        "<body><div id='grid' style='display: grid; grid-template-columns: 1fr 1fr; gap: 10px 40px'><div class='i'>a</div><div class='i'>b</div><div class='i'>c</div><div class='i'>d</div></div></body>",
        "",
    );
    let grid = find(&root, "grid");
    let items: Vec<&sdl2htmlmaniac::layout::LayoutBox> = grid
        .children
        .iter()
        .filter(|c| html::has_class(&c.element, "i"))
        .collect();
    assert_eq!(items.len(), 4);
    let col_gap = items[1].rect.origin.x - (items[0].rect.origin.x + items[0].rect.width());
    assert!((col_gap - 40.0).abs() < 1.0, "column gap {}", col_gap);
    let row_gap = items[2].rect.origin.y - (items[0].rect.origin.y + items[0].rect.height());
    assert!((row_gap - 10.0).abs() < 1.0, "row gap {}", row_gap);
}

#[test]
fn hidden_elements_are_skipped_without_holes() {
    // display:none items must not leave holes in grid auto-placement.
    let root = layout_of(
        "<body><div id='g' style='display: grid; grid-template-columns: 1fr 1fr 1fr'><div class='i'>1</div><div class='hidden' style='display: none'>2</div><div class='i'>3</div><div class='i'>4</div></div></body>",
        "",
    );
    let grid = find(&root, "g");
    let items: Vec<&sdl2htmlmaniac::layout::LayoutBox> = grid
        .children
        .iter()
        .filter(|c| html::has_class(&c.element, "i"))
        .collect();
    assert_eq!(items.len(), 3, "hidden item not laid out");
    // The three visible items must be contiguous in the first row — the
    // hidden item left no hole (previously item #2 stayed in column 2 and
    // #3 wrapped to the next row).
    for item in &items {
        assert!((item.rect.origin.y - items[0].rect.origin.y).abs() < 1e-4, "same row");
    }
    assert!(items[1].rect.origin.x > items[0].rect.origin.x, "col 1 filled");
    assert!(items[2].rect.origin.x > items[1].rect.origin.x, "col 2 filled");
}

#[test]
fn text_elements_get_content_height() {
    // Regression: elements with only text used to collapse to zero height.
    let root = layout_of(
        "<body><p id='t'>Hello world this is a paragraph of text</p></body>",
        "",
    );
    let t = find(&root, "t");
    assert!(t.rect.height() > 0.0, "text content produces height");
    assert!(t.rect.height() < 200.0, "single line stays small: {}", t.rect.height());
}

#[test]
fn long_text_wraps_into_multiple_lines() {
    let short = layout_of("<body><p id='t'>Hi</p></body>", "");
    let long = layout_of(
        "<body><p id='t' style='width: 200px'>word word word word word word word word word word word word word word word word</p></body>",
        "",
    );
    let s = find(&short, "t");
    let l = find(&long, "t");
    assert!(
        l.rect.height() > s.rect.height() + 1.0,
        "wrapped text is taller: {} vs {}",
        l.rect.height(),
        s.rect.height()
    );
}

#[test]
fn display_none_removes_element() {
    let root = layout_of(
        "<body><div id='gone' style='display: none'>x</div><div id='here'>y</div></body>",
        "",
    );
    fn walk(b: &sdl2htmlmaniac::layout::LayoutBox, id: &str) -> bool {
        if html::get_id(&b.element).as_deref() == Some(id) {
            return true;
        }
        b.children.iter().any(|c| walk(c, id))
    }
    assert!(!walk(&root, "gone"));
    assert!(walk(&root, "here"));
}

#[test]
fn inherited_color_cascades() {
    let root = layout_of(
        "<body><div id='p' style='color: rgb(10, 20, 30)'><p id='c'>x</p></div></body>",
        "",
    );
    let c = find(&root, "c");
    assert_eq!(c.style.color, sdl2htmlmaniac::css::Color::rgb(10, 20, 30));
}

// ---------------------------------------------------------------------------
// Spacing regressions: the engine used to butt boxes and text against each
// other ("as if they had a negative margin").
// ---------------------------------------------------------------------------

#[test]
fn inline_block_margins_space_boxes_apart() {
    let root = layout_of(
        "<body><div id='row'>\
           <span id='a' class='c' style='display: inline-block; width: 50px; height: 40px'>a</span>\
           <span id='b' class='c' style='display: inline-block; width: 50px; height: 40px'>b</span>\
         </div></body>",
        ".c { margin: 0 12px; }",
    );
    let a = find(&root, "a");
    let b = find(&root, "b");
    // a's right margin (12) plus b's left margin (12) must both be paid.
    let gap = b.rect.origin.x - (a.rect.origin.x + a.rect.width());
    assert!(
        (gap - 24.0).abs() < 1.0,
        "inline-block margins keep boxes apart, gap = {}",
        gap
    );
}

#[test]
fn inline_block_top_margin_pushes_the_box_down() {
    let root = layout_of(
        "<body><div id='row'>\
           <span id='a' style='display: inline-block; width: 40px; height: 30px; margin-top: 10px'>a</span>\
         </div></body>",
        "",
    );
    let row = find(&root, "row");
    let a = find(&root, "a");
    let offset = a.rect.origin.y - row.rect.origin.y;
    assert!(offset >= 9.0, "inline-block honours margin-top, got {}", offset);
}

#[test]
fn text_after_a_block_keeps_the_block_bottom_margin() {
    let root = layout_of(
        "<body><div id='wrap'>\
           <div id='head' style='height: 20px; margin-bottom: 30px'></div>trailing text\
         </div></body>",
        "",
    );
    let head = find(&root, "head");
    let wrap = find(&root, "wrap");
    let text_box = wrap
        .children
        .iter()
        .find(|c| c.anonymous && c.text_run.is_some())
        .expect("the trailing text became an anonymous line box");
    let gap = text_box.rect.origin.y - (head.rect.origin.y + head.rect.height());
    assert!(
        (gap - 30.0).abs() < 1.0,
        "text starts after the block's bottom margin, gap = {}",
        gap
    );
}

#[test]
fn paragraphs_keep_their_ua_margins() {
    let root = layout_of("<body><p id='a'>one</p><p id='b'>two</p></body>", "");
    let a = find(&root, "a");
    let b = find(&root, "b");
    let gap = b.rect.origin.y - (a.rect.origin.y + a.rect.height());
    // `p { margin: 1em 0 }` collapses to a single 1em gap at the default size.
    assert!(gap >= 15.0, "paragraphs are separated by ~1em, gap = {}", gap);
}

#[test]
fn line_boxes_cover_the_font() {
    let root = layout_of(
        "<body><p id='t' style='font-size: 20px'>Hxg</p></body>",
        "",
    );
    let t = find(&root, "t");
    assert!(
        t.rect.height() >= 20.0,
        "a line box is never shorter than the font size, got {}",
        t.rect.height()
    );
}

#[test]
fn explicit_line_height_is_honoured() {
    let normal = layout_of("<body><p id='t'>one line</p></body>", "");
    let loose = layout_of(
        "<body><p id='t' style='line-height: 3'>one line</p></body>",
        "",
    );
    let n = find(&normal, "t").rect.height();
    let l = find(&loose, "t").rect.height();
    assert!(
        l > n * 2.0,
        "line-height: 3 triples the line box: {} vs {}",
        l,
        n
    );
}

#[test]
fn demo_document_lays_out() {
    let source = include_str!("../assets/demo.html");
    let dom = html::parse_html(source);
    let start = source.find("<style>").expect("demo has a style block") + "<style>".len();
    let end = source[start..].find("</style>").expect("style block closes") + start;
    let sheets = vec![StyleSheet::parse(&source[start..end])];
    assert!(
        !sheets[0].rules.is_empty(),
        "demo stylesheet produced rules"
    );
    let ctx = LayoutContext {
        viewport_width: 1280.0,
        viewport_height: 900.0,
        root_font_size: 16.0,
        ..Default::default()
    };
    let root = layout_document(&dom.document, &sheets, &ctx);
    assert!(
        root.rect.height() > 500.0,
        "demo page is tall, got {}",
        root.rect.height()
    );
}

#[test]
fn auto_margins_centre_a_block() {
    let root = layout_of(
        "<body><div id='c' style='width: 400px; margin: 0 auto; height: 20px'></div></body>",
        "",
    );
    let c = find(&root, "c");
    // 800px viewport, 400px box: 200px of free space on each side.
    assert!(
        (c.rect.origin.x - 200.0).abs() < 1.0,
        "margin: 0 auto centres the box, x = {}",
        c.rect.origin.x
    );
}

#[test]
fn max_width_column_is_centred_by_auto_margins() {
    let root = layout_of(
        "<body><div id='c' style='max-width: 500px; margin: 0 auto; height: 20px'></div></body>",
        "",
    );
    let c = find(&root, "c");
    assert!((c.rect.width() - 500.0).abs() < 1.0, "max-width clamps");
    assert!(
        (c.rect.origin.x - 150.0).abs() < 1.0,
        "clamped column is centred, x = {}",
        c.rect.origin.x
    );
}
