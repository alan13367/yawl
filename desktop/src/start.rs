//! What the main pane shows before there is a session.

use rune::{El, ScrollSpec, Tx, col, icon, row, text};
use rune_kit::{Button, ButtonVariant, Kit, Markdown, Spinner, glyphs};
use yawl::desktop::{Project, Setup, Trust, Untrusted};

use crate::{App, buttons, card, icons, menu};

const WIDTH: f32 = 600.0;
/// How many projects to offer while none is open.
const RECENT: usize = 6;

pub(crate) fn welcome(s: &App, problem: Option<&str>, k: &Kit) -> El {
    let (title, detail) = match problem {
        Some(problem) => ("This workspace could not be opened", problem),
        None => (
            "Start a chat",
            "Open a project, or start a new chat without choosing a folder.",
        ),
    };
    let mut actions = row().gap(8.0).child(
        Button::new("New chat")
            .variant(ButtonVariant::Contrast)
            .on_press(App::new_chat)
            .build(k)
            .key("new-chat"),
    );
    actions = actions.child(
        Button::new("Choose folder…")
            .variant(ButtonVariant::Neutral)
            .on_press(App::choose_project)
            .build(k)
            .key("choose"),
    );
    if problem.is_some() {
        actions = actions.child(
            Button::new("Set up a provider")
                .variant(ButtonVariant::Neutral)
                .on_press(App::set_up)
                .build(k)
                .key("set-up"),
        );
    }
    let mut content = vec![paragraph(detail, k)];
    if !s.projects.list.is_empty() {
        let recent = s.projects.list.iter().take(RECENT).enumerate();
        let recent = recent.map(|(index, project)| recent_row(project, index, k));
        let list = col().w_full().padding(5.0).children(recent);
        content.push(card(k).child(list));
    }
    content.push(actions);
    page("welcome", title, content, k)
}

fn recent_row(project: &Project, index: usize, k: &Kit) -> El {
    let workspace = project.workspace.clone();
    let glyph = if workspace.is_scratch() {
        &icons::CHAT
    } else {
        &glyphs::FOLDER
    };
    row()
        .key(format!("recent-{index}"))
        .w_full()
        .min_w(0.0)
        .h(36.0)
        .items_center()
        .gap(10.0)
        .px(10.0)
        .radius(k.radius.lg)
        .hover_fill(k.c.hover)
        .focusable(true)
        .on_press(move |s: &mut App, _: &mut Tx| s.open_workspace(workspace.clone()))
        .child(icon(glyph, 15.0).color(k.c.icon_muted))
        .child(
            text(project.name.clone())
                .font(k.ty.ui_medium)
                .color(k.c.text_base),
        )
        .child(
            text(project.folder.clone())
                .font(k.ty.small)
                .color(k.c.text_faint)
                .truncate()
                .min_w(0.0)
                .shrink(),
        )
}

pub(crate) fn trust(project: &Untrusted, k: &Kit) -> El {
    let path = |content: &str| {
        text(content.to_string())
            .font(k.ty.mono)
            .color(k.c.text_base)
            .w_full()
            .wrap()
    };
    let found = project.found.join(", ");
    let mut about = col()
        .w_full()
        .padding(16.0)
        .gap(8.0)
        .child(path(&project.folder))
        .child(paragraph(&format!("It brings {found}."), k));
    if let Some(command) = &project.verify_command {
        about = about
            .child(paragraph("After edits it would run:", k))
            .child(path(command));
    }
    let answer = |label: &str, variant, trust, key: &'static str| {
        Button::new(label)
            .variant(variant)
            .on_press(move |s: &mut App| s.open(Some(trust)))
            .build(k)
            .key(key)
    };
    let why = "What a folder brings can run commands on this computer. Use it only if you trust \
               where the folder comes from.";
    let content = [
        paragraph(why, k),
        card(k).child(about),
        buttons([
            answer(
                "Don't use them",
                ButtonVariant::Ghost,
                Trust::Never,
                "never",
            ),
            answer(
                "Trust this time",
                ButtonVariant::Neutral,
                Trust::ThisTime,
                "once",
            ),
            answer("Trust", ButtonVariant::Contrast, Trust::Always, "always"),
        ]),
    ];
    page("trust", "Do you trust this folder?", content, k)
}

pub(crate) fn setup(s: &App, setup: &Setup, k: &Kit) -> El {
    let shown = setup.page();
    let mut steps = row().gap(12.0);
    for (index, step) in shown.steps.iter().enumerate() {
        let color = if index <= shown.done {
            k.c.text_base
        } else {
            k.c.text_faint
        };
        let mark = if index < shown.done { "✓ " } else { "" };
        steps = steps.child(text(format!("{mark}{step}")).font(k.ty.small).color(color));
    }
    let mut head = row().gap(8.0).items_center();
    if shown.busy {
        head = head.child(Spinner::new().size(14.0).build(k));
    }
    let mut content = vec![head.child(steps)];
    for (index, detail) in shown.details.iter().enumerate() {
        content.push(linked(detail, index, k));
    }
    if let Some(notice) = &shown.notice {
        content.push(
            text(notice.clone())
                .font(k.ty.ui)
                .color(k.c.warning.fg)
                .w_full()
                .wrap()
                .selectable(true),
        );
    }
    let open = setup.menu();
    let list = menu::content(s, &open, k).key("setup-menu");
    content.push(card(k).h(360.0).py(6.0).child(list));
    content.push(menu::footer(&open, k));
    page("setup", &shown.title, content, k)
}

/// A column in the middle of the pane: a title and `content`.
fn page(key: &'static str, title: &str, content: impl IntoIterator<Item = El>, k: &Kit) -> El {
    let title = text(title.to_string())
        .font(k.ty.body_medium)
        .color(k.c.text_base);
    let column = col()
        .w_full()
        .max_w(WIDTH)
        .gap(14.0)
        .child(title)
        .children(content);
    col()
        .key(key)
        .w_full()
        .h_full()
        .scroll(ScrollSpec::default())
        .items_center()
        .justify_center()
        .padding(32.0)
        .child(column)
}

fn paragraph(content: &str, k: &Kit) -> El {
    text(content.to_string())
        .font(k.ty.ui)
        .color(k.c.text_muted)
        .w_full()
        .wrap()
        .selectable(true)
}

/// Like [`paragraph`], with links the user can open.
fn linked(content: &str, index: usize, k: &Kit) -> El {
    Markdown::new(content)
        .key(format!("detail-{index}"))
        .selectable(true)
        .on_link_tx(|_: &mut App, url, tx: &mut Tx| {
            let _ = tx.open_url(url);
        })
        .build(k)
        .w_full()
}
