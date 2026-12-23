//! Simplified CSS table layout: rows, columns, and cells.

use markup5ever_rcdom::Handle;

use crate::css::{compute_style, ComputedStyle, CssVariables, Display, Length, Visibility};
use crate::html;
use crate::layout::{
    estimated_border_height, layout_element_box, resolve, LayoutBox, LayoutContext, PixelPoint,
    PixelRect, PixelSize,
};

type Sheet = crate::css::parser::StyleSheet;

/// Lay out the children of a `display: table` element.
pub(crate) fn layout_table(
    element: &Handle,
    content_rect: PixelRect,
    ctx: &LayoutContext,
    stylesheets: &[Sheet],
    parent_style: &ComputedStyle,
    parent_vars: &CssVariables,
    abspos_containing: PixelRect,
) -> (Vec<LayoutBox>, f32) {
    let mut boxes = Vec::new();
    let mut y = content_rect.origin.y;
    let mut captions = Vec::new();
    let mut groups: Vec<(Option<Handle>, ComputedStyle, CssVariables, Vec<Handle>)> = Vec::new();

    let children = html::children(element);
    let element_children: Vec<Handle> = children
        .iter()
        .filter(|h| html::is_element(h))
        .cloned()
        .collect();

    for (index, child) in element_children.iter().enumerate() {
        let (style, vars) = compute_style(
            child,
            stylesheets,
            Some(parent_style),
            parent_vars,
            index,
            &element_children,
            ctx.root_font_size,
            &ctx.style_overrides,
        );
        if style.display == Display::None || style.visibility == Visibility::Hidden {
            continue;
        }
        match style.display {
            Display::TableCaption => {
                let rect = PixelRect::new(
                    PixelPoint::new(content_rect.origin.x, y),
                    PixelSize::new(content_rect.width(), 0.0),
                );
                let b = layout_element_box(
                    child, style, vars, rect, ctx, stylesheets, abspos_containing, index, true, None,
                );
                y = b.rect.max_y();
                captions.push(b);
            }
            Display::TableHeaderGroup
            | Display::TableRowGroup
            | Display::TableFooterGroup => {
                let rows: Vec<Handle> = html::children(child)
                    .into_iter()
                    .filter(|h| html::tag_name(h).as_deref() == Some("tr"))
                    .collect();
                groups.push((Some(child.clone()), style, vars, rows));
            }
            Display::TableRow => {
                groups.push((None, style, vars, vec![child.clone()]));
            }
            _ => {}
        }
    }

    // Collect all rows and determine column count.
    let mut all_rows: Vec<(Handle, ComputedStyle, CssVariables, Vec<Handle>)> = Vec::new();
    for (_, _, _, rows) in &groups {
        for (row_idx, row) in rows.iter().enumerate() {
            let (style, vars) = compute_style(
                row,
                stylesheets,
                Some(parent_style),
                parent_vars,
                row_idx,
                rows,
                ctx.root_font_size,
                &ctx.style_overrides,
            );
            if style.display == Display::None || style.visibility == Visibility::Hidden {
                continue;
            }
            let cells: Vec<Handle> = html::children(row)
                .into_iter()
                .filter(|h| html::is_element(h))
                .collect();
            all_rows.push((row.clone(), style, vars, cells));
        }
    }
    let num_cols = all_rows.iter().map(|r| r.3.len()).max().unwrap_or(0);
    if num_cols == 0 {
        boxes.extend(captions);
        return (boxes, y);
    }

    // Column widths: prefer explicit cell widths from the first row, otherwise
    // distribute the table's available width evenly.
    let mut col_widths = vec![0.0f32; num_cols];
    let mut explicit_total = 0.0;
    for (col, cell) in all_rows[0].3.iter().take(num_cols).enumerate() {
        if let Some(css) = html::get_attribute(cell, "style") {
            if let Some(px) = css
                .split(';')
                .find_map(|d| d.split_once(':').and_then(|(p, v)| (p.trim() == "width").then(|| v.trim())))
                .and_then(|v| v.strip_suffix("px"))
                .and_then(|v| v.parse::<f32>().ok())
            {
                col_widths[col] = px;
                explicit_total += px;
            }
        }
    }
    let remaining = (content_rect.width() - explicit_total).max(0.0);
    let unspecified = col_widths.iter().filter(|w| **w <= 0.0).count();
    if unspecified > 0 {
        let share = remaining / unspecified as f32;
        for w in &mut col_widths {
            if *w <= 0.0 {
                *w = share;
            }
        }
    } else if explicit_total < content_rect.width() {
        let extra = (content_rect.width() - explicit_total) / num_cols as f32;
        for w in &mut col_widths {
            *w += extra;
        }
    }

    // Lay out rows, building boxes for cells.
    let mut laid_out_rows: Vec<LayoutBox> = Vec::new();
    for (row, row_style, row_vars, cells) in &all_rows {
        let row_font = row_style.font_size.to_px(
            ctx.root_font_size,
            ctx.root_font_size,
            ctx.viewport_width,
            ctx.viewport_height,
            content_rect.width(),
        );
        let explicit_row_h = match &row_style.height {
            Length::Auto | Length::None => None,
            l => Some(resolve(l.clone(), row_font, ctx, content_rect.width())),
        };
        let mut cell_boxes = Vec::new();
        let mut x = content_rect.origin.x;
        let mut row_height = explicit_row_h.unwrap_or(0.0);
        for (col, cell) in cells.iter().take(num_cols).enumerate() {
            let (cell_style, cell_vars) = compute_style(
                cell,
                stylesheets,
                Some(row_style),
                row_vars,
                col,
                cells,
                ctx.root_font_size,
                &ctx.style_overrides,
            );
            if cell_style.display == Display::None || cell_style.visibility == Visibility::Hidden {
                x += col_widths[col];
                continue;
            }
            let cb_font = cell_style.font_size.to_px(
                ctx.root_font_size,
                ctx.root_font_size,
                ctx.viewport_width,
                ctx.viewport_height,
                col_widths[col],
            );
            let pad_l = resolve(cell_style.padding.left.clone(), cb_font, ctx, col_widths[col]);
            let pad_r = resolve(cell_style.padding.right.clone(), cb_font, ctx, col_widths[col]);
            let pad_t = resolve(cell_style.padding.top.clone(), cb_font, ctx, col_widths[col]);
            let pad_b = resolve(cell_style.padding.bottom.clone(), cb_font, ctx, col_widths[col]);
            let bor_l = resolve(cell_style.border_width.left.clone(), cb_font, ctx, col_widths[col]);
            let bor_r = resolve(cell_style.border_width.right.clone(), cb_font, ctx, col_widths[col]);
            let bor_t = resolve(cell_style.border_width.top.clone(), cb_font, ctx, col_widths[col]);
            let bor_b = resolve(cell_style.border_width.bottom.clone(), cb_font, ctx, col_widths[col]);
            let content_w = (col_widths[col] - pad_l - pad_r - bor_l - bor_r).max(0.0);

            let est = estimated_border_height(cell, &cell_style, &cell_vars, ctx, stylesheets, col_widths[col]);
            let est = match &cell_style.height {
                Length::Auto | Length::None => est,
                l => resolve(l.clone(), cb_font, ctx, col_widths[col])
                    + match cell_style.box_sizing {
                        crate::css::BoxSizing::ContentBox => pad_t + pad_b + bor_t + bor_b,
                        crate::css::BoxSizing::BorderBox => 0.0,
                    },
            };
            row_height = row_height.max(est);
            let cell_rect = PixelRect::new(
                PixelPoint::new(x, y),
                PixelSize::new(col_widths[col], est.max(pad_t + pad_b + bor_t + bor_b)),
            );
            let b = layout_element_box(
                cell, cell_style, cell_vars, cell_rect, ctx, stylesheets, abspos_containing, col, false, None,
            );
            row_height = row_height.max(b.rect.height());
            let _ = content_w;
            cell_boxes.push(b);
            x += col_widths[col];
        }
        let mut row_box = LayoutBox::new(
            row.clone(),
            PixelRect::new(
                PixelPoint::new(content_rect.origin.x, y),
                PixelSize::new(content_rect.width(), row_height),
            ),
            row_style.clone(),
            row_vars.clone(),
        );
        row_box.children = cell_boxes;
        laid_out_rows.push(row_box);
        y += row_height;
    }

    // Preserve row-group wrappers so group backgrounds/borders render.
    if groups.iter().any(|(h, _, _, _)| h.is_some()) {
        for (group_handle, group_style, group_vars, rows) in &groups {
            let Some(handle) = group_handle else {
                // Ungrouped rows: emit directly.
                for rb in &laid_out_rows {
                    if rows.iter().any(|r| std::rc::Rc::ptr_eq(r, &rb.element)) {
                        boxes.push(rb.clone());
                    }
                }
                continue;
            };
            let group_rows: Vec<LayoutBox> = laid_out_rows
                .iter()
                .filter(|rb| rows.iter().any(|r| std::rc::Rc::ptr_eq(r, &rb.element)))
                .cloned()
                .collect();
            if group_rows.is_empty() {
                continue;
            }
            let top = group_rows[0].rect.origin.y;
            let bottom = group_rows.last().unwrap().rect.max_y();
            let mut gb = LayoutBox::new(
                handle.clone(),
                PixelRect::new(
                    PixelPoint::new(content_rect.origin.x, top),
                    PixelSize::new(content_rect.width(), bottom - top),
                ),
                group_style.clone(),
                group_vars.clone(),
            );
            gb.children = group_rows;
            boxes.push(gb);
        }
    } else {
        boxes.extend(laid_out_rows);
    }

    // Captions paint first (above the table content).
    let mut result = captions;
    result.extend(boxes);
    (result, y)
}

