//! Where the user types, with completions, waiting messages, and what the next
//! message runs with.

use rune::{El, Key, KeyEvent, ScrollSpec, Tx, col, el, icon, row, spacer, text};
use rune_kit::{
    Button, ButtonVariant, ControlSize, IconButton, IconButtonVariant, Kit, ProgressCircle,
    TextArea, glyphs,
};
use yawl::desktop::{Completion, DraftKey, Pick, Session, Waiting};

use crate::{App, card, icons};

const COMPLETIONS_SHOWN: usize = 8;
/// The buttons that show the model and the effort, named by what they run.
pub(crate) const MODEL: &str = "/model";
pub(crate) const REASONING: &str = "/reasoning";

pub(crate) fn view(s: &App, session: &Session, k: &Kit) -> El {
    let mut column = col().w_full().gap(8.0);
    let waiting = session.waiting();
    if !waiting.is_empty() {
        column = column.child(queue(&waiting, k).key("waiting"));
    }
    if !session.completions().is_empty() {
        column = column.child(completions(session, k).key("completions"));
    }
    let activity = session.activity();
    if !session.is_running() && !activity.is_empty() {
        column = column.child(
            text(activity)
                .key("activity")
                .font(k.ty.ui)
                .color(k.c.text_muted)
                .px(12.0)
                .truncate(),
        );
    }
    column.child(
        card(k)
            .radius(16.0)
            .padding(6.0)
            .child(
                col()
                    .w_full()
                    .child(field(s, session, k))
                    .child(controls(s, session, k)),
            )
            .key("draft"),
    )
}

/// What the next message runs with, and the button that sends it.
fn controls(s: &App, session: &Session, k: &Kit) -> El {
    let mut line = row()
        .key("composer-controls")
        .w_full()
        .min_w(0.0)
        .items_center()
        .gap(2.0)
        .child(
            IconButton::new(&glyphs::PLUS)
                .variant(IconButtonVariant::GhostMuted)
                .label("Add files")
                .help("Add files")
                .on_press(App::attach)
                .build(k)
                .key("attach"),
        );
    line = match session.mode() {
        Some(mode) => line.child(
            text(mode)
                .key("mode")
                .font(k.ty.ui_medium)
                .color(k.c.text_accent)
                .px(8.0),
        ),
        None => line.child(plan_switch(s.plan, k)),
    };
    let model = session.model();
    let name = model.split_once(':').map_or(model, |(_, name)| name);
    let open = session.menu().and_then(|menu| menu.picks);
    line = line.child(spacer()).child(context(session, k)).child(chip(
        name,
        "Choose a model (⇧⌘M)",
        MODEL,
        open == Some(Pick::Model),
        k,
    ));
    if let Some(effort) = session.reasoning_effort() {
        line = line.child(chip(
            effort,
            "How hard the model thinks",
            REASONING,
            open == Some(Pick::Reasoning),
            k,
        ));
    }
    line.child(send_button(s, session, k))
}

fn plan_switch(on: bool, k: &Kit) -> El {
    let ink = if on { k.c.text_accent } else { k.c.text_muted };
    let mut button = row()
        .key("plan")
        .h(28.0)
        .items_center()
        .gap(6.0)
        .px(8.0)
        .radius(k.radius.lg)
        .hover_fill(k.c.hover)
        .preserve_focus_on_press(true)
        .help("Agree on a plan before anything changes")
        .on_press(|s: &mut App, _: &mut Tx| s.plan = !s.plan)
        .child(icon(&icons::THOUGHT, 14.0).color(ink))
        .child(text("Plan").font(k.ty.ui_medium).color(ink));
    if on {
        button = button.fill(k.alpha(k.c.text_accent, 0.14));
    }
    button
}

fn chip(label: &str, help: &str, command: &'static str, open: bool, k: &Kit) -> El {
    let ink = if open { k.c.text_base } else { k.c.text_muted };
    let button = row()
        .key(command)
        .h(28.0)
        .min_w(0.0)
        .max_w(240.0)
        .shrink()
        .items_center()
        .gap(5.0)
        .px(8.0)
        .radius(k.radius.lg)
        .hover_fill(k.c.hover)
        .help(help)
        .preserve_focus_on_press(true)
        .on_press(move |s: &mut App, _: &mut Tx| s.command(command))
        .child(
            text(label.to_string())
                .font(k.ty.ui_medium)
                .color(ink)
                .truncate()
                .min_w(0.0)
                .shrink(),
        )
        .child(icon(&glyphs::CHEVRON_DOWN, 11.0).color(k.c.icon_faint));
    if open {
        button.fill(k.c.pressed)
    } else {
        button
    }
}

/// How full the context is, with the configured status line as its tooltip.
fn context(session: &Session, k: &Kit) -> El {
    let (used, size) = session.context();
    let full = if size == 0 {
        0.0
    } else {
        (used as f64 / size as f64).clamp(0.0, 1.0) as f32
    };
    let color = match full {
        full if full >= 0.9 => k.c.danger.fg,
        full if full >= 0.75 => k.c.warning.fg,
        _ => k.c.text_muted,
    };
    row()
        .key("context")
        .h(28.0)
        .items_center()
        .gap(6.0)
        .px(8.0)
        .help(format!("Context used · {}", session.status()))
        .child(
            ProgressCircle::new(full)
                .size(14.0)
                .thickness(2.0)
                .color(color)
                .label("Context used")
                .build(k),
        )
        .child(
            text(format!("{:.0}%", full * 100.0))
                .font(k.ty.ui)
                .color(k.c.text_faint),
        )
}

