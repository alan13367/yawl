//! The panel of background shell commands: the list, and one open command with its log.

use rune::{El, ScrollSpec, Tx, col, el, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize, Kit};

use yawl::desktop::Process;

use crate::panel::{self, MARGIN, Mark};
use crate::transcript::clock;

pub(crate) fn view(
    all: &[yawl::desktop::Process],
    open: Option<(&yawl::desktop::Process, &str)>,
    k: &Kit,
) -> El {
    let page = col().key("processes").w_full().h_full().min_h(0.0);
    if let Some((process, log)) = open {
        let back: fn(&mut crate::App) = |s| s.open_process = None;
        let actions = vec![actions(process, k)];
        let header = panel::header(&process.name, None, Some(back), actions, k);
        return page.child(header).child(opened(process, log, k));
    }
    let running = all.iter().filter(|process| process.active).count();
    let note = match (running, all.len()) {
        (_, 0) => None,
        (0, count) => Some(count.to_string()),
        (running, count) => Some(format!("{running} of {count} running")),
    };
    page.child(panel::header(
        "Background commands",
        note,
        None,
        Vec::new(),
        k,
    ))
    .child(listed(all, k))
}

fn listed(all: &[Process], k: &Kit) -> El {
    if all.is_empty() {
        return panel::empty(
            "No background commands",
            "Servers and watchers that the model starts run here.",
            k,
        );
    }
    col()
        .key("process-list")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .px(8.0)
        .pb(8.0)
        .gap(2.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .children(
            all.iter()
                .map(|process| listed_row(process, k))
                .collect::<Vec<_>>(),
        )
}

fn listed_row(process: &Process, k: &Kit) -> El {
    let open = process.id.clone();
    row()
        .key(format!("process-{}", process.id))
        .w_full()
        .min_w(0.0)
        .items_center()
        .gap(10.0)
        .px(8.0)
        .py(8.0)
        .child(panel::mark(mark_of(process), k))
        .child(
            el().grow(1.0)
                .min_w(0.0)
                .on_press(move |s: &mut crate::App, _: &mut Tx| s.open_process = Some(open.clone()))
                .child(name_and_status(process, k)),
        )
        .child(actions(process, k))
}

fn mark_of(process: &Process) -> Mark {
    if process.active {
        Mark::Busy
    } else if process.failed {
        Mark::Failed
    } else {
        Mark::Done
    }
}

fn name_and_status(process: &Process, k: &Kit) -> El {
    col()
        .w_full()
        .min_w(0.0)
        .gap(2.0)
        .child(
            text(process.name.clone())
                .font(k.ty.ui_medium)
                .color(k.c.text_base)
                .truncate(),
        )
        .child(
            text(status_line(process))
                .font(k.ty.small)
                .color(k.c.text_muted)
                .truncate(),
        )
}

fn actions(process: &Process, k: &Kit) -> El {
    let id = process.id.as_str();
    let buttons = if process.active {
        vec![stop_button(id, k)]
    } else {
        vec![restart_button(id, k), remove_button(id, k)]
    };
    row()
        .key(format!("actions-{}", process.id))
        .items_center()
        .gap(4.0)
        .children(buttons)
}

fn stop_button(id: &str, k: &Kit) -> El {
    let key = format!("stop-{id}");
    let id = id.to_string();
    Button::new("Stop")
        .variant(ButtonVariant::Ghost)
        .control_size(ControlSize::Small)
        .on_press(move |s: &mut crate::App, _: &mut Tx| s.stop_process(&id))
        .build(k)
        .key(key)
}

fn restart_button(id: &str, k: &Kit) -> El {
    let key = format!("restart-{id}");
    let id = id.to_string();
    Button::new("Restart")
        .variant(ButtonVariant::Ghost)
        .control_size(ControlSize::Small)
        .on_press(move |s: &mut crate::App, _: &mut Tx| s.restart_process(&id))
        .build(k)
        .key(key)
}

fn remove_button(id: &str, k: &Kit) -> El {
    let key = format!("remove-{id}");
    let id = id.to_string();
    Button::new("Remove")
        .variant(ButtonVariant::Ghost)
        .control_size(ControlSize::Small)
        .on_press(move |s: &mut crate::App, _: &mut Tx| s.remove_process(&id))
        .build(k)
        .key(key)
}

fn opened(process: &Process, log: &str, k: &Kit) -> El {
    col()
        .key("process-opened")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .px(MARGIN)
        .pb(12.0)
        .gap(10.0)
        .child(
            text(process.command.clone())
                .font(k.ty.mono)
                .color(k.c.text_muted)
                .w_full()
                .wrap(),
        )
        .child(
            row()
                .w_full()
                .min_w(0.0)
                .items_center()
                .gap(8.0)
                .child(panel::mark(mark_of(process), k))
                .child(
                    text(status_line(process))
                        .font(k.ty.small)
                        .color(k.c.text_muted)
                        .truncate()
                        .shrink(),
                ),
        )
        .child(log_box(log, k))
}

fn log_box(log: &str, k: &Kit) -> El {
    let empty = log.is_empty();
    let shown = if empty { "No output yet" } else { log };
    el().key("process-log")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .padding(12.0)
        .radius(k.radius.md)
        .fill(k.c.layer_01)
        .child(
            col()
                .w_full()
                .h_full()
                .scroll(ScrollSpec { stick_bottom: true })
                .child(
                    text(shown)
                        .font(k.ty.mono)
                        .color(if empty {
                            k.c.text_faint
                        } else {
                            k.c.text_muted
                        })
                        .w_full()
                        .wrap()
                        .selectable(true),
                ),
        )
}

fn status_line(process: &Process) -> String {
    let mut parts = vec![process.status.clone(), clock(process.elapsed)];
    if let Some(pid) = process.pid {
        parts.push(format!("pid {pid}"));
    }
    parts.join(" · ")
}
