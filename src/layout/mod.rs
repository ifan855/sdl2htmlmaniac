// Layout engine — computes positions and sizes for all elements.
// Supports: block/inline layout, flexbox, CSS Grid.
//
// Auto heights are content-based: text is measured (via the font subsystem)
// and wrapped at the available width, and element children stack naturally.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Instant;

use euclid::{Point2D, Rect, Size2D, Vector2D};
use markup5ever_rcdom::Handle;

use crate::css::{
    compute_style, AlignItems, BoxSizing, ComputedStyle, CssVariables, Display, FlexDirection,
    FlexWrap, JustifyContent, Length, Overflow, Position,
};
use crate::css::parser::StyleSheet;
pub(crate) mod inline;
pub(crate) mod replaced;
pub(crate) mod table;

use crate::assets::{AssetStore, DecodedImage};

impl std::fmt::Debug for AssetStore {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.debug_struct("AssetStore").field("base_dir", &self.base_dir).finish()
    }
}
use crate::html;
use crate::render::font as font_sys;

/// A rectangular region in pixels.
pub type PixelRect = Rect<f32, Pixel>;
pub type PixelPoint = Point2D<f32, Pixel>;
pub type PixelSize = Size2D<f32, Pixel>;
pub type PixelVector = Vector2D<f32, Pixel>;

// Marker type for pixel coordinates
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Pixel;

/// Layout context passed down during layout.
#[derive(Debug, Clone)]
pub struct LayoutContext {
    pub viewport_width: f32,
    pub viewport_height: f32,
    pub root_font_size: f32,
    /// Monotonic document epoch: bumped on every relayout so the renderer's
    /// effect/backdrop caches can tell stale composites from current ones.
    pub frame_epoch: u64,
    /// Per-element style overrides keyed by element pointer.
    /// Applied with the highest priority by `compute_style`; used for
    /// running CSS animations and IPC-driven transitions.
    pub style_overrides: HashMap<usize, Vec<(String, String)>>,
    /// Shared resource cache for images/SVG/video.
    pub assets: Rc<RefCell<AssetStore>>,
    /// Scroll offsets of `overflow: auto|scroll` boxes, keyed by element
    /// pointer. Filled in by the UI layer and read during layout.
    pub inner_scroll: Rc<RefCell<HashMap<usize, f32>>>,
}

impl Default for LayoutContext {
    fn default() -> Self {
        Self {
            viewport_width: 800.0,
            viewport_height: 600.0,
            root_font_size: 16.0,
            frame_epoch: 0,
            style_overrides: HashMap::new(),
            assets: Rc::new(RefCell::new(AssetStore::new(None))),
            inner_scroll: Rc::new(RefCell::new(HashMap::new())),
        }
    }
}

/// The result of laying out a single element.
#[derive(Debug, Clone)]
pub struct LayoutBox {
    /// The element this box represents
    pub element: Handle,
    /// Border box rect (includes padding and border, excludes margin)
    pub rect: PixelRect,
    /// Computed style
    pub style: ComputedStyle,
    /// Child boxes
    pub children: Vec<LayoutBox>,
    /// The CSS variables for this element (for inheritance)
    pub variables: CssVariables,
    /// Text for an anonymous inline run (not part of the DOM as its own text).
    pub text_run: Option<String>,
    /// Anonymous boxes paint text only (no background/border).
    pub anonymous: bool,
    /// Decoded image/video frame to paint for replaced elements.
    pub replaced_image: Option<Rc<DecodedImage>>,
    /// Decoded CSS background image/gradient to paint.
    pub background_image: Option<Rc<DecodedImage>>,
    /// List marker text to draw for `display: list-item`.
    pub list_marker: Option<String>,
    /// Containing block used to clamp `position: sticky` (nearest scrollport).
    pub sticky_container: Option<PixelRect>,
    /// Vertical scroll offset applied to this box's children.
    pub scroll_top: f32,
    /// Text run is a form control placeholder (painted grey by the renderer).
    pub placeholder: bool,
    /// Which pseudo-element this box paints (`::before`/`::after`), if any.
    pub pseudo: Option<String>,
    /// Live scroll state for a `<marquee>` element.
    pub marquee: Option<MarqueeState>,
}

/// Parsed `<marquee>` attributes and the box/content extents the scrolling
/// animation needs. Computed once during layout; the render loop derives the
/// live offset from `marquee_offset` (pure function of the clock, so the
/// animation stays continuous across relayouts).
#[derive(Debug, Clone)]
pub struct MarqueeState {
    pub direction: MarqueeDirection,
    pub behavior: MarqueeBehavior,
    /// Pixels travelled per millisecond (`scrollamount` px per `scrolldelay` ms).
    pub px_per_ms: f32,
    /// One full cycle of the scroll: the distance content travels per pass.
    pub travel: f32,
    /// Hold time at the end of a cycle, in milliseconds.
    pub hold_ms: f32,
    /// `None` = infinite loop.
    pub loops: Option<u32>,
    /// Border-box size of the marquee element.
    pub box_w: f32,
    pub box_h: f32,
    /// Extent of the scrolled content, measured at layout time.
    pub content_w: f32,
    pub content_h: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarqueeDirection {
    Left,
    Right,
    Up,
    Down,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarqueeBehavior {
    Scroll,
    Slide,
    Alternate,
}

impl LayoutBox {
    fn new(
        element: Handle,
        rect: PixelRect,
        style: ComputedStyle,
        variables: CssVariables,
    ) -> Self {
        Self {
            element,
            rect,
            style,
            children: Vec::new(),
            variables,
            text_run: None,
            anonymous: false,
            replaced_image: None,
            background_image: None,
            list_marker: None,
            sticky_container: None,
            scroll_top: 0.0,
            placeholder: false,
            pseudo: None,
            marquee: None,
        }
    }
}

impl LayoutBox {
    /// Font size of this box resolved to pixels.
    pub fn font_px(&self, ctx: &LayoutContext) -> f32 {
        self.style.font_size.to_px(
            ctx.root_font_size,
            ctx.root_font_size,
            ctx.viewport_width,
            ctx.viewport_height,
            self.rect.width(),
        )
    }

    fn margin_px(&self, ctx: &LayoutContext) -> [f32; 4] {
        let f = self.font_px(ctx);
        [
            self.style.margin.top.to_px(f, ctx.root_font_size, ctx.viewport_width, ctx.viewport_height, self.rect.width()),
            self.style.margin.right.to_px(f, ctx.root_font_size, ctx.viewport_width, ctx.viewport_height, self.rect.width()),
            self.style.margin.bottom.to_px(f, ctx.root_font_size, ctx.viewport_width, ctx.viewport_height, self.rect.width()),
            self.style.margin.left.to_px(f, ctx.root_font_size, ctx.viewport_width, ctx.viewport_height, self.rect.width()),
        ]
    }

    /// Total outer width including margin
    pub fn outer_width(&self, ctx: &LayoutContext) -> f32 {
        let m = self.margin_px(ctx);
        self.rect.width() + m[3] + m[1]
    }

    /// Total outer height including margin
    pub fn outer_height(&self, ctx: &LayoutContext) -> f32 {
        let m = self.margin_px(ctx);
        self.rect.height() + m[0] + m[2]
    }

    /// Content box rect (inside padding and border)
    pub fn content_rect(&self, ctx: &LayoutContext) -> PixelRect {
        let f = self.font_px(ctx);
        let w = self.rect.width();
        let pad_l = self.style.padding.left.to_px(f, ctx.root_font_size, ctx.viewport_width, ctx.viewport_height, w);
        let pad_t = self.style.padding.top.to_px(f, ctx.root_font_size, ctx.viewport_width, ctx.viewport_height, w);
        let pad_r = self.style.padding.right.to_px(f, ctx.root_font_size, ctx.viewport_width, ctx.viewport_height, w);
        let pad_b = self.style.padding.bottom.to_px(f, ctx.root_font_size, ctx.viewport_width, ctx.viewport_height, w);
        let bor_l = self.style.border_width.left.to_px(f, ctx.root_font_size, ctx.viewport_width, ctx.viewport_height, w);
        let bor_t = self.style.border_width.top.to_px(f, ctx.root_font_size, ctx.viewport_width, ctx.viewport_height, w);
        let bor_r = self.style.border_width.right.to_px(f, ctx.root_font_size, ctx.viewport_width, ctx.viewport_height, w);
        let bor_b = self.style.border_width.bottom.to_px(f, ctx.root_font_size, ctx.viewport_width, ctx.viewport_height, w);

        Rect::new(
            PixelPoint::new(self.rect.origin.x + pad_l + bor_l, self.rect.origin.y + pad_t + bor_t),
            PixelSize::new(
                (self.rect.width() - pad_l - pad_r - bor_l - bor_r).max(0.0),
                (self.rect.height() - pad_t - pad_b - bor_t - bor_b).max(0.0),
            ),
        )
    }
}

/// Resolve a length against an element's font size and a containing size.
fn resolve(length: Length, font_px: f32, ctx: &LayoutContext, parent_size: f32) -> f32 {
    length.to_px(
        font_px,
        ctx.root_font_size,
        ctx.viewport_width,
        ctx.viewport_height,
        parent_size,
    )
}

fn collapse_margins(a: f32, b: f32) -> f32 {
    // CSS margin-collapsing (simplified): both positive -> max; both negative -> min; mixed -> sum.
    if a >= 0.0 && b >= 0.0 {
        a.max(b)
    } else if a < 0.0 && b < 0.0 {
        a.min(b)
    } else {
        a + b
    }
}

// ---------------------------------------------------------------------------
// Margin collapsing through a box's edges (CSS 2.1 §8.3.1)
//
// A block box with no top border and no top padding collapses its top margin
// with its first in-flow block child's top margin: the child's margin escapes
// the parent and the child sits at the parent's content top edge. The same
// applies at the bottom edge when the parent's height is auto. Without this,
// a `<div>` wrapper around a `<p>` renders its background taller than in a
// real browser (the paragraph margin stays *inside* the wrapper).
// ---------------------------------------------------------------------------

/// Whether a box's margins can collapse with those of its in-flow children at
/// all: only in-flow, non-floated, non-absolutely-positioned block boxes that
/// do not establish a new formatting context.
fn participates_in_parent_child_collapse(style: &ComputedStyle) -> bool {
    use crate::css::{Display, Overflow, Position};
    if !matches!(style.display, Display::Block | Display::ListItem) {
        return false;
    }
    if !matches!(style.position, Position::Static | Position::Relative) {
        return false;
    }
    if !style.float.trim().is_empty() && !style.float.trim().eq_ignore_ascii_case("none") {
        return false;
    }
    style.overflow == Overflow::Visible
}

/// Whether the top margin can collapse through with the first in-flow child
/// (no top border, no top padding).
pub(crate) fn can_collapse_through_top(style: &ComputedStyle, ctx: &LayoutContext, available_w: f32) -> bool {
    if !participates_in_parent_child_collapse(style) {
        return false;
    }
    let font_px = font_px_for_style(style, ctx, available_w);
    resolve(style.padding.top.clone(), font_px, ctx, available_w) <= 0.0
        && resolve(style.border_width.top.clone(), font_px, ctx, available_w) <= 0.0
}

/// Whether the bottom margin can collapse through with the last in-flow child
/// (auto height, no bottom border, no bottom padding).
pub(crate) fn can_collapse_through_bottom(style: &ComputedStyle, ctx: &LayoutContext, available_w: f32) -> bool {
    if !participates_in_parent_child_collapse(style) {
        return false;
    }
    if !matches!(style.height, Length::Auto | Length::None) {
        return false;
    }
    let font_px = font_px_for_style(style, ctx, available_w);
    resolve(style.padding.bottom.clone(), font_px, ctx, available_w) <= 0.0
        && resolve(style.border_width.bottom.clone(), font_px, ctx, available_w) <= 0.0
}

fn font_px_for_style(style: &ComputedStyle, ctx: &LayoutContext, available_w: f32) -> f32 {
    style.font_size.to_px(
        ctx.root_font_size,
        ctx.root_font_size,
        ctx.viewport_width,
        ctx.viewport_height,
        available_w.max(1.0),
    )
}

/// Non-whitespace direct text of `element` (text blocks margin collapsing).
fn has_direct_text(element: &Handle) -> bool {
    html::children(element).iter().any(|child| {
        if !matches!(&child.data, html::NodeData::Text { .. }) {
            return false;
        }
        html::text_content(child)
            .trim()
            .chars()
            .any(|c| !c.is_whitespace())
    })
}

/// The first in-flow content of `element`: the first element child unless
/// non-whitespace text precedes it (text is inline content and blocks the
/// collapse-through).
fn first_in_flow_block_child(element: &Handle) -> Option<Handle> {
    for child in html::children(element) {
        match &child.data {
            html::NodeData::Text { .. } => {
                if html::text_content(&child)
                    .trim()
                    .chars()
                    .any(|c| !c.is_whitespace())
                {
                    return None;
                }
            }
            _ => {
                if !html::is_element(&child) {
                    continue;
                }
                if html::tag_name(&child).as_deref() == Some("br") {
                    return None;
                }
                return Some(child);
            }
        }
    }
    None
}

/// The last element child of `element` (candidates for bottom-edge collapse).
fn last_element_child(element: &Handle) -> Option<Handle> {
    html::children(element)
        .into_iter()
        .filter(|c| html::is_element(c))
        .next_back()
}

/// Margin that escapes `element`'s top edge: its own top margin is combined
/// with (and its first in-flow block child may add to) the collapse chain.
/// Returns the effective collapsed top margin **including** `margin_top_own`.
pub(crate) fn first_top_margin_escape(
    element: &Handle,
    margin_top_own: f32,
    style: &ComputedStyle,
    ctx: &LayoutContext,
    stylesheets: &[StyleSheet],
    available_width: f32,
    depth: usize,
) -> f32 {
    if depth > 8
        || !can_collapse_through_top(style, ctx, available_width)
        || has_direct_text(element)
    {
        return margin_top_own;
    }
    let Some(first) = first_in_flow_block_child(element) else {
        return margin_top_own;
    };
    let siblings: Vec<Handle> = html::children(element)
        .into_iter()
        .filter(|h| html::is_element(h))
        .collect();
    let index = siblings
        .iter()
        .position(|h| std::rc::Rc::ptr_eq(h, &first))
        .unwrap_or(0);
    let (child_style, _) = crate::css::compute_style(
        &first,
        stylesheets,
        Some(style),
        &CssVariables::new(),
        index,
        &siblings,
        ctx.root_font_size,
        &ctx.style_overrides,
    );
    use crate::css::{Display, Position};
    if !matches!(child_style.display, Display::Block | Display::ListItem)
        || !matches!(child_style.position, Position::Static | Position::Relative)
    {
        return margin_top_own;
    }
    let child_font_px = font_px_for_style(&child_style, ctx, available_width);
    let child_margin_top = resolve(
        child_style.margin.top.clone(),
        child_font_px,
        ctx,
        available_width,
    );
    first_top_margin_escape(
        &first,
        margin_top_own.max(child_margin_top),
        &child_style,
        ctx,
        stylesheets,
        available_width,
        depth + 1,
    )
}

/// Margin that escapes `element`'s bottom edge: the effective collapsed bottom
/// margin including `margin_bottom_own`.
pub(crate) fn last_bottom_margin_escape(
    element: &Handle,
    margin_bottom_own: f32,
    style: &ComputedStyle,
    ctx: &LayoutContext,
    stylesheets: &[StyleSheet],
    available_width: f32,
    depth: usize,
) -> f32 {
    if depth > 8
        || !can_collapse_through_bottom(style, ctx, available_width)
        || has_direct_text(element)
    {
        return margin_bottom_own;
    }
    let Some(last) = last_element_child(element) else {
        return margin_bottom_own;
    };
    let siblings: Vec<Handle> = html::children(element)
        .into_iter()
        .filter(|h| html::is_element(h))
        .collect();
    let index = siblings
        .iter()
        .position(|h| std::rc::Rc::ptr_eq(h, &last))
        .unwrap_or(0);
    let (child_style, _) = crate::css::compute_style(
        &last,
        stylesheets,
        Some(style),
        &CssVariables::new(),
        index,
        &siblings,
        ctx.root_font_size,
        &ctx.style_overrides,
    );
    use crate::css::{Display, Position};
    if !matches!(child_style.display, Display::Block | Display::ListItem)
        || !matches!(child_style.position, Position::Static | Position::Relative)
    {
        return margin_bottom_own;
    }
    let child_font_px = font_px_for_style(&child_style, ctx, available_width);
    let child_margin_bottom = resolve(
        child_style.margin.bottom.clone(),
        child_font_px,
        ctx,
        available_width,
    );
    last_bottom_margin_escape(
        &last,
        margin_bottom_own.max(child_margin_bottom),
        &child_style,
        ctx,
        stylesheets,
        available_width,
        depth + 1,
    )
}

/// True when the element has no in-flow content at all (no element children,
/// no direct text): such a box self-collapses its top and bottom margins.
pub(crate) fn is_contentless(element: &Handle) -> bool {
    let children = html::children(element);
    if children.iter().any(|c| html::is_element(c)) {
        return false;
    }
    !has_direct_text(element)
}

/// Effective line height for a style, in pixels.
///
/// `line-height: normal` (stored as `0`) uses the face's own ascent, descent and
/// line gap instead of a hardcoded 1.2 multiple. System fonts vary a lot here
/// (DejaVu Sans is ~1.16em, Noto Sans ~1.36em); assuming 1.2em made lines from
/// a tall font overlap, which reads as text crammed together.
fn line_height_px(style: &ComputedStyle, font_px: f32) -> f32 {
    match style.line_height {
        Length::Px(v) if v > 0.0 => v,
        Length::Em(v) if v > 0.0 => v * font_px,
        Length::Percent(v) if v > 0.0 => v * font_px / 100.0,
        _ => font_sys::normal_line_height(
            &style.font_family,
            style.font_weight,
            &style.font_style,
            font_px,
        ),
    }
}

/// Text options used for measuring and wrapping an element's text.
fn text_options<'a>(
    style: &'a ComputedStyle,
    font_px: f32,
    max_width: f32,
    ctx: &'a LayoutContext,
) -> font_sys::TextOptions<'a> {
    font_sys::TextOptions {
        family: &style.font_family,
        weight: style.font_weight,
        style: &style.font_style,
        size: font_px,
        max_width,
        letter_spacing: resolve(style.letter_spacing.clone(), font_px, ctx, 0.0),
        word_spacing: resolve(style.word_spacing.clone(), font_px, ctx, 0.0),
        text_transform: &style.text_transform,
        white_space: &style.white_space,
    }
}