/// Lay out cells of a standalone `display: table-row` element horizontally.
pub(crate) fn layout_row_children(
    element: &Handle,
    content_rect: PixelRect,
    ctx: &LayoutContext,
    stylesheets: &[Sheet],
    parent_style: &ComputedStyle,
    parent_vars: &CssVariables,
    abspos_containing: PixelRect,
) -> Vec<LayoutBox> {
    let children: Vec<Handle> = html::children(element)
        .into_iter()
        .filter(|h| html::is_element(h))
        .collect();
    let num = children.len().max(1);
    let col_w = content_rect.width() / num as f32;
    let mut boxes = Vec::new();
    let mut x = content_rect.origin.x;
    for (col, child) in children.iter().enumerate() {
        let (style, vars) = compute_style(
            child,
            stylesheets,
            Some(parent_style),
            parent_vars,
            col,
            &children,
            ctx.root_font_size,
            &ctx.style_overrides,
        );
        if style.display == Display::None || style.visibility == Visibility::Hidden {
            continue;
        }
        let h = estimated_border_height(child, &style, &vars, ctx, stylesheets, col_w);
        let rect = PixelRect::new(PixelPoint::new(x, content_rect.origin.y), PixelSize::new(col_w, h));
        boxes.push(layout_element_box(
            child, style, vars, rect, ctx, stylesheets, abspos_containing, col, true, None,
        ));
        x += col_w;
    }
    boxes
}
