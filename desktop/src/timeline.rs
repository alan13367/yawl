//! The rows of the conversation. The work of a turn is one group apart from
//! the answer, so what the model did never reads like what it says.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use yawl::desktop::{Brief, Entry, Session, Step, SubagentLog, ToolKind, ToolStatus};

/// A conversation to lay out: the session's own, or a subagent's.
pub(crate) trait Talk {
    /// The first item that is still kept.
    fn first(&self) -> usize;
    /// One more than the last item's index.
    fn count(&self) -> usize;
    /// What an item is, and whether it still changes.
    fn step(&self, index: usize) -> Option<(Step, bool)>;
    fn entry(&self, index: usize) -> Option<Entry>;
    fn shows_thoughts(&self) -> bool;
    fn is_running(&self) -> bool;
    /// What is going on, while it runs.
    fn activity(&self) -> String;
    /// How long the last turn took, when that is known.
    fn time(&self) -> Option<Duration>;
}

impl Talk for Session {
    fn first(&self) -> usize {
        0
    }

    fn count(&self) -> usize {
        self.entry_count()
    }

    fn step(&self, index: usize) -> Option<(Step, bool)> {
        self.step(index)
    }

    fn entry(&self, index: usize) -> Option<Entry> {
        self.entry(index)
    }

    fn shows_thoughts(&self) -> bool {
        self.shows_thoughts()
    }

    fn is_running(&self) -> bool {
        self.is_running()
    }

    fn activity(&self) -> String {
        self.activity()
    }

    fn time(&self) -> Option<Duration> {
        self.turn_time()
    }
}

impl Talk for SubagentLog {
    fn first(&self) -> usize {
        self.first_entry()
    }

    fn count(&self) -> usize {
        self.entry_count()
    }

    fn step(&self, index: usize) -> Option<(Step, bool)> {
        self.step(index)
    }

    fn entry(&self, index: usize) -> Option<Entry> {
        self.entry(index)
    }

    fn shows_thoughts(&self) -> bool {
        self.shows_thoughts()
    }

    fn is_running(&self) -> bool {
        self.subagent().active
    }

    fn activity(&self) -> String {
        // The rows show which tool runs.
        match self
            .entry_count()
            .checked_sub(1)
            .and_then(|last| self.step(last))
        {
            Some((Step::Tool(_), true)) => "Working".into(),
            _ => self.subagent().activity,
        }
    }

    fn time(&self) -> Option<Duration> {
        Some(self.elapsed())
    }
}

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
    /// Starts the keys of its items, to tell them from another timeline's.
    name: String,
    steps: Vec<Option<Step>>,
    /// How many of `steps` stay as they are.
    settled: usize,
    /// How long each turn took, by its first item.
    times: HashMap<usize, Duration>,
}

impl Timeline {
    pub(crate) fn named(name: &str) -> Self {
        Self {
            name: name.into(),
            ..Self::default()
        }
    }

    pub(crate) fn clear(&mut self) {
        *self = Self::named(&self.name);
    }

    /// The key of an item.
    pub(crate) fn place(&self, index: usize) -> String {
        format!("{}{index}", self.name)
    }

    /// Reads what changed and lays the rows out again.
    pub(crate) fn update(&mut self, talk: &dyn Talk, toggled: &HashSet<String>) {
        let count = talk.count();
        self.settled = self.settled.min(count.saturating_sub(UNSETTLED));
        self.steps.truncate(self.settled);
        let mut settled = true;
        for index in self.settled..count {
            let step = talk.step(index);
            settled &= step.as_ref().is_none_or(|(_, changes)| !changes);
            if settled && index + UNSETTLED < count {
                self.settled = index + 1;
            }
            self.steps.push(step.map(|(step, _)| step));
        }
        // Items that are gone have nothing to show any more.
        let gone = talk.first().min(count);
        self.steps[..gone].fill(None);
        let start = self.last_turn();
        if let Some(time) = talk.time() {
            self.times.insert(start, time);
        }
        self.lay_out(talk.is_running(), talk.shows_thoughts(), toggled);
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
        let key = format!("{}work-{start}", self.name);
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
                key: format!("{}changes-{start}", self.name),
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
        Some(format!("{}work-{start}", self.name))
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
    let started = count(tools, |tool| {
        tool.kind == ToolKind::Subagent && matches!(tool.verb, "Started" | "Starting")
    });
    [
        part(files(ToolKind::Edit), "edited", "file", "files"),
        part(kind(ToolKind::Run), "ran", "command", "commands"),
        part(files(ToolKind::Read), "read", "file", "files"),
        part(kind(ToolKind::Search), "ran", "search", "searches"),
        part(kind(ToolKind::Web), "looked at", "web page", "web pages"),
        part(started, "started", "subagent", "subagents"),
        (started == 0 && kind(ToolKind::Subagent) > 0).then(|| "talked to subagents".into()),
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

    /// A log that lost the items before `first`.
    struct Log {
        first: usize,
        steps: Vec<Step>,
    }

    impl Talk for Log {
        fn first(&self) -> usize {
            self.first
        }
        fn count(&self) -> usize {
            self.first + self.steps.len()
        }
        fn step(&self, index: usize) -> Option<(Step, bool)> {
            let step = self.steps.get(index.checked_sub(self.first)?)?;
            Some((step.clone(), false))
        }
        fn entry(&self, _: usize) -> Option<Entry> {
            None
        }
        fn shows_thoughts(&self) -> bool {
            true
        }
        fn is_running(&self) -> bool {
            false
        }
        fn activity(&self) -> String {
            String::new()
        }
        fn time(&self) -> Option<Duration> {
            None
        }
    }

    #[test]
    fn a_log_that_loses_its_start_keeps_the_place_of_the_rest() {
        let items = |timeline: &Timeline| {
            let item = |row: &Row| match row {
                Row::Item(index) => Some(timeline.place(*index)),
                _ => None,
            };
            timeline.rows.iter().filter_map(item).collect::<Vec<_>>()
        };
        let mut timeline = Timeline::named("sa-1/");
        let mut log = Log {
            first: 0,
            steps: vec![Step::Message, Step::Answer, Step::Message, Step::Answer],
        };
        timeline.update(&log, &HashSet::new());
        assert_eq!(items(&timeline), ["sa-1/0", "sa-1/1", "sa-1/2", "sa-1/3"]);
        log.first = 2;
        log.steps.drain(..2);
        log.steps.push(Step::Message);
        timeline.update(&log, &HashSet::new());
        assert_eq!(items(&timeline), ["sa-1/2", "sa-1/3", "sa-1/4"]);
    }

    #[test]
    fn started_subagents_are_counted_and_other_calls_to_them_are_not() {
        let call = |verb| Brief {
            kind: ToolKind::Subagent,
            verb,
            target: "api".into(),
            lines: None,
            status: ToolStatus::Done,
        };
        let (start, wait) = (call("Started"), call("Waited for"));
        assert_eq!(parts(&[&start, &start, &wait]), ["started 2 subagents"]);
        assert_eq!(parts(&[&wait]), ["talked to subagents"]);
    }
}
