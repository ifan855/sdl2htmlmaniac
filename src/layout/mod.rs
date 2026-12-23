// Layout engine — computes positions and sizes for all elements.
// Supports: block/inline layout, flexbox, CSS Grid.

use euclid::{Point2D, Rect, Size2D, Vector2D};
use markup5ever_rcdom::Handle;

use crate::css::{
    compute_style, AlignItems, BoxSizing, ComputedStyle, CssVariables, Display, FlexDirection,
    FlexWrap, JustifyContent, Length,
};
use crate::html;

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
}

impl Default for LayoutContext {
    fn default() -> Self {
        Self {
            viewport_width: 800.0,
            viewport_height: 600.0,
            root_font_size: 16.0,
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
    /// Total outer width including margin
    pub fn outer_width(&self, ctx: &LayoutContext) -> f32 {
        self.rect.width()
            + self.style.margin.left.to_px(
                self.style.font_size.to_px(ctx.root_font_size, ctx.viewport_width, ctx.viewport_height, 0.0),
                ctx.viewport_width,
                ctx.viewport_height,
                self.rect.width(),
            )
            + self.style.margin.right.to_px(
                self.style.font_size.to_px(ctx.root_font_size, ctx.viewport_width, ctx.viewport_height, 0.0),
                ctx.viewport_width,
                ctx.viewport_height,
                self.rect.width(),
            )
    }

    /// Total outer height including margin
    pub fn outer_height(&self, ctx: &LayoutContext) -> f32 {
        self.rect.height()
            + self.style.margin.top.to_px(
                self.style.font_size.to_px(ctx.root_font_size, ctx.viewport_width, ctx.viewport_height, 0.0),
                ctx.viewport_width,
                ctx.viewport_height,
                self.rect.height(),
            )
            + self.style.margin.bottom.to_px(
                self.style.font_size.to_px(ctx.root_font_size, ctx.viewport_width, ctx.viewport_height, 0.0),
                ctx.viewport_width,
                ctx.viewport_height,
                self.rect.height(),
            )
    }

    /// Content box rect (inside padding and border)
    pub fn content_rect(&self, ctx: &LayoutContext) -> PixelRect {
        let font_px = self.style.font_size.to_px(
            ctx.root_font_size,
            ctx.viewport_width,
            ctx.viewport_height,
            self.rect.width(),
        );
        let pad_l = self.style.padding.left.to_px(font_px, ctx.viewport_width, ctx.viewport_height, self.rect.width());
        let pad_t = self.style.padding.top.to_px(font_px, ctx.viewport_width, ctx.viewport_height, self.rect.width());
        let pad_r = self.style.padding.right.to_px(font_px, ctx.viewport_width, ctx.viewport_height, self.rect.width());
        let pad_b = self.style.padding.bottom.to_px(font_px, ctx.viewport_width, ctx.viewport_height, self.rect.width());
        let bor_l = self.style.border_width.left.to_px(font_px, ctx.viewport_width, ctx.viewport_height, self.rect.width());
        let bor_t = self.style.border_width.top.to_px(font_px, ctx.viewport_width, ctx.viewport_height, self.rect.width());
        let bor_r = self.style.border_width.right.to_px(font_px, ctx.viewport_width, ctx.viewport_height, self.rect.width());
        let bor_b = self.style.border_width.bottom.to_px(font_px, ctx.viewport_width, ctx.viewport_height, self.rect.width());

        Rect::new(
            PixelPoint::new(self.rect.origin.x + pad_l + bor_l, self.rect.origin.y + pad_t + bor_t),
            PixelSize::new(
                (self.rect.width() - pad_l - pad_r - bor_l - bor_r).max(0.0),
                (self.rect.height() - pad_t - pad_b - bor_t - bor_b).max(0.0),
            ),
        )
    }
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
        compute_style(&root, stylesheets, None, &CssVariables::new(), 0, &root_element_children)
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
        Display::Flex | Display::InlineFlex => {
            layout_flex_container(element_children, content_rect, ctx, stylesheets, parent_style, parent_vars)
        }
        Display::Grid | Display::InlineGrid => {
            layout_grid_container(element_children, content_rect, ctx, stylesheets, parent_style, parent_vars)
        }
        _ => layout_block_container(element_children, content_rect, ctx, stylesheets, parent_style, parent_vars),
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
        );

        if style.display == Display::None || style.visibility == crate::css::Visibility::Hidden {
            continue;
        }

        let font_px = style.font_size.to_px(
            ctx.root_font_size,
            ctx.viewport_width,
            ctx.viewport_height,
            available_width,
        );

        // Resolve dimensions
        let margin_l = style.margin.left.to_px(font_px, ctx.viewport_width, ctx.viewport_height, available_width);
        let margin_r = style.margin.right.to_px(font_px, ctx.viewport_width, ctx.viewport_height, available_width);
        let margin_t = style.margin.top.to_px(font_px, ctx.viewport_width, ctx.viewport_height, available_width);
        let margin_b = style.margin.bottom.to_px(font_px, ctx.viewport_width, ctx.viewport_height, available_width);
        let pad_l = style.padding.left.to_px(font_px, ctx.viewport_width, ctx.viewport_height, available_width);
        let pad_r = style.padding.right.to_px(font_px, ctx.viewport_width, ctx.viewport_height, available_width);
        let pad_t = style.padding.top.to_px(font_px, ctx.viewport_width, ctx.viewport_height, available_width);
        let pad_b = style.padding.bottom.to_px(font_px, ctx.viewport_width, ctx.viewport_height, available_width);
        let bor_l = style.border_width.left.to_px(font_px, ctx.viewport_width, ctx.viewport_height, available_width);
        let bor_r = style.border_width.right.to_px(font_px, ctx.viewport_width, ctx.viewport_height, available_width);
        let bor_t = style.border_width.top.to_px(font_px, ctx.viewport_width, ctx.viewport_height, available_width);
        let bor_b = style.border_width.bottom.to_px(font_px, ctx.viewport_width, ctx.viewport_height, available_width);

        let box_sizing_width = match style.box_sizing {
            BoxSizing::ContentBox => pad_l + pad_r + bor_l + bor_r,
            BoxSizing::BorderBox => 0.0,
        };
        let box_sizing_height = match style.box_sizing {
            BoxSizing::ContentBox => pad_t + pad_b + bor_t + bor_b,
            BoxSizing::BorderBox => 0.0,
        };

        // Width: if auto, fill available space (minus margins)
        let width = match &style.width {
            Length::Auto => (available_width - margin_l - margin_r).max(0.0),
            Length::None => 0.0,
            l => {
                let resolved = l.to_px(font_px, ctx.viewport_width, ctx.viewport_height, available_width);
                match style.box_sizing {
                    BoxSizing::ContentBox => resolved + box_sizing_width,
                    BoxSizing::BorderBox => resolved,
                }
            }
        };

        // Height: auto means content-based; for now, use a default or compute from children
        let height = match &style.height {
            Length::Auto => {
                // Will be determined by children layout; use 0 for now and adjust
                0.0
            }
            Length::None => 0.0,
            l => {
                let resolved = l.to_px(font_px, ctx.viewport_width, ctx.viewport_height, available_width);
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

        // If height was auto, compute from children
        if matches!(style.height, Length::Auto) && !layout_box.children.is_empty() {
            let children_bottom = layout_box
                .children
                .iter()
                .map(|c| c.rect.max_y())
                .fold(rect.origin.y, f32::max);
            let new_height = (children_bottom - rect.origin.y + pad_b + bor_b).max(0.0);
            layout_box.rect.size.height = match style.box_sizing {
                BoxSizing::ContentBox => new_height - pad_t - pad_b - bor_t - bor_b,
                BoxSizing::BorderBox => new_height,
            };
        }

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
    let font_px = parent_style.font_size.to_px(
        ctx.root_font_size,
        ctx.viewport_width,
        ctx.viewport_height,
        container_width,
    );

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
            ctx.viewport_width,
            ctx.viewport_height,
            container_width,
        );

        let (margin_main_start, margin_main_end, margin_cross_start, margin_cross_end) =
            if is_row {
                (
                    style.margin.left.to_px(item_font_px, ctx.viewport_width, ctx.viewport_height, container_width),
                    style.margin.right.to_px(item_font_px, ctx.viewport_width, ctx.viewport_height, container_width),
                    style.margin.top.to_px(item_font_px, ctx.viewport_width, ctx.viewport_height, container_width),
                    style.margin.bottom.to_px(item_font_px, ctx.viewport_width, ctx.viewport_height, container_width),
                )
            } else {
                (
                    style.margin.top.to_px(item_font_px, ctx.viewport_width, ctx.viewport_height, container_height),
                    style.margin.bottom.to_px(item_font_px, ctx.viewport_width, ctx.viewport_height, container_height),
                    style.margin.left.to_px(item_font_px, ctx.viewport_width, ctx.viewport_height, container_width),
                    style.margin.right.to_px(item_font_px, ctx.viewport_width, ctx.viewport_height, container_width),
                )
            };

        let base_size = if is_row {
            match &style.width {
                Length::Auto => 0.0, // Will be content-based; approximate
                Length::None => 0.0,
                l => l.to_px(item_font_px, ctx.viewport_width, ctx.viewport_height, container_width),
            }
        } else {
            match &style.height {
                Length::Auto => 0.0,
                Length::None => 0.0,
                l => l.to_px(item_font_px, ctx.viewport_width, ctx.viewport_height, container_height),
            }
        };

        let cross_size = if is_row {
            match &style.height {
                Length::Auto => container_height, // stretch by default
                Length::None => 0.0,
                l => l.to_px(item_font_px, ctx.viewport_width, ctx.viewport_height, container_height),
            }
        } else {
            match &style.width {
                Length::Auto => container_width,
                Length::None => 0.0,
                l => l.to_px(item_font_px, ctx.viewport_width, ctx.viewport_height, container_width),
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

    let mut main_offset = match parent_style.justify_content {
        JustifyContent::FlexStart => 0.0,
        JustifyContent::FlexEnd => free_space,
        JustifyContent::Center => free_space / 2.0,
        JustifyContent::SpaceBetween => {
            if items.len() > 1 {
                // Space is distributed between items, handled below
                0.0
            } else {
                0.0
            }
        }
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
        let cross_offset = match item.style.align_self.unwrap_or(parent_style.align_items) {
            AlignItems::FlexStart => 0.0,
            AlignItems::FlexEnd => {
                let container_cross = if is_row { container_height } else { container_width };
                container_cross - item.cross_size - item.margin_cross_start - item.margin_cross_end
            }
            AlignItems::Center => {
                let container_cross = if is_row { container_height } else { container_width };
                (container_cross - item.cross_size - item.margin_cross_start - item.margin_cross_end) / 2.0
            }
            AlignItems::Stretch => 0.0, // stretch to fill
            AlignItems::Baseline => 0.0, // TODO: baseline alignment
        };

        let (rect, item_cross_size) = if is_row {
            let width = item.base_size;
            let height = match item.style.align_self.unwrap_or(parent_style.align_items) {
                AlignItems::Stretch => {
                    container_height - item.margin_cross_start - item.margin_cross_end
                }
                _ => item.cross_size,
            };
            let x = current_main + item.margin_main_start;
            let y = content_rect.origin.y + cross_offset + item.margin_cross_start;
            (
                Rect::new(PixelPoint::new(x, y), PixelSize::new(width, height)),
                height,
            )
        } else {
            let height = item.base_size;
            let width = match item.style.align_self.unwrap_or(parent_style.align_items) {
                AlignItems::Stretch => {
                    container_width - item.margin_cross_start - item.margin_cross_end
                }
                _ => item.cross_size,
            };
            let x = content_rect.origin.x + cross_offset + item.margin_cross_start;
            let y = current_main_y + item.margin_main_start;
            (
                Rect::new(PixelPoint::new(x, y), PixelSize::new(width, height)),
                width,
            )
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
    let num_rows = rows.len().max(1);

    let container_width = content_rect.width();
    let container_height = content_rect.height();
    let gap = parent_style.grid_gap.to_px(
        parent_style.font_size.to_px(ctx.root_font_size, ctx.viewport_width, ctx.viewport_height, container_width),
        ctx.viewport_width,
        ctx.viewport_height,
        container_width,
    );

    // Compute track sizes
    let total_gap_width = gap * (num_columns.saturating_sub(1)) as f32;
    let total_gap_height = gap * (num_rows.saturating_sub(1)) as f32;
    let available_width = container_width - total_gap_width;
    let available_height = container_height - total_gap_height;

    let col_sizes = resolve_track_sizes(&columns, available_width);
    let row_sizes = resolve_track_sizes(&rows, available_height);

    // Compute track positions
    let col_positions = compute_track_positions(&col_sizes, content_rect.origin.x, gap);
    let row_positions = compute_track_positions(&row_sizes, content_rect.origin.y, gap);

    // Place children in grid cells (auto-placement: row by row)
    let mut boxes = Vec::new();
    for (index, child) in children.iter().enumerate() {
        let siblings = children.clone();
        let (style, vars) = compute_style(
            child,
            stylesheets,
            Some(parent_style),
            parent_vars,
            index,
            &siblings,
        );

        if style.display == Display::None || style.visibility == crate::css::Visibility::Hidden {
            continue;
        }

        // Auto-placement: fill row by row
        let col_idx = index % num_columns;
        let row_idx = index / num_columns;

        if col_idx >= col_positions.len() || row_idx >= row_positions.len() {
            continue; // Overflow
        }

        let x = col_positions[col_idx];
        let y = row_positions[row_idx];
        let width = col_sizes[col_idx];
        let height = row_sizes.get(row_idx).copied().unwrap_or(50.0);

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

#[derive(Debug, Clone, Copy)]
enum GridTrack {
    Fr(f32),
    Px(f32),
    Percent(f32),
    Auto,
}

/// Resolve track sizes given available space.
fn resolve_track_sizes(tracks: &[GridTrack], available: f32) -> Vec<f32> {
    if tracks.is_empty() {
        return vec![available];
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

fn compute_track_positions(sizes: &[f32], start: f32, gap: f32) -> Vec<f32> {
    let mut positions = Vec::with_capacity(sizes.len());
    let mut current = start;
    for size in sizes {
        positions.push(current);
        current += size + gap;
    }
    positions
}
