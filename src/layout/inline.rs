//! Inline formatting: interleaves wrapped text runs and inline-level element
//! boxes into line boxes inside a block container.

use markup5ever_rcdom::Handle;

use crate::css::{compute_style, ComputedStyle, CssVariables, Display, TextAlign, Visibility};
use crate::html::{self, NodeData};
use crate::layout::{resolve, text_options, LayoutBox, LayoutContext, PixelPoint, PixelRect, PixelSize};
use crate::render::font as font_sys;

type Sheet = crate::css::parser::StyleSheet;

struct Flow<'a> {
    ctx: &'a LayoutContext,
    stylesheets: &'a [Sheet],
    content_rect: PixelRect,
    parent_style: &'a ComputedStyle,
    parent_vars: &'a CssVariables,
    abspos_containing: PixelRect,
    element: &'a Handle,
    boxes: Vec<LayoutBox>,
    y: f32,
    prev_margin_bottom: f32,
    prev_collapsed: bool,
    line: Vec<Piece>,
    line_width: f32,
    line_height: f32,
    element_index: usize,
}

enum Piece {
    Text(String),
    Box(LayoutBox),
}

/// Lay out a block container's children (including text nodes) with inline
/// flow. Returns `(boxes, final_y)` where `final_y` is the bottom of the last
/// line/block in flow.
pub(crate) fn layout_inline_flow(
    element: &Handle,
    content_rect: PixelRect,
    ctx: &LayoutContext,
    stylesheets: &[Sheet],
    parent_style: &ComputedStyle,
    parent_vars: &CssVariables,
    abspos_containing: PixelRect,
) -> (Vec<LayoutBox>, f32) {
    let font_px = parent_font_px(parent_style, ctx, content_rect.width());
    let mut flow = Flow {
        ctx,
        stylesheets,
        content_rect,
        parent_style,
        parent_vars,
        abspos_containing,
        element,
        boxes: Vec::new(),
        y: content_rect.origin.y,
        prev_margin_bottom: 0.0,
        prev_collapsed: false,
        line: Vec::new(),
        line_width: 0.0,
        line_height: super::line_height_px(parent_style, font_px),
        element_index: 0,
    };
    process_children(&html::children(element), &mut flow);
    flush_line(&mut flow);
    (flow.boxes, flow.y)
}

fn parent_font_px(style: &ComputedStyle, ctx: &LayoutContext, width: f32) -> f32 {
    style.font_size.to_px(
        ctx.root_font_size,
        ctx.root_font_size,
        ctx.viewport_width,
        ctx.viewport_height,
        width,
    )
}

fn flush_line(flow: &mut Flow) {
    if flow.line.is_empty() {
        flow.line_height = super::line_height_px(flow.parent_style, parent_font_px(flow.parent_style, flow.ctx, flow.content_rect.width()));
        return;
    }
    let font_px = parent_font_px(flow.parent_style, flow.ctx, flow.content_rect.width());
    let opts = text_options(flow.parent_style, font_px, flow.content_rect.width(), flow.ctx);
    let extra = (flow.content_rect.width() - flow.line_width).max(0.0);
    let (start_x, gap) = match flow.parent_style.text_align {
        TextAlign::Left => (flow.content_rect.origin.x, 0.0),
        TextAlign::Center => (flow.content_rect.origin.x + extra / 2.0, 0.0),
        TextAlign::Right => (flow.content_rect.origin.x + extra, 0.0),
        TextAlign::Justify => {
            let gaps = flow.line.len().saturating_sub(1);
            (flow.content_rect.origin.x, if gaps > 0 { extra / gaps as f32 } else { 0.0 })
        }
    };
    let mut x = start_x;
    for piece in flow.line.drain(..) {
        match piece {
            Piece::Text(text) => {
                let w = font_sys::measure_line(&text, &opts);
                let mut b = LayoutBox::new(
                    flow.element.clone(),
                    PixelRect::new(PixelPoint::new(x, flow.y), PixelSize::new(w.max(0.0), flow.line_height)),
                    flow.parent_style.clone(),
                    flow.parent_vars.clone(),
                );
                b.text_run = Some(text);
                b.anonymous = true;
                flow.boxes.push(b);
                x += w + gap;
            }
            Piece::Box(mut b) => {
                b.rect.origin.x = x;
                // Align the bottom of inline boxes near the text baseline.
                b.rect.origin.y = flow.y + (flow.line_height - b.rect.height()).max(0.0) * 0.8;
                let w = b.rect.width();
                flow.boxes.push(b);
                x += w + gap;
            }
        }
    }
    flow.line_width = 0.0;
    flow.line_height = super::line_height_px(flow.parent_style, font_px);
    flow.y += flow.line_height;
}

