//! The subagents panel: every agent with what it does, and the log of the open
//! one, laid out like the main conversation.

use std::collections::{HashMap, HashSet};

use rune::{El, Key, ScrollSpec, TextEdit, Tx, col, el, row, spacer, text};
use rune_kit::{Button, ButtonVariant, ControlSize, IconButton, IconButtonVariant, Kit, TextArea};
use yawl::desktop::{Panel, Session, Subagent, SubagentLog, Waiting};

use crate::panel::{self, MARGIN, Mark};
use crate::timeline::Timeline;
use crate::transcript::{self, Conversation, clock};
use crate::{App, icons};

pub(crate) const SCROLL: &str = "subagent-log";
const COMPOSER: &str = "subagent-message";

/// What the panel remembers.
#[derive(Default)]
pub(crate) struct Helpers {
    open: Option<Open>,
    /// What is typed for each subagent.
    drafts: HashMap<String, TextEdit>,
    /// Why the last message was not sent.
    problem: Option<String>,
}

/// The subagent whose log is shown.
struct Open {
    id: String,
    log: SubagentLog,
    timeline: Timeline,
}

impl Helpers {
    /// Shows the log of a subagent, unless it is not tracked any more.
    fn open(&mut self, id: &str, session: &Session, toggled: &HashSet<String>) {
        self.problem = None;
        self.open = session.subagent_log(id).map(|log| Open {
            id: id.to_string(),
            log,
            timeline: Timeline::named(&format!("{id}/")),
        });
        self.lay_out(toggled);
        let draft = self.drafts.entry(id.to_string()).or_default();
        draft.focused = true;
    }

    pub(crate) fn close(&mut self) {
        (self.open, self.problem) = (None, None);
    }

    /// Reads what the open subagent did since the last time.
    pub(crate) fn follow(&mut self, session: &Session, toggled: &HashSet<String>) {
        if let Some(open) = &mut self.open {
            match session.subagent_log(&open.id) {
                Some(log) => open.log = log,
                None => return self.close(),
            }
            self.lay_out(toggled);
        }
    }

    pub(crate) fn lay_out(&mut self, toggled: &HashSet<String>) {
        if let Some(open) = &mut self.open {
            open.timeline.update(&open.log, toggled);
        }
    }

    /// The log that is shown, for its rows.
    fn conversation(&self) -> Option<Conversation<'_>> {
        let open = self.open.as_ref()?;
        Some(Conversation {
            talk: &open.log,
            timeline: &open.timeline,
            margin: MARGIN,
            found: None,
        })
    }
}

impl App {
    /// Opens a subagent's log beside the conversation.
    pub(crate) fn open_subagent(&mut self, id: &str) {
        if let crate::Stage::Session(session) = &self.stage {
            self.helpers.open(id, session, &self.toggled);
            self.panel = Some(Panel::Subagents);
            self.draft.focused = false;
        }
    }

    pub(crate) fn close_subagent(&mut self) {
        self.helpers.close();
        self.draft.focused = true;
    }

    fn stop_subagent(&mut self, id: &str) {
        if let Some(session) = self.session() {
            session.stop_subagent(id);
        }
    }

    /// Sends the typed message to the open subagent, or queues it for `later`.
    /// One that is refused stays in the field, with the reason above it.
    fn message_subagent(&mut self, later: bool, tx: &mut Tx) {
        let Some(id) = self.helpers.open.as_ref().map(|open| open.id.clone()) else {
            return;
        };
        let draft = self.helpers.drafts.get(&id);
        let message = draft.map(|draft| draft.text.clone()).unwrap_or_default();
        if message.trim().is_empty() {
            return;
        }
        let Some(session) = self.session() else {
            return;
        };
        let sent = session.message_subagent(&id, &message, later);
        if sent.is_ok() {
            let empty = crate::app::focused(String::new());
            self.helpers.drafts.insert(id, empty);
            tx.scroll_to_bottom(SCROLL);
        }
        self.helpers.problem = sent.err();
    }
}

pub(crate) fn view(s: &App, all: &[Subagent], k: &Kit) -> El {
    let page = col().key("subagents").w_full().h_full().min_h(0.0);
    if let Some(open) = &s.helpers.open {
        return opened(s, open, page, k);
    }
    let active = all.iter().filter(|agent| agent.active).count();
    let note = match (active, all.len()) {
        (_, 0) => None,
        (0, count) => Some(count.to_string()),
        (active, count) => Some(format!("{active} of {count} working")),
    };
    let page = page.child(panel::header("Subagents", note, None, Vec::new(), k));
    if all.is_empty() {
        return page.child(panel::empty(
            "No subagents",
            "They show up here when the model hands work to one.",
            k,
        ));
    }
    page.child(
        col()
            .key("subagents-list")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .px(8.0)
            .pb(8.0)
            .gap(2.0)
            .scroll(ScrollSpec::default())
            .children(all.iter().map(|agent| listed(agent, k)).collect::<Vec<_>>()),
    )
}