/// Wrap an element's direct text at `max_width`. Returns the list of lines.
fn wrap_direct_text(
    element: &Handle,
    style: &ComputedStyle,
    font_px: f32,
    max_width: f32,
    ctx: &LayoutContext,
) -> Vec<String> {
    let text = html::direct_text(element);
    if text.is_empty() {
        return Vec::new();
    }
    let opts = text_options(style, font_px, max_width, ctx);
    font_sys::wrap_text(&text, &opts)
}

/// Height of the wrapped direct text of an element (excluding padding/border).
fn text_content_height(
    element: &Handle,
    style: &ComputedStyle,
    font_px: f32,
    content_width: f32,
    ctx: &LayoutContext,
) -> f32 {
    let lines = wrap_direct_text(element, style, font_px, content_width, ctx);
    lines.len() as f32 * line_height_px(style, font_px)
}

/// Block-level tags for intrinsic-size walks. The walks cannot run the full
/// cascade for every descendant, so display is approximated by tag: block
/// children stack vertically (their widths contend by max), inline children
/// share a line box (their widths add).
fn intrinsic_block_tag(tag: &str) -> bool {
    matches!(
        tag,
        "address" | "article" | "aside" | "blockquote" | "body" | "dd" | "details"
            | "dialog" | "div" | "dl" | "dt" | "fieldset" | "figcaption" | "figure"
            | "footer" | "form" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "header"
            | "hr" | "html" | "li" | "main" | "nav" | "ol" | "p" | "pre" | "section"
            | "summary" | "table" | "ul"
    )
}

/// Intrinsic width of a replaced descendant (attribute width where available,
/// else the same rough defaults as `replaced::intrinsic_size`). `None` for
/// non-replaced elements.
fn intrinsic_replaced_width(node: &Handle) -> Option<f32> {
    let tag = html::tag_name(node)?;
    let attr_w = replaced::attr_size(node).map(|(w, _)| w);
    let w = match tag.as_str() {
        "img" | "video" | "canvas" | "svg" => attr_w.unwrap_or(0.0),
        "input" => {
            let ty = html::get_attribute(node, "type").unwrap_or_default();
            match ty.to_ascii_lowercase().as_str() {
                "checkbox" | "radio" => 13.0,
                "range" => 129.0,
                "color" => 40.0,
                _ => attr_w.unwrap_or(160.0),
            }
        }
        "select" => attr_w.unwrap_or(80.0),
        "textarea" => {
            let cols: f32 = html::get_attribute(node, "cols")
                .and_then(|v| v.trim().parse().ok())
                .unwrap_or(20.0);
            (cols * 8.0).max(40.0)
        }
        "button" => {
            let chars = html::text_content(node).chars().count() as f32;
            (chars * 8.0).max(48.0)
        }
        "progress" | "meter" => attr_w.unwrap_or(160.0),
        _ => return None,
    };
    Some(w)
}

/// Min-content width of a subtree: the longest unbreakable word among all
/// descendant text (plus replaced descendants' intrinsic widths), measured
/// with the flex item's text options. Block and inline children both
/// contribute by max — a line can break between inline elements, so only
/// the widest unbreakable run floors the size. This replaces the old
/// direct-text-only measurement, which sized items whose text lives inside
/// child elements (e.g. `<p><code>flex: 1</code> …</p>`) at zero and let
/// them shrink until words wrapped mid-phrase.
fn descendant_min_content_width(node: &Handle, opts: &font_sys::TextOptions) -> f32 {
    if let Some(text) = html::get_text(node) {
        let mut longest = 0.0f32;
        for word in text.split_whitespace() {
            longest = longest.max(font_sys::measure_line(word, opts));
        }
        return longest;
    }
    if !html::is_element(node) {
        return 0.0;
    }
    if let Some(w) = intrinsic_replaced_width(node) {
        return w;
    }
    html::children(node)
        .iter()
        .map(|c| descendant_min_content_width(c, opts))
        .fold(0.0, f32::max)
}

/// Max-content width of a subtree: unwrapped inline runs add up, block
/// children contend by max. Used as the flex base size fallback
/// (`flex-basis: auto` with no width) for items whose content is element
/// children rather than direct text.
fn descendant_max_content_width(node: &Handle, opts: &font_sys::TextOptions) -> f32 {
    if let Some(text) = html::get_text(node) {
        let collapsed: Vec<&str> = text.split_whitespace().collect();
        if collapsed.is_empty() {
            // Pure-whitespace node between inline elements still occupies a
            // space on the unwrapped line.
            return if text.is_empty() {
                0.0
            } else {
                font_sys::measure_line(" ", opts)
            };
        }
        return font_sys::measure_line(&collapsed.join(" "), opts);
    }
    if !html::is_element(node) {
        return 0.0;
    }
    if let Some(w) = intrinsic_replaced_width(node) {
        return w;
    }
    let block = html::tag_name(node)
        .map(|t| intrinsic_block_tag(&t))
        .unwrap_or(false);
    let widths = html::children(node)
        .iter()
        .map(|c| descendant_max_content_width(c, opts));
    if block {
        widths.fold(0.0, f32::max)
    } else {
        widths.sum()
    }
}

/// Estimated content height of an element: wrapped text and/or stacked
/// element children. Used for auto sizing in flex and grid.
fn estimated_content_height(
    element: &Handle,
    style: &ComputedStyle,
    vars: &CssVariables,
    ctx: &LayoutContext,
    stylesheets: &[crate::css::parser::StyleSheet],
    content_width: f32,
) -> f32 {
    let font_px = style.font_size.to_px(
        ctx.root_font_size,
        ctx.root_font_size,
        ctx.viewport_width,
        ctx.viewport_height,
        content_width,
    );

    let mut height = text_content_height(element, style, font_px, content_width, ctx);

    // Estimate stacked block children.
    let children = html::children(element);
    let element_children: Vec<Handle> = children
        .iter()
        .filter(|h| html::is_element(h))
        .cloned()
        .collect();
    if !element_children.is_empty() {
        let mut stacked: f32 = 0.0;
        // Inline-level children sit on line boxes at least as tall as the
        // child itself. Skipping them made a <figure> wrapping a 150px inline
        // <svg> (or a text-only grid tile) estimate far too short, and
        // grid/flex/table sizing then clipped or squashed the real content.
        let mut inline_line: f32 = 0.0;
        let mut inline_stack: f32 = 0.0;
        let has_direct_text = height > line_height_px(style, font_px) * 0.5;
        let mut any_block_child = false;
        for (index, child) in element_children.iter().enumerate() {
            let (child_style, _) = compute_style(
                child,
                stylesheets,
                Some(style),
                vars,
                index,
                &element_children,
                ctx.root_font_size,
                &ctx.style_overrides,
            );
            if child_style.display == Display::None
                || child_style.visibility == crate::css::Visibility::Hidden
            {
                continue;
            }
            if matches!(
                child_style.display,
                Display::Inline | Display::InlineBlock | Display::InlineFlex | Display::InlineGrid
            ) {
                let child_font_px = child_style.font_size.to_px(
                    ctx.root_font_size,
                    ctx.root_font_size,
                    ctx.viewport_width,
                    ctx.viewport_height,
                    content_width,
                );
                let margin_t =
                    resolve(child_style.margin.top.clone(), child_font_px, ctx, content_width);
                let margin_b =
                    resolve(child_style.margin.bottom.clone(), child_font_px, ctx, content_width);
                let est = estimated_border_height(
                    child,
                    &child_style,
                    vars,
                    ctx,
                    stylesheets,
                    content_width,
                );
                // With sibling text, inline children ride along the text's
                // own lines and only taller-than-a-line children (a tall
                // inline-block) add height. With no text at all, the inline
                // children are the content: each estimated line stacks.
                let line_h = line_height_px(&child_style, child_font_px);
                if has_direct_text {
                    inline_line =
                        inline_line.max((est + margin_t + margin_b - line_h).max(0.0));
                } else {
                    inline_stack += est + margin_t + margin_b;
                }
                continue;
            }
            any_block_child = true;
            let child_font_px = child_style.font_size.to_px(
                ctx.root_font_size,
                ctx.root_font_size,
                ctx.viewport_width,
                ctx.viewport_height,
                content_width,
            );
            let margin_t = resolve(child_style.margin.top.clone(), child_font_px, ctx, content_width);
            let margin_b = resolve(child_style.margin.bottom.clone(), child_font_px, ctx, content_width);
            stacked += margin_t
                + estimated_border_height(
                    child,
                    &child_style,
                    vars,
                    ctx,
                    stylesheets,
                    content_width,
                )
                + margin_b;
        }
        if any_block_child {
            height = height.max(stacked);
        }
        if inline_line > 0.0 {
            height += inline_line;
        }
        if !has_direct_text {
            if any_block_child {
                // Inline runs and block children stack vertically (an image
                // line followed by a caption block): taking max() dropped
                // the caption's height and let it overflow the figure.
                height += inline_stack;
            } else {
                height = height.max(inline_stack);
            }
        }
    }

    height
}

