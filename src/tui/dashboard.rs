//! Shared compact panel and table primitives for full-screen dashboards.

use crate::config::UiColor;

use super::markdown;
use super::render::{foreground_color, selected_row, selection_style, status_style};

const BASE_PANEL_CHROME_ROWS: usize = 7;
const MAX_PANEL_WIDTH: usize = 116;

#[derive(Clone, Copy)]
pub(super) enum Alignment {
    Left,
    Right,
}

#[derive(Clone, Copy)]
struct Column {
    header: &'static str,
    width: usize,
    alignment: Alignment,
}

impl Column {
    const fn new(header: &'static str, width: usize, alignment: Alignment) -> Self {
        Self {
            header,
            width,
            alignment,
        }
    }
}

/// A table column and the item field `F` that fills it.
pub(super) struct FieldColumn<F> {
    field: F,
    column: Column,
}

impl<F> FieldColumn<F> {
    pub(super) const fn new(
        field: F,
        header: &'static str,
        width: usize,
        alignment: Alignment,
    ) -> Self {
        Self {
            field,
            column: Column::new(header, width, alignment),
        }
    }
}

/// The chrome around a dashboard table.
pub(super) struct TableChrome<'a> {
    pub(super) title: &'a str,
    pub(super) summary: String,
    /// Row shown when there are no items.
    pub(super) empty: &'a str,
    pub(super) hint: &'a str,
    pub(super) accent: UiColor,
    pub(super) selection: UiColor,
    /// Lines about the selected item under the table, on screens with room.
    pub(super) detail_rows: usize,
}

pub(super) struct Table {
    pub(super) lines: Vec<String>,
    pub(super) hits: RowHits,
}

/// Which screen rows show which items.
#[derive(Default)]
pub(super) struct RowHits {
    first_row: usize,
    first_item: usize,
    count: usize,
}

impl RowHits {
    pub(super) fn item_at(&self, row: usize) -> Option<usize> {
        let offset = row.checked_sub(self.first_row)?;
        (offset < self.count).then_some(self.first_item + offset)
    }
}

/// Renders `items` as a selectable table in a centered panel, scrolled so
/// the `selected` row stays visible. `columns` lays out fields for the
/// panel's inner width; `cell` fills one field of one item, knowing
/// whether that item is selected; `detail` writes the lines under the table.
pub(super) fn render_table<T, F: Copy>(
    items: &[T],
    selected: Option<usize>,
    chrome: TableChrome<'_>,
    columns: impl FnOnce(usize) -> Vec<FieldColumn<F>>,
    mut cell: impl FnMut(&T, F, bool) -> String,
    detail: impl FnOnce(usize) -> Vec<String>,
    (screen_columns, screen_rows): (usize, usize),
) -> Table {
    let panel = Panel::new(screen_columns, screen_rows, items.len(), chrome.detail_rows);
    let capacity = panel.capacity();
    let width = panel.inner_width();
    let start = selected
        .unwrap_or(0)
        .saturating_sub(capacity.saturating_sub(1));
    let fields = columns(width);
    let table = fields.iter().map(|field| field.column).collect::<Vec<_>>();
    let header = render_header(&table, width);
    let mut rows = Vec::with_capacity(capacity);
    for (index, item) in items.iter().enumerate().skip(start).take(capacity) {
        let is_selected = selected == Some(index);
        let cells = fields
            .iter()
            .map(|field| cell(item, field.field, is_selected))
            .collect::<Vec<_>>();
        rows.push(PanelRow {
            content: render_row(&table, &cells, width),
            selected: is_selected,
        });
    }
    if items.is_empty() {
        rows.push(PanelRow {
            content: markdown::fit_width(chrome.empty, width),
            selected: false,
        });
    }
    let mut detail = if panel.detail_rows > 0 {
        detail(width)
    } else {
        Vec::new()
    };
    detail.resize(panel.detail_rows, String::new());
    let hits = RowHits {
        first_row: panel.first_row(),
        first_item: start,
        count: items.len().saturating_sub(start).min(capacity),
    };
    let lines = panel.render(PanelContent {
        title: chrome.title,
        summary: &chrome.summary,
        header: &header,
        rows: &rows,
        detail: &detail,
        hint: chrome.hint,
        accent: chrome.accent,
        selection: chrome.selection,
    });
    Table { lines, hits }
}

