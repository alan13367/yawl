//! The rows of the conversation. The work of a turn is one group apart from
//! the answer, so what the model did never reads like what it says.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use yawl::desktop::{Brief, Session, Step, ToolKind, ToolStatus};

/// Items this close to the end can still be replaced.
const UNSETTLED: usize = 2;

pub(crate) enum Row {
    Item(usize),
    Work(Work),
    /// One step of an open group.
    Step(usize),
    Changes(Changes),
    /// What the running turn does now.
    Live,
}

/// Everything a turn did before its answer.
#[derive(Clone)]
pub(crate) struct Work {
    pub(crate) key: String,
    pub(crate) open: bool,
    pub(crate) running: bool,
    /// Known for turns this window saw.
    pub(crate) time: Option<Duration>,
    /// Such as `read 3 files`, most telling first.
    pub(crate) parts: Vec<String>,
    pub(crate) failed: usize,
}

/// The files a turn changed.
#[derive(Clone)]
pub(crate) struct Changes {
    pub(crate) key: String,
    pub(crate) files: Vec<Change>,
}

#[derive(Clone)]
pub(crate) struct Change {
    pub(crate) path: String,
    /// Unknown when a file was overwritten.
    pub(crate) lines: Option<(usize, usize)>,
}

#[derive(Default)]
pub(crate) struct Timeline {
    pub(crate) rows: Vec<Row>,
    steps: Vec<Option<Step>>,
    /// How many of `steps` stay as they are.
    settled: usize,
    /// How long each turn took, by its first item.
    times: HashMap<usize, Duration>,
}

impl Timeline {
    pub(crate) fn clear(&mut self) {
        *self = Self::default();
    }

    /// Reads what changed and lays the rows out again.
    pub(crate) fn update(&mut self, session: &Session, toggled: &HashSet<String>) {
        let count = session.entry_count();
        self.settled = self.settled.min(count.saturating_sub(UNSETTLED));
        self.steps.truncate(self.settled);
        let mut settled = true;
        for index in self.settled..count {
            let step = session.step(index);
            settled &= step.as_ref().is_none_or(|(_, changes)| !changes);
            if settled && index + UNSETTLED < count {
                self.settled = index + 1;
            }
            self.steps.push(step.map(|(step, _)| step));
        }
        let start = self.last_turn();
        if let Some(time) = session.turn_time() {
            self.times.insert(start, time);
        }
        self.lay_out(session.is_running(), session.shows_thoughts(), toggled);
    }

    /// Where the last turn's items start.
    fn last_turn(&self) -> usize {
        let last = self.steps.iter().rposition(begins_turn);
        last.map_or(0, |index| index + 1)
    }

    fn lay_out(&mut self, running: bool, thoughts: bool, toggled: &HashSet<String>) {
        let mut rows = Vec::new();
        let mut start = 0;
        while start <= self.steps.len() {
            let rest = &self.steps[start..];
            let end = rest.iter().position(begins_turn);
            let items = start..end.map_or(self.steps.len(), |length| start + length);
            let last = end.is_none();
            let shown = items.clone().filter(|index| match &self.steps[*index] {
                Some(Step::Thought) => thoughts,
                step => step.is_some(),
            });
            self.turn(
                &mut rows,
                start,
                &shown.collect::<Vec<_>>(),
                running && last,
                toggled,
            );
            if last {
                break;
            }
            rows.push(Row::Item(items.end));
            start = items.end + 1;
        }
        if running {
            rows.push(Row::Live);
        }
        self.rows = rows;
    }

    fn turn(
        &self,
        rows: &mut Vec<Row>,
        start: usize,
        items: &[usize],
        running: bool,
        toggled: &HashSet<String>,
    ) {
        let step = |index: &usize| self.steps[*index].as_ref();
        let is_tool = |index: &usize| matches!(step(index), Some(Step::Tool(_)));
        let is_work = |index: &usize| is_tool(index) || matches!(step(index), Some(Step::Thought));
        let Some(last_tool) = items.iter().rposition(is_tool) else {
            rows.extend(items.iter().map(|index| Row::Item(*index)));
            return;
        };
        let first = items.iter().position(is_work).unwrap_or(last_tool);
        // Thoughts between the last call and the answer belong to the work.
        let after = items[last_tool + 1..].iter();
        let thoughts = after
            .take_while(|index| matches!(step(index), Some(Step::Thought)))
            .count();
        let end = last_tool + 1 + thoughts;
        let answered = items[end..]
            .iter()
            .any(|index| matches!(step(index), Some(Step::Answer)));

        rows.extend(items[..first].iter().map(|index| Row::Item(*index)));
        let key = format!("work-{start}");
        let work = &items[first..end];
        let tools = work.iter().filter_map(|index| match step(index) {
            Some(Step::Tool(brief)) => Some(brief),
            _ => None,
        });
        let tools = tools.collect::<Vec<_>>();
        let open = toggled.contains(&key) != (running || !answered);
        rows.push(Row::Work(Work {
            key,
            open,
            running,
            time: self.times.get(&start).copied(),
            parts: parts(&tools),
            failed: count(&tools, |tool| tool.status == ToolStatus::Failed),
        }));
        if open {
            rows.extend(work.iter().map(|index| Row::Step(*index)));
        }
        rows.extend(items[end..].iter().map(|index| Row::Item(*index)));
        let files = changes(&tools);
        if !running && !files.is_empty() {
            rows.push(Row::Changes(Changes {
                key: format!("changes-{start}"),
                files,
            }));
        }
    }