/// Estimated border-box height of an element at a given border-box width.
fn estimated_border_height(
    element: &Handle,
    style: &ComputedStyle,
    vars: &CssVariables,
    ctx: &LayoutContext,
    stylesheets: &[crate::css::parser::StyleSheet],
    border_width: f32,
) -> f32 {
    let font_px = style.font_size.to_px(
        ctx.root_font_size,
        ctx.root_font_size,
        ctx.viewport_width,
        ctx.viewport_height,
        border_width,
    );
    let pad_t = resolve(style.padding.top.clone(), font_px, ctx, border_width);
    let pad_b = resolve(style.padding.bottom.clone(), font_px, ctx, border_width);
    let bor_t = resolve(style.border_width.top.clone(), font_px, ctx, border_width);
    let bor_b = resolve(style.border_width.bottom.clone(), font_px, ctx, border_width);
    let pad_l = resolve(style.padding.left.clone(), font_px, ctx, border_width);
    let pad_r = resolve(style.padding.right.clone(), font_px, ctx, border_width);
    let bor_l = resolve(style.border_width.left.clone(), font_px, ctx, border_width);
    let bor_r = resolve(style.border_width.right.clone(), font_px, ctx, border_width);
    let extra_h = match style.box_sizing {
        BoxSizing::ContentBox => pad_t + pad_b + bor_t + bor_b,
        BoxSizing::BorderBox => 0.0,
    };
    // Replaced elements have an intrinsic size independent of their children.
    if let Some(replaced) = replaced::replaced_content(element, style, ctx) {
        let (_, h) = replaced::replaced_dimensions(
            style, font_px, ctx, border_width, replaced.intrinsic,
            (pad_l + pad_r, pad_t + pad_b, bor_l + bor_r, bor_t + bor_b),
        );
        return h;
    }
    if !matches!(style.height, Length::Auto | Length::None) {
        let explicit = resolve(style.height.clone(), font_px, ctx, border_width);
        return match style.box_sizing {
            BoxSizing::ContentBox => explicit + extra_h,
            BoxSizing::BorderBox => explicit,
        };
    }
    let content_width = (border_width - pad_l - pad_r - bor_l - bor_r).max(0.0);
    let content = estimated_content_height(element, style, vars, ctx, stylesheets, content_width);
    content + pad_t + pad_b + bor_t + bor_b
}

/// Perform the full layout of a document.
pub fn layout_document(
    document: &Handle,
    stylesheets: &[crate::css::parser::StyleSheet],
    ctx: &LayoutContext,
) -> LayoutBox {
    // Find the body element, or use the document root
    let root = html::find_first_by_tag(document, "body")
        .or_else(|| html::find_first_by_tag(document, "html"))
        .unwrap_or_else(|| document.clone());

    let root_tag = html::tag_name(&root).unwrap_or_default();
    // Resolve `@media` queries against the current viewport once, so every
    // downstream style computation sees only the rules that apply.
    let media_env = crate::css::parser::MediaEnv::new(ctx.viewport_width, ctx.viewport_height);
    let mut all_sheets = std::vec![crate::css::ua_stylesheet_parsed().filter_media(&media_env)];
    for sheet in stylesheets {
        all_sheets.push(sheet.filter_media(&media_env));
    }
    let stylesheets = &all_sheets;

    let root_siblings = html::children(&root);
    let root_element_children: Vec<Handle> = root_siblings
        .iter()
        .filter(|h| html::is_element(h))
        .cloned()
        .collect();

    // Custom properties authored on `:root` / `html` must be visible to the
    // whole document. The layout root is <body>, so its variable map starts
    // from the html element's computed variables.
    let root_vars = if root_tag == "body" {
        html::find_first_by_tag(document, "html")
            .map(|html_el| {
                let html_siblings: Vec<Handle> = html::children(&html_el)
                    .into_iter()
                    .filter(|h| html::is_element(h))
                    .collect();
                compute_style(
                    &html_el,
                    stylesheets,
                    None,
                    &CssVariables::new(),
                    0,
                    &html_siblings,
                    ctx.root_font_size,
                    &ctx.style_overrides,
                )
                .1
            })
            .unwrap_or_default()
    } else {
        CssVariables::new()
    };

    let (style, vars) = if html::is_element(&root) {
        compute_style(
            &root,
            stylesheets,
            None,
            &root_vars,
            0,
            &root_element_children,
            ctx.root_font_size,
            &ctx.style_overrides,
        )
    } else {
        (ComputedStyle::default(), CssVariables::new())
    };

    // Apply root margins so UA defaults like `body { margin: 8px; }` take effect.
    let root_font_px = style.font_size.to_px(
        ctx.root_font_size,
        ctx.root_font_size,
        ctx.viewport_width,
        ctx.viewport_height,
        ctx.viewport_width,
    );
    let margin_l = resolve(style.margin.left.clone(), root_font_px, ctx, ctx.viewport_width);
    let margin_r = resolve(style.margin.right.clone(), root_font_px, ctx, ctx.viewport_width);
    let margin_t = resolve(style.margin.top.clone(), root_font_px, ctx, ctx.viewport_width);
    let margin_b = resolve(style.margin.bottom.clone(), root_font_px, ctx, ctx.viewport_width);
    // The first in-flow block child of the root collapses through the root's
    // top margin (e.g. body { margin: 8px } with an <h1> child): the visible
    // gap is the max of the collapse chain, not margin + inner offset.
    let margin_t = first_top_margin_escape(
        &root,
        margin_t,
        &style,
        ctx,
        stylesheets,
        ctx.viewport_width,
        0,
    );
    let root_width = (ctx.viewport_width - margin_l - margin_r).max(0.0);
    let root_height = (ctx.viewport_height - margin_t - margin_b).max(0.0);

    let mut root_box = LayoutBox::new(
        root.clone(),
        Rect::new(
            PixelPoint::new(margin_l, margin_t),
            PixelSize::new(root_width, root_height),
        ),
        style,
        vars.clone(),
    );

    // Layout children
    let viewport_rect = PixelRect::new(
        PixelPoint::new(0.0, 0.0),
        PixelSize::new(ctx.viewport_width, ctx.viewport_height),
    );
    let content = root_box.content_rect(ctx);
    root_box.children = layout_children(
        &root,
        content,
        ctx,
        stylesheets,
        &root_box.style,
        &vars,
        viewport_rect,
        false,
    );

    // If root height is auto-like in practice, grow to fit content.
    if matches!(root_box.style.height, Length::Auto) {
        let mut bottom = content.origin.y;
        for child in &root_box.children {
            bottom = bottom.max(child.rect.max_y() + child.margin_px(ctx)[2]);
        }
        let pad_b = resolve(root_box.style.padding.bottom.clone(), root_font_px, ctx, root_width);
        let bor_b = resolve(root_box.style.border_width.bottom.clone(), root_font_px, ctx, root_width);
        let content_bottom = bottom + pad_b + bor_b;
        if content_bottom > root_box.rect.max_y() {
            root_box.rect.size.height = content_bottom - root_box.rect.origin.y;
        }
    }

    // Keep bottom margin from creating negative-looking scroll bounds; it's
    // accounted for by content extents/max_bottom in the app.
    let _ = margin_b;

    root_box
}

/// Find the layout box for a DOM element (pointer identity).
pub fn find_box_by_element<'a>(
    root: &'a LayoutBox,
    element: &Handle,
) -> Option<&'a LayoutBox> {
    if std::rc::Rc::ptr_eq(&root.element, element) {
        return Some(root);
    }
    for child in &root.children {
        if let Some(found) = find_box_by_element(child, element) {
            return Some(found);
        }
    }
    None
}

/// Find the layout box for an element by its Rc pointer identity — the same
/// key the animation/hover override maps use.
pub fn find_box_by_ptr<'a>(root: &'a LayoutBox, ptr: usize) -> Option<&'a LayoutBox> {
    if std::rc::Rc::as_ptr(&root.element) as usize == ptr {
        return Some(root);
    }
    for child in &root.children {
        if let Some(found) = find_box_by_ptr(child, ptr) {
            return Some(found);
        }
    }
    None
}

/// Hot-apply paint-only override declarations onto an existing layout tree
/// without re-running layout. Used for `opacity` / `transform` / colour /
/// filter / shadow animations and pseudo-class paint changes: the geometry is
/// untouched, so every cached texture stays valid and the next frame costs
/// only the paint work the change actually implies.
pub fn apply_paint_overrides_to_tree(
    root: &mut LayoutBox,
    overrides: &std::collections::HashMap<usize, Vec<(String, String)>>,
    root_font_size: f32,
    parent_font_px: f32,
) {
    let ptr = std::rc::Rc::as_ptr(&root.element) as usize;
    if let Some(props) = overrides.get(&ptr) {
        crate::css::apply_override_list_to_style(
            &mut root.style,
            props,
            &root.variables,
            parent_font_px,
            root_font_size,
        );
    }
    // Children resolve `em` against this box's font size.
    let font_px = root
        .style
        .font_size
        .to_px(root_font_size, root_font_size, 0.0, 0.0, 0.0);
    for child in &mut root.children {
        apply_paint_overrides_to_tree(child, overrides, root_font_size, font_px);
    }
}

/// Layout the children of an element within a given content rect.
fn layout_children(
    element: &Handle,
    content_rect: PixelRect,
    ctx: &LayoutContext,
    stylesheets: &[StyleSheet],
    parent_style: &ComputedStyle,
    parent_vars: &CssVariables,
    abspos_containing: PixelRect,
    shrink_wrap: bool,
) -> Vec<LayoutBox> {
    let children = html::children(element);
    let element_children: Vec<Handle> = children
        .iter()
        .filter(|h| html::is_element(h))
        .cloned()
        .collect();

    match parent_style.display {
        Display::Flex | Display::InlineFlex => {
            let mut boxes = flex_or_grid_direct_text(element, parent_style, content_rect, ctx);
            boxes.extend(layout_flex_container(
                element_children, content_rect, ctx, stylesheets, parent_style, parent_vars,
                abspos_containing,
            ));
            boxes
        }
        Display::Grid | Display::InlineGrid => {
            let mut boxes = flex_or_grid_direct_text(element, parent_style, content_rect, ctx);
            boxes.extend(layout_grid_container(
                element_children, content_rect, ctx, stylesheets, parent_style, parent_vars,
                abspos_containing,
            ));
            boxes
        }
        Display::Table => {
            let (boxes, _) = table::layout_table(
                element, content_rect, ctx, stylesheets, parent_style, parent_vars,
                abspos_containing,
            );
            boxes
        }
        Display::TableRow => table::layout_row_children(
            element, content_rect, ctx, stylesheets, parent_style, parent_vars,
            abspos_containing,
        ),
        _ => {
            let (boxes, _) = inline::layout_inline_flow(
                element, content_rect, ctx, stylesheets, parent_style, parent_vars,
                abspos_containing, shrink_wrap,
            );
            boxes
        }
    }
}

/// Resolved multi-column configuration for a block container.
pub(crate) struct Multicol {
    pub count: usize,
    pub width: f32,
    pub gap: f32,
}

/// Resolve `column-count` / `column-width` / `column-gap` for a container.
/// Returns `None` when the element is not a multicol container.
pub(crate) fn multicol_columns(
    style: &ComputedStyle,
    content: PixelRect,
    ctx: &LayoutContext,
    font_px: f32,
) -> Option<Multicol> {
    let available = content.width().max(1.0);
    let gap = match resolve(style.grid_column_gap.clone(), font_px, ctx, available) {
        g if g > 0.0 => g,
        _ => 16.0,
    };
    let requested_w = match &style.column_width {
        Length::Auto | Length::None => 0.0,
        length => resolve(length.clone(), font_px, ctx, available),
    };
    let mut count = style.column_count;
    if count == 0 && requested_w > 0.0 {
        count = (((available + gap) / (requested_w + gap)).floor() as usize).max(1);
    }
    if count < 2 {
        return None;
    }
    let count = count.max(1).min(12);
    let width = if requested_w > 0.0 && style.column_count == 0 {
        requested_w.min(available)
    } else {
        ((available - gap * (count as f32 - 1.0)) / count as f32).max(1.0)
    };
    Some(Multicol { count, width, gap })
}

