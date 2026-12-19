//! The subagents panel: a list of agents, and the log of the open one.

use rune::{El, Key, ScrollSpec, Tx, col, el, row, spacer, text};
use rune_kit::{Button, ButtonVariant, Kit, TextArea};
use yawl::desktop::{Subagent, SubagentLog};

use crate::transcript::{self, clock};

pub(crate) fn view(
    s: &crate::App,
    all: &[Subagent],
    open: Option<(&Subagent, &SubagentLog)>,
    k: &Kit,
) -> El {
    let header = row()
        .key("subagents-header")
        .w_full()
        .items_center()
        .gap(8.0)
        .px(12.0)
        .py(10.0)
        .child(
            text("Subagents")
                .font(k.ty.body_medium)
                .color(k.c.text_base),
        )
        .child(spacer())
        .child(
            Button::new("Close")
                .variant(ButtonVariant::Ghost)
                .on_press(|s: &mut crate::App, _: &mut Tx| s.close_panel())
                .build(k)
                .key("close"),
        );
    let body = match open {
        Some((agent, log)) => open_view(s, agent, log, k),
        None => list_view(all, k),
    };
    col()
        .key("subagents")
        .w_full()
        .h_full()
        .child(header)
        .child(body)
}

fn list_view(all: &[Subagent], k: &Kit) -> El {
    if all.is_empty() {
        return col()
            .key("subagents-empty")
            .w_full()
            .grow(1.0)
            .center()
            .child(text("No subagents").font(k.ty.ui).color(k.c.text_muted));
    }
    col()
        .key("subagents-list")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .children(
            all.iter()
                .map(|agent| agent_row(agent, k))
                .collect::<Vec<_>>(),
        )
}

fn agent_row(agent: &Subagent, k: &Kit) -> El {
    let id = agent.id.clone();
    let dot = if agent.active {
        k.c.text_base
    } else if agent.failed {
        k.c.danger.fg
    } else {
        k.c.text_faint
    };
    let mut row = row()
        .key(format!("subagent-{}", agent.id))
        .w_full()
        .min_w(0.0)
        .items_center()
        .gap(10.0)
        .px(12.0)
        .py(8.0)
        .on_press(move |s: &mut crate::App| s.open_subagent = Some(id.clone()))
        .child(el().size(8.0, 8.0).radius(4.0).fill(dot))
        .child(
            col()
                .min_w(0.0)
                .grow(1.0)
                .gap(2.0)
                .child(
                    text(agent.name.clone())
                        .font(k.ty.ui_medium)
                        .color(k.c.text_base)
                        .truncate(),
                )
                .child(
                    text(detail(agent))
                        .font(k.ty.small)
                        .color(k.c.text_muted)
                        .truncate()
                        .shrink(),
                ),
        );
    if agent.active {
        let stop = agent.id.clone();
        row = row.child(
            Button::new("Stop")
                .variant(ButtonVariant::Ghost)
                .on_press(move |s: &mut crate::App, _: &mut Tx| s.stop_subagent(&stop))
                .build(k)
                .key(format!("stop-{}", agent.id)),
        );
    }
    row
}

fn open_view(s: &crate::App, agent: &Subagent, log: &SubagentLog, k: &Kit) -> El {
    let back = Button::new("Back")
        .variant(ButtonVariant::Ghost)
        .on_press(|s: &mut crate::App, _: &mut Tx| s.open_subagent = None)
        .build(k)
        .key("back");
    let percent = agent
        .context_tokens
        .saturating_mul(100)
        .checked_div(agent.context_window)
        .unwrap_or(0);
    let entries = log
        .entries
        .iter()
        .enumerate()
        .map(|(index, entry)| {
            let place = format!("{}/{index}", agent.id);
            transcript::entry(s, &place, entry.clone(), k)
                .w_full()
                .key(format!("entry-{index}"))
        })
        .collect::<Vec<_>>();
    let waiting = log
        .waiting
        .iter()
        .enumerate()
        .map(|(index, message)| {
            row()
                .key(format!("waiting-{index}"))
                .w_full()
                .min_w(0.0)
                .child(
                    text(format!("Waiting: {}", message.text))
                        .font(k.ty.small)
                        .color(k.c.text_muted)
                        .truncate()
                        .shrink(),
                )
        })
        .collect::<Vec<_>>();
    let muted = |content: String| {
        row().w_full().min_w(0.0).px(12.0).child(
            text(content)
                .font(k.ty.small)
                .color(k.c.text_muted)
                .truncate()
                .shrink(),
        )
    };
    col()
        .key("subagent-open")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .gap(6.0)
        .child(
            row()
                .w_full()
                .min_w(0.0)
                .items_center()
                .gap(8.0)
                .px(12.0)
                .py(4.0)
                .child(back)
                .child(
                    text(agent.name.clone())
                        .font(k.ty.body_medium)
                        .color(k.c.text_base)
                        .truncate()
                        .shrink(),
                ),
        )
        .child(muted(detail(agent)))
        .child(muted(format!(
            "{} · {percent}% of context used",
            agent.model
        )))
        .child(
            col()
                .key("subagent-log")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .gap(6.0)
                .px(12.0)
                .scroll(ScrollSpec { stick_bottom: true })
                .children(entries.into_iter().chain(waiting).collect::<Vec<_>>()),
        )
        .child(composer(s, k))
}

fn composer(s: &crate::App, k: &Kit) -> El {
    let field = TextArea::new(&s.subagent_message)
        .plain()
        .auto_grow(1, 6)
        .width(None)
        .scroll_bar(true)
        .label("Message")
        .placeholder("Message this subagent, or press Tab to queue it")
        .on_edit(|s: &mut crate::App| &mut s.subagent_message)
        .on_submit(|s: &mut crate::App, _| s.message_subagent(false))
        .on_key_preview(|s: &mut crate::App, event, _| {
            let later = event.key == Key::Tab && !s.subagent_message.text.trim().is_empty();
            if later {
                s.message_subagent(true);
            }
            later
        })
        .build(k)
        .key("subagent-message");
    col()
        .key("subagent-composer")
        .w_full()
        .px(12.0)
        .pb(12.0)
        .child(
            el().w_full()
                .padding(4.0)
                .radius(k.radius.xl)
                .fill(k.c.layer_01)
                .border(1.0, k.c.border_base)
                .child(field),
        )
}

fn detail(agent: &Subagent) -> String {
    let mut parts = vec![
        agent.status.clone(),
        agent.preset.clone(),
        clock(agent.elapsed),
    ];
    if !agent.activity.is_empty() {
        parts.push(agent.activity.clone());
    }
    parts.join(" · ")
}
