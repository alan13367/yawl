//! The list of subagents: what each one does, and more about the selected one.

use std::time::Instant;

use crate::config::UiColor;
use crate::subagent::{SubagentSnapshot, format_duration, sanitize_preview};
use crate::tui::dashboard::{
    Alignment, FieldColumn, RowHits, TableChrome, reconcile_selection, render_table, summary,
};
use crate::tui::events::{Event, Key, MouseKind};
use crate::tui::render::HIDDEN_CURSOR;
use crate::tui::{ViewState, markdown};

use super::{ellipsize, headline, snapshot_by_id, state_color};

/// Lines of the detail pane: identity, task, two for the outcome, and usage.
const DETAIL_ROWS: usize = 5;

pub(in crate::tui) struct Dashboard {
    selected_id: Option<String>,
    selected_index: usize,
    confirm_stop: bool,
    /// Why the last stop did not go through, until the next key.
    problem: Option<String>,
    /// Which rows of the last frame show which subagents.
    hits: RowHits,
}

/// Where an event leads.
pub(super) enum Next {
    Stay,
    Close,
    Open(String),
}

fn snapshot_id(snapshot: &SubagentSnapshot) -> &str {
    snapshot.id.as_str()
}

impl Dashboard {
    /// The dashboard with `id` selected, or the first subagent.
    pub(super) fn at(snapshots: &[SubagentSnapshot], id: Option<&str>) -> Self {
        let mut dashboard = Self {
            selected_id: id.map(str::to_string),
            selected_index: 0,
            confirm_stop: false,
            problem: None,
            hits: RowHits::default(),
        };
        dashboard.follow(snapshots);
        dashboard
    }

    pub(super) fn follow(&mut self, snapshots: &[SubagentSnapshot]) {
        reconcile_selection(
            snapshots,
            snapshot_id,
            &mut self.selected_id,
            &mut self.selected_index,
        );
    }

    fn select(&mut self, snapshots: &[SubagentSnapshot], index: usize) {
        self.selected_id = None;
        self.selected_index = index;
        self.follow(snapshots);
    }

    pub(super) fn handle(&mut self, state: &ViewState, event: Event) -> Next {
        let snapshots = &state.subagent_snapshots;
        if matches!(event, Event::Key(_)) {
            self.problem = None;
        }
        if self.confirm_stop {
            match event {
                Event::Key(Key::Enter) => {
                    let id = self.selected_id.as_deref();
                    self.problem = id.and_then(|id| state.subagent_manager.stop(id).err());
                    self.confirm_stop = false;
                }
                Event::Key(Key::Escape | Key::Ctrl('c')) => self.confirm_stop = false,
                _ => {}
            }
            return Next::Stay;
        }
        let index = self.selected_index;
        match event {
            Event::Key(Key::Escape) => return Next::Close,
            Event::Key(Key::Enter) => {
                return self.selected_id.clone().map_or(Next::Stay, Next::Open);
            }
            Event::Key(Key::Up | Key::Char('k')) => self.select(snapshots, index.saturating_sub(1)),
            Event::Key(Key::Down | Key::Char('j')) => self.select(snapshots, index + 1),
            Event::Key(Key::Home) => self.select(snapshots, 0),
            Event::Key(Key::End) => self.select(snapshots, usize::MAX),
            Event::Key(Key::PageUp) => self.select(snapshots, index.saturating_sub(10)),
            Event::Key(Key::PageDown) => self.select(snapshots, index + 10),
            Event::MouseScroll(1..) => self.select(snapshots, index.saturating_sub(1)),
            Event::MouseScroll(..=-1) => self.select(snapshots, index + 1),
            // A click selects, and a click on the selected row opens it.
            Event::Mouse(mouse) if mouse.kind == MouseKind::Press => {
                if let Some(hit) = self.hits.item_at(mouse.row) {
                    if hit == index {
                        return self.selected_id.clone().map_or(Next::Stay, Next::Open);
                    }
                    self.select(snapshots, hit);
                }
            }
            Event::Key(Key::Char('x') | Key::Ctrl('c')) => {
                self.confirm_stop = self
                    .selected(snapshots)
                    .is_some_and(|snapshot| snapshot.status.is_active());
            }
            _ => {}
        }
        Next::Stay
    }