/// Distribute already laid out boxes (laid out at column width) into columns.
/// Returns the new boxes plus the bottom edge of the tallest column.
///
/// Balancing (`column-fill: balance`, the default): a box that crosses the
/// per-column target height is split at a child boundary — a paragraph
/// breaks between its lines, the fragment continuing at the top of the next
/// column — instead of whole paragraphs jumping columns and leaving the
/// first column twice as tall as the last.
pub(crate) fn columnize(
    boxes: Vec<LayoutBox>,
    content: PixelRect,
    bottom: f32,
    multicol: &Multicol,
    ctx: &LayoutContext,
) -> (Vec<LayoutBox>, f32) {
    let total = (bottom - content.origin.y).max(0.0);
    let target = (total / multicol.count as f32).max(1.0);
    let mut out: Vec<LayoutBox> = Vec::new();
    let mut pending: std::collections::VecDeque<LayoutBox> = boxes.into_iter().collect();
    let mut col = 0usize;
    // Single-column flow y (relative to the content top) where the current
    // column's first fragment starts.
    let mut column_start = 0.0f32;
    let mut tallest = 0.0f32;

    // Can this box be split between its children? Only plain in-flow
    // children — splitting around floats/abs-pos would detach them.
    fn can_split(b: &LayoutBox) -> bool {
        !b.children.is_empty()
            && b.children
                .iter()
                .all(|c| c.style.position == Position::Static && c.style.float.trim().is_empty())
    }

    // Split `child` so the head fits in `avail` flow pixels (border-box
    // height budget). Returns (head, tail) shells sharing the child's
    // style; the tail's top padding/border/margin are zeroed because it is
    // a continuation fragment, not a fresh box.
    fn split_at_height(
        child: &LayoutBox,
        avail: f32,
        ctx: &LayoutContext,
    ) -> Option<(LayoutBox, LayoutBox)> {
        let font_px = child.font_px(ctx);
        let w = child.rect.width();
        let bor_t = resolve(child.style.border_width.top.clone(), font_px, ctx, w);
        let bor_b = resolve(child.style.border_width.bottom.clone(), font_px, ctx, w);
        let pad_t = resolve(child.style.padding.top.clone(), font_px, ctx, w);
        let pad_b = resolve(child.style.padding.bottom.clone(), font_px, ctx, w);
        let content_top = child.rect.origin.y + bor_t + pad_t;
        let avail_content = avail - bor_t - pad_t - pad_b - bor_b;
        if avail_content <= 0.0 {
            return None;
        }
        let mut idx = 0usize;
        for (i, c) in child.children.iter().enumerate() {
            if c.rect.max_y() - content_top <= avail_content {
                idx = i + 1;
            } else {
                break;
            }
        }
        if idx == 0 || idx >= child.children.len() {
            return None;
        }
        let head_bottom = child.children[..idx]
            .iter()
            .map(|c| c.rect.max_y())
            .fold(content_top, f32::max);
        let mut head = child.clone();
        head.children = child.children[..idx].to_vec();
        head.rect.size.height = head_bottom - child.rect.origin.y + pad_b + bor_b;
        head.style.margin.bottom = Length::Px(0.0);

        let mut tail = child.clone();
        tail.children = child.children[idx..].to_vec();
        tail.style.margin.top = Length::Px(0.0);
        tail.style.padding.top = Length::Px(0.0);
        tail.style.border_width.top = Length::Px(0.0);
        tail.rect.origin.y = tail
            .children
            .first()
            .map(|c| c.rect.origin.y)
            .unwrap_or(content_top);
        let tail_bottom = tail
            .children
            .iter()
            .map(|c| c.rect.max_y())
            .fold(tail.rect.origin.y, f32::max);
        tail.rect.size.height = tail_bottom - tail.rect.origin.y + pad_b + bor_b;
        Some((head, tail))
    }

    while let Some(mut child) = pending.pop_front() {
        let rel_top = (child.rect.origin.y - content.origin.y).max(0.0);
        let rel_bottom = rel_top + child.rect.height();
        // Column already past the target: break before this box.
        if col + 1 < multicol.count
            && rel_top > column_start
            && rel_top - column_start >= target
        {
            col += 1;
            column_start = rel_top;
        }
        // Box crosses the target boundary: split it at a child boundary so
        // the columns balance line by line.
        if col + 1 < multicol.count && rel_bottom - column_start > target && can_split(&child) {
            let avail = target - (rel_top - column_start);
            if avail > 0.0 {
                if let Some((mut head, tail)) = split_at_height(&child, avail, ctx) {
                    let head_h = head.rect.height();
                    let new_x = content.origin.x + col as f32 * (multicol.width + multicol.gap);
                    move_box_to(
                        &mut head,
                        new_x,
                        content.origin.y + (rel_top - column_start),
                    );
                    tallest = tallest.max(rel_top - column_start + head_h);
                    out.push(head);
                    column_start = (tail.rect.origin.y - content.origin.y).max(0.0);
                    pending.push_front(tail);
                    col += 1;
                    continue;
                }
            }
            // Nothing fits here: move the whole box to the next column.
            if rel_top > column_start {
                col += 1;
                column_start = rel_top;
            }
        }
        let new_x = content.origin.x + col as f32 * (multicol.width + multicol.gap);
        let new_y = content.origin.y + (rel_top - column_start);
        move_box_to(&mut child, new_x, new_y);
        tallest = tallest.max(rel_bottom - column_start);
        out.push(child);
    }
    (out, content.origin.y + tallest)
}

/// Direct text of flex/grid containers becomes an anonymous item at the top
/// of the content area (the renderer draws it from `text_run`).
fn flex_or_grid_direct_text(
    element: &Handle,
    parent_style: &ComputedStyle,
    content_rect: PixelRect,
    ctx: &LayoutContext,
) -> Vec<LayoutBox> {
    let text = html::direct_text(element);
    if text.is_empty() {
        return Vec::new();
    }
    let font_px = parent_style.font_size.to_px(
        ctx.root_font_size, ctx.root_font_size, ctx.viewport_width,
        ctx.viewport_height, content_rect.width(),
    );
    let opts = text_options(parent_style, font_px, content_rect.width(), ctx);
    let lines = font_sys::wrap_text(&text, &opts);
    let lh = line_height_px(parent_style, font_px);
    let parent_vars = CssVariables::new();
    lines
        .into_iter()
        .enumerate()
        .map(|(i, line)| {
            let w = font_sys::measure_line(&line, &opts);
            let mut b = LayoutBox::new(
                element.clone(),
                PixelRect::new(
                    PixelPoint::new(content_rect.origin.x, content_rect.origin.y + i as f32 * lh),
                    PixelSize::new(w, lh),
                ),
                parent_style.clone(),
                parent_vars.clone(),
            );
            b.text_run = Some(line);
            b.anonymous = true;
            b
        })
        .collect()
}

/// Build a complete layout box for one element: resolves replaced content,
/// background images, children, auto height, list marker, and positioning.
pub(crate) fn layout_element_box(
    element: &Handle,
    style: ComputedStyle,
    vars: CssVariables,
    mut rect: PixelRect,
    ctx: &LayoutContext,
    stylesheets: &[StyleSheet],
    abspos_containing: PixelRect,
    list_index: usize,
    apply_css_size: bool,
    inline_available_width: Option<f32>,
) -> LayoutBox {
    let font_px = style.font_size.to_px(
        ctx.root_font_size,
        ctx.root_font_size,
        ctx.viewport_width,
        ctx.viewport_height,
        rect.width().max(1.0),
    );
    // An absolutely positioned box with `width: auto` shrinks to fit its
    // containing block. Without this it would lay its text out in zero width
    // (one word per line) and paint outside itself.
    let abs_auto_width = matches!(style.position, Position::Absolute | Position::Fixed)
        && matches!(style.width, Length::Auto | Length::None)
        && rect.width() <= 0.0;
    let available_w = if abs_auto_width {
        if style.position == Position::Fixed {
            ctx.viewport_width.max(1.0)
        } else {
            abspos_containing.width().max(1.0)
        }
    } else {
        rect.width()
    };
    let pad_l = resolve(style.padding.left.clone(), font_px, ctx, available_w);
    let pad_r = resolve(style.padding.right.clone(), font_px, ctx, available_w);
    let pad_t = resolve(style.padding.top.clone(), font_px, ctx, available_w);
    let pad_b = resolve(style.padding.bottom.clone(), font_px, ctx, available_w);
    let bor_l = resolve(style.border_width.left.clone(), font_px, ctx, available_w);
    let bor_r = resolve(style.border_width.right.clone(), font_px, ctx, available_w);
    let bor_t = resolve(style.border_width.top.clone(), font_px, ctx, available_w);
    let bor_b = resolve(style.border_width.bottom.clone(), font_px, ctx, available_w);
    let box_sizing_w = match style.box_sizing {
        BoxSizing::ContentBox => pad_l + pad_r + bor_l + bor_r,
        BoxSizing::BorderBox => 0.0,
    };
    let box_sizing_h = match style.box_sizing {
        BoxSizing::ContentBox => pad_t + pad_b + bor_t + bor_b,
        BoxSizing::BorderBox => 0.0,
    };

    if apply_css_size {
        let mut width = match &style.width {
            Length::Auto | Length::None => available_w,
            l => {
                let resolved = resolve(l.clone(), font_px, ctx, available_w);
                match style.box_sizing {
                    BoxSizing::ContentBox => resolved + box_sizing_w,
                    BoxSizing::BorderBox => resolved,
                }
            }
        };
        if !matches!(style.max_width, Length::None) {
            width = width.min(resolve(style.max_width.clone(), font_px, ctx, available_w));
        }
        if !matches!(style.min_width, Length::Auto | Length::None) {
            width = width.max(resolve(style.min_width.clone(), font_px, ctx, available_w));
        }
        rect.size.width = width.max(0.0);
    }

    let mut b = LayoutBox::new(element.clone(), rect, style.clone(), vars.clone());
    b.background_image = replaced::resolve_background_image(&style, ctx);

    // Replaced elements: intrinsic dimensions and decoded content.
    if let Some(replaced) = replaced::replaced_content(element, &style, ctx) {
        let (w, h) = replaced::replaced_dimensions(
            &style, font_px, ctx, rect.width(), replaced.intrinsic,
            (pad_l + pad_r, pad_t + pad_b, bor_l + bor_r, bor_t + bor_b),
        );
        rect.size = PixelSize::new(w, h);
        b.rect = rect;
        b.replaced_image = replaced.image;
        if let Some(text) = replaced.text {
            b.text_run = Some(text);
            b.placeholder = replaced.placeholder;
        }
        apply_positioning(&mut b, abspos_containing, ctx);
        return b;
    }

    // Absolute containing block for descendants: the padding box of a
    // positioned ancestor, otherwise inherit the nearest positioned ancestor.
    let child_abspos = if style.position != Position::Static {
        padding_box(&b, ctx)
    } else {
        abspos_containing
    };

    // Explicit CSS height overrides the caller's rect when allowed; otherwise
    // the caller (flex/grid/table) has already computed a height for us.
    let explicit_height = if apply_css_size {
        match &style.height {
            Length::Auto | Length::None => None,
            l => Some(match style.box_sizing {
                BoxSizing::ContentBox => resolve(l.clone(), font_px, ctx, rect.width()) + box_sizing_h,
                BoxSizing::BorderBox => resolve(l.clone(), font_px, ctx, rect.width()),
            }),
        }
    } else if rect.height() > 0.0 {
        Some(rect.height())
    } else {
        None
    };
    let auto_height = explicit_height.is_none();
    if let Some(h) = explicit_height {
        b.rect.size.height = h;
    }
    // For auto height, compute an estimate before laying out children so
    // flex stretch, grid rows and tables have a real containing height.
    if auto_height
        && matches!(
            style.display,
            Display::Flex | Display::InlineFlex | Display::Grid | Display::InlineGrid | Display::Table
        )
    {
        let est = estimated_border_height(element, &style, &vars, ctx, stylesheets, rect.width());
        b.rect.size.height = est;
    }

    // List item marker.
    if style.display == Display::ListItem {
        b.list_marker = list_marker_text(&style, list_index);
    }

    let mut content = b.content_rect(ctx);
    let shrink_to_fit = abs_auto_width
        || (inline_available_width.is_some()
            && style.display.is_inline_level()
            && matches!(style.width, Length::Auto | Length::None)
            && b.rect.width() <= 0.0);
    if let Some(available) = inline_available_width {
        if shrink_to_fit {
            content.size.width = available.max(1.0);
        }
    }
    b.children = layout_children(
        element, content, ctx, stylesheets, &b.style, &b.variables, child_abspos, shrink_to_fit,
    );

    if auto_height {
        let bottom = b.children.iter().map(|c| c.rect.max_y()).fold(content.origin.y, f32::max);
        let has_text_runs = b.children.iter().any(|c| c.anonymous);
        let text_h = if has_text_runs {
            0.0
        } else {
            text_content_height(element, &style, font_px, content.width(), ctx)
        };
        let inner_bottom = bottom.max(content.origin.y + text_h);
        let pad_b = resolve(style.padding.bottom.clone(), font_px, ctx, rect.width());
        let bor_b = resolve(style.border_width.bottom.clone(), font_px, ctx, rect.width());
        // `rect` is the border box everywhere in this layout, so the auto
        // height is the distance from the border-box top to the content
        // bottom plus the bottom padding/border. (Subtracting the paddings
        // again here used to make every padded box too short, which made
        // following content overlap it.)
        let border_h = (inner_bottom + pad_b + bor_b - b.rect.origin.y).max(0.0);
        b.rect.size.height = border_h;
    }

    // Clamp height by min/max height. `rect` is the border box, so a
    // content-box limit has to grow by the box's padding and border.
    let mut h = b.rect.height();
    let height_extra = box_sizing_h;
    if !matches!(style.max_height, Length::None) {
        h = h.min(
            resolve(style.max_height.clone(), font_px, ctx, b.rect.width()) + height_extra,
        );
    }
    if !matches!(style.min_height, Length::Auto | Length::None) {
        h = h.max(
            resolve(style.min_height.clone(), font_px, ctx, b.rect.width()) + height_extra,
        );
    }
    b.rect.size.height = h.max(0.0);

    if shrink_to_fit {
        let right = b
            .children
            .iter()
            .map(|c| c.rect.max_x())
            .fold(content.origin.x, f32::max);
        b.rect.size.width = (right - b.rect.origin.x + pad_r + bor_r).max(0.0);
    }

    // `overflow: auto|scroll` containers can be scrolled by the UI layer.
    apply_inner_scroll(&mut b, ctx);

    // `<marquee>`: capture the scroll attributes and the content extent so the
    // renderer can translate the children by a time-based offset every frame.
    if html::tag_name(element).as_deref() == Some("marquee") {
        b.marquee = marquee_state_for(element, &b, content, ctx);
    }

    apply_positioning(&mut b, abspos_containing, ctx);
    b
}

