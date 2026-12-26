//! Inline formatting: interleaves wrapped text runs and inline-level element
//! boxes into line boxes inside a block container.

use markup5ever_rcdom::Handle;

use crate::css::{
    compute_pseudo_style, compute_style, content_text, ComputedStyle, CssVariables, Display,
    TextAlign, Visibility,
};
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
    /// Out-of-flow float boxes (left/right) the current band must flow around.
    floats: Vec<FloatBox>,
    /// True while laying out the inside of a shrink-to-fit box (inline-block
    /// with `width: auto`, auto-width abs-pos). Such a box hugs its content,
    /// so inner `text-align` has no slack to distribute: lines must start at
    /// the content edge or the box measures wider than its text.
    shrink_wrap: bool,
}

/// A `float` box: the horizontal band it occupies.
struct FloatBox {
    side: String,
    top: f32,
    bottom: f32,
    width: f32,
}

impl<'a> Flow<'a> {
    /// Total left/right float width intersecting the band starting at `y`.
    fn float_insets_at(&self, y: f32) -> (f32, f32) {
        let mut left = 0.0;
        let mut right = 0.0;
        for float in &self.floats {
            if float.top <= y && y < float.bottom {
                match float.side.as_str() {
                    "left" => left += float.width,
                    _ => right += float.width,
                }
            }
        }
        (left, right)
    }

    /// Width available to a line starting at the current flow position.
    fn line_limit(&self) -> f32 {
        let (left, right) = self.float_insets_at(self.y);
        (self.content_rect.width() - left - right).max(1.0)
    }

    /// First y that is clear of the floats named by `clear`.
    fn clear_offset(&self, clear: &str) -> f32 {
        let mut y = 0.0f32;
        for float in &self.floats {
            let affected = match clear {
                "left" | "inline-start" => float.side == "left",
                "right" | "inline-end" => float.side == "right",
                _ => true,
            };
            if affected {
                y = y.max(float.bottom);
            }
        }
        y
    }

    /// A block sibling leaves its bottom margin pending so that it can collapse
    /// with the next block's top margin. Inline content cannot collapse margins,
    /// so the pending space has to be consumed before the first piece of the
    /// following line — otherwise text butts straight against the box above it.
    fn settle_pending_margin(&mut self) {
        if self.prev_collapsed && self.prev_margin_bottom != 0.0 {
            self.y += self.prev_margin_bottom;
        }
        self.prev_collapsed = false;
        self.prev_margin_bottom = 0.0;
    }
}

enum Piece {
    Text(String),
    Box(LayoutBox),
}

/// How much room one line piece takes, split into the outer (margin box) width
/// used for alignment and the margins paid when the piece is placed.
struct LineMetric {
    outer_width: f32,
    margin_left: f32,
    margin_right: f32,
    margin_top: f32,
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
    shrink_wrap: bool,
) -> (Vec<LayoutBox>, f32) {
    let font_px = parent_font_px(parent_style, ctx, content_rect.width());
    // Multi-column containers: children are laid out at column width and then
    // distributed into columns once their heights are known.
    let multicol = super::multicol_columns(parent_style, content_rect, ctx, parent_font_px(parent_style, ctx, content_rect.width()));
    let layout_rect = match &multicol {
        Some(m) => PixelRect::new(
            content_rect.origin,
            PixelSize::new(m.width, content_rect.size.height),
        ),
        None => content_rect,
    };
    let mut flow = Flow {
        ctx,
        stylesheets,
        content_rect: layout_rect,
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
        floats: Vec::new(),
        shrink_wrap,
    };
    place_pseudo(element, "before", &mut flow);
    process_children(&html::children(element), &mut flow);
    place_pseudo(element, "after", &mut flow);
    flush_line(&mut flow);
    match multicol {
        Some(m) => super::columnize(flow.boxes, content_rect, flow.y, &m),
        None => (flow.boxes, flow.y),
    }
}

/// The element's element-siblings plus its index among them.
fn element_siblings(element: &Handle) -> (Vec<Handle>, usize) {
    match html::element_parent_handle(element) {
        Some(parent) => {
            let siblings: Vec<Handle> = html::children(&parent)
                .into_iter()
                .filter(|h| html::is_element(h))
                .collect();
            let index = siblings
                .iter()
                .position(|h| std::rc::Rc::ptr_eq(h, element))
                .unwrap_or(0);
            (siblings, index)
        }
        None => (vec![element.clone()], 0),
    }
}