fn send_button(s: &App, session: &Session, k: &Kit) -> El {
    let empty = s.draft.text.trim().is_empty();
    let button = if session.is_running() && empty {
        IconButton::new(&icons::STOP)
            .label("Stop")
            .help("Stop (Esc)")
            .on_press(|s: &mut App| {
                if let Some(session) = s.session() {
                    session.stop();
                }
            })
    } else {
        IconButton::new(&icons::SEND)
            .label("Send")
            .help("Send (Return)")
            .disabled(empty && !session.offers_continue())
            .on_press(App::send)
    };
    el().pl(4.0).child(
        button
            .variant(IconButtonVariant::Contrast)
            .build(k)
            .key("send"),
    )
}

fn field(s: &App, session: &Session, k: &Kit) -> El {
    let running = session.is_running();
    let placeholder = if running {
        "Steer the running turn, or press Tab to send it afterwards"
    } else if session.offers_continue() {
        "Press Return to continue the last turn, or type something else"
    } else if s.plan {
        "What should the plan be about?"
    } else {
        "Ask for a change or a fix.  / commands   @ files   ! shell"
    };
    TextArea::new(&s.draft)
        .plain()
        .auto_grow(1, 10)
        .width(None)
        .scroll_bar(true)
        .label("Message")
        .placeholder(placeholder)
        .on_edit(|s: &mut App| &mut s.draft)
        .on_change(|s: &mut App, _| s.draft_changed())
        .on_input_selection(|s: &mut App, _| s.draft_changed())
        .on_submit(App::send)
        .on_key_preview(preview)
        .on_input_paste(|s: &mut App, pasted, _| {
            let image = pasted.image().is_some();
            if image && let Some(session) = s.session() {
                session.paste_image();
            }
            image
        })
        .build(k)
        .key("composer")
}

/// Gives completions and history the keys they use.
fn preview(s: &mut App, event: &KeyEvent, _: &mut Tx) -> bool {
    if event.mods.shift || event.mods.alt || event.mods.ctrl || event.mods.cmd {
        return false;
    }
    if event.key == Key::Escape && s.keep_session() {
        return true;
    }
    let Some(session) = s.session() else {
        return false;
    };
    let key = match event.key {
        Key::Up => DraftKey::Up,
        Key::Down => DraftKey::Down,
        Key::Tab => DraftKey::Tab,
        Key::Escape => DraftKey::Escape,
        _ => return false,
    };
    if session.key(key) {
        return true;
    }
    // Tab never leaves the composer by accident while something is typed.
    let typed = !session.draft().0.is_empty();
    if key == DraftKey::Tab && typed && session.is_running() {
        session.submit_later();
    }
    key == DraftKey::Tab && typed
}

fn completions(session: &Session, k: &Kit) -> El {
    let all = session.completions();
    let selected = session.selected_completion();
    // Keeps the selected row in the window.
    let first = (selected + 1).saturating_sub(COMPLETIONS_SHOWN);
    let rows = all.iter().enumerate().skip(first).take(COMPLETIONS_SHOWN);
    card(k).padding(4.0).child(
        col().w_full().scroll(ScrollSpec::default()).children(
            rows.map(|(index, completion)| suggestion(completion, index, index == selected, k))
                .collect::<Vec<_>>(),
        ),
    )
}

fn suggestion(completion: &Completion, index: usize, selected: bool, k: &Kit) -> El {
    let mut line = row()
        .key(format!("completion-{index}"))
        .w_full()
        .items_center()
        .gap(12.0)
        .px(10.0)
        .py(5.0)
        .radius(k.radius.md)
        .hover_fill(k.c.hover)
        .preserve_focus_on_press(true)
        .on_press(move |s: &mut App, _: &mut Tx| {
            if let Some(session) = s.session() {
                session.complete(index);
            }
        });
    if selected {
        line = line.fill(k.c.pressed);
    }
    line.child(
        text(completion.label.clone())
            .font(k.ty.ui_medium)
            .color(k.c.text_base),
    )
    .child(
        text(completion.detail.clone())
            .font(k.ty.small)
            .color(k.c.text_muted)
            .truncate()
            .shrink(),
    )
}

fn queue(waiting: &[Waiting], k: &Kit) -> El {
    let line = |message: &Waiting| {
        let label = if message.steers {
            "Next step"
        } else {
            "Next turn"
        };
        row()
            .w_full()
            .gap(8.0)
            .child(text(label).font(k.ty.small).color(k.c.text_faint))
            .child(
                text(message.text.clone())
                    .font(k.ty.small)
                    .color(k.c.text_muted)
                    .truncate()
                    .shrink(),
            )
    };
    let lines = waiting.iter().map(line).collect::<Vec<_>>();
    row()
        .w_full()
        .px(8.0)
        .gap(8.0)
        .items_center()
        .child(col().grow(1.0).min_w(0.0).gap(3.0).children(lines))
        .child(
            Button::new("Edit")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .help("Edit, reorder, or remove waiting messages")
                .on_press(|s: &mut App| s.command("/unqueue"))
                .build(k)
                .key("edit-queue"),
        )
}