/// Parse a `<marquee>` element's attributes into a [`MarqueeState`].
///
/// Classic defaults: `scrollamount=6`, `scrolldelay=85` (values below 60 ms
/// are clamped unless `truespeed` is set), `direction=left`,
/// `behavior=scroll`, `loop=infinite`.
fn marquee_state_for(
    element: &Handle,
    b: &LayoutBox,
    content: PixelRect,
    ctx: &LayoutContext,
) -> Option<MarqueeState> {
    let attr = |name: &str| html::get_attribute(element, name).unwrap_or_default();
    let direction = match attr("direction").to_lowercase().as_str() {
        "right" => MarqueeDirection::Right,
        "up" => MarqueeDirection::Up,
        "down" => MarqueeDirection::Down,
        _ => MarqueeDirection::Left,
    };
    let behavior = match attr("behavior").to_lowercase().as_str() {
        "slide" => MarqueeBehavior::Slide,
        "alternate" => MarqueeBehavior::Alternate,
        _ => MarqueeBehavior::Scroll,
    };
    let amount = attr("scrollamount").trim().parse::<f32>().unwrap_or(6.0).max(0.0);
    let mut delay = attr("scrolldelay").trim().parse::<f32>().unwrap_or(85.0).max(1.0);
    if attr("truespeed").is_empty() && delay < 60.0 {
        // Browsers historically clamp tiny delays unless truespeed is given.
        delay = 60.0;
    }
    let loops = match attr("loop").trim().parse::<i64>() {
        Ok(n) if n < 0 => None,
        Ok(0) => Some(1),
        Ok(n) => Some(n as u32),
        Err(_) => None,
    };
    // Content extent: how far the children reach inside the marquee.
    let mut max_x = content.origin.x;
    let mut max_y = content.origin.y;
    let mut min_x = content.origin.x;
    let mut min_y = content.origin.y;
    for c in &b.children {
        max_x = max_x.max(c.rect.max_x());
        max_y = max_y.max(c.rect.max_y());
        min_x = min_x.min(c.rect.origin.x);
        min_y = min_y.min(c.rect.origin.y);
    }
    let content_w = (max_x - min_x).max(0.0);
    let content_h = (max_y - min_y).max(0.0);
    let box_w = b.rect.width().max(1.0);
    let box_h = b.rect.height().max(1.0);
    let travel = match direction {
        MarqueeDirection::Left | MarqueeDirection::Right => content_w + box_w,
        MarqueeDirection::Up | MarqueeDirection::Down => content_h + box_h,
    };
    let _ = ctx;
    Some(MarqueeState {
        direction,
        behavior,
        px_per_ms: (amount / delay).max(0.0001),
        travel: travel.max(1.0),
        hold_ms: 1500.0,
        loops,
        box_w,
        box_h,
        content_w,
        content_h,
    })
}

/// The animation clock every marquee shares: process start. A shared start
/// means relayouts never reset the scroll position mid-flight. `main` calls
/// [`init_marquee_clock`] first thing so screenshots taken after a settle
/// delay still show elapsed time.
pub fn init_marquee_clock() {
    let _ = marquee_clock_start();
}

fn marquee_clock_start() -> Instant {
    use std::sync::OnceLock;
    static START: OnceLock<Instant> = OnceLock::new();
    *START.get_or_init(Instant::now)
}

/// Current scroll offset (dx, dy) of a marquee's content, in pixels. Positive
/// dx moves the content right, positive dy moves it down. Pure function of
/// wall-clock time so every frame is deterministic across relayouts.
pub fn marquee_offset(m: &MarqueeState, now: Instant) -> (f32, f32) {
    let elapsed_ms =
        now.duration_since(marquee_clock_start()).as_secs_f64().max(0.0) * 1000.0;
    let move_ms = (m.travel / m.px_per_ms) as f64;
    let cycle_ms = move_ms + m.hold_ms as f64;
    // Fractional number of cycles completed since the clock started.
    let total = if cycle_ms <= 0.0 { 0.0 } else { elapsed_ms / cycle_ms };
    let finished = m.loops.map(|n| total >= n as f64).unwrap_or(false);
    // Progress (0..1) of the active pass; 1.0 while paused at the end of a
    // pass, or forever once a finite loop count is exhausted.
    let p = if finished || move_ms <= 0.0 {
        1.0f32
    } else {
        let in_cycle_ms = (total - total.floor()) * cycle_ms;
        ((in_cycle_ms / move_ms) as f32).clamp(0.0, 1.0)
    };
    let horizontal = matches!(m.direction, MarqueeDirection::Left | MarqueeDirection::Right);
    let (box_dim, content_dim) =
        if horizontal { (m.box_w, m.content_w) } else { (m.box_h, m.content_h) };
    // Offset of the content's leading edge relative to the box's content
    // origin: 0 is the natural (laid out) position.
    let offset = match (m.behavior, m.direction) {
        // Scroll: enter from the start edge, run across, exit at the far edge.
        (MarqueeBehavior::Scroll, MarqueeDirection::Left)
        | (MarqueeBehavior::Scroll, MarqueeDirection::Up) => box_dim - p * m.travel,
        (MarqueeBehavior::Scroll, MarqueeDirection::Right)
        | (MarqueeBehavior::Scroll, MarqueeDirection::Down) => p * m.travel - content_dim,
        // Slide: enter from the start edge, then stop at the natural position.
        (MarqueeBehavior::Slide, MarqueeDirection::Left)
        | (MarqueeBehavior::Slide, MarqueeDirection::Up) => box_dim * (1.0 - p),
        (MarqueeBehavior::Slide, MarqueeDirection::Right)
        | (MarqueeBehavior::Slide, MarqueeDirection::Down) => -box_dim * (1.0 - p),
        // Alternate: bounce between the two edges, never leaving the box.
        (MarqueeBehavior::Alternate, _) => {
            let tri = 1.0 - (2.0 * p - 1.0).abs();
            let span = (content_dim - box_dim).max(0.0).max((box_dim - content_dim).max(0.0));
            span * tri
        }
    };
    if horizontal { (offset, 0.0) } else { (0.0, offset) }
}

/// Clamp this box's stored scroll offset to its content extent.
fn apply_inner_scroll(b: &mut LayoutBox, ctx: &LayoutContext) {
    let scrolls = matches!(
        b.style.overflow_y,
        Overflow::Scroll | Overflow::Auto | Overflow::Hidden
    ) || matches!(b.style.overflow, Overflow::Scroll | Overflow::Auto | Overflow::Hidden);
    if !scrolls || b.children.is_empty() {
        return;
    }
    let content = b.content_rect(ctx);
    let bottom = b
        .children
        .iter()
        .map(|c| c.rect.max_y())
        .fold(content.origin.y, f32::max);
    let overflow = (bottom - content.max_y()).max(0.0);
    let key = Rc::as_ptr(&b.element) as usize;
    let wanted = ctx
        .inner_scroll
        .borrow()
        .get(&key)
        .copied()
        .unwrap_or(0.0);
    if overflow <= 0.5 {
        b.scroll_top = 0.0;
        return;
    }
    b.scroll_top = wanted.clamp(0.0, overflow);
    if (b.scroll_top - wanted).abs() > 0.5 {
        // Keep the stored offset in range so it cannot drift.
        ctx.inner_scroll.borrow_mut().insert(key, b.scroll_top);
    }
}

/// Padding box of a box (used as the containing block for absolute children).
fn padding_box(b: &LayoutBox, ctx: &LayoutContext) -> PixelRect {
    let f = b.font_px(ctx);
    let w = b.rect.width();
    let bt = resolve(b.style.border_width.top.clone(), f, ctx, w);
    let br = resolve(b.style.border_width.right.clone(), f, ctx, w);
    let bb = resolve(b.style.border_width.bottom.clone(), f, ctx, w);
    let bl = resolve(b.style.border_width.left.clone(), f, ctx, w);
    PixelRect::new(
        PixelPoint::new(b.rect.origin.x + bl, b.rect.origin.y + bt),
        PixelSize::new((w - bl - br).max(0.0), (b.rect.height() - bt - bb).max(0.0)),
    )
}

/// Move a box and everything inside it.
///
/// Absolute/fixed descendants are anchored to the nearest *positioned*
/// ancestor, so they only travel with this box when this box is itself
/// positioned (i.e. it is their containing block).
pub(crate) fn translate_box(b: &mut LayoutBox, dx: f32, dy: f32) {
    if dx == 0.0 && dy == 0.0 {
        return;
    }
    b.rect.origin.x += dx;
    b.rect.origin.y += dy;
    if let Some(ref mut sticky) = b.sticky_container {
        sticky.origin.x += dx;
        sticky.origin.y += dy;
    }
    let is_containing_block = !matches!(b.style.position, Position::Static);
    for child in b.children.iter_mut() {
        // `fixed` always resolves against the viewport.
        if child.style.position == Position::Fixed {
            continue;
        }
        if !is_containing_block && child.style.position == Position::Absolute {
            continue;
        }
        translate_box(child, dx, dy);
    }
}

/// Move just this box (no descendants) to a new origin.
pub(crate) fn move_box_to(b: &mut LayoutBox, x: f32, y: f32) {
    let dx = x - b.rect.origin.x;
    let dy = y - b.rect.origin.y;
    translate_box(b, dx, dy);
}

/// Apply `position: relative` / `absolute` / `fixed` / `sticky` offsets.
fn apply_positioning(b: &mut LayoutBox, containing: PixelRect, ctx: &LayoutContext) {
    // `sticky` keeps its static position and is clamped at paint time.
    if b.style.position == Position::Sticky {
        b.sticky_container = Some(containing);
        return;
    }
    if b.style.position == Position::Static {
        return;
    }
    let f = b.font_px(ctx);
    // `position: fixed` resolves against the viewport, not an ancestor.
    let containing = if b.style.position == Position::Fixed {
        PixelRect::new(
            PixelPoint::new(0.0, 0.0),
            PixelSize::new(ctx.viewport_width, ctx.viewport_height),
        )
    } else {
        containing
    };
    let cw = containing.width();
    let ch = containing.height();
    let is_abs = matches!(b.style.position, Position::Absolute | Position::Fixed);
    let left = if matches!(b.style.left, Length::Auto) { None } else { Some(resolve(b.style.left.clone(), f, ctx, cw)) };
    let right = if matches!(b.style.right, Length::Auto) { None } else { Some(resolve(b.style.right.clone(), f, ctx, cw)) };
    let top = if matches!(b.style.top, Length::Auto) { None } else { Some(resolve(b.style.top.clone(), f, ctx, ch)) };
    let bottom = if matches!(b.style.bottom, Length::Auto) { None } else { Some(resolve(b.style.bottom.clone(), f, ctx, ch)) };

    if is_abs {
        let mut x = b.rect.origin.x;
        let mut y = b.rect.origin.y;
        if let Some(l) = left {
            x = containing.origin.x + l;
        } else if let Some(r) = right {
            x = containing.max_x() - r - b.rect.width();
        }
        if let Some(t) = top {
            y = containing.origin.y + t;
        } else if let Some(bo) = bottom {
            y = containing.max_y() - bo - b.rect.height();
        }
        move_box_to(b, x, y);
    } else {
        let mut dx = 0.0;
        let mut dy = 0.0;
        if let Some(l) = left {
            dx = l;
        } else if let Some(r) = right {
            dx = -r;
        }
        if let Some(t) = top {
            dy = t;
        } else if let Some(bo) = bottom {
            dy = -bo;
        }
        // `position: relative` moves the whole subtree with the box.
        translate_box(b, dx, dy);
    }
}

/// Generate the marker glyphs for `display: list-item`.
fn list_marker_text(style: &ComputedStyle, index: usize) -> Option<String> {
    match style.list_style_type.as_str() {
        "none" => None,
        "disc" => Some("•".to_string()),
        "circle" => Some("◦".to_string()),
        "square" => Some("▪".to_string()),
        "decimal" => Some(format!("{}.", index + 1)),
        "decimal-leading-zero" => Some(format!("{:02}.", index + 1)),
        "lower-alpha" | "lower-latin" => Some(format!("{}.", alpha_index(index))),
        "upper-alpha" | "upper-latin" => Some(format!("{}.", alpha_index(index).to_ascii_uppercase())),
        "lower-roman" => Some(format!("{}.", roman(index + 1).to_lowercase())),
        "upper-roman" => Some(format!("{}.", roman(index + 1))),
        _ => Some("•".to_string()),
    }
}

fn alpha_index(mut n: usize) -> String {
    let mut out = String::new();
    loop {
        let rem = n % 26;
        out.insert(0, (b'a' + rem as u8) as char);
        n = n / 26;
        if n == 0 { break; }
        n -= 1;
    }
    out
}

fn roman(mut n: usize) -> String {
    let table = [(1000, "M"), (900, "CM"), (500, "D"), (400, "CD"), (100, "C"),
        (90, "XC"), (50, "L"), (40, "XL"), (10, "X"), (9, "IX"), (5, "V"),
        (4, "IV"), (1, "I")];
    let mut out = String::new();
    for (val, sym) in table {
        while n >= val {
            out.push_str(sym);
            n -= val;
        }
    }
    out
}

