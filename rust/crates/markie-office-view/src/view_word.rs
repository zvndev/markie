//! Word's own paragraph boxes and tables, from the display-only looks the
//! DOCX engine reads (`markie_office::model::ParagraphDisplay`,
//! `TableDisplay`, `CellDisplay`). RTF and ODT have none of these and keep
//! the Electron look in `view.rs`.

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use markie_office::model::{Block, Border, BorderStyle, Paragraph, Table, TableCell};

use super::{MAX_TABLE_DEPTH, PageColors, WordView, rgb_hsla};
use crate::colors::{RunColor, parse_hex};
use crate::layout::{ParagraphLook, PX_PER_POINT};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Top,
    Bottom,
    Left,
    Right,
}

fn edge_px(border: &Border, zoom: f32) -> Pixels {
    // Word never draws a hairline thinner than a pixel, and GPUI drops edges
    // thinner than one: Table Grid's half-point rules are 0.5 px at 75%.
    px((border.width_points as f32 * PX_PER_POINT * zoom).max(1.0))
}

fn space_px(border: Option<&Border>, zoom: f32) -> Pixels {
    px(border.map_or(0.0, |b| b.space_points as f32 * PX_PER_POINT * zoom))
}

fn width(border: Option<&Border>, zoom: f32) -> Pixels {
    border.map_or(px(0.), |b| edge_px(b, zoom))
}

fn border_color(border: &Border, colors: &PageColors) -> Hsla {
    match border.color.as_deref().map(|hex| colors.authored(hex)) {
        Some(Some(RunColor::Rgb(c))) => rgb_hsla(c),
        _ => colors.text,
    }
}

/// One border edge, laid over the inside of its box. A double line is two
/// thirds ink with a gap between.
fn edge(side: Side, border: &Border, colors: &PageColors, zoom: f32) -> AnyElement {
    let w = edge_px(border, zoom);
    let color = border_color(border, colors);
    let line = div().absolute().border_color(color);
    let line = match side {
        Side::Top => line.top_0().left_0().right_0().h(w),
        Side::Bottom => line.bottom_0().left_0().right_0().h(w),
        Side::Left => line.top_0().bottom_0().left_0().w(w),
        Side::Right => line.top_0().bottom_0().right_0().w(w),
    };
    let line = match (border.style, side) {
        (BorderStyle::Double, Side::Top | Side::Bottom) => line.border_t(w / 3.).border_b(w / 3.),
        (BorderStyle::Double, _) => line.border_l(w / 3.).border_r(w / 3.),
        (_, Side::Top) => line.border_t(w),
        (_, Side::Bottom) => line.border_b(w),
        (_, Side::Left) => line.border_l(w),
        (_, Side::Right) => line.border_r(w),
    };
    line.when(matches!(border.style, BorderStyle::Dotted | BorderStyle::Dashed), |d| d.border_dashed()).into_any_element()
}