/// Scroll position of a live view whose content keeps growing. While
/// pinned, the window holds its place in the content so output arriving
/// below does not drag it along; scrolling back down to where the reader
/// left the tail resumes following.
///
/// Pins hold absolute line indices, so when bounded content starts
/// dropping lines at the front, a pinned window shows progressively later
/// content and releases once it reaches the bottom.
#[derive(Default)]
pub(super) struct PinnedScroll {
    /// Absolute first visible line while pinned; `None` follows the tail.
    pinned: Option<usize>,
    /// Window top captured when the pin started; reaching it again
    /// releases the pin even if the tail has moved on.
    pin_floor: usize,
    /// First visible line of the last placed window; anchors new pins.
    window_top: usize,
}

impl PinnedScroll {
    pub(super) fn up(&mut self, amount: usize) {
        let top = match self.pinned {
            Some(top) => top,
            None => {
                self.pin_floor = self.window_top;
                self.window_top
            }
        };
        self.pinned = Some(top.saturating_sub(amount));
    }

    pub(super) fn down(&mut self, amount: usize) {
        // Already at the live tail: there is nothing further down to show.
        if let Some(top) = self.pinned {
            self.pinned = Some(top.saturating_add(amount));
        }
    }

    pub(super) fn follow(&mut self) {
        self.pinned = None;
    }

    #[cfg(test)]
    pub(super) fn is_pinned(&self) -> bool {
        self.pinned.is_some()
    }

    pub(super) fn window_top(&self) -> usize {
        self.window_top
    }

    /// First visible line for `content_len` lines shown in `height` rows.
    /// Back at (or past) the bottom the reader left, the view follows again.
    pub(super) fn place(&mut self, content_len: usize, height: usize) -> usize {
        let max_top = content_len.saturating_sub(height);
        let top = match self.pinned.map(|pinned| pinned.min(max_top)) {
            Some(top) if top < max_top && top < self.pin_floor => top,
            _ => {
                self.follow();
                max_top
            }
        };
        self.window_top = top;
        top
    }
}

/// Keeps a dashboard selection on the same item as rows come and go, and
/// falls back to the nearest row when that item disappears.
pub(super) fn reconcile_selection<T>(
    items: &[T],
    id: impl Fn(&T) -> &str,
    selected_id: &mut Option<String>,
    selected_index: &mut usize,
) {
    if items.is_empty() {
        *selected_id = None;
        *selected_index = 0;
        return;
    }
    if let Some(index) = selected_id
        .as_deref()
        .and_then(|selected| items.iter().position(|item| id(item) == selected))
    {
        *selected_index = index;
    } else {
        *selected_index = (*selected_index).min(items.len() - 1);
        *selected_id = Some(id(&items[*selected_index]).to_string());
    }
}

fn render_header(columns: &[Column], width: usize) -> String {
    render_cells(
        columns,
        &columns
            .iter()
            .map(|column| column.header.to_string())
            .collect::<Vec<_>>(),
        width,
    )
}

fn render_row(columns: &[Column], cells: &[String], width: usize) -> String {
    debug_assert_eq!(columns.len(), cells.len());
    render_cells(columns, cells, width)
}

pub(super) fn summary(active: usize, total: usize, active_label: &str) -> String {
    match (active, total) {
        (0, total) => format!("{total} tracked"),
        (active, total) if active == total => format!("{active} {active_label}"),
        (active, total) => format!("{active} {active_label} · {total} tracked"),
    }
}

fn render_cells(columns: &[Column], cells: &[String], width: usize) -> String {
    let line = columns
        .iter()
        .zip(cells)
        .map(|(column, cell)| fit_cell(cell, column.width, column.alignment))
        .collect::<Vec<_>>()
        .join(" ");
    markdown::fit_width(&line, width)
}