/// Flexbox layout.
fn layout_flex_container(
    children: Vec<Handle>,
    content_rect: PixelRect,
    ctx: &LayoutContext,
    stylesheets: &[crate::css::parser::StyleSheet],
    parent_style: &ComputedStyle,
    parent_vars: &CssVariables,
    abspos_containing: PixelRect,
) -> Vec<LayoutBox> {
    // Compute styles for all children first
    let mut child_data: Vec<(Handle, ComputedStyle, CssVariables)> = Vec::new();
    for (index, child) in children.iter().enumerate() {
        let siblings = children.clone();
        let (style, vars) = compute_style(
            child,
            stylesheets,
            Some(parent_style),
            parent_vars,
            index,
            &siblings,
            ctx.root_font_size,
            &ctx.style_overrides,
        );
        if style.display != Display::None && style.visibility != crate::css::Visibility::Hidden {
            child_data.push((child.clone(), style, vars));
        }
    }

    // Sort by order
    child_data.sort_by_key(|(_, s, _)| s.order);

    let is_row = matches!(
        parent_style.flex_direction,
        FlexDirection::Row | FlexDirection::RowReverse
    );
    let is_reverse = matches!(
        parent_style.flex_direction,
        FlexDirection::RowReverse | FlexDirection::ColumnReverse
    );

    if is_reverse {
        child_data.reverse();
    }

    let container_width = content_rect.width();
    let container_height = content_rect.height();
    let container_main_size = if is_row { container_width } else { container_height };

    let parent_font_px = parent_style.font_size.to_px(
        ctx.root_font_size,
        ctx.root_font_size,
        ctx.viewport_width,
        ctx.viewport_height,
        container_width,
    );
    // `gap` / `row-gap` / `column-gap` apply to flex containers too: along the
    // main axis it is the column gap for rows and the row gap for columns; the
    // other axis gap separates wrapped lines.
    let main_gap = if is_row {
        resolve(
            parent_style.grid_column_gap.clone(),
            parent_font_px,
            ctx,
            container_width,
        )
    } else {
        resolve(
            parent_style.grid_gap.clone(),
            parent_font_px,
            ctx,
            container_height,
        )
    };
    let cross_gap = if is_row {
        resolve(
            parent_style.grid_gap.clone(),
            parent_font_px,
            ctx,
            container_height,
        )
    } else {
        resolve(
            parent_style.grid_column_gap.clone(),
            parent_font_px,
            ctx,
            container_width,
        )
    };

    // First pass: compute base sizes from `flex-basis` (falling back to the
    // main size property, then content) plus the hypothetical cross size.
    struct FlexItem {
        element: Handle,
        style: ComputedStyle,
        vars: CssVariables,
        base_size: f32, // width if row, height if column
        cross_size: f32,
        margin_main_start: f32,
        margin_main_end: f32,
        margin_cross_start: f32,
        margin_cross_end: f32,
    }

    let mut items: Vec<FlexItem> = Vec::new();

    for (element, style, vars) in child_data {
        let item_font_px = style.font_size.to_px(
            ctx.root_font_size,
            ctx.root_font_size,
            ctx.viewport_width,
            ctx.viewport_height,
            container_width,
        );

        let (margin_main_start, margin_main_end, margin_cross_start, margin_cross_end) = if is_row
        {
            (
                resolve(style.margin.left.clone(), item_font_px, ctx, container_width),
                resolve(style.margin.right.clone(), item_font_px, ctx, container_width),
                resolve(style.margin.top.clone(), item_font_px, ctx, container_width),
                resolve(style.margin.bottom.clone(), item_font_px, ctx, container_width),
            )
        } else {
            (
                resolve(style.margin.top.clone(), item_font_px, ctx, container_height),
                resolve(style.margin.bottom.clone(), item_font_px, ctx, container_height),
                resolve(style.margin.left.clone(), item_font_px, ctx, container_width),
                resolve(style.margin.right.clone(), item_font_px, ctx, container_width),
            )
        };

        // Content-based estimate used when a dimension is auto.
        let intrinsic_cross =
            estimated_border_height(&element, &style, &vars, ctx, stylesheets, container_width);
        let main_container = if is_row { container_width } else { container_height };
        let text_main_width = {
            let lines = wrap_direct_text(&element, &style, item_font_px, main_container, ctx);
            let opts = text_options(&style, item_font_px, main_container, ctx);
            lines
                .iter()
                .map(|l| font_sys::measure_line(l, &opts))
                .fold(0.0f32, f32::max)
        };

        // Automatic minimum size (flexbox §4.5): with `min-width: auto` the
        // floor is the min-content size — the longest word across all
        // descendant text (plus replaced descendants), plus padding/border
        // — so flex shrinking can never clip a word
        // mid-way ("@keyfram…"). An explicit min-width replaces it, and
        // non-visible overflow opts out of the automatic minimum.
        let min_main = if is_row {
            let pad_lr = resolve(style.padding.left.clone(), item_font_px, ctx, container_width)
                + resolve(style.padding.right.clone(), item_font_px, ctx, container_width);
            let bor_lr = resolve(style.border_width.left.clone(), item_font_px, ctx, container_width)
                + resolve(style.border_width.right.clone(), item_font_px, ctx, container_width);
            if matches!(style.min_width, Length::Auto | Length::None) {
                if style.overflow == Overflow::Visible {
                    // Longest unbreakable run across ALL descendant text
                    // (the item's own words usually live inside child
                    // elements — <p><code>flex: 1</code>…</p> — where a
                    // direct-text-only measure sees nothing and the item
                    // collapses to zero).
                    let opts = text_options(&style, item_font_px, main_container, ctx);
                    let longest = descendant_min_content_width(&element, &opts);
                    if longest > 0.0 {
                        longest + pad_lr + bor_lr
                    } else {
                        0.0
                    }
                } else {
                    0.0
                }
            } else {
                resolve(style.min_width.clone(), item_font_px, ctx, container_width)
            }
        } else {
            0.0
        };

        // CSS flexbox §9.2: the flex base size comes from `flex-basis`; `auto`
        // defers to the main size property; only when both are auto does the
        // content size apply. (The engine previously ignored flex-basis
        // entirely, which broke `flex: 1` — basis 0 — and every explicit
        // basis value.)
        let content_main = if is_row {
            // Content-based base size: the unwrapped descendant max-content
            // (direct text alone misses items whose words live inside child
            // elements, which used to base-size at 0 and collapse).
            let opts = text_options(&style, item_font_px, main_container, ctx);
            let descendant_max = descendant_max_content_width(&element, &opts);
            text_main_width
                .max(descendant_max)
                .min(container_width)
        } else {
            intrinsic_cross.max(0.0)
        };
        let main_length = if is_row {
            style.width.clone()
        } else {
            style.height.clone()
        };
        let base_size = match &style.flex_basis {
            Length::Px(_)
            | Length::Em(_)
            | Length::Rem(_)
            | Length::Percent(_)
            | Length::Vw(_)
            | Length::Vh(_)
            | Length::Vmin(_)
            | Length::Vmax(_)
            | Length::Ch(_)
            | Length::Calc(_, _, _)
            | Length::Min(_)
            | Length::Max(_)
            | Length::Clamp(_, _, _) => {
                resolve(style.flex_basis.clone(), item_font_px, ctx, main_container)
            }
            Length::Auto | Length::None => match &main_length {
                Length::Auto | Length::None => content_main,
                l => resolve(l.clone(), item_font_px, ctx, main_container),
            },
        };

        let cross_size = if is_row {
            match &style.height {
                Length::Auto => intrinsic_cross.max(0.0),
                Length::None => 0.0,
                l => resolve(l.clone(), item_font_px, ctx, container_height),
            }
        } else {
            match &style.width {
                Length::Auto => 0.0,
                Length::None => 0.0,
                l => resolve(l.clone(), item_font_px, ctx, container_width),
            }
        };

        items.push(FlexItem {
            element,
            style,
            vars,
            base_size,
            cross_size,
            margin_main_start,
            margin_main_end,
            margin_cross_start,
            margin_cross_end,
        });
    }

    // Second pass: distribute the items into flex lines.
    //
    // `flex-wrap: wrap` breaks the items into lines along the main axis; the
    // engine previously had no wrapping at all, so every wrapped layout
    // squeezed onto one line and shrank instead of breaking.
    let mut lines: Vec<Vec<usize>> = Vec::new();
    let can_wrap = parent_style.flex_wrap != FlexWrap::NoWrap && is_row;
    if !can_wrap {
        lines.push((0..items.len()).collect());
    } else {
        let mut current: Vec<usize> = Vec::new();
        let mut current_size = 0.0f32;
        for (idx, item) in items.iter().enumerate() {
            let outer = item.base_size + item.margin_main_start + item.margin_main_end;
            let gap_cost = if current.is_empty() { 0.0 } else { main_gap };
            if !current.is_empty() && current_size + gap_cost + outer > container_main_size {
                lines.push(std::mem::take(&mut current));
                current_size = 0.0;
            }
            if !current.is_empty() {
                current_size += main_gap;
            }
            current_size += outer;
            current.push(idx);
        }
        if !current.is_empty() {
            lines.push(current);
        }
        // wrap-reverse shows the first line at the cross axis end.
        if parent_style.flex_wrap == FlexWrap::WrapReverse {
            lines.reverse();
        }
    }

    // Resolve flexible lengths within each line, then measure the line's
    // cross size (the largest item outer cross size).
    let mut line_crosses: Vec<f32> = Vec::with_capacity(lines.len());
    for line in &lines {
        let line_main: f32 = line
            .iter()
            .map(|&i| {
                let it = &items[i];
                it.base_size + it.margin_main_start + it.margin_main_end
            })
            .sum::<f32>()
            + main_gap * line.len().saturating_sub(1) as f32;
        let free = container_main_size - line_main;
        if free > 0.0 {
            let total_grow: f32 = line.iter().map(|&i| items[i].style.flex_grow).sum();
            if total_grow > 0.0 {
                for &i in line {
                    let grow = items[i].style.flex_grow;
                    if grow > 0.0 {
                        items[i].base_size += free * (grow / total_grow);
                    }
                }
            }
        } else if free < 0.0 {
            // Shrink is weighted by the scaled flex shrink factor
            // (shrink × base size), per the spec.
            let overflow = -free;
            let total_scaled: f32 = line
                .iter()
                .map(|&i| items[i].style.flex_shrink * items[i].base_size)
                .sum();
            if total_scaled > 0.0 {
                for &i in line {
                    let it = &mut items[i];
                    if it.style.flex_shrink > 0.0 && it.base_size > 0.0 {
                        let scaled = it.style.flex_shrink * it.base_size;
                        // Never shrink through the automatic minimum size.
                        it.base_size =
                            (it.base_size - overflow * (scaled / total_scaled)).max(it.min_main);
                    }
                }
            }
        }

        let mut line_cross = 0.0f32;
        for &i in line {
            let it = &items[i];
            line_cross = line_cross.max(it.cross_size + it.margin_cross_start + it.margin_cross_end);
        }
        line_crosses.push(line_cross.max(0.0));
    }

    // align-content: stretch grows the lines to fill a definite container
    // cross size (a single-line container stretches that line fully — this is
    // why `display: flex; height: 200px` makes auto-height children fill the
    // container, exactly like the browser). Per spec this only applies to a
    // *definite* cross size: an auto-height row container stays as tall as
    // its tallest item.
    let container_cross = if is_row { container_height } else { container_width };
    let cross_definite = if is_row {
        !matches!(parent_style.height, Length::Auto | Length::None)
    } else {
        true // the cross axis of a column container is its (always definite) width
    };
    if cross_definite && container_cross > 0.0 && parent_style.align_content == AlignItems::Stretch {
        let sum: f32 = line_crosses.iter().sum();
        let gaps = cross_gap * lines.len().saturating_sub(1) as f32;
        let extra = container_cross - sum - gaps;
        if extra > 0.0 {
            let per_line = extra / lines.len() as f32;
            for cross in &mut line_crosses {
                *cross += per_line;
            }
        }
    }

    // Third pass: place each line, distributing leftover main-axis space with
    // justify-content, and cross positions with align-items / align-self.
    let mut boxes = Vec::new();
    // Lines advance along the cross axis (y for rows, x for columns); the
    // cursor starts at the content-box origin on that axis.
    let mut line_cross_cursor = if is_row {
        content_rect.origin.y
    } else {
        content_rect.origin.x
    };

    for (line_idx, line) in lines.iter().enumerate() {
        let line_cross = line_crosses[line_idx];
        let line_main: f32 = line
            .iter()
            .map(|&i| {
                let it = &items[i];
                it.base_size + it.margin_main_start + it.margin_main_end
            })
            .sum::<f32>()
            + main_gap * line.len().saturating_sub(1) as f32;
        let free_space = (container_main_size - line_main).max(0.0);

        let main_offset = match parent_style.justify_content {
            JustifyContent::FlexStart => 0.0,
            JustifyContent::FlexEnd => free_space,
            JustifyContent::Center => free_space / 2.0,
            JustifyContent::SpaceBetween => 0.0,
            JustifyContent::SpaceAround => free_space / (line.len() as f32 * 2.0),
            JustifyContent::SpaceEvenly => free_space / (line.len() as f32 + 1.0),
        };
        let space_between = match parent_style.justify_content {
            JustifyContent::SpaceBetween if line.len() > 1 => {
                free_space / (line.len() as f32 - 1.0)
            }
            _ => 0.0,
        };

        let mut current_main = if is_row {
            content_rect.origin.x + main_offset
        } else {
            content_rect.origin.y + main_offset
        };

        for (pos_in_line, &i) in line.iter().enumerate() {
            let item = &items[i];

            if pos_in_line > 0 {
                current_main += main_gap;
                match parent_style.justify_content {
                    JustifyContent::SpaceBetween => {
                        current_main += space_between;
                    }
                    JustifyContent::SpaceAround => {
                        current_main += (free_space / (line.len() as f32 * 2.0)) * 2.0;
                    }
                    JustifyContent::SpaceEvenly => {
                        current_main += free_space / (line.len() as f32 + 1.0);
                    }
                    _ => {}
                }
            }
            // (The leading space-around/evenly space is already part of
            // `main_offset`, so the first item needs no extra step.)

            // Cross-axis position/size within the line.
            let align = item.style.align_self.unwrap_or(parent_style.align_items);
            let item_outer_cross =
                item.cross_size + item.margin_cross_start + item.margin_cross_end;
            let cross_offset = match align {
                AlignItems::FlexStart | AlignItems::Stretch | AlignItems::Baseline => 0.0,
                AlignItems::FlexEnd => (line_cross - item_outer_cross).max(0.0),
                AlignItems::Center => ((line_cross - item_outer_cross) / 2.0).max(0.0),
            };

            let rect = if is_row {
                let width = item.base_size;
                // Stretch fills the line's cross size — but only when the
                // item's own cross size is auto. An explicit height wins
                // (the old code stretched every item, ignoring `height:`).
                let stretches = matches!(align, AlignItems::Stretch)
                    && matches!(item.style.height, Length::Auto | Length::None);
                let height = if stretches {
                    (line_cross - item.margin_cross_start - item.margin_cross_end)
                        .max(item.cross_size)
                } else {
                    item.cross_size
                };
                let x = current_main + item.margin_main_start;
                let y = line_cross_cursor + cross_offset + item.margin_cross_start;
                Rect::new(PixelPoint::new(x, y), PixelSize::new(width, height))
            } else {
                let height = item.base_size;
                let stretches = matches!(align, AlignItems::Stretch)
                    && matches!(item.style.width, Length::Auto | Length::None);
                let width = if stretches {
                    (line_cross - item.margin_cross_start - item.margin_cross_end)
                        .max(item.cross_size)
                } else {
                    item.cross_size
                };
                let x = line_cross_cursor + cross_offset + item.margin_cross_start;
                let y = current_main + item.margin_main_start;
                Rect::new(PixelPoint::new(x, y), PixelSize::new(width, height))
            };

            let mut layout_box = layout_element_box(
                &item.element, item.style.clone(), item.vars.clone(), rect,
                ctx, stylesheets, abspos_containing, i, false, None,
            );

            // If height was auto in a column flex parent the base size came from
            // the intrinsic estimate; re-derive from laid-out children if larger.
            if matches!(item.style.height, Length::Auto) && is_row
                && !layout_box.children.is_empty() {
                    let children_bottom = layout_box
                        .children
                        .iter()
                        .map(|c| c.rect.max_y())
                        .fold(rect.origin.y, f32::max);
                    // `rect` is the border box, so the bottom padding and border
                    // have to be added to the children's extent.
                    let font_px = layout_box.font_px(ctx);
                    let pad_b = resolve(
                        layout_box.style.padding.bottom.clone(), font_px, ctx, rect.width(),
                    );
                    let bor_b = resolve(
                        layout_box.style.border_width.bottom.clone(), font_px, ctx, rect.width(),
                    );
                    let from_children = children_bottom - rect.origin.y + pad_b + bor_b;
                    if from_children > layout_box.rect.height() {
                        layout_box.rect.size.height = from_children;
                    }
                }

            // Advance the main axis (rows move along x, columns along y —
            // `current_main` tracks whichever is active).
            current_main += item.base_size + item.margin_main_start + item.margin_main_end;
            boxes.push(layout_box);
        }

        // Move to the next line's cross position (the row gap separates lines).
        line_cross_cursor += line_cross + if line_idx + 1 < lines.len() { cross_gap } else { 0.0 };
    }

    boxes
}