/// A paragraph inside Word's border box. The left and right borders sit
/// outside the text by their space, so the text keeps its indent; neighbors
/// that share the box leave out the edge between them, and Word's `between`
/// line takes its place.
#[allow(clippy::too_many_arguments)]
pub(super) fn bordered_paragraph(look: &ParagraphLook, colors: &PageColors, zoom: f32, before: Pixels, after: Pixels, indent: Pixels, right: Pixels, content: impl FnOnce(Div) -> Div) -> AnyElement {
    let borders = &look.borders;
    let top = if look.joins_previous { borders.between.as_ref() } else { borders.top.as_ref() };
    let bottom = if look.joins_next { None } else { borders.bottom.as_ref() };
    let (left, right_edge) = (borders.left.as_ref(), borders.right.as_ref());
    let box_left = indent - space_px(left, zoom) - width(left, zoom);
    let box_right = right - space_px(right_edge, zoom) - width(right_edge, zoom);
    let inner_top = if look.joins_previous { before } else { px(0.) } + width(top, zoom) + space_px(top, zoom);
    let inner_bottom = if look.joins_next { after } else { px(0.) } + width(bottom, zoom) + space_px(bottom, zoom);
    let fill = look.shading.as_deref().and_then(parse_hex).map(rgb_hsla);
    let mut frame = div()
        .relative()
        .when(box_left < px(0.), |d| d.ml(box_left))
        .when(box_right < px(0.), |d| d.mr(box_right))
        .when_some(fill, |d, fill| d.bg(fill))
        .pt(inner_top)
        .pb(inner_bottom)
        .pl(width(left, zoom) + space_px(left, zoom))
        .pr(width(right_edge, zoom) + space_px(right_edge, zoom));
    for (side, border) in [(Side::Top, top), (Side::Bottom, bottom), (Side::Left, left), (Side::Right, right_edge)] {
        if let Some(border) = border {
            frame = frame.child(edge(side, border, colors, zoom));
        }
    }
    div()
        .w_full()
        .pt(if look.joins_previous { px(0.) } else { before })
        .pb(if look.joins_next { px(0.) } else { after })
        .pl(box_left.max(px(0.)))
        .pr(box_right.max(px(0.)))
        .child(content(frame))
        .into_any_element()
}

/// The heavier of two edges that meet, as Word resolves cell borders.
fn stronger<'a>(own: Option<&'a Border>, neighbor: Option<&'a Border>) -> Option<&'a Border> {
    match (own, neighbor) {
        (Some(a), Some(b)) => Some(if b.width_points > a.width_points { b } else { a }),
        (a, b) => a.or(b),
    }
}

impl WordView {
    /// A Word table at its own grid widths, with its cell margins, borders
    /// and shading. Each cell draws its top and left edges, resolved against
    /// the neighbor it shares them with; the last row and column close the box.
    pub(super) fn word_table(&self, table: &Table, colors: &PageColors) -> AnyElement {
        self.word_table_at(table, colors, 0)
    }

