// Layout engine — computes positions and sizes for all elements.
// Supports: block/inline layout, flexbox, CSS Grid.
//
// Auto heights are content-based: text is measured (via the font subsystem)
// and wrapped at the available width, and element children stack naturally.

use std::collections::HashMap;

use euclid::{Point2D, Rect, Size2D, Vector2D};
use markup5ever_rcdom::Handle;

use crate::css::{
    compute_style, AlignItems, BoxSizing, ComputedStyle, CssVariables, Display, FlexDirection,
    JustifyContent, Length,
};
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
}

impl Default for LayoutContext {
    fn default() -> Self {
        Self {
            viewport_width: 800.0,
            viewport_height: 600.0,
            root_font_size: 16.0,
            style_overrides: HashMap::new(),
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
        letter_spacing: resolve(style.letter_spacing, font_px, ctx, 0.0),
        word_spacing: resolve(style.word_spacing, font_px, ctx, 0.0),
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
            let margin_t = resolve(child_style.margin.top, child_font_px, ctx, content_width);
            let margin_b = resolve(child_style.margin.bottom, child_font_px, ctx, content_width);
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
    let pad_t = resolve(style.padding.top, font_px, ctx, border_width);
    let pad_b = resolve(style.padding.bottom, font_px, ctx, border_width);
    let bor_t = resolve(style.border_width.top, font_px, ctx, border_width);
    let bor_b = resolve(style.border_width.bottom, font_px, ctx, border_width);
    let content_width = (border_width - pad_t - pad_b - bor_t - bor_b).max(0.0);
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

    let mut root_box = LayoutBox {
        element: root.clone(),
        rect: Rect::new(
            PixelPoint::new(0.0, 0.0),
            PixelSize::new(ctx.viewport_width, ctx.viewport_height),
        ),
        style,
        children: Vec::new(),
        variables: vars.clone(),
    };

    // Layout children
    let content = root_box.content_rect(ctx);
    root_box.children = layout_children(
        &root,
        content,
        ctx,
        stylesheets,
        &root_box.style,
        &vars,
    );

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
    stylesheets: &[crate::css::parser::StyleSheet],
    parent_style: &ComputedStyle,
    parent_vars: &CssVariables,
) -> Vec<LayoutBox> {
    let children = html::children(element);
    let element_children: Vec<Handle> = children
        .iter()
        .filter(|h| html::is_element(h))
        .cloned()
        .collect();

    if element_children.is_empty() {
        return Vec::new();
    }

    // Determine layout mode based on parent's display
    match parent_style.display {
        Display::Flex | Display::InlineFlex => layout_flex_container(
            element_children,
            content_rect,
            ctx,
            stylesheets,
            parent_style,
            parent_vars,
        ),
        Display::Grid | Display::InlineGrid => layout_grid_container(
            element_children,
            content_rect,
            ctx,
            stylesheets,
            parent_style,
            parent_vars,
        ),
        _ => layout_block_container(
            element_children,
            content_rect,
            ctx,
            stylesheets,
            parent_style,
            parent_vars,
        ),
    }
}

/// Block layout: stack children vertically.
fn layout_block_container(
    children: Vec<Handle>,
    content_rect: PixelRect,
    ctx: &LayoutContext,
    stylesheets: &[crate::css::parser::StyleSheet],
    parent_style: &ComputedStyle,
    parent_vars: &CssVariables,
) -> Vec<LayoutBox> {
    let mut boxes = Vec::new();
    let mut y_offset = content_rect.origin.y;
    let available_width = content_rect.width();

    for (index, child) in children.iter().enumerate() {
        let siblings: Vec<Handle> = children.clone();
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

        let font_px = style.font_size.to_px(
            ctx.root_font_size,
            ctx.root_font_size,
            ctx.viewport_width,
            ctx.viewport_height,
            available_width,
        );

        // Resolve dimensions
        let margin_l = resolve(style.margin.left, font_px, ctx, available_width);
        let margin_r = resolve(style.margin.right, font_px, ctx, available_width);
        let margin_t = resolve(style.margin.top, font_px, ctx, available_width);
        let margin_b = resolve(style.margin.bottom, font_px, ctx, available_width);
        let pad_l = resolve(style.padding.left, font_px, ctx, available_width);
        let pad_r = resolve(style.padding.right, font_px, ctx, available_width);
        let pad_t = resolve(style.padding.top, font_px, ctx, available_width);
        let pad_b = resolve(style.padding.bottom, font_px, ctx, available_width);
        let bor_l = resolve(style.border_width.left, font_px, ctx, available_width);
        let bor_r = resolve(style.border_width.right, font_px, ctx, available_width);
        let bor_t = resolve(style.border_width.top, font_px, ctx, available_width);
        let bor_b = resolve(style.border_width.bottom, font_px, ctx, available_width);

        let box_sizing_width = match style.box_sizing {
            BoxSizing::ContentBox => pad_l + pad_r + bor_l + bor_r,
            BoxSizing::BorderBox => 0.0,
        };
        let box_sizing_height = match style.box_sizing {
            BoxSizing::ContentBox => pad_t + pad_b + bor_t + bor_b,
            BoxSizing::BorderBox => 0.0,
        };

        // Width: if auto, fill available space (minus margins)
        let mut width = match &style.width {
            Length::Auto => (available_width - margin_l - margin_r).max(0.0),
            Length::None => 0.0,
            l => {
                let resolved = resolve(*l, font_px, ctx, available_width);
                match style.box_sizing {
                    BoxSizing::ContentBox => resolved + box_sizing_width,
                    BoxSizing::BorderBox => resolved,
                }
            }
        };
        // Clamp by min/max width.
        if !matches!(style.max_width, Length::None) {
            width = width.min(resolve(style.max_width, font_px, ctx, available_width));
        }
        if !matches!(style.min_width, Length::Auto | Length::None) {
            width = width.max(resolve(style.min_width, font_px, ctx, available_width));
        }

        // Height: auto means content-based; start at 0 and adjust below.
        let mut height = match &style.height {
            Length::Auto => 0.0,
            Length::None => 0.0,
            l => {
                let resolved = resolve(*l, font_px, ctx, available_width);
                match style.box_sizing {
                    BoxSizing::ContentBox => resolved + box_sizing_height,
                    BoxSizing::BorderBox => resolved,
                }
            }
        };

        let x = content_rect.origin.x + margin_l;
        let y = y_offset + margin_t;

        let rect = Rect::new(
            PixelPoint::new(x, y),
            PixelSize::new(width, height),
        );

        let mut layout_box = LayoutBox {
            element: child.clone(),
            rect,
            style: style.clone(),
            children: Vec::new(),
            variables: vars.clone(),
        };

        // Layout children recursively
        let child_content = layout_box.content_rect(ctx);
        layout_box.children = layout_children(
            child,
            child_content,
            ctx,
            stylesheets,
            &layout_box.style,
            &layout_box.variables,
        );

        // If height was auto, compute from children and/or wrapped text.
        if matches!(style.height, Length::Auto) {
            let mut auto_border_height = 0.0;
            if !layout_box.children.is_empty() {
                let children_bottom = layout_box
                    .children
                    .iter()
                    .map(|c| c.rect.max_y())
                    .fold(rect.origin.y, f32::max);
                auto_border_height = (children_bottom - rect.origin.y + pad_b + bor_b).max(0.0);
            }
            // Wrapped direct text height.
            let text_h = text_content_height(
                child,
                &style,
                font_px,
                (width - pad_l - pad_r - bor_l - bor_r).max(0.0),
                ctx,
            );
            auto_border_height = auto_border_height.max(text_h + pad_t + pad_b + bor_t + bor_b);
            height = match style.box_sizing {
                BoxSizing::ContentBox => auto_border_height - pad_t - pad_b - bor_t - bor_b,
                BoxSizing::BorderBox => auto_border_height,
            }
            .max(0.0);
            layout_box.rect.size.height = height;
        }

        // Clamp by min/max height.
        let mut final_height = layout_box.rect.height();
        if !matches!(style.max_height, Length::None) {
            final_height =
                final_height.min(resolve(style.max_height, font_px, ctx, available_width));
        }
        if !matches!(style.min_height, Length::Auto | Length::None) {
            final_height =
                final_height.max(resolve(style.min_height, font_px, ctx, available_width));
        }
        layout_box.rect.size.height = final_height.max(0.0);

        y_offset = layout_box.rect.max_y() + margin_b;
        boxes.push(layout_box);
    }

    boxes
}

/// Flexbox layout.
fn layout_flex_container(
    children: Vec<Handle>,
    content_rect: PixelRect,
    ctx: &LayoutContext,
    stylesheets: &[crate::css::parser::StyleSheet],
    parent_style: &ComputedStyle,
    parent_vars: &CssVariables,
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
                resolve(style.margin.left, item_font_px, ctx, container_width),
                resolve(style.margin.right, item_font_px, ctx, container_width),
                resolve(style.margin.top, item_font_px, ctx, container_width),
                resolve(style.margin.bottom, item_font_px, ctx, container_width),
            )
        } else {
            (
                resolve(style.margin.top, item_font_px, ctx, container_height),
                resolve(style.margin.bottom, item_font_px, ctx, container_height),
                resolve(style.margin.left, item_font_px, ctx, container_width),
                resolve(style.margin.right, item_font_px, ctx, container_width),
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
                l => resolve(*l, item_font_px, ctx, container_width),
            }
        } else {
            match &style.height {
                Length::Auto => intrinsic_cross,
                Length::None => 0.0,
                l => resolve(*l, item_font_px, ctx, container_height),
            }
        };