fn fit_cell(text: &str, width: usize, alignment: Alignment) -> String {
    if width == 0 {
        return String::new();
    }
    let visible = markdown::visible_width(text);
    if visible > width {
        return if width == 1 {
            "…".into()
        } else {
            format!("{}…", markdown::fit_width(text, width - 1))
        };
    }
    let padding = " ".repeat(width - visible);
    match alignment {
        Alignment::Left => format!("{text}{padding}"),
        Alignment::Right => format!("{padding}{text}"),
    }
}

pub(super) struct PanelRow {
    pub(super) content: String,
    pub(super) selected: bool,
}

pub(super) struct PanelContent<'a> {
    pub(super) title: &'a str,
    pub(super) summary: &'a str,
    pub(super) header: &'a str,
    pub(super) rows: &'a [PanelRow],
    pub(super) detail: &'a [String],
    pub(super) hint: &'a str,
    pub(super) accent: UiColor,
    pub(super) selection: UiColor,
}

/// Geometry for a dense dashboard card centered within the alternate screen.
pub(super) struct Panel {
    columns: usize,
    rows: usize,
    width: usize,
    inner_width: usize,
    visible_rows: usize,
    header_spacing: bool,
    /// Zero when the screen has no room for them.
    detail_rows: usize,
}

impl Panel {
    pub(super) fn new(columns: usize, rows: usize, item_count: usize, detail_rows: usize) -> Self {
        let columns = columns.max(20);
        let rows = rows.max(8);
        let width = if columns >= 28 {
            columns.saturating_sub(4).min(MAX_PANEL_WIDTH)
        } else {
            columns
        };
        let header_spacing = rows >= 9;
        let chrome_rows = BASE_PANEL_CHROME_ROWS + usize::from(header_spacing);
        let outer_margin = usize::from(rows >= chrome_rows + 5) * 4;
        let max_height = rows.saturating_sub(outer_margin);
        let capacity = max_height.saturating_sub(chrome_rows).max(1);
        // The table comes first: it keeps most of its rows, or all of them.
        let left = capacity.saturating_sub(detail_rows + 1);
        let detail_rows = if left >= item_count.clamp(1, 6) {
            detail_rows
        } else {
            0
        };
        let capacity = if detail_rows > 0 { left } else { capacity };
        let visible_rows = item_count.max(1).min(capacity);
        Self {
            columns,
            rows,
            width,
            inner_width: width.saturating_sub(2),
            visible_rows,
            header_spacing,
            detail_rows,
        }
    }

    fn height(&self) -> usize {
        let detail = match self.detail_rows {
            0 => 0,
            rows => rows + 1,
        };
        BASE_PANEL_CHROME_ROWS + usize::from(self.header_spacing) + self.visible_rows + detail
    }

    fn top(&self) -> usize {
        self.rows.saturating_sub(self.height()) / 2
    }

    /// The screen row of the first item, under the title and the header.
    fn first_row(&self) -> usize {
        self.top() + 4 + usize::from(self.header_spacing)
    }

    pub(super) const fn inner_width(&self) -> usize {
        self.inner_width
    }

    pub(super) const fn capacity(&self) -> usize {
        self.visible_rows
    }