/// Build the box for a generated `::before` / `::after` pseudo-element.
fn pseudo_layout_box(element: &Handle, pseudo: &str, flow: &mut Flow) -> Option<LayoutBox> {
    let (siblings, index) = element_siblings(element);
    let style = compute_pseudo_style(
        element,
        pseudo,
        flow.stylesheets,
        flow.parent_style,
        flow.parent_vars,
        &siblings,
        index,
        flow.ctx.root_font_size,
    )?;
    if style.display == Display::None {
        return None;
    }
    let text = content_text(&style, element).unwrap_or_default();
    let font_px = style.font_size.to_px(
        flow.ctx.root_font_size,
        flow.ctx.root_font_size,
        flow.ctx.viewport_width,
        flow.ctx.viewport_height,
        flow.content_rect.width().max(1.0),
    );
    let opts = super::text_options(&style, font_px, flow.content_rect.width(), flow.ctx);
    let text_width = if text.is_empty() {
        0.0
    } else {
        font_sys::measure_line(&text, &opts)
    };
    let width = match &style.width {
        crate::css::Length::Auto | crate::css::Length::None => text_width,
        length => resolve(length.clone(), font_px, flow.ctx, flow.content_rect.width()),
    };
    let height = match &style.height {
        crate::css::Length::Auto | crate::css::Length::None => {
            if text.is_empty() {
                0.0
            } else {
                super::line_height_px(&style, font_px)
            }
        }
        length => resolve(length.clone(), font_px, flow.ctx, flow.content_rect.width()),
    };
    if text.is_empty() && width <= 0.0 && height <= 0.0 {
        return None;
    }
    let mut b = LayoutBox::new(
        element.clone(),
        PixelRect::new(
            PixelPoint::new(flow.content_rect.origin.x, flow.y),
            PixelSize::new(width, height),
        ),
        style,
        flow.parent_vars.clone(),
    );
    if !text.is_empty() {
        b.text_run = Some(text);
    }
    b.pseudo = Some(pseudo.to_string());
    Some(b)
}