        let cross_size = if is_row {
            match &style.height {
                Length::Auto => intrinsic_cross.max(0.0),
                Length::None => 0.0,
                l => resolve(*l, item_font_px, ctx, container_height),
            }
        } else {
            match &style.width {
                Length::Auto => 0.0,
                Length::None => 0.0,
                l => resolve(*l, item_font_px, ctx, container_width),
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

        let mut layout_box = LayoutBox {
            element: item.element.clone(),
            rect,
            style: item.style.clone(),
            children: Vec::new(),
            variables: item.vars.clone(),
        };

        // Layout children recursively
        let child_content = layout_box.content_rect(ctx);
        layout_box.children = layout_children(
            &item.element,
            child_content,
            ctx,
            stylesheets,
            &layout_box.style,
            &layout_box.variables,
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
    let row_gap = resolve(parent_style.grid_gap, parent_font_px, ctx, container_width);
    let col_gap = resolve(parent_style.grid_column_gap, parent_font_px, ctx, container_width);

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

        let mut layout_box = LayoutBox {
            element: child.clone(),
            rect: Rect::new(PixelPoint::new(x, y), PixelSize::new(width, height)),
            style: style.clone(),
            children: Vec::new(),
            variables: vars.clone(),
        };

        // Layout children recursively
        let child_content = layout_box.content_rect(ctx);
        layout_box.children = layout_children(
            child,
            child_content,
            ctx,
            stylesheets,
            &layout_box.style,
            &layout_box.variables,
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