fn process_children(nodes: &[Handle], flow: &mut Flow) {
    let parent_font_px = parent_font_px(flow.parent_style, flow.ctx, flow.content_rect.width());
    let opts = text_options(flow.parent_style, parent_font_px, flow.content_rect.width(), flow.ctx);
    let pre = flow.parent_style.white_space.contains("pre");

    for node in nodes {
        match &node.data {
            NodeData::Text { contents } => {
                let text = contents.borrow();
                for token in split_inline_words(&text, pre) {
                    if token.chars().all(char::is_whitespace) {
                        if flow.line.is_empty() {
                            continue; // collapse leading whitespace on a line
                        }
                        if matches!(flow.line.last(), Some(Piece::Text(t)) if t.ends_with(char::is_whitespace)) {
                            continue; // collapse consecutive whitespace
                        }
                    }
                    let w = font_sys::measure_line(&token, &opts);
                    if flow.line_width + w > flow.content_rect.width() && !flow.line.is_empty() {
                        // Drop trailing whitespace before wrapping.
                        if let Some(Piece::Text(t)) = flow.line.last_mut() {
                            let trimmed = t.trim_end().to_string();
                            let old_w = font_sys::measure_line(t, &opts);
                            let new_w = font_sys::measure_line(&trimmed, &opts);
                            flow.line_width -= old_w - new_w;
                            if trimmed.is_empty() {
                                flow.line.pop();
                            } else {
                                *t = trimmed;
                            }
                        }
                        flush_line(flow);
                    }
                    match flow.line.last_mut() {
                        Some(Piece::Text(t)) => t.push_str(&token),
                        _ => flow.line.push(Piece::Text(token)),
                    }
                    flow.line_width += w;
                }
            }
            NodeData::Element { .. } => {
                if html::tag_name(node).as_deref() == Some("br") {
                    flush_line(flow);
                    continue;
                }
                let index = flow.element_index;
                flow.element_index += 1;
                let siblings: Vec<Handle> = nodes
                    .iter()
                    .filter(|n| html::is_element(n))
                    .cloned()
                    .collect();
                let (style, vars) = compute_style(
                    node,
                    flow.stylesheets,
                    Some(flow.parent_style),
                    flow.parent_vars,
                    index,
                    &siblings,
                    flow.ctx.root_font_size,
                    &flow.ctx.style_overrides,
                );
                if style.display == Display::None || style.visibility == Visibility::Hidden {
                    continue;
                }
                if style.display == Display::Contents {
                    process_children(&html::children(node), flow);
                    continue;
                }

                let font_px = style.font_size.to_px(
                    flow.ctx.root_font_size,
                    flow.ctx.root_font_size,
                    flow.ctx.viewport_width,
                    flow.ctx.viewport_height,
                    flow.content_rect.width(),
                );
                let margin_l = resolve(style.margin.left.clone(), font_px, flow.ctx, flow.content_rect.width());
                let margin_r = resolve(style.margin.right.clone(), font_px, flow.ctx, flow.content_rect.width());
                let margin_t = resolve(style.margin.top.clone(), font_px, flow.ctx, flow.content_rect.width());
                let margin_b = resolve(style.margin.bottom.clone(), font_px, flow.ctx, flow.content_rect.width());

                if style.position == crate::css::Position::Absolute {
                    flush_line(flow);
                    let rect = PixelRect::new(
                        PixelPoint::new(flow.content_rect.origin.x + margin_l, flow.y + margin_t),
                        PixelSize::new(0.0, 0.0),
                    );
                    let b = super::layout_element_box(
                        node, style, vars, rect, flow.ctx, flow.stylesheets,
                        flow.abspos_containing, index, true, None,
                    );
                    flow.boxes.push(b);
                    continue;
                }

                if !style.display.is_inline_level() {
                    // Block-level child: flush inline line, then stack.
                    flush_line(flow);
                    let collapsed_top = if flow.prev_collapsed {
                        super::collapse_margins(flow.prev_margin_bottom, margin_t)
                    } else {
                        margin_t
                    };
                    let width = match &style.width {
                        crate::css::Length::Auto => (flow.content_rect.width() - margin_l - margin_r).max(0.0),
                        _ => flow.content_rect.width(), // explicit width resolved in layout_element_box
                    };
                    let rect = PixelRect::new(
                        PixelPoint::new(flow.content_rect.origin.x + margin_l, flow.y + collapsed_top),
                        PixelSize::new(width, 0.0),
                    );
                    let b = super::layout_element_box(
                        node, style, vars, rect, flow.ctx, flow.stylesheets,
                        flow.abspos_containing, index, true, None,
                    );
                    flow.y = b.rect.max_y();
                    flow.boxes.push(b);
                    flow.prev_margin_bottom = margin_b;
                    flow.prev_collapsed = true;
                    continue;
                }

                // Inline-level child: build its box with shrink-to-fit width.
                let rect = PixelRect::new(
                    PixelPoint::new(flow.content_rect.origin.x, flow.y),
                    PixelSize::new(0.0, 0.0),
                );
                let b = super::layout_element_box(
                    node, style.clone(), vars, rect, flow.ctx, flow.stylesheets,
                    flow.abspos_containing, index, true, None,
                );
                let w = b.rect.width() + margin_l + margin_r;
                let bh = b.rect.height();
                if flow.line_width + w > flow.content_rect.width() && !flow.line.is_empty() {
                    flush_line(flow);
                }
                flow.line.push(Piece::Box(b));
                flow.line_width += w;
                flow.line_height = flow.line_height.max(bh + margin_t + margin_b);
            }
            _ => {}
        }
    }
}

fn split_inline_words(s: &str, pre: bool) -> Vec<String> {
    if pre {
        return s.split_inclusive('\n').map(|p| p.to_string()).collect();
    }
    let mut out = Vec::new();
    let mut token = String::new();
    for c in s.chars() {
        if c.is_whitespace() {
            if !token.is_empty() {
                out.push(std::mem::take(&mut token));
            }
            out.push(" ".to_string());
        } else {
            token.push(c);
        }
    }
    if !token.is_empty() {
        out.push(token);
    }
    out
}