fn mark_of(agent: &Subagent) -> Mark {
    match agent.status.as_str() {
        "queued" => Mark::Waiting,
        _ if agent.active => Mark::Busy,
        _ if agent.failed => Mark::Failed,
        "interrupted" => Mark::Stopped,
        _ => Mark::Done,
    }
}

/// A subagent in the list: what it was asked, and what it does or found out.
fn listed(agent: &Subagent, k: &Kit) -> El {
    let id = agent.id.clone();
    let line = |content: &str, color| {
        text(content.to_string())
            .font(k.ty.ui)
            .color(color)
            .truncate()
            .min_w(0.0)
            .shrink()
    };
    let name = row()
        .w_full()
        .min_w(0.0)
        .items_center()
        .gap(8.0)
        .child(line(&agent.name, k.c.text_base).font(k.ty.ui_medium))
        .children(agent.preset.as_ref().map(|preset| {
            text(preset.clone())
                .key("preset")
                .font(k.ty.small)
                .color(k.c.text_faint)
        }))
        .child(spacer())
        .child(
            text(clock(agent.elapsed))
                .font(k.ty.small)
                .color(k.c.text_faint),
        );
    let state = if agent.failed {
        k.c.danger.fg
    } else if agent.active {
        k.c.text_accent
    } else {
        k.c.text_faint
    };
    let mut entry = row()
        .key(format!("subagent-{}", agent.id))
        .w_full()
        .min_w(0.0)
        .items_start()
        .gap(10.0)
        .px(8.0)
        .py(9.0)
        .radius(k.radius.md)
        .hover_fill(k.c.hover)
        .on_press(move |s: &mut App, _: &mut Tx| s.open_subagent(&id))
        .child(el().pt(2.0).child(panel::mark(mark_of(agent), k)))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(name)
                .child(line(&agent.task, k.c.text_muted))
                .child(line(&agent.activity, state)),
        );
    if agent.active {
        entry = entry.child(stop(agent, k));
    }
    entry
}

fn stop(agent: &Subagent, k: &Kit) -> El {
    let id = agent.id.clone();
    IconButton::new(&icons::STOP)
        .variant(IconButtonVariant::GhostMuted)
        .control_size(ControlSize::Small)
        .label("Stop this subagent")
        .help("Stop this subagent")
        .disabled(agent.status == "canceling")
        .on_press(move |s: &mut App| s.stop_subagent(&id))
        .build(k)
        .key(format!("stop-{}", agent.id))
}

fn opened(s: &App, open: &Open, page: El, k: &Kit) -> El {
    let agent = open.log.subagent();
    let actions = agent.active.then(|| stop(&agent, k));
    let header = panel::header(
        &agent.name,
        None,
        Some(App::close_subagent),
        actions.into_iter().collect(),
        k,
    );
    let rows = transcript::rows(
        SCROLL,
        &open.id,
        open.timeline.rows.len(),
        |s: &App| s.helpers.conversation(),
        k,
    );
    let mut page = page.child(header).child(facts(&agent, k)).child(rows);
    if let Some(problem) = &agent.problem {
        page = page.child(reason(&agent, problem, k));
    }
    let waiting = open.log.waiting();
    if !waiting.is_empty() {
        page = page.child(queue(&waiting, k));
    }
    page.child(composer(s, &agent, k))
}

/// How the run goes, and what it runs with.
fn facts(agent: &Subagent, k: &Kit) -> El {
    let percent = agent
        .context_tokens
        .saturating_mul(100)
        .checked_div(agent.context_window)
        .unwrap_or(0);
    let requests = match agent.requests {
        1 => "1 request".to_string(),
        count => format!("{count} requests"),
    };
    let run = format!(
        "{} · {} · {requests} · {percent}% of context",
        agent.status,
        clock(agent.elapsed)
    );
    let setup = agent.preset.iter().chain([&agent.model, &agent.id]);
    let setup = setup.map(String::as_str).collect::<Vec<_>>().join(" · ");
    let line = |content: String, color| {
        row().w_full().min_w(0.0).child(
            text(content)
                .font(k.ty.small)
                .color(color)
                .truncate()
                .min_w(0.0)
                .shrink(),
        )
    };
    row()
        .key("subagent-facts")
        .w_full()
        .min_w(0.0)
        .items_start()
        .gap(8.0)
        .px(MARGIN)
        .pb(10.0)
        .border_sides([0.0, 0.0, 1.0, 0.0], k.c.border_muted)
        .child(panel::mark(mark_of(agent), k))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(line(run, k.c.text_muted))
                .child(line(setup, k.c.text_faint)),
        )
}