/// Lay out a pseudo-element as a block or inline box in the current flow.
fn place_pseudo(element: &Handle, pseudo: &str, flow: &mut Flow) {
    let Some(mut b) = pseudo_layout_box(element, pseudo, flow) else {
        return;
    };
    if b.style.display.is_inline_level() {
        let w = b.rect.width();
        if flow.line_width + w > flow.content_rect.width() && !flow.line.is_empty() {
            flush_line(flow);
        }
        flow.line_height = flow.line_height.max(b.rect.height());
        flow.line.push(Piece::Box(b));
        flow.line_width += w;
        return;
    }
    flush_line(flow);
    flow.settle_pending_margin();
    super::move_box_to(&mut b, flow.content_rect.origin.x, flow.y);
    flow.y = b.rect.max_y();
    flow.boxes.push(b);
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

    // Floats narrow the band this line lives in.
    let (float_left, float_right) = flow.float_insets_at(flow.y);
    let line_width = (flow.content_rect.width() - float_left - float_right).max(0.0);
    let extra = (line_width - flow.line_width).max(0.0);
    let base_x = flow.content_rect.origin.x + float_left;

    // Right-to-left writing mirrors the alignment keywords.
    let rtl = flow.parent_style.direction.eq_ignore_ascii_case("rtl");
    let align = if flow.shrink_wrap {
        // The box hugs its content: there is no extra space to give away,
        // so alignment must not push the text away from the content edge.
        TextAlign::Left
    } else if rtl {
        match flow.parent_style.text_align {
            TextAlign::Left => TextAlign::Right,
            TextAlign::Right => TextAlign::Left,
            other => other,
        }
    } else {
        flow.parent_style.text_align
    };
    let justify_gaps = !flow.shrink_wrap;
    let (mut start_x, gap) = match align {
        TextAlign::Left => (base_x, 0.0),
        TextAlign::Center => (base_x + extra / 2.0, 0.0),
        TextAlign::Right => (base_x + extra, 0.0),
        TextAlign::Justify => {
            let gaps = if justify_gaps { flow.line.len().saturating_sub(1) } else { 0 };
            (base_x, if gaps > 0 { extra / gaps as f32 } else { 0.0 })
        }
    };

    if flow.boxes.is_empty() {
        // `text-indent` shifts the first line of a block.
        let indent = resolve(
            flow.parent_style.text_indent.clone(),
            font_px,
            flow.ctx,
            flow.content_rect.width(),
        );
        if rtl {
            start_x -= indent;
        } else {
            start_x += indent;
        }
    }

    let mut pieces: Vec<Piece> = flow.line.drain(..).collect();
    // Collapsible trailing whitespace never paints and never creates a line
    // box: a space between `</label>` and a wrapped `<input>` used to spill
    // onto its own strut-height line, padding every field and pushing the
    // last one out of its container. Browsers drop it.
    while matches!(pieces.last(), Some(Piece::Text(t)) if t.chars().all(char::is_whitespace)) {
        pieces.pop();
    }
    if let Some(Piece::Text(t)) = pieces.last_mut() {
        let trimmed = t.trim_end().to_string();
        if trimmed.len() != t.len() {
            *t = trimmed;
        }
    }
    if pieces.is_empty() {
        flow.line_width = 0.0;
        flow.line_height = super::line_height_px(
            flow.parent_style,
            parent_font_px(flow.parent_style, flow.ctx, flow.content_rect.width()),
        );
        return;
    }
    let line_box_width = flow.content_rect.width();
    // Every piece occupies its full margin box in the line: the outer width
    // drives alignment, and the margins themselves are paid when the piece is
    // placed. Text has no margins; inline-level boxes keep theirs (this is what
    // spaces `display: inline-block` cards apart instead of butting them
    // together).
    let metrics: Vec<LineMetric> = pieces
        .iter()
        .map(|piece| match piece {
            Piece::Text(text) => LineMetric {
                outer_width: font_sys::measure_line(text, &opts),
                margin_left: 0.0,
                margin_right: 0.0,
                margin_top: 0.0,
            },
            Piece::Box(b) => {
                let box_font = b.font_px(flow.ctx);
                let margin_left =
                    resolve(b.style.margin.left.clone(), box_font, flow.ctx, line_box_width);
                let margin_right =
                    resolve(b.style.margin.right.clone(), box_font, flow.ctx, line_box_width);
                // `display: inline` boxes ignore vertical margins, inline-blocks
                // and inline-flex elements honour them.
                let margin_top = if b.style.display == Display::Inline {
                    0.0
                } else {
                    resolve(b.style.margin.top.clone(), box_font, flow.ctx, line_box_width)
                };
                LineMetric {
                    outer_width: b.rect.width() + margin_left + margin_right,
                    margin_left,
                    margin_right,
                    margin_top,
                }
            }
        })
        .collect();
    let total: f32 = metrics.iter().map(|m| m.outer_width).sum::<f32>()
        + gap * pieces.len().saturating_sub(1) as f32;

    // Real line-box model (CSS 2.1 §10.8): the baseline comes from font
    // metrics. Every inline piece contributes (above, below) extents around
    // the baseline; the line box is as tall as the widest pair. This makes
    // mixed font sizes, inline-block cards and empty inline-blocks align the
    // way a browser aligns them instead of sitting in hand-tuned offsets.
    let (strut_ascent, strut_descent) = font_sys::ascent_descent(
        &flow.parent_style.font_family,
        flow.parent_style.font_weight,
        &flow.parent_style.font_style,
        font_px,
    );
    // The strut's effective extents include the leading of the parent's
    // DECLARED line-height — not the line box height that inline pieces have
    // already grown (flow.line_height doubles as a running max during
    // collection; using it here double-counted tall inline-blocks into the
    // strut's leading).
    let declared_line_height = super::line_height_px(flow.parent_style, font_px);
    let strut_ink = strut_ascent + strut_descent;
    let strut_half_leading = ((declared_line_height - strut_ink) / 2.0).max(0.0);
    let strut_above = strut_ascent + strut_half_leading;
    let strut_below = strut_descent + strut_half_leading;

    // Extents of each piece around the line baseline, plus the y offset of
    // the piece's border-box top relative to the baseline (after placement).
    struct PieceAlign {
        above: f32,
        below: f32,
        top_from_baseline: f32,
    }
    let piece_aligns: Vec<PieceAlign> = pieces
        .iter()
        .zip(metrics.iter())
        .map(|(piece, metric)| match piece {
            Piece::Text(_) => PieceAlign {
                above: strut_above,
                below: strut_below,
                top_from_baseline: strut_ascent + strut_half_leading,
            },
            Piece::Box(b) => {
                let box_font = b.font_px(flow.ctx);
                let box_w = b.rect.width().max(1.0);
                let pad_t = resolve(b.style.padding.top.clone(), box_font, flow.ctx, box_w);
                let bor_t = resolve(b.style.border_width.top.clone(), box_font, flow.ctx, box_w);
                let pad_b = resolve(b.style.padding.bottom.clone(), box_font, flow.ctx, box_w);
                let bor_b = resolve(b.style.border_width.bottom.clone(), box_font, flow.ctx, box_w);
                if b.style.display == Display::Inline {
                    // Pure inline boxes: their text baseline sits on the line
                    // baseline (vertical padding/border do not grow the line).
                    let (a, d) = font_sys::ascent_descent(
                        &b.style.font_family,
                        b.style.font_weight,
                        &b.style.font_style,
                        box_font,
                    );
                    PieceAlign {
                        above: (a + pad_t + bor_t).max(a),
                        below: (d + pad_b + bor_b).max(d),
                        top_from_baseline: pad_t + bor_t + a,
                    }
                } else {
                    // Inline-block / inline-flex: baseline is the baseline of
                    // its last in-flow line — approximated by the first text
                    // line when the box has text, otherwise the bottom margin
                    // edge (the CSS rule for boxes with no line boxes).
                    let (a, d) = font_sys::ascent_descent(
                        &b.style.font_family,
                        b.style.font_weight,
                        &b.style.font_style,
                        box_font,
                    );
                    let has_text = b
                        .text_run
                        .as_ref()
                        .map(|t| !t.trim().is_empty())
                        .unwrap_or(false);
                    let inner_baseline = if has_text {
                        pad_t + bor_t + a
                    } else {
                        b.rect.height()
                    };
                    let mut above = metric.margin_top + inner_baseline;
                    let mut below = b.rect.height() + pad_b + bor_b - inner_baseline
                        + resolve(b.style.margin.bottom.clone(), box_font, flow.ctx, box_w);
                    // vertical-align: middle / top / bottom reposition the
                    // box relative to the line instead of sharing a baseline.
                    match b.style.vertical_align.trim().to_lowercase().as_str() {
                        "middle" => {
                            // Centre the box on (baseline - x-height/2);
                            // x-height ≈ 0.52em is close enough for layout.
                            let x_height = box_font * 0.52;
                            let centre = strut_ascent - x_height / 2.0;
                            let box_top = centre - (b.rect.height() + pad_t + bor_t) / 2.0;
                            above = box_top + b.rect.height() + pad_t + bor_t;
                            below = strut_below.max(
                                -(box_top) + b.rect.height() + pad_b + bor_b + resolve(
                                    b.style.margin.bottom.clone(), box_font, flow.ctx, box_w,
                                ),
                            );
                            return PieceAlign {
                                above,
                                below: below.max(0.0),
                                top_from_baseline: box_top + pad_t + bor_t * 0.0,
                            };
                        }
                        "top" => {
                            return PieceAlign {
                                above: strut_above.max(
                                    metric.margin_top + b.rect.height() + pad_t + bor_t,
                                ),
                                below: strut_below,
                                top_from_baseline: strut_above - metric.margin_top,
                            };
                        }
                        "bottom" => {
                            return PieceAlign {
                                above: strut_above,
                                below: strut_below.max(
                                    b.rect.height() + pad_b + bor_b
                                        + resolve(
                                            b.style.margin.bottom.clone(),
                                            box_font,
                                            flow.ctx,
                                            box_w,
                                        ),
                                ),
                                top_from_baseline: f32::MIN, // placed after the line height is known
                            };
                        }
                        _ => {}
                    }
                    PieceAlign {
                        above,
                        below: below.max(0.0),
                        // The border-box top sits `inner_baseline` above the
                        // line baseline: the top margin moves the margin box
                        // down without moving the baseline within the box.
                        top_from_baseline: inner_baseline,
                    }
                }
            }
        })
        .collect();

    let max_above = piece_aligns
        .iter()
        .map(|pa| pa.above)
        .fold(strut_above, f32::max);
    let max_below = piece_aligns
        .iter()
        .map(|pa| pa.below)
        .fold(strut_below, f32::max);
    let placed_line_height = (max_above + max_below).max(declared_line_height);
    let baseline_y = flow.y + max_above;

    let mut x = if rtl { start_x + total } else { start_x };
    for ((piece, metric), align) in pieces.into_iter().zip(metrics).zip(piece_aligns) {
        let width = metric.outer_width;
        if rtl {
            x -= width;
        }
        match piece {
            Piece::Text(text) => {
                let mut b = LayoutBox::new(
                    flow.element.clone(),
                    PixelRect::new(
                        PixelPoint::new(x, baseline_y - align.top_from_baseline),
                        PixelSize::new(width.max(0.0), align.above + align.below),
                    ),
                    flow.parent_style.clone(),
                    flow.parent_vars.clone(),
                );
                b.text_run = Some(text);
                b.anonymous = true;
                flow.boxes.push(b);
            }
            Piece::Box(mut b) => {
                // The box (and everything inside it) was built at the line's
                // left edge; move the whole subtree to where it actually sits.
                let box_font = b.font_px(flow.ctx);
                let margin_bottom = resolve(
                    b.style.margin.bottom.clone(),
                    box_font,
                    flow.ctx,
                    line_box_width,
                );
                let y = if (align.top_from_baseline - f32::MIN).abs() < 1.0 {
                    // vertical-align: bottom — bottom margin edge on the line
                    // box bottom.
                    baseline_y + max_below
                        - b.rect.height()
                        - pad_b_of(&b, flow)
                        - bor_b_of(&b, flow)
                        - margin_bottom
                } else {
                    baseline_y - align.top_from_baseline
                };
                let inner_x = if rtl { x + metric.margin_right } else { x + metric.margin_left };
                super::move_box_to(&mut b, inner_x, y);
                flow.boxes.push(b);
            }
        }
        x += if rtl { -(width + gap) } else { width + gap };
    }
    flow.line_width = 0.0;
    flow.line_height = super::line_height_px(flow.parent_style, font_px);
    flow.y += placed_line_height;
}