    /// The group that hides the item, if one does.
    pub(crate) fn hidden_in(&self, item: usize) -> Option<String> {
        let shown =
            |row: &Row| matches!(row, Row::Item(index) | Row::Step(index) if *index == item);
        if self.rows.iter().any(shown) {
            return None;
        }
        let before = self.steps.get(..item)?;
        let start = before
            .iter()
            .rposition(begins_turn)
            .map_or(0, |index| index + 1);
        Some(format!("work-{start}"))
    }
}

fn begins_turn(step: &Option<Step>) -> bool {
    matches!(step, Some(Step::Message | Step::Report))
}

fn count(tools: &[&Brief], matches: impl Fn(&Brief) -> bool) -> usize {
    tools.iter().filter(|tool| matches(tool)).count()
}

fn parts(tools: &[&Brief]) -> Vec<String> {
    let files = |kind: ToolKind| {
        let of_kind = tools.iter().filter(|tool| tool.kind == kind);
        of_kind
            .map(|tool| tool.target.as_str())
            .collect::<HashSet<_>>()
            .len()
    };
    let kind = |kind: ToolKind| count(tools, |tool| tool.kind == kind);
    let part = |count: usize, verb: &str, one: &str, many: &str| {
        let noun = if count == 1 { one } else { many };
        (count > 0).then(|| format!("{verb} {count} {noun}"))
    };
    [
        part(files(ToolKind::Edit), "edited", "file", "files"),
        part(kind(ToolKind::Run), "ran", "command", "commands"),
        part(files(ToolKind::Read), "read", "file", "files"),
        part(kind(ToolKind::Search), "ran", "search", "searches"),
        part(kind(ToolKind::Web), "looked at", "web page", "web pages"),
        part(
            kind(ToolKind::Subagent),
            "made",
            "subagent call",
            "subagent calls",
        ),
        part(kind(ToolKind::Other), "used", "other tool", "other tools"),
    ]
    .into_iter()
    .flatten()
    .collect()
}

fn changes(tools: &[&Brief]) -> Vec<Change> {
    let mut files: Vec<Change> = Vec::new();
    for tool in tools {
        if tool.kind != ToolKind::Edit || tool.status != ToolStatus::Done {
            continue;
        }
        match files.iter_mut().find(|file| file.path == tool.target) {
            Some(file) => {
                file.lines = file
                    .lines
                    .zip(tool.lines)
                    .map(|((added, removed), (more, fewer))| (added + more, removed + fewer));
            }
            None => files.push(Change {
                path: tool.target.clone(),
                lines: tool.lines,
            }),
        }
    }
    files
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edit(path: &str) -> Option<Step> {
        Some(Step::Tool(Brief {
            kind: ToolKind::Edit,
            verb: "Edited",
            target: path.into(),
            lines: Some((2, 1)),
            status: ToolStatus::Done,
        }))
    }

    fn rows(steps: Vec<Option<Step>>, running: bool, toggled: &[&str]) -> Vec<String> {
        let mut timeline = Timeline {
            steps,
            ..Timeline::default()
        };
        let toggled = toggled.iter().map(|key| key.to_string()).collect();
        timeline.lay_out(running, true, &toggled);
        let name = |row: &Row| match row {
            Row::Item(index) => format!("item {index}"),
            Row::Step(index) => format!("step {index}"),
            Row::Work(work) => format!("{} {}", work.key, work.parts.join(", ")),
            Row::Changes(changes) => format!("{} files", changes.files.len()),
            Row::Live => "live".into(),
        };
        timeline.rows.iter().map(name).collect()
    }

    #[test]
    fn a_finished_turn_folds_its_work_and_keeps_the_answer() {
        let steps = vec![
            Some(Step::Message),
            Some(Step::Thought),
            edit("a.rs"),
            Some(Step::Answer),
            edit("a.rs"),
            Some(Step::Answer),
            Some(Step::Message),
            Some(Step::Answer),
        ];
        assert_eq!(
            rows(steps.clone(), false, &[]),
            [
                "item 0",
                "work-1 edited 1 file",
                "item 5",
                "1 files",
                "item 6",
                "item 7"
            ]
        );
        let open = rows(steps, false, &["work-1"]);
        assert_eq!(open[2..6], ["step 1", "step 2", "step 3", "step 4"]);
    }

    #[test]
    fn a_running_turn_shows_its_work() {
        let steps = vec![Some(Step::Message), edit("a.rs")];
        assert_eq!(
            rows(steps, true, &[]),
            ["item 0", "work-1 edited 1 file", "step 1", "live"]
        );
    }
}