/// Why the run failed or stopped, or what it warns about.
fn reason(agent: &Subagent, problem: &str, k: &Kit) -> El {
    let (title, ink) = if agent.active {
        ("Warning", k.c.warning.fg)
    } else if agent.failed {
        ("This run failed", k.c.danger.fg)
    } else {
        ("This run stopped early", k.c.text_muted)
    };
    el().key("subagent-problem")
        .w_full()
        .px(MARGIN)
        .pb(8.0)
        .child(
            col()
                .w_full()
                .max_h(160.0)
                .scroll(ScrollSpec::default())
                .px(12.0)
                .py(9.0)
                .gap(2.0)
                .radius(k.radius.lg)
                .fill(k.alpha(ink, 0.10))
                .child(text(title).font(k.ty.ui_medium).color(ink))
                .child(
                    text(problem.to_string())
                        .font(k.ty.ui)
                        .color(k.c.text_base)
                        .w_full()
                        .wrap()
                        .wrap_anywhere()
                        .selectable(true),
                ),
        )
}

fn queue(waiting: &[Waiting], k: &Kit) -> El {
    let line = |(index, message): (usize, &Waiting)| {
        let label = if message.steers {
            "Next step"
        } else {
            "Next turn"
        };
        row()
            .key(format!("waiting-{index}"))
            .w_full()
            .min_w(0.0)
            .gap(8.0)
            .child(text(label).font(k.ty.small).color(k.c.text_faint))
            .child(
                text(message.text.clone())
                    .font(k.ty.small)
                    .color(k.c.text_muted)
                    .truncate()
                    .min_w(0.0)
                    .shrink(),
            )
    };
    let lines = waiting.iter().enumerate().map(line).collect::<Vec<_>>();
    col()
        .key("subagent-waiting")
        .w_full()
        .px(MARGIN + 4.0)
        .pb(8.0)
        .gap(3.0)
        .children(lines)
}

fn composer(s: &App, agent: &Subagent, k: &Kit) -> El {
    let Some(draft) = s.helpers.drafts.get(&agent.id) else {
        return el();
    };
    let id = agent.id.clone();
    let placeholder = if agent.active {
        "Steer, or press Tab to send it afterwards"
    } else {
        "Ask this subagent something else"
    };
    let working = agent.active;
    let field = TextArea::new(draft)
        .plain()
        .auto_grow(1, 6)
        .width(None)
        .scroll_bar(true)
        .label("Message to this subagent")
        .placeholder(placeholder)
        .on_edit(move |s: &mut App| s.helpers.drafts.entry(id.clone()).or_default())
        .on_submit(|s: &mut App, tx| s.message_subagent(false, tx))
        .on_key_preview(move |s: &mut App, event, tx| {
            let plain = !(event.mods.shift || event.mods.alt || event.mods.ctrl || event.mods.cmd);
            match event.key {
                // Back to the list. Escape elsewhere stops the main turn.
                Key::Escape => s.close_subagent(),
                Key::Tab if plain && working => s.message_subagent(true, tx),
                _ => return false,
            }
            true
        })
        .build(k)
        .key(COMPOSER);
    let problem = s.helpers.problem.as_ref().map(|problem| {
        text(format!("Not sent: {problem}"))
            .key("subagent-refused")
            .font(k.ty.small)
            .color(k.c.danger.fg)
            .w_full()
            .wrap()
            .px(4.0)
    });
    let empty = draft.text.trim().is_empty();
    let send = Button::new(if working { "Steer" } else { "Send" })
        .variant(ButtonVariant::Contrast)
        .control_size(ControlSize::Small)
        .disabled(empty)
        .on_press(|s: &mut App, tx: &mut Tx| s.message_subagent(false, tx))
        .build(k)
        .key("subagent-send");
    col()
        .key("subagent-composer")
        .w_full()
        .px(MARGIN)
        .pb(12.0)
        .gap(6.0)
        .children(problem)
        .child(
            row()
                .w_full()
                .min_w(0.0)
                .items_end()
                .gap(4.0)
                .padding(5.0)
                .radius(k.radius.xl)
                .fill(k.c.layer_01)
                .border(1.0, k.c.border_base)
                .child(el().grow(1.0).min_w(0.0).child(field))
                .child(el().padding(3.0).child(send)),
        )
}