fn pad_b_of(b: &LayoutBox, flow: &Flow<'_>) -> f32 {
    resolve(
        b.style.padding.bottom.clone(),
        b.font_px(flow.ctx),
        flow.ctx,
        b.rect.width(),
    )
}

fn bor_b_of(b: &LayoutBox, flow: &Flow<'_>) -> f32 {
    resolve(
        b.style.border_width.bottom.clone(),
        b.font_px(flow.ctx),
        flow.ctx,
        b.rect.width(),
    )
}

/// `margin-left/right: auto` absorbs the leftover space on that side — the way
/// almost every page centres a content column with `margin: 0 auto`.
fn apply_auto_margins(b: &mut LayoutBox, flow: &Flow<'_>, margin_l: f32, margin_r: f32) {
    let auto_l = matches!(b.style.margin.left, crate::css::Length::Auto);
    let auto_r = matches!(b.style.margin.right, crate::css::Length::Auto);
    if !auto_l && !auto_r {
        return;
    }
    // Out-of-flow boxes resolve their auto margins to zero.
    if !b.style.float.trim().eq_ignore_ascii_case("none") {
        return;
    }
    let free = (flow.content_rect.width() - margin_l - margin_r - b.rect.width()).max(0.0);
    let dx = match (auto_l, auto_r) {
        (true, true) => free / 2.0,
        (true, false) => free,
        _ => 0.0,
    };
    if dx > 0.0 {
        super::translate_box(b, dx, 0.0);
    }
}