/// CSS Grid layout.
fn layout_grid_container(
    children: Vec<Handle>,
    content_rect: PixelRect,
    ctx: &LayoutContext,
    stylesheets: &[crate::css::parser::StyleSheet],
    parent_style: &ComputedStyle,
    parent_vars: &CssVariables,
    abspos_containing: PixelRect,
) -> Vec<LayoutBox> {
    let container_width = content_rect.width();
    let container_height = content_rect.height();
    let parent_font_px = parent_style.font_size.to_px(
        ctx.root_font_size,
        ctx.root_font_size,
        ctx.viewport_width,
        ctx.viewport_height,
        container_width,
    );
    let row_gap = resolve(parent_style.grid_gap.clone(), parent_font_px, ctx, container_width);
    let col_gap = resolve(parent_style.grid_column_gap.clone(), parent_font_px, ctx, container_width);

    // Compute styles for visible children up front so auto-placement skips
    // hidden items without leaving holes.
    let mut visible: Vec<(Handle, ComputedStyle, CssVariables)> = Vec::new();
    for (index, child) in children.iter().enumerate() {
        let siblings = children.clone();
        let (style, vars) = compute_style(
            child,
            stylesheets,
            Some(parent_style),
            parent_vars,
            index,
            &siblings,
            ctx.root_font_size,
            &ctx.style_overrides,
        );
        if style.display == Display::None || style.visibility == crate::css::Visibility::Hidden {
            continue;
        }
        visible.push((child.clone(), style, vars));
    }
    if visible.is_empty() {
        return Vec::new();
    }

    let areas = parse_grid_areas(&parent_style.grid_template_areas);
    let mut columns = parse_grid_template(
        &parent_style.grid_template_columns,
        ctx,
        parent_font_px,
        container_width,
        col_gap,
    );
    let mut rows = parse_grid_template(
        &parent_style.grid_template_rows,
        ctx,
        parent_font_px,
        container_height,
        row_gap,
    );
    let implicit_rows = parse_grid_template(
        &parent_style.grid_auto_rows,
        ctx,
        parent_font_px,
        container_height,
        row_gap,
    );
    let implicit_columns = parse_grid_template(
        &parent_style.grid_auto_columns,
        ctx,
        parent_font_px,
        container_width,
        col_gap,
    );

    // --- item placement -----------------------------------------------------
    let mut placements: Vec<GridPlacement> = visible
        .iter()
        .map(|(_, style, _)| parse_item_placement(style, &areas))
        .collect();

    let mut num_columns = columns.len().max(1);
    for placement in &placements {
        if let Some(col) = placement.col {
            num_columns = num_columns.max(col + placement.col_span.max(1));
        }
    }

    let flow = parent_style.grid_auto_flow.to_lowercase();
    let dense = flow.contains("dense");

    let mut used: Vec<Vec<bool>> = Vec::new();
    let mut cursor_row = 0usize;
    let mut cursor_col = 0usize;

    for placement in placements.iter_mut() {
        let cs = placement.col_span.max(1);
        let rs = placement.row_span.max(1);
        match (placement.col, placement.row) {
            (Some(col), Some(row)) => {
                grid_mark(&mut used, row, col, rs, cs, num_columns);
            }
            (Some(col), None) => {
                let mut row = if dense { 0 } else { cursor_row };
                while !grid_fits(&used, row, col, rs, cs) {
                    row += 1;
                }
                placement.row = Some(row);
                grid_mark(&mut used, row, col, rs, cs, num_columns);
            }
            (None, row_hint) => {
                // A span wider than the grid must not make the scan loop forever.
                let cs = cs.min(num_columns).max(1);
                let mut row = row_hint.or(if dense { None } else { Some(cursor_row) }).unwrap_or(0);
                let mut col = if dense || row_hint.is_none() { 0 } else { cursor_col };
                if row_hint.is_some() && !dense && col >= num_columns {
                    col = 0;
                }
                loop {
                    if col + cs > num_columns {
                        row += 1;
                        col = 0;
                        continue;
                    }
                    if grid_fits(&used, row, col, rs, cs) {
                        break;
                    }
                    col += 1;
                }
                placement.row = Some(row);
                placement.col = Some(col);
                grid_mark(&mut used, row, col, rs, cs, num_columns);
                if row_hint.is_none() {
                    cursor_row = row;
                    cursor_col = col + cs;
                    if cursor_col >= num_columns {
                        cursor_row += 1;
                        cursor_col = 0;
                    }
                }
            }
        }
    }

    // Implicit tracks created by placement.
    let needed_rows = used.len().max(rows.len()).max(1);
    let explicit_row_count = rows.len();
    while rows.len() < needed_rows {
        let implicit_index = rows.len() - explicit_row_count;
        rows.push(
            implicit_rows
                .get(implicit_index)
                .cloned()
                .unwrap_or(GridTrack::Auto),
        );
    }
    let explicit_col_count = columns.len();
    while columns.len() < num_columns {
        let implicit_index = columns.len() - explicit_col_count;
        columns.push(
            implicit_columns
                .get(implicit_index)
                .cloned()
                .unwrap_or(GridTrack::Auto),
        );
    }

    // --- track sizing -------------------------------------------------------
    let total_col_gap = col_gap * (num_columns.saturating_sub(1)) as f32;
    let available_width = (container_width - total_col_gap).max(0.0);
    let col_sizes = resolve_track_sizes(&columns, available_width, num_columns);

    let row_track_count = rows.len().max(1);
    let total_row_gap = row_gap * (row_track_count.saturating_sub(1)) as f32;
    let available_height = (container_height - total_row_gap).max(0.0);
    let mut row_sizes: Vec<f32> = Vec::with_capacity(row_track_count);
    for (row_idx, track) in rows.iter().enumerate() {
        if matches!(track, GridTrack::Auto | GridTrack::MinContent | GridTrack::MaxContent) {
            // Content-sized row: tallest item that starts in this row.
            let mut size = 0.0f32;
            for (item_idx, placement) in placements.iter().enumerate() {
                if placement.row != Some(row_idx) {
                    continue;
                }
                let (element, style, vars) = &visible[item_idx];
                let col = placement.col.unwrap_or(0);
                let width = span_size(&col_sizes, col, placement.col_span.max(1), col_gap);
                let h = estimated_border_height(element, style, vars, ctx, stylesheets, width);
                size = size.max(h);
            }
            row_sizes.push(size);
        } else {
            row_sizes.push(resolve_single_track(track, available_height));
        }
    }
    // A row that only holds spanning items still needs some height.
    for (row_idx, size) in row_sizes.iter_mut().enumerate() {
        if *size > 0.0 {
            continue;
        }
        for (item_idx, placement) in placements.iter().enumerate() {
            if placement.row.unwrap_or(0) + placement.row_span.max(1) <= row_idx {
                continue;
            }
            if placement.row.unwrap_or(0) > row_idx {
                continue;
            }
            if placement.row_span.max(1) <= 1 {
                continue;
            }
            let (element, style, vars) = &visible[item_idx];
            let col = placement.col.unwrap_or(0);
            let width = span_size(&col_sizes, col, placement.col_span.max(1), col_gap);
            let h = estimated_border_height(element, style, vars, ctx, stylesheets, width);
            let span = placement.row_span.max(1) as f32;
            *size = (*size).max(h / span);
        }
    }

    let col_positions = compute_track_positions(&col_sizes, content_rect.origin.x, col_gap);
    let row_positions = compute_track_positions(&row_sizes, content_rect.origin.y, row_gap);

    // --- build boxes --------------------------------------------------------
    let mut boxes = Vec::new();
    for (index, (child, style, vars)) in visible.iter().enumerate() {
        let placement = placements[index];
        let col = placement.col.unwrap_or(0);
        let row = placement.row.unwrap_or(0);
        if col >= col_positions.len() || row >= row_positions.len() {
            continue;
        }
        let width = span_size(&col_sizes, col, placement.col_span.max(1), col_gap);
        let height = span_size(&row_sizes, row, placement.row_span.max(1), row_gap);
        let layout_box = layout_element_box(
            child,
            style.clone(),
            vars.clone(),
            Rect::new(
                PixelPoint::new(col_positions[col], row_positions[row]),
                PixelSize::new(width, height),
            ),
            ctx,
            stylesheets,
            abspos_containing,
            index,
            false,
            None,
        );
        boxes.push(layout_box);
    }

    boxes
}

/// Where a grid item sits (0-based track indices and spans).
#[derive(Debug, Clone, Copy, Default)]
struct GridPlacement {
    row: Option<usize>,
    row_span: usize,
    col: Option<usize>,
    col_span: usize,
}

fn grid_fits(used: &[Vec<bool>], row: usize, col: usize, rs: usize, cs: usize) -> bool {
    for r in row..row + rs.max(1) {
        for c in col..col + cs.max(1) {
            if used
                .get(r)
                .and_then(|cells| cells.get(c))
                .copied()
                .unwrap_or(false)
            {
                return false;
            }
        }
    }
    true
}

fn grid_mark(used: &mut Vec<Vec<bool>>, row: usize, col: usize, rs: usize, cs: usize, cols: usize) {
    let width = cols.max(col + cs.max(1));
    while used.len() < row + rs.max(1) {
        used.push(vec![false; width]);
    }
    for cells in used.iter_mut() {
        if cells.len() < width {
            cells.resize(width, false);
        }
    }
    for r in row..row + rs.max(1) {
        if let Some(cells) = used.get_mut(r) {
            for c in col..col + cs.max(1) {
                if c < cells.len() {
                    cells[c] = true;
                }
            }
        }
    }
}

fn span_size(sizes: &[f32], start: usize, span: usize, gap: f32) -> f32 {
    let span = span.max(1);
    let mut total = 0.0;
    for i in 0..span {
        if let Some(size) = sizes.get(start + i) {
            total += *size;
        }
    }
    if span > 1 {
        total += gap * (span - 1) as f32;
    }
    total
}

/// Split on a delimiter at parenthesis depth zero.
fn split_grid_commas(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut current = String::new();
    for ch in s.chars() {
        match ch {
            '(' => {
                depth += 1;
                current.push(ch);
            }
            ')' => {
                depth -= 1;
                current.push(ch);
            }
            ',' if depth == 0 => {
                out.push(current.trim().to_string());
                current.clear();
            }
            _ => current.push(ch),
        }
    }
    if !current.trim().is_empty() {
        out.push(current.trim().to_string());
    }
    out
}