    /// A Word table `depth` tables deep in table cells.
    fn word_table_at(&self, table: &Table, colors: &PageColors, depth: usize) -> AnyElement {
        let zoom = self.zoom;
        let doc = self.editor.rich();
        // Page view: a header's cells are drawn from the header (view_page.rs), and rows report where pages may break.
        let story = self.story.borrow().clone();
        let probe = self.take_row_probe();
        // A slice of a long table on one page draws only its rows (view_page.rs).
        let shown = if depth == 0 { self.rows_window.borrow_mut().take() } else { None };
        let display = &table.display;
        let grid = &display.grid_points;
        let total: f64 = grid.iter().sum();
        let [mt, ml, mb, mr] = display.cell_margins_points.map(|v| px(v as f32 * PX_PER_POINT * zoom));
        // Each row's cells by grid column: (start, span, cell).
        let rows: Vec<Vec<(usize, usize, &TableCell)>> = table
            .rows
            .iter()
            .map(|row| {
                let mut at = 0;
                row.cells
                    .iter()
                    .map(|cell| {
                        let span = (cell.display.span.max(1) as usize).min(grid.len().saturating_sub(at).max(1));
                        let placed = (at, span, cell);
                        at += span;
                        placed
                    })
                    .collect()
            })
            .collect();
        let cell_at = |r: usize, column: usize| rows.get(r).and_then(|row| row.iter().find(|(s, n, _)| column >= *s && column < s + n).map(|(_, _, c)| *c));
        let indent = px(display.indent_points as f32 * PX_PER_POINT * zoom);
        let last_row = rows.len().saturating_sub(1);
        v_flex()
            .flex_none()
            .w(px(total as f32 * PX_PER_POINT * zoom))
            .max_w_full()
            .map(|t| match display.alignment.as_deref() {
                Some("center") => t.mx_auto(),
                Some("right" | "end") => t.ml_auto(),
                _ => t.ml(indent),
            })
            .children(shown.as_ref().filter(|w| w.above > 0.0).map(|w| div().flex_none().h(px(w.above))))
            .children(rows.iter().enumerate().filter(|(r, _)| shown.as_ref().is_none_or(|w| w.rows.contains(r))).map(|(r, row)| {
                let row_end = row.last().map_or(0, |(s, n, _)| s + n);
                h_flex().w_full().items_stretch().relative().children(probe.as_ref().map(super::page::row_probe)).children(row.iter().map(|&(start, span, cell)| {
                    let own = &cell.display;
                    let fraction = (grid[start..(start + span).min(grid.len())].iter().sum::<f64>() / total) as f32;
                    let above = r.checked_sub(1).and_then(|a| cell_at(a, start)).and_then(|c| c.display.borders.bottom.as_ref());
                    let before = start.checked_sub(1).and_then(|c| cell_at(r, c)).and_then(|c| c.display.borders.right.as_ref());
                    let top = if own.merged_up { None } else { stronger(own.borders.top.as_ref(), above) };
                    let left = stronger(own.borders.left.as_ref(), before);
                    let below_merges = cell_at(r + 1, start).is_some_and(|c| c.display.merged_up);
                    let bottom = if r == last_row && !below_merges { own.borders.bottom.as_ref() } else { None };
                    let right = if start + span >= row_end { own.borders.right.as_ref() } else { None };
                    let fill = own.shading.as_deref().and_then(parse_hex);
                    let cell_colors = fill.map(|f| colors.on(f));
                    let colors = cell_colors.as_ref().unwrap_or(colors);
                    let mut previous = px(0.);
                    let mut paragraph = |p: &Paragraph| {
                        let element = self.paragraph_element(p, colors, previous);
                        previous = self.after_px(p);
                        element
                    };
                    // A header's or footer's cells are in its story, not the document (view_page.rs).
                    let find = |id: &String| doc.paragraph(id).or_else(|| story.as_ref().and_then(|s| s.get(id)));
                    // A cell with a table in it lists its paragraphs and tables in order.
                    let paragraphs: Vec<AnyElement> = if cell.blocks.is_empty() {
                        cell.paragraph_ids.iter().filter_map(find).map(&mut paragraph).collect()
                    } else {
                        cell.blocks
                            .iter()
                            .filter_map(|block| match block {
                                Block::Paragraph(id) => find(id).map(&mut paragraph),
                                Block::Table(id) => doc
                                    .tables
                                    .iter()
                                    .find(|t| &t.id == id)
                                    .filter(|t| depth < MAX_TABLE_DEPTH && t.display.grid_points.iter().sum::<f64>() > 0.0)
                                    .map(|t| self.word_table_at(t, colors, depth + 1)),
                            })
                            .collect()
                    };
                    let mut cell_box = v_flex()
                        .flex_none()
                        .w(relative(fraction))
                        .relative()
                        .when_some(fill, |d, f| d.bg(rgb_hsla(f)))
                        .pt(mt + width(top, zoom))
                        .pb(mb + width(bottom, zoom))
                        .pl(ml + width(left, zoom))
                        .pr(mr + width(right, zoom))
                        .map(|d| match own.vertical_align.as_deref() {
                            Some("center") => d.justify_center(),
                            Some("bottom") => d.justify_end(),
                            _ => d,
                        })
                        .children(paragraphs);
                    for (side, border) in [(Side::Top, top), (Side::Bottom, bottom), (Side::Left, left), (Side::Right, right)] {
                        if let Some(border) = border {
                            cell_box = cell_box.child(edge(side, border, colors, zoom));
                        }
                    }
                    cell_box
                }))
            }))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::edge_px;
    use gpui_kit::px;
    use markie_office::model::{Border, BorderStyle};

    #[test]
    fn a_hairline_border_is_at_least_a_pixel_wide() {
        let half_point = Border { style: BorderStyle::Single, width_points: 0.5, space_points: 0.0, color: None };
        assert_eq!(edge_px(&half_point, 0.75), px(1.));
        let three_points = Border { width_points: 3.0, ..half_point };
        assert_eq!(edge_px(&three_points, 1.0), px(4.));
    }
}