fn process_children(nodes: &[Handle], flow: &mut Flow) {
    let parent_font_px = parent_font_px(flow.parent_style, flow.ctx, flow.content_rect.width());
    let opts = text_options(flow.parent_style, parent_font_px, flow.content_rect.width(), flow.ctx);
    let pre = flow.parent_style.white_space.contains("pre");
    // `white-space: nowrap` (and `pre`) never wrap: the inline flow packs the
    // whole run into one line that the container clips. `<marquee>` relies on
    // this — its content used to wrap at the marquee's width instead of
    // scrolling as a single line.
    let no_wrap = flow.parent_style.white_space == "nowrap" || pre;

    for node in nodes {
        match &node.data {
            NodeData::Text { contents } => {
                let text = contents.borrow();
                for token in split_inline_words(&text, pre) {
                    let blank = token.chars().all(char::is_whitespace);
                    if !blank && flow.line.is_empty() {
                        // Text cannot collapse the bottom margin a preceding
                        // block left pending, so pay it before the line starts.
                        flow.settle_pending_margin();
                    }
                    if blank {
                        if flow.line.is_empty() {
                            continue; // collapse leading whitespace on a line
                        }
                        if matches!(flow.line.last(), Some(Piece::Text(t)) if t.ends_with(char::is_whitespace)) {
                            continue; // collapse consecutive whitespace
                        }
                    }
                    let w = font_sys::measure_line(&token, &opts);
                    let breakable = !no_wrap
                        && (flow.parent_style.word_break != "normal"
                            || matches!(
                                flow.parent_style.overflow_wrap.as_str(),
                                "anywhere" | "break-word"
                            ));
                    if breakable && w > flow.line_limit() && !token.trim().is_empty() {
                        for chunk in break_long_token(&token, &opts, flow.line_limit()) {
                            let chunk_width = font_sys::measure_line(&chunk, &opts);
                            if flow.line_width + chunk_width > flow.line_limit()
                                && !flow.line.is_empty()
                            {
                                flush_line(flow);
                            }
                            match flow.line.last_mut() {
                                Some(Piece::Text(t)) => t.push_str(&chunk),
                                _ => flow.line.push(Piece::Text(chunk)),
                            }
                            flow.line_width += chunk_width;
                        }
                        continue;
                    }
                    if !no_wrap && flow.line_width + w > flow.line_limit() && !flow.line.is_empty() {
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

                if matches!(style.position, crate::css::Position::Absolute | crate::css::Position::Fixed) {
                    flush_line(flow);
                    flow.settle_pending_margin();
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

                // `float: left|right` takes the element out of the flow and lets
                // the following lines and blocks flow beside it.
                let float_side = style.float.trim().to_lowercase();
                if float_side == "left" || float_side == "right" {
                    flush_line(flow);
                    flow.settle_pending_margin();
                    let (left_inset, right_inset) = flow.float_insets_at(flow.y);
                    let available = (flow.content_rect.width()
                        - left_inset
                        - right_inset
                        - margin_l
                        - margin_r)
                        .max(1.0);
                    let rect = PixelRect::new(
                        PixelPoint::new(flow.content_rect.origin.x, flow.y),
                        PixelSize::new(0.0, 0.0),
                    );
                    let mut b = super::layout_element_box(
                        node,
                        style.clone(),
                        vars,
                        rect,
                        flow.ctx,
                        flow.stylesheets,
                        flow.abspos_containing,
                        index,
                        true,
                        Some(available),
                    );
                    let mut top = flow.y + margin_t;
                    for existing in &flow.floats {
                        if existing.side == float_side
                            && existing.top <= top
                            && existing.bottom > top
                        {
                            top = existing.bottom;
                        }
                    }
                    let (left_now, right_now) = flow.float_insets_at(top);
                    let x = if float_side == "left" {
                        flow.content_rect.origin.x + left_now + margin_l
                    } else {
                        flow.content_rect.max_x() - right_now - margin_r - b.rect.width()
                    };
                    super::move_box_to(&mut b, x, top);
                    let bottom = top + b.rect.height() + margin_b;
                    let width = b.rect.width() + margin_l + margin_r;
                    flow.floats.push(FloatBox {
                        side: float_side,
                        top,
                        bottom,
                        width,
                    });
                    flow.boxes.push(b);
                    continue;
                }

                if !style.display.is_inline_level() {
                    // Block-level child: flush inline line, then stack.
                    flush_line(flow);

                    // `clear` drops the box below earlier floats.
                    let clear = style.clear.trim().to_lowercase();
                    if clear != "none" {
                        let offset = flow.clear_offset(&clear);
                        if offset > flow.y {
                            flow.y = offset;
                        }
                    }

                    // Collapse-through: our first in-flow block child's top
                    // margin merges with ours (CSS 2.1 §8.3.1), so the margin
                    // we pay above the box is the max of the whole chain. The
                    // child itself then sits at our content top edge.
                    let margin_t_eff = super::first_top_margin_escape(
                        node,
                        margin_t,
                        &style,
                        flow.ctx,
                        flow.stylesheets,
                        flow.content_rect.width(),
                        0,
                    );

                    // At the very top edge of a collapse-through parent the
                    // child's margin has already escaped us: no inner offset.
                    let parent_collapsible = super::can_collapse_through_top(
                        flow.parent_style,
                        flow.ctx,
                        flow.content_rect.width(),
                    );
                    let at_top_edge = parent_collapsible
                        && !flow.prev_collapsed
                        && (flow.y - flow.content_rect.origin.y).abs() < 0.5
                        && flow.boxes.is_empty();

                    let mut collapsed_top = if flow.prev_collapsed {
                        super::collapse_margins(flow.prev_margin_bottom, margin_t_eff)
                    } else if at_top_edge {
                        0.0
                    } else {
                        margin_t_eff
                    };
                    // An empty block (no children, no text) self-collapses:
                    // instead of paying top margin + zero height + pending
                    // bottom margin, the box contributes max(top, bottom).
                    let self_collapses = super::is_contentless(node)
                        && super::can_collapse_through_top(&style, flow.ctx, flow.content_rect.width())
                        && super::can_collapse_through_bottom(&style, flow.ctx, flow.content_rect.width());
                    if self_collapses {
                        collapsed_top = 0.0;
                    }
                    let (float_left, float_right) = flow.float_insets_at(flow.y + collapsed_top);
                    // A block box keeps its full width beside floats — only the
                    // line boxes inside it shorten (the engine used to narrow
                    // the block itself, painting backgrounds narrower than a
                    // browser would).
                    let width = match &style.width {
                        crate::css::Length::Auto => {
                            (flow.content_rect.width() - margin_l - margin_r).max(0.0)
                        }
                        _ => flow.content_rect.width(), // explicit width resolved in layout_element_box
                    };
                    let rect = PixelRect::new(
                        PixelPoint::new(
                            flow.content_rect.origin.x + margin_l,
                            flow.y + collapsed_top,
                        ),
                        PixelSize::new(width, 0.0),
                    );
                    let mut b = super::layout_element_box(
                        node, style.clone(), vars, rect, flow.ctx, flow.stylesheets,
                        flow.abspos_containing, index, true, None,
                    );
                    apply_auto_margins(&mut b, flow, margin_l, margin_r);
                    // A relative box is shifted visually by top/left, but the
                    // flow continues where the box would sit unshifted (the
                    // shift must not push following content down).
                    flow.y = if style.position == crate::css::Position::Relative {
                        flow.y + collapsed_top + b.rect.height()
                    } else {
                        b.rect.max_y()
                    };
                    flow.boxes.push(b);
                    // The bottom margin pending for the next sibling is ours
                    // combined with the last child's, when it collapses
                    // through our bottom edge.
                    let bottom_pending = if self_collapses {
                        margin_t_eff.max(margin_b)
                    } else {
                        super::last_bottom_margin_escape(
                            node,
                            margin_b,
                            &style,
                            flow.ctx,
                            flow.stylesheets,
                            flow.content_rect.width(),
                            0,
                        )
                    };
                    flow.prev_margin_bottom = bottom_pending;
                    flow.prev_collapsed = true;
                    continue;
                }

                if flow.line.is_empty() {
                    // An inline sibling also cannot collapse a pending margin.
                    flow.settle_pending_margin();
                }

                // Inline-level child: build its box with shrink-to-fit width.
                let rect = PixelRect::new(
                    PixelPoint::new(flow.content_rect.origin.x, flow.y),
                    PixelSize::new(0.0, 0.0),
                );
                let available = (flow.line_limit() - flow.line_width).max(1.0);
                let b = super::layout_element_box(
                    node, style.clone(), vars, rect, flow.ctx, flow.stylesheets,
                    flow.abspos_containing, index, true, Some(available),
                );
                let w = b.rect.width() + margin_l + margin_r;
                let bh = b.rect.height();
                if flow.line_width + w > flow.line_limit() && !flow.line.is_empty() {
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

/// Break an over-long word into chunks that fit `max_width`.
fn break_long_token(
    token: &str,
    opts: &crate::render::font::TextOptions,
    max_width: f32,
) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    for ch in token.chars() {
        current.push(ch);
        if font_sys::measure_line(&current, opts) > max_width && current.chars().count() > 1 {
            if let Some(last) = current.pop() {
                if !current.is_empty() {
                    out.push(std::mem::take(&mut current));
                }
                current.push(last);
            }
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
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
