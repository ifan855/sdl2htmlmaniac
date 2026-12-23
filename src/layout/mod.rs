// Layout engine — computes positions and sizes for all elements.
// Supports: block/inline layout, flexbox, CSS Grid.
//
// Auto heights are content-based: text is measured (via the font subsystem)
// and wrapped at the available width, and element children stack naturally.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use euclid::{Point2D, Rect, Size2D, Vector2D};
use markup5ever_rcdom::Handle;

use crate::css::{
    compute_style, AlignItems, BoxSizing, ComputedStyle, CssVariables, Display, FlexDirection,
    JustifyContent, Length, Position,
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
    /// Per-element style overrides keyed by element pointer.
    /// Applied with the highest priority by `compute_style`; used for
    /// running CSS animations and IPC-driven transitions.
    pub style_overrides: HashMap<usize, Vec<(String, String)>>,
    /// Shared resource cache for images/SVG/video.
    pub assets: Rc<RefCell<AssetStore>>,
}

impl Default for LayoutContext {
    fn default() -> Self {
        Self {
            viewport_width: 800.0,
            viewport_height: 600.0,
            root_font_size: 16.0,
            style_overrides: HashMap::new(),
            assets: Rc::new(RefCell::new(AssetStore::new(None))),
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

/// Effective line height for a style, in pixels.
fn line_height_px(style: &ComputedStyle, font_px: f32) -> f32 {
    match style.line_height {
        Length::Px(v) if v > 0.0 => v,
        Length::Em(v) if v > 0.0 => v * font_px,
        Length::Percent(v) if v > 0.0 => v * font_px / 100.0,
        _ => font_px * 1.2,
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

    let mut all_sheets = std::vec![crate::css::ua_stylesheet_parsed().clone()];
    all_sheets.extend_from_slice(stylesheets);
    let stylesheets = &all_sheets;

    let root_siblings = html::children(&root);
    let root_element_children: Vec<Handle> = root_siblings
        .iter()
        .filter(|h| html::is_element(h))
        .cloned()
        .collect();

    let (style, vars) = if html::is_element(&root) {
        compute_style(
            &root,
            stylesheets,
            None,
            &CssVariables::new(),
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

/// Layout the children of an element within a given content rect.
fn layout_children(
    element: &Handle,
    content_rect: PixelRect,
    ctx: &LayoutContext,
    stylesheets: &[StyleSheet],
    parent_style: &ComputedStyle,
    parent_vars: &CssVariables,
    abspos_containing: PixelRect,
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
                abspos_containing,
            );
            boxes
        }
    }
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
    let available_w = rect.width();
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
    let shrink_to_fit = inline_available_width.is_some()
        && style.display.is_inline_level()
        && matches!(style.width, Length::Auto | Length::None)
        && b.rect.width() <= 0.0;
    if shrink_to_fit {
        content.size.width = inline_available_width.unwrap().max(1.0);
    }
    b.children = layout_children(
        element, content, ctx, stylesheets, &b.style, &b.variables, child_abspos,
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
        let border_h = (inner_bottom + pad_b + bor_b - b.rect.origin.y).max(0.0);
        b.rect.size.height = match style.box_sizing {
            BoxSizing::ContentBox => {
                let pad_t = resolve(style.padding.top.clone(), font_px, ctx, rect.width());
                let bor_t = resolve(style.border_width.top.clone(), font_px, ctx, rect.width());
                (border_h - pad_t - pad_b - bor_t - bor_b).max(0.0)
            }
            BoxSizing::BorderBox => border_h,
        };
    }

    // Clamp height by min/max height.
    let mut h = b.rect.height();
    if !matches!(style.max_height, Length::None) {
        h = h.min(resolve(style.max_height.clone(), font_px, ctx, b.rect.width()));
    }
    if !matches!(style.min_height, Length::Auto | Length::None) {
        h = h.max(resolve(style.min_height.clone(), font_px, ctx, b.rect.width()));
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

    apply_positioning(&mut b, abspos_containing, ctx);
    b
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

/// Apply `position: relative` / `position: absolute` offsets.
fn apply_positioning(b: &mut LayoutBox, containing: PixelRect, ctx: &LayoutContext) {
    if b.style.position == Position::Static {
        return;
    }
    let f = b.font_px(ctx);
    let cw = containing.width();
    let ch = containing.height();
    let is_abs = b.style.position == Position::Absolute;
    let left = if matches!(b.style.left, Length::Auto) { None } else { Some(resolve(b.style.left.clone(), f, ctx, cw)) };
    let right = if matches!(b.style.right, Length::Auto) { None } else { Some(resolve(b.style.right.clone(), f, ctx, cw)) };
    let top = if matches!(b.style.top, Length::Auto) { None } else { Some(resolve(b.style.top.clone(), f, ctx, ch)) };
    let bottom = if matches!(b.style.bottom, Length::Auto) { None } else { Some(resolve(b.style.bottom.clone(), f, ctx, ch)) };

    if is_abs {
        if let Some(l) = left {
            b.rect.origin.x = containing.origin.x + l;
        } else if let Some(r) = right {
            b.rect.origin.x = containing.max_x() - r - b.rect.width();
        }
        if let Some(t) = top {
            b.rect.origin.y = containing.origin.y + t;
        } else if let Some(bo) = bottom {
            b.rect.origin.y = containing.max_y() - bo - b.rect.height();
        }
    } else {
        if let Some(l) = left {
            b.rect.origin.x += l;
        } else if let Some(r) = right {
            b.rect.origin.x -= r;
        }
        if let Some(t) = top {
            b.rect.origin.y += t;
        } else if let Some(bo) = bottom {
            b.rect.origin.y -= bo;
        }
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

    // First pass: compute base sizes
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
    let mut total_main_size: f32 = 0.0;
    let mut total_flex_grow: f32 = 0.0;
    let mut total_flex_shrink: f32 = 0.0;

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

        let base_size = if is_row {
            match &style.width {
                Length::Auto => {
                    // Content-based: use text width when there is any.
                    if text_main_width > 0.0 {
                        text_main_width.min(container_width)
                    } else {
                        0.0
                    }
                }
                Length::None => 0.0,
                l => resolve(l.clone(), item_font_px, ctx, container_width),
            }
        } else {
            match &style.height {
                Length::Auto => intrinsic_cross,
                Length::None => 0.0,
                l => resolve(l.clone(), item_font_px, ctx, container_height),
            }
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

        total_main_size += base_size + margin_main_start + margin_main_end;
        total_flex_grow += style.flex_grow;
        total_flex_shrink += style.flex_shrink * base_size;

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

    // Second pass: resolve flexible lengths
    let container_main_size = if is_row { container_width } else { container_height };

    if total_flex_grow > 0.0 && total_main_size < container_main_size {
        // Distribute positive free space
        let free_space = container_main_size - total_main_size;
        for item in &mut items {
            if item.style.flex_grow > 0.0 {
                let share = free_space * (item.style.flex_grow / total_flex_grow);
                item.base_size += share;
            }
        }
    } else if total_flex_shrink > 0.0 && total_main_size > container_main_size {
        // Distribute negative free space (shrink)
        let overflow = total_main_size - container_main_size;
        for item in &mut items {
            if item.style.flex_shrink > 0.0 && item.base_size > 0.0 {
                let scaled_shrink = item.style.flex_shrink * item.base_size;
                let share = overflow * (scaled_shrink / total_flex_shrink);
                item.base_size = (item.base_size - share).max(0.0);
            }
        }
    }

    // Third pass: compute positions based on justify-content
    let total_main_size_final: f32 = items
        .iter()
        .map(|i| i.base_size + i.margin_main_start + i.margin_main_end)
        .sum();
    let free_space = container_main_size - total_main_size_final;

    let main_offset = match parent_style.justify_content {
        JustifyContent::FlexStart => 0.0,
        JustifyContent::FlexEnd => free_space,
        JustifyContent::Center => free_space / 2.0,
        JustifyContent::SpaceBetween => 0.0,
        JustifyContent::SpaceAround => {
            if !items.is_empty() {
                free_space / (items.len() as f32 * 2.0)
            } else {
                0.0
            }
        }
        JustifyContent::SpaceEvenly => {
            if !items.is_empty() {
                free_space / (items.len() as f32 + 1.0)
            } else {
                0.0
            }
        }
    };

    let space_between = match parent_style.justify_content {
        JustifyContent::SpaceBetween if items.len() > 1 => {
            free_space / (items.len() as f32 - 1.0)
        }
        _ => 0.0,
    };

    let mut boxes = Vec::new();
    let mut current_main = content_rect.origin.x + main_offset;
    let mut current_main_y = content_rect.origin.y + main_offset;

    for (i, item) in items.iter().enumerate() {
        if i > 0 {
            match parent_style.justify_content {
                JustifyContent::SpaceBetween => {
                    if is_row {
                        current_main += space_between;
                    } else {
                        current_main_y += space_between;
                    }
                }
                JustifyContent::SpaceAround => {
                    let spacing = free_space / (items.len() as f32 * 2.0);
                    if is_row {
                        current_main += spacing * 2.0;
                    } else {
                        current_main_y += spacing * 2.0;
                    }
                }
                JustifyContent::SpaceEvenly => {
                    let spacing = free_space / (items.len() as f32 + 1.0);
                    if is_row {
                        current_main += spacing;
                    } else {
                        current_main_y += spacing;
                    }
                }
                _ => {}
            }
        } else {
            // First item: apply space-around/evenly leading space
            match parent_style.justify_content {
                JustifyContent::SpaceAround => {
                    let spacing = free_space / (items.len() as f32 * 2.0);
                    if is_row {
                        current_main += spacing;
                    } else {
                        current_main_y += spacing;
                    }
                }
                JustifyContent::SpaceEvenly => {
                    let spacing = free_space / (items.len() as f32 + 1.0);
                    if is_row {
                        current_main += spacing;
                    } else {
                        current_main_y += spacing;
                    }
                }
                _ => {}
            }
        }

        // Compute cross-axis position based on align-items
        let container_cross = if is_row { container_height } else { container_width };
        let align = item.style.align_self.unwrap_or(parent_style.align_items);
        let cross_offset = match align {
            AlignItems::FlexStart => 0.0,
            AlignItems::FlexEnd => {
                container_cross - item.cross_size - item.margin_cross_start - item.margin_cross_end
            }
            AlignItems::Center => {
                (container_cross - item.cross_size - item.margin_cross_start - item.margin_cross_end)
                    / 2.0
            }
            AlignItems::Stretch => 0.0,
            AlignItems::Baseline => 0.0, // TODO: baseline alignment
        };

        let rect = if is_row {
            let width = item.base_size;
            // Stretch fills the container cross size, but never below the
            // item's own content-based minimum.
            let height = match align {
                AlignItems::Stretch => (container_cross - item.margin_cross_start - item.margin_cross_end)
                    .max(item.cross_size),
                _ => item.cross_size,
            };
            let x = current_main + item.margin_main_start;
            let y = content_rect.origin.y + cross_offset + item.margin_cross_start;
            Rect::new(PixelPoint::new(x, y), PixelSize::new(width, height))
        } else {
            let height = item.base_size;
            let width = match align {
                AlignItems::Stretch => container_cross - item.margin_cross_start - item.margin_cross_end,
                _ => item.cross_size,
            };
            let x = content_rect.origin.x + cross_offset + item.margin_cross_start;
            let y = current_main_y + item.margin_main_start;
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
                let from_children = children_bottom - rect.origin.y;
                if from_children > layout_box.rect.height() {
                    layout_box.rect.size.height = from_children;
                }
            }

        // Advance main axis
        if is_row {
            current_main += item.base_size + item.margin_main_start + item.margin_main_end;
        } else {
            current_main_y += item.base_size + item.margin_main_start + item.margin_main_end;
        }

        boxes.push(layout_box);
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
    // Parse grid template
    let columns = parse_grid_template(&parent_style.grid_template_columns);
    let rows = parse_grid_template(&parent_style.grid_template_rows);

    let num_columns = columns.len().max(1);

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

    let num_items = visible.len();
    let needed_rows = num_items.div_ceil(num_columns).max(1);

    // Column track sizes.
    let total_gap_width = col_gap * (num_columns.saturating_sub(1)) as f32;
    let available_width = (container_width - total_gap_width).max(0.0);
    let col_sizes = resolve_track_sizes(&columns, available_width, num_columns);

    // Row track sizes: explicit rows resolve against the container height,
    // implicit rows (and "auto" tracks) size to their content.
    let mut row_track_count = rows.len().max(needed_rows);
    if row_track_count == 0 {
        row_track_count = 1;
    }

    // Group items by row index for content-based sizing.
    let mut row_items: Vec<Vec<usize>> = vec![Vec::new(); row_track_count];
    for (idx, (_, style, _)) in visible.iter().enumerate() {
        let row_idx = idx / num_columns;
        if row_idx < row_track_count {
            row_items[row_idx].push(idx);
        }
        let _ = style;
    }

    let mut row_sizes: Vec<f32> = Vec::with_capacity(row_track_count);
    for (row_idx, row_items_in_row) in row_items.iter().enumerate() {
        let track = rows.get(row_idx).copied();
        match track {
            Some(GridTrack::Auto) | None => {
                // Content-based: max intrinsic height of items in this row.
                let mut size = 0.0f32;
                for &item_idx in row_items_in_row {
                    let (element, style, vars) = &visible[item_idx];
                    let width = col_sizes
                        .get(item_idx % num_columns)
                        .copied()
                        .unwrap_or(0.0);
                    let h = estimated_border_height(element, style, vars, ctx, stylesheets, width);
                    size = size.max(h);
                }
                row_sizes.push(size);
            }
            Some(track) => {
                let total_gap_height = row_gap * (row_track_count.saturating_sub(1)) as f32;
                let available_height = (container_height - total_gap_height).max(0.0);
                row_sizes.push(resolve_single_track(track, available_height));
            }
        }
    }

    // Compute track positions
    let col_positions = compute_track_positions(&col_sizes, content_rect.origin.x, col_gap);
    let row_positions = compute_track_positions(&row_sizes, content_rect.origin.y, row_gap);

    // Place children in grid cells (auto-placement: row by row)
    let mut boxes = Vec::new();
    for (index, (child, style, vars)) in visible.iter().enumerate() {
        let col_idx = index % num_columns;
        let row_idx = index / num_columns;

        if col_idx >= col_positions.len() || row_idx >= row_positions.len() {
            continue; // Overflow
        }

        let x = col_positions[col_idx];
        let y = row_positions[row_idx];
        let width = col_sizes[col_idx];
        let height = row_sizes.get(row_idx).copied().unwrap_or(0.0);

        let layout_box = layout_element_box(
            child, style.clone(), vars.clone(),
            Rect::new(PixelPoint::new(x, y), PixelSize::new(width, height)),
            ctx, stylesheets, abspos_containing, index, false, None,
        );

        boxes.push(layout_box);
    }

    boxes
}

/// Parse a grid template string like "1fr 2fr 100px" or "auto 1fr".
fn parse_grid_template(template: &str) -> Vec<GridTrack> {
    if template == "none" || template.is_empty() {
        return Vec::new();
    }

    template
        .split_whitespace()
        .map(|part| {
            if let Some(fr) = part.strip_suffix("fr") {
                GridTrack::Fr(fr.parse().unwrap_or(1.0))
            } else if part == "auto" {
                GridTrack::Auto
            } else if let Some(px) = part.strip_suffix("px") {
                GridTrack::Px(px.parse().unwrap_or(0.0))
            } else if let Some(pct) = part.strip_suffix('%') {
                GridTrack::Percent(pct.parse().unwrap_or(0.0))
            } else if let Ok(n) = part.parse::<f32>() {
                GridTrack::Px(n)
            } else {
                GridTrack::Auto
            }
        })
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum GridTrack {
    Fr(f32),
    Px(f32),
    Percent(f32),
    Auto,
}

/// Resolve track sizes given available space.
fn resolve_track_sizes(tracks: &[GridTrack], available: f32, min_tracks: usize) -> Vec<f32> {
    if tracks.is_empty() {
        // Implicit columns: split the available space evenly.
        return vec![available / min_tracks.max(1) as f32; min_tracks.max(1)];
    }

    let mut sizes = vec![0.0f32; tracks.len()];
    let mut total_fr: f32 = 0.0;
    let mut total_fixed: f32 = 0.0;
    let mut auto_count = 0;

    for (i, track) in tracks.iter().enumerate() {
        match track {
            GridTrack::Fr(f) => total_fr += f,
            GridTrack::Px(px) => {
                sizes[i] = *px;
                total_fixed += px;
            }
            GridTrack::Percent(p) => {
                sizes[i] = available * p / 100.0;
                total_fixed += sizes[i];
            }
            GridTrack::Auto => auto_count += 1,
        }
    }

    let remaining = (available - total_fixed).max(0.0);

    if total_fr > 0.0 {
        for (i, track) in tracks.iter().enumerate() {
            if let GridTrack::Fr(f) = track {
                sizes[i] = remaining * f / total_fr;
            }
        }
    }

    if auto_count > 0 {
        let auto_size = if total_fr > 0.0 {
            0.0 // Auto tracks get 0 if fr tracks exist
        } else {
            remaining / auto_count as f32
        };
        for (i, track) in tracks.iter().enumerate() {
            if matches!(track, GridTrack::Auto) {
                sizes[i] = auto_size;
            }
        }
    }

    // If no fr and no auto, distribute remaining equally
    if total_fr == 0.0 && auto_count == 0 {
        let extra = remaining / tracks.len() as f32;
        for size in &mut sizes {
            *size += extra;
        }
    }

    sizes
}

/// Resolve a single track against the available space.
fn resolve_single_track(track: GridTrack, available: f32) -> f32 {
    match track {
        GridTrack::Fr(_) => available,
        GridTrack::Px(px) => px,
        GridTrack::Percent(p) => available * p / 100.0,
        GridTrack::Auto => available,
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