    pub(super) fn render(&self, content: PanelContent<'_>) -> Vec<String> {
        debug_assert_eq!(content.rows.len(), self.visible_rows);
        let mut panel = Vec::with_capacity(self.height());
        panel.push(self.rule('╭', '─', '╮'));
        panel.push(self.bordered(&title_line(
            content.title,
            content.summary,
            self.inner_width,
            content.accent,
        )));
        panel.push(self.rule('├', '─', '┤'));
        panel.push(self.bordered(&format!("\x1b[2m{}\x1b[0m", content.header)));
        if self.header_spacing {
            panel.push(self.bordered(""));
        }
        let selection_style = selection_style(content.selection);
        for row in content.rows {
            let fitted = markdown::fit_width(&row.content, self.inner_width);
            let content = if row.selected {
                selected_row(&fitted, &selection_style)
            } else {
                fitted
            };
            panel.push(self.bordered(&content));
        }
        if self.detail_rows > 0 {
            panel.push(self.rule('├', '─', '┤'));
            panel.extend(content.detail.iter().map(|line| self.bordered(line)));
        }
        panel.push(self.rule('├', '─', '┤'));
        panel.push(self.bordered(&format!(
            "{}{}\x1b[0m",
            status_style(content.accent),
            content.hint
        )));
        panel.push(self.rule('╰', '─', '╯'));

        let top = self.top();
        let left = self.columns.saturating_sub(self.width) / 2;
        let mut frame = vec![" ".repeat(self.columns); self.rows];
        for (offset, line) in panel.into_iter().enumerate() {
            frame[top + offset] =
                markdown::fit_width(&format!("{}{line}", " ".repeat(left)), self.columns);
        }
        frame
    }

    fn bordered(&self, content: &str) -> String {
        format!(
            "\x1b[2m│\x1b[0m{}\x1b[2m│\x1b[0m",
            markdown::fit_width(content, self.inner_width)
        )
    }

    fn rule(&self, left: char, fill: char, right: char) -> String {
        format!(
            "\x1b[2m{left}{}{right}\x1b[0m",
            fill.to_string().repeat(self.inner_width)
        )
    }
}

fn title_line(title: &str, summary: &str, width: usize, accent: UiColor) -> String {
    let title_width = markdown::visible_width(title);
    let summary_width = markdown::visible_width(summary);
    let title = format!("{}\x1b[1m{title}\x1b[0m", foreground_color(accent));
    if title_width + summary_width + 1 > width {
        return markdown::fit_width(&title, width);
    }
    format!(
        "{title}{}{}{summary}\x1b[0m",
        " ".repeat(width - title_width - summary_width),
        status_style(accent)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panel_stays_compact_and_centered_for_one_item() {
        let panel = Panel::new(80, 24, 1, 0);
        let rows = [PanelRow {
            content: "row".into(),
            selected: true,
        }];
        let frame = panel.render(PanelContent {
            title: "Background terminals",
            summary: "1 running",
            header: "HEADER",
            rows: &rows,
            detail: &[],
            hint: "Esc close",
            accent: UiColor::WHITE,
            selection: UiColor::WHITE,
        });

        assert_eq!(frame.len(), 24);
        assert!(frame.iter().all(|line| markdown::visible_width(line) == 80));
        let occupied = frame
            .iter()
            .enumerate()
            .filter(|(_, line)| !markdown::strip_ansi(line).trim().is_empty())
            .map(|(index, _)| index)
            .collect::<Vec<_>>();
        assert_eq!(occupied.len(), 9);
        assert!(occupied[0] > 0);
        assert!(occupied[8] < 23);
        assert!(markdown::strip_ansi(&frame[occupied[0]]).starts_with("  ╭"));
        let header_index = frame
            .iter()
            .position(|line| markdown::strip_ansi(line).contains("HEADER"))
            .expect("the header should be visible");
        let spacer = markdown::strip_ansi(&frame[header_index + 1]);
        let spacer = spacer.trim().trim_matches('│');
        assert!(spacer.trim().is_empty());
    }

    #[test]
    fn table_cells_share_header_positions_and_truncate_cleanly() {
        let columns = [
            Column::new("STATUS", 8, Alignment::Left),
            Column::new("TIME", 5, Alignment::Right),
        ];
        let header = markdown::strip_ansi(&render_header(&columns, 14));
        let row = markdown::strip_ansi(&render_row(
            &columns,
            &["running forever".into(), "2s".into()],
            14,
        ));

        let right_edge = |line: &str, value: &str| {
            let start = line.find(value).expect("fixture value should be visible");
            markdown::visible_width(&line[..start]) + markdown::visible_width(value)
        };
        assert_eq!(right_edge(&header, "TIME"), right_edge(&row, "2s"));
        assert!(row.contains('…'));
        assert_eq!(markdown::visible_width(&row), 14);
    }
}