    fn selected<'a>(&self, snapshots: &'a [SubagentSnapshot]) -> Option<&'a SubagentSnapshot> {
        snapshot_by_id(snapshots, self.selected_id.as_deref()?)
    }

    pub(super) fn render(
        &mut self,
        snapshots: &[SubagentSnapshot],
        accent: UiColor,
        selection: UiColor,
        columns: usize,
        rows: usize,
    ) -> (Vec<String>, (usize, usize)) {
        let now = Instant::now();
        let selected = self.selected(snapshots);
        let active = snapshots.iter().filter(|it| it.status.is_active()).count();
        let problem = self.problem.as_ref();
        let problem = problem.map(|it| format!("\x1b[31m{}", sanitize_preview(it, 400)));
        let stoppable = selected.is_some_and(|it| it.status.is_active());
        let chrome = TableChrome {
            title: "Subagents",
            summary: summary(active, snapshots.len(), "active"),
            empty: "No tracked subagents.",
            hint: match &problem {
                Some(problem) => problem,
                None if self.confirm_stop => {
                    "Stop this subagent? Enter confirms, Esc keeps it running"
                }
                None if stoppable => "↑↓ move · Enter open · x stop · Esc close",
                None => "↑↓ move · Enter open · Esc close",
            },
            accent,
            selection,
            detail_rows: DETAIL_ROWS,
        };
        let cell = |snapshot: &SubagentSnapshot, field, selected: bool| match field {
            Field::Status => format!(
                "{} {}■\x1b[0m {}",
                if selected { "›" } else { " " },
                state_color(snapshot),
                snapshot.state()
            ),
            Field::Name => sanitize_preview(&snapshot.name, 256),
            Field::Now => headline(snapshot),
            Field::Context => format!("{}%", snapshot.context_percent()),
            Field::Elapsed => format_duration(snapshot.elapsed(now)),
        };
        let table = render_table(
            snapshots,
            selected.map(|_| self.selected_index),
            chrome,
            field_columns,
            cell,
            |width| selected.map_or_else(Vec::new, |snapshot| detail(snapshot, width)),
            (columns, rows),
        );
        self.hits = table.hits;
        (table.lines, HIDDEN_CURSOR)
    }
}

#[derive(Clone, Copy)]
enum Field {
    Status,
    Name,
    Now,
    Context,
    Elapsed,
}

/// Columns for a panel `width` wide. The detail pane has what gets no room.
fn field_columns(width: usize) -> Vec<FieldColumn<Field>> {
    const STATUS: usize = 15;
    let column = |field, header, width| FieldColumn::new(field, header, width, Alignment::Left);
    let right = |field, header, width| FieldColumn::new(field, header, width, Alignment::Right);
    let status = column(Field::Status, "    STATUS", STATUS.min(width));
    // One blank separates two columns.
    let rest = width.saturating_sub(STATUS + 1);
    if width < 40 {
        return vec![status, column(Field::Name, "NAME", rest)];
    }
    let rest = rest - 8;
    if width < 60 {
        return vec![
            status,
            column(Field::Name, "NAME", rest),
            right(Field::Elapsed, "TIME", 7),
        ];
    }
    let rest = rest - 5;
    let name = (rest / 3).clamp(12, 24);
    vec![
        status,
        column(Field::Name, "NAME", name),
        column(Field::Now, "NOW", rest - name - 1),
        right(Field::Context, "CTX", 4),
        right(Field::Elapsed, "TIME", 7),
    ]
}

/// More about the selected subagent, always as many lines, so the panel does
/// not jump as the selection moves.
fn detail(snapshot: &SubagentSnapshot, width: usize) -> Vec<String> {
    let clean = |text: &str| sanitize_preview(text, 512);
    let mut identity = vec![snapshot.id.to_string()];
    if snapshot.agent != "default" {
        identity.push(clean(&snapshot.agent));
    }
    identity.push(clean(&snapshot.model));
    let mut lines = vec![format!(
        " \x1b[1m{}\x1b[0m \x1b[2m· {}\x1b[0m",
        clean(&snapshot.name),
        identity.join(" · ")
    )];
    let label = |name: &str| format!(" \x1b[2m{name:<8}\x1b[0m");
    let room = width.saturating_sub(10).max(1);
    lines.push(format!(
        "{}{}",
        label("Task"),
        ellipsize(&snapshot.task, room)
    ));
    let title = match () {
        () if snapshot.status.is_active() => "Now",
        () if snapshot.error.is_empty() => "Result",
        () => "Reason",
    };
    let words = headline(snapshot);
    let mut wrapped = markdown::wrapped_plain_lines(&words, room).into_iter();
    let first = wrapped.next().unwrap_or_default();
    // What does not fit a second line is cut there.
    let rest = wrapped.collect::<Vec<_>>().join(" ");
    lines.push(format!("{}{first}", label(title)));
    lines.push(format!("{}{}", label(""), ellipsize(&rest, room)));
    let plural =
        |count: u64, one: &str| format!("{count} {one}{}", if count == 1 { "" } else { "s" });
    let mut usage = vec![plural(snapshot.requests, "request")];
    if snapshot.context_window > 0 {
        usage.push(format!(
            "{}% of {} context tokens",
            snapshot.context_percent(),
            snapshot.context_window
        ));
    }
    let queued = snapshot.queued_messages.len() as u64;
    if queued > 0 {
        usage.push(format!("{} queued", plural(queued, "message")));
    }
    lines.push(format!("{}{}", label("Usage"), usage.join(" · ")));
    lines
}
