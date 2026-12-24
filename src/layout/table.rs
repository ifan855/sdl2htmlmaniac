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
    // --- cell placement (colspan / rowspan) ---------------------------------
    let mut occupied: Vec<Vec<bool>> = Vec::new();
    let mut row_cells: Vec<Vec<TableCell>> = Vec::new();
    for (row_idx, (_row, row_style, row_vars, cells)) in all_rows.iter().enumerate() {
        while occupied.len() <= row_idx {
            occupied.push(Vec::new());
        }
        let mut col = 0usize;
        let mut placed: Vec<TableCell> = Vec::new();
        for (cell_idx, cell) in cells.iter().enumerate() {
            let (style, vars) = compute_style(
                cell,
                stylesheets,
                Some(row_style),
                row_vars,
                cell_idx,
                cells,
                ctx.root_font_size,
                &ctx.style_overrides,
            );
            if style.display == Display::None || style.visibility == Visibility::Hidden {
                continue;
            }
            while occupied
                .get(row_idx)
                .map(|r| r.get(col).copied().unwrap_or(false))
                .unwrap_or(false)
            {
                col += 1;
            }
            let col_span = html::get_attribute(cell, "colspan")
                .and_then(|v| v.trim().parse::<usize>().ok())
                .unwrap_or(1)
                .clamp(1, 64);
            let row_span = html::get_attribute(cell, "rowspan")
                .and_then(|v| v.trim().parse::<usize>().ok())
                .unwrap_or(1)
                .clamp(1, 512);
            occupy_cell(&mut occupied, row_idx, col, row_span, col_span);
            placed.push(TableCell {
                handle: cell.clone(),
                style,
                vars,
                col,
                col_span,
                row_span,
            });
            col += col_span;
        }
        row_cells.push(placed);
    }

    let num_cols = occupied
        .iter()
        .map(|r| r.len())
        .max()
        .unwrap_or(0)
        .max(
            row_cells
                .iter()
                .map(|cells| cells.iter().map(|c| c.col + c.col_span).max().unwrap_or(0))
                .max()
                .unwrap_or(0),
        );
    if num_cols == 0 {
        boxes.extend(captions);
        return (boxes, y);
    }

    // `border-spacing` (only meaningful with separated borders): one gap
    // between neighbouring columns/rows plus an outer gap on every edge.
    // `parent_style` is the table's own computed style.
    let (hspace, vspace) = if parent_style
        .border_collapse
        .trim()
        .eq_ignore_ascii_case("collapse")
    {
        (0.0, 0.0)
    } else {
        let (h, v) = parent_style.border_spacing;
        (h.max(0.0), v.max(0.0))
    };

    // Column widths: explicit cell widths first, then a fair share of the rest.
    // The available width loses (columns + 1) border-spacing gaps.
    let usable_width = (content_rect.width() - hspace * (num_cols as f32 + 1.0)).max(0.0);
    let mut col_widths = vec![0.0f32; num_cols];
    if let Some(first_row) = row_cells.first() {
        for cell in first_row {
            let Some(spec) = explicit_cell_width(&cell.handle) else {
                continue;
            };
            let span = cell.col_span.max(1) as f32;
            let width = if let Some(px) = spec.strip_suffix("px").and_then(|v| v.trim().parse::<f32>().ok()) {
                Some(px)
            } else if let Some(pct) = spec.strip_suffix('%').and_then(|v| v.trim().parse::<f32>().ok()) {
                Some(usable_width * pct / 100.0)
            } else {
                spec.parse::<f32>().ok()
            };
            if let Some(width) = width {
                let per = width / span;
                for c in cell.col..(cell.col + cell.col_span).min(num_cols) {
                    col_widths[c] = per;
                }
            }
        }
    }
    let explicit_total: f32 = col_widths.iter().sum();
    let unspecified = col_widths.iter().filter(|w| **w <= 0.0).count();
    let remaining = (usable_width - explicit_total).max(0.0);
    if unspecified > 0 {
        let share = remaining / unspecified as f32;
        for w in &mut col_widths {
            if *w <= 0.0 {
                *w = share;
            }
        }
    } else if explicit_total < usable_width {
        let extra = (usable_width - explicit_total) / num_cols as f32;
        for w in &mut col_widths {
            *w += extra;
        }
    }

    let mut col_offsets = Vec::with_capacity(num_cols);
    let mut cursor_x = content_rect.origin.x + hspace;
    for w in &col_widths {
        col_offsets.push(cursor_x);
        cursor_x += w + hspace;
    }
    let span_width = |cell: &TableCell| -> f32 {
        (cell.col..(cell.col + cell.col_span).min(num_cols))
            .map(|c| col_widths[c])
            .sum()
    };

    // Measure cell heights, then size rows (distributing rowspans).
    let mut cell_heights: Vec<Vec<f32>> = Vec::new();
    for cells in &row_cells {
        let mut heights = Vec::new();
        for cell in cells {
            let width = span_width(cell).max(0.0);
            heights.push(estimated_border_height(
                &cell.handle,
                &cell.style,
                &cell.vars,
                ctx,
                stylesheets,
                width,
            ));
        }
        cell_heights.push(heights);
    }

    let mut row_heights = vec![0.0f32; row_cells.len().max(occupied.len()).max(1)];
    for (row_idx, cells) in row_cells.iter().enumerate() {
        for (cell_idx, cell) in cells.iter().enumerate() {
            if cell.row_span <= 1 {
                row_heights[row_idx] = row_heights[row_idx].max(cell_heights[row_idx][cell_idx]);
            }
        }
    }
    for (row_idx, cells) in row_cells.iter().enumerate() {
        for (cell_idx, cell) in cells.iter().enumerate() {
            let span = cell.row_span.max(1);
            if span <= 1 {
                continue;
            }
            let height = cell_heights[row_idx][cell_idx];
            let last = (row_idx + span - 1).min(row_heights.len() - 1);
            let spanned: f32 = row_heights[row_idx..=last].iter().sum();
            if spanned < height {
                row_heights[last] += height - spanned;
            }
        }
    }
    // Explicit row heights win when they are larger.
    for (row_idx, (_, row_style, _, _)) in all_rows.iter().enumerate().take(row_heights.len()) {
        let row_font = row_style.font_size.to_px(
            ctx.root_font_size,
            ctx.root_font_size,
            ctx.viewport_width,
            ctx.viewport_height,
            content_rect.width(),
        );
        if let Length::Auto | Length::None = row_style.height {
            continue;
        }
        let px = resolve(row_style.height.clone(), row_font, ctx, content_rect.width());
        row_heights[row_idx] = row_heights[row_idx].max(px);
    }

    let mut row_offsets = Vec::with_capacity(row_heights.len());
    let mut cursor_y = y + vspace;
    for h in &row_heights {
        row_offsets.push(cursor_y);
        cursor_y += h + vspace;
    }

    // Lay out rows, building boxes for cells.
    let mut laid_out_rows: Vec<LayoutBox> = Vec::new();
    for (row_idx, (row, row_style, row_vars, _cells)) in all_rows.iter().enumerate() {
        let row_y = row_offsets.get(row_idx).copied().unwrap_or(cursor_y);
        let row_height = row_heights.get(row_idx).copied().unwrap_or(0.0);
        let mut cell_boxes = Vec::new();
        for cell in &row_cells[row_idx] {
            let width = span_width(cell);
            let last_row = (row_idx + cell.row_span.max(1) - 1).min(row_heights.len() - 1);
            let bottom = row_offsets.get(last_row).copied().unwrap_or(row_y)
                + row_heights.get(last_row).copied().unwrap_or(row_height);
            let height = (bottom - row_y).max(0.0);
            let cell_rect = PixelRect::new(
                PixelPoint::new(col_offsets.get(cell.col).copied().unwrap_or(content_rect.origin.x), row_y),
                PixelSize::new(width, height.max(0.0)),
            );
            let b = layout_element_box(
                &cell.handle,
                cell.style.clone(),
                cell.vars.clone(),
                cell_rect,
                ctx,
                stylesheets,
                abspos_containing,
                cell.col,
                false,
                None,
            );
            cell_boxes.push(b);
        }
        let mut row_box = LayoutBox::new(
            row.clone(),
            PixelRect::new(
                PixelPoint::new(content_rect.origin.x, row_y),
                PixelSize::new(content_rect.width(), row_height),
            ),
            row_style.clone(),
            row_vars.clone(),
        );
        row_box.children = cell_boxes;
        laid_out_rows.push(row_box);
    }
    y = cursor_y;

    // Preserve row-group wrappers so group backgrounds/borders render.
    if groups.iter().any(|(handle, _, _, _)| handle.is_some()) {
        for (group_handle, group_style, group_vars, rows) in &groups {
            let Some(handle) = group_handle else {
                // Ungrouped rows: emit directly.
                for row_box in &laid_out_rows {
                    if rows.iter().any(|r| std::rc::Rc::ptr_eq(r, &row_box.element)) {
                        boxes.push(row_box.clone());
                    }
                }
                continue;
            };
            let group_rows: Vec<LayoutBox> = laid_out_rows
                .iter()
                .filter(|row_box| rows.iter().any(|r| std::rc::Rc::ptr_eq(r, &row_box.element)))
                .cloned()
                .collect();
            if group_rows.is_empty() {
                continue;
            }
            let top = group_rows[0].rect.origin.y;
            let bottom = group_rows.last().unwrap().rect.max_y();
            let mut group_box = LayoutBox::new(
                handle.clone(),
                PixelRect::new(
                    PixelPoint::new(content_rect.origin.x, top),
                    PixelSize::new(content_rect.width(), bottom - top),
                ),
                group_style.clone(),
                group_vars.clone(),
            );
            group_box.children = group_rows;
            boxes.push(group_box);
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

/// One placed table cell: its element, style and grid position.
struct TableCell {
    handle: Handle,
    style: ComputedStyle,
    vars: CssVariables,
    col: usize,
    col_span: usize,
    row_span: usize,
}

/// Mark cells covered by a spanning `<td>`/`<th>`.
fn occupy_cell(occupied: &mut Vec<Vec<bool>>, row: usize, col: usize, row_span: usize, col_span: usize) {
    for r in row..row + row_span.max(1) {
        while occupied.len() <= r {
            occupied.push(Vec::new());
        }
        let grid_row = &mut occupied[r];
        if grid_row.len() < col + col_span.max(1) {
            grid_row.resize(col + col_span.max(1), false);
        }
        for c in col..col + col_span.max(1) {
            grid_row[c] = true;
        }
    }
}

/// `width` from the attribute, or the inline `style="width: …"` declaration.
fn explicit_cell_width(cell: &Handle) -> Option<String> {
    if let Some(width) = html::get_attribute(cell, "width") {
        return Some(width.trim().to_string());
    }
    let css = html::get_attribute(cell, "style")?;
    css.split(';').find_map(|decl| {
        let (property, value) = decl.split_once(':')?;
        (property.trim() == "width").then(|| value.trim().to_string())
    })
}