/// Split a track list on whitespace, keeping `minmax(a, b)` / `repeat(…)` whole.
fn split_grid_tokens(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut current = String::new();
    for ch in s.chars() {
        match ch {
            '(' => {
                depth += 1;
                current.push(ch);
            }
            ')' => {
                depth -= 1;
                current.push(ch);
            }
            c if c.is_whitespace() && depth == 0 => {
                if !current.is_empty() {
                    out.push(std::mem::take(&mut current));
                }
            }
            _ => current.push(ch),
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

/// Minimum contribution of a track, used to size `repeat(auto-fill, …)`.
fn track_min_size(track: &GridTrack, available: f32) -> f32 {
    match track {
        GridTrack::Px(px) => *px,
        GridTrack::Percent(p) => available * p / 100.0,
        GridTrack::MinMax(min, _) => track_min_size(min, available),
        _ => 0.0,
    }
}

/// Parse one track value (`1fr`, `minmax(100px, 1fr)`, `auto`, …).
fn track_from_str(spec: &str, ctx: &LayoutContext, font_px: f32, base: f32) -> GridTrack {
    let spec = spec.trim();
    if spec.is_empty() {
        return GridTrack::Auto;
    }
    let lower = spec.to_lowercase();
    if let Some(inner) = lower.strip_prefix("minmax(").and_then(|v| v.strip_suffix(')')) {
        let parts = split_grid_commas(inner);
        if parts.len() == 2 {
            return GridTrack::MinMax(
                Box::new(track_from_str(&parts[0], ctx, font_px, base)),
                Box::new(track_from_str(&parts[1], ctx, font_px, base)),
            );
        }
    }
    if let Some(inner) = lower
        .strip_prefix("fit-content(")
        .and_then(|v| v.strip_suffix(')'))
    {
        return track_from_str(inner, ctx, font_px, base);
    }
    if let Some(fr) = lower.strip_suffix("fr") {
        return GridTrack::Fr(fr.trim().parse().unwrap_or(1.0));
    }
    match lower.as_str() {
        "auto" => return GridTrack::Auto,
        "min-content" => return GridTrack::MinContent,
        "max-content" => return GridTrack::MaxContent,
        "none" => return GridTrack::Auto,
        _ => {}
    }
    if let Some(pct) = lower.strip_suffix('%') {
        return GridTrack::Percent(pct.trim().parse().unwrap_or(0.0));
    }
    if let Ok(n) = lower.parse::<f32>() {
        return GridTrack::Px(n);
    }
    match Length::parse(&lower) {
        Some(Length::Percent(p)) => GridTrack::Percent(p),
        Some(len) => {
            let px = len.to_px(font_px, ctx.root_font_size, ctx.viewport_width, ctx.viewport_height, base);
            GridTrack::Px(px)
        }
        None => GridTrack::Auto,
    }
}

/// Parse a `grid-template-columns` / `grid-template-rows` value, expanding
/// `repeat(<n>|auto-fill|auto-fit, …)` and dropping `[line names]`.


/// Named `grid-template-areas` → (row start, column start, row span, column span).
fn parse_grid_areas(spec: &str) -> std::collections::HashMap<String, (usize, usize, usize, usize)> {
    let mut map: std::collections::HashMap<String, (usize, usize, usize, usize)> =
        std::collections::HashMap::new();
    if spec.trim().is_empty() || spec.trim().eq_ignore_ascii_case("none") {
        return map;
    }
    let mut quoted: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    for ch in spec.chars() {
        match quote {
            Some(q) => {
                if ch == q {
                    quoted.push(std::mem::take(&mut current));
                    quote = None;
                } else {
                    current.push(ch);
                }
            }
            None => {
                if ch == '"' || ch == '\'' {
                    quote = Some(ch);
                    current.clear();
                }
            }
        }
    }
    for (row, line) in quoted.iter().enumerate() {
        for (col, name) in line.split_whitespace().enumerate() {
            if name == "." {
                continue;
            }
            let name = name.to_lowercase();
            match map.get_mut(&name) {
                None => {
                    map.insert(name, (row, col, 1, 1));
                }
                Some(entry) => {
                    if entry.0 == row && entry.1 + entry.3 == col {
                        entry.3 += 1;
                    } else if entry.1 == col && entry.0 + entry.2 == row {
                        entry.2 += 1;
                    }
                }
            }
        }
    }
    map
}

/// One axis of `grid-row`/`grid-column`: (start track, span).
fn parse_grid_axis(
    start: &str,
    end: Option<&str>,
    areas: &std::collections::HashMap<String, (usize, usize, usize, usize)>,
    row_axis: bool,
) -> (Option<usize>, usize) {
    let start = start.trim().to_lowercase();
    let end = end.map(|e| e.trim().to_lowercase());

    let mut span_from_end = 1usize;
    if let Some(end) = end.as_ref() {
        if let Some(rest) = end.strip_prefix("span") {
            span_from_end = rest.trim().parse::<usize>().unwrap_or(1).max(1);
        }
    }

    if start.is_empty() || start == "auto" {
        return (None, span_from_end);
    }
    if let Some(rest) = start.strip_prefix("span") {
        let span = rest.trim().parse::<usize>().unwrap_or(1).max(1);
        return (None, span);
    }
    if let Ok(line) = start.parse::<i32>() {
        if line > 0 {
            let index = (line - 1) as usize;
            let span = match end.as_ref().and_then(|e| e.parse::<i32>().ok()) {
                Some(end_line) => {
                    let span = end_line - line;
                    span.max(1) as usize
                }
                None => span_from_end,
            };
            return (Some(index), span);
        }
        return (None, span_from_end); // negative lines: treated as auto
    }
    // Named area.
    if let Some(area) = areas.get(&start) {
        let (row_start, col_start, row_span, col_span) = *area;
        return if row_axis {
            (Some(row_start), row_span.max(1))
        } else {
            (Some(col_start), col_span.max(1))
        };
    }
    (None, span_from_end)
}

/// Resolve an item's `grid-area` / `grid-row` / `grid-column` declarations.
fn parse_item_placement(
    style: &ComputedStyle,
    areas: &std::collections::HashMap<String, (usize, usize, usize, usize)>,
) -> GridPlacement {
    let mut placement = GridPlacement {
        row: None,
        row_span: 1,
        col: None,
        col_span: 1,
    };

    let area = style.grid_area.trim().to_string();
    if !area.is_empty() && !area.eq_ignore_ascii_case("auto") {
        if !area.contains('/') {
            if let Some((row_start, col_start, row_span, col_span)) = areas.get(&area.to_lowercase())
            {
                placement.row = Some(*row_start);
                placement.row_span = (*row_span).max(1);
                placement.col = Some(*col_start);
                placement.col_span = (*col_span).max(1);
                return placement;
            }
        } else {
            let parts = split_grid_commas(&area.replace('/', ","));
            let part = |i: usize| parts.get(i).cloned().unwrap_or_default();
            let (row_start, col_start, row_end, col_end) = (part(0), part(1), part(2), part(3));
            let (row, row_span) = parse_grid_axis(&row_start, Some(row_end.as_str()), areas, true);
            let (col, col_span) = parse_grid_axis(&col_start, Some(col_end.as_str()), areas, false);
            placement.row = row;
            placement.row_span = row_span.max(1);
            placement.col = col;
            placement.col_span = col_span.max(1);
            return placement;
        }
    }

    let row_spec = style.grid_row.trim().to_string();
    if !row_spec.is_empty() && !row_spec.eq_ignore_ascii_case("auto") {
        let parts = split_grid_commas(&row_spec.replace('/', ","));
        let (row, span) = parse_grid_axis(
            parts.first().map(|s| s.as_str()).unwrap_or(""),
            parts.get(1).map(|s| s.as_str()),
            areas,
            true,
        );
        placement.row = row;
        placement.row_span = span.max(1);
    }
    let col_spec = style.grid_column.trim().to_string();
    if !col_spec.is_empty() && !col_spec.eq_ignore_ascii_case("auto") {
        let parts = split_grid_commas(&col_spec.replace('/', ","));
        let (col, span) = parse_grid_axis(
            parts.first().map(|s| s.as_str()).unwrap_or(""),
            parts.get(1).map(|s| s.as_str()),
            areas,
            false,
        );
        placement.col = col;
        placement.col_span = span.max(1);
    }
    placement
}


/// One grid track as parsed from `grid-template-columns` / `-rows`.
#[derive(Debug, Clone, PartialEq)]
enum GridTrack {
    Fr(f32),
    Px(f32),
    Percent(f32),
    Auto,
    MinContent,
    MaxContent,
    MinMax(Box<GridTrack>, Box<GridTrack>),
}

/// Parse a `grid-template-columns` / `grid-template-rows` value, expanding
/// `repeat(<n>|auto-fill|auto-fit, …)` and dropping `[line names]`.
fn parse_grid_template(
    template: &str,
    ctx: &LayoutContext,
    font_px: f32,
    available: f32,
    gap: f32,
) -> Vec<GridTrack> {
    let template = template.trim();
    if template.is_empty() || template.eq_ignore_ascii_case("none") {
        return Vec::new();
    }
    let mut tracks: Vec<GridTrack> = Vec::new();
    for token in split_grid_tokens(template) {
        let lower = token.to_lowercase();
        if lower.starts_with('[') || lower.ends_with(']') {
            continue; // line names
        }
        if let Some(inner) = lower.strip_prefix("repeat(").and_then(|v| v.strip_suffix(')')) {
            let args = split_grid_commas(inner);
            if args.len() >= 2 {
                let count_spec = args[0].trim().to_lowercase();
                let mut inner_tracks: Vec<GridTrack> = Vec::new();
                for part in &args[1..] {
                    for piece in split_grid_tokens(part) {
                        if piece.starts_with('[') || piece.ends_with(']') {
                            continue;
                        }
                        inner_tracks.push(track_from_str(&piece, ctx, font_px, available));
                    }
                }
                if inner_tracks.is_empty() {
                    continue;
                }
                let count = if let Ok(n) = count_spec.parse::<usize>() {
                    n
                } else if count_spec == "auto-fill" || count_spec == "auto-fit" {
                    let mut inner = 0.0f32;
                    for track in &inner_tracks {
                        inner += track_min_size(track, available);
                    }
                    inner += gap * (inner_tracks.len().saturating_sub(1)) as f32;
                    if inner <= 0.0 {
                        // `repeat(auto-fill, 1fr)`: guess by a 200px minimum.
                        4
                    } else {
                        (((available + gap) / (inner + gap)).floor() as usize).max(1)
                    }
                } else {
                    1
                };
                for _ in 0..count {
                    tracks.extend(inner_tracks.iter().cloned());
                }
                continue;
            }
        }
        tracks.push(track_from_str(&token, ctx, font_px, available));
    }
    if tracks.is_empty() {
        tracks.push(GridTrack::Auto);
    }
    tracks
}

/// Resolve track sizes given available space.
fn resolve_track_sizes(tracks: &[GridTrack], available: f32, min_tracks: usize) -> Vec<f32> {
    let count = tracks.len().max(min_tracks).max(1);
    let mut sizes = vec![0.0f32; count];
    let mut total_fr: f32 = 0.0;
    let mut fixed: f32 = 0.0;
    let mut auto_count = 0usize;
    let mut min_floors = vec![0.0f32; count];

    for i in 0..count {
        match tracks.get(i) {
            Some(GridTrack::Fr(f)) => total_fr += f.max(0.001),
            Some(GridTrack::Px(px)) => {
                sizes[i] = *px;
                fixed += px;
            }
            Some(GridTrack::Percent(p)) => {
                sizes[i] = available * p / 100.0;
                fixed += sizes[i];
            }
            Some(GridTrack::MinMax(min, max)) => {
                let floor = track_min_size(min, available);
                min_floors[i] = floor;
                match max.as_ref() {
                    GridTrack::Fr(f) => {
                        total_fr += f.max(0.001);
                        sizes[i] = floor;
                        fixed += floor;
                    }
                    GridTrack::Px(px) => {
                        sizes[i] = floor.max(*px);
                        fixed += sizes[i];
                    }
                    GridTrack::Percent(p) => {
                        sizes[i] = floor.max(available * p / 100.0);
                        fixed += sizes[i];
                    }
                    _ => {
                        auto_count += 1;
                        sizes[i] = floor;
                        fixed += floor;
                    }
                }
            }
            _ => auto_count += 1,
        }
    }

    let remaining = (available - fixed).max(0.0);

    // fr tracks share what is left, but never shrink below their minimum.
    if total_fr > 0.0 {
        for i in 0..count {
            let weight = match tracks.get(i) {
                Some(GridTrack::Fr(f)) => Some(f.max(0.001)),
                Some(GridTrack::MinMax(_, max)) => match max.as_ref() {
                    GridTrack::Fr(f) => Some(f.max(0.001)),
                    _ => None,
                },
                _ => None,
            };
            if let Some(weight) = weight {
                sizes[i] = (remaining * weight / total_fr).max(min_floors[i]);
            }
        }
    } else if auto_count > 0 {
        let share = remaining / auto_count as f32;
        for i in 0..count {
            if sizes[i] == 0.0 {
                sizes[i] = share.max(min_floors[i]);
            }
        }
    } else if (fixed - available).abs() > 0.01 {
        // Only fixed tracks: stretch the leftover evenly.
        let extra = (available - fixed) / count as f32;
        for size in &mut sizes {
            *size = (*size + extra).max(0.0);
        }
    }

    sizes
}

/// Resolve a single track against the available space.
fn resolve_single_track(track: &GridTrack, available: f32) -> f32 {
    match track {
        GridTrack::Fr(_) => available,
        GridTrack::Px(px) => *px,
        GridTrack::Percent(p) => available * p / 100.0,
        GridTrack::MinMax(min, max) => {
            let min_size = resolve_single_track(min, available);
            match max.as_ref() {
                GridTrack::Fr(_) | GridTrack::Auto => min_size,
                other => resolve_single_track(other, available).max(min_size),
            }
        }
        _ => available,
    }
}

fn compute_track_positions(sizes: &[f32], start: f32, gap: f32) -> Vec<f32> {
    let mut positions = Vec::with_capacity(sizes.len());
    let mut current = start;
    for size in sizes {
        positions.push(current);
        current += size + gap;
    }
    positions
}
