//! Lists to choose from and values to type, as the session describes them.
//! Settings, models, sessions, queued messages, and provider setup all use
//! these.

use rune::{Color, El, GrowthSpec, Key, KeyEvent, ScrollSpec, Tx, col, el, row, spacer, text};
use rune_kit::{
    Button, ButtonVariant, ControlSize, Dialog, IconButton, IconButtonVariant, Kit, TextArea,
    TextInput, glyphs,
};
use yawl::desktop::{Field, Menu, MenuAction, MenuRow};

use crate::{App, Stage, buttons, card};

const LIST: &str = "menu-list";
const ROW: f32 = 44.0;

/// The open dialog, if there is one.
pub(crate) fn dialogs(s: &App, k: &Kit, layer: &mut Vec<El>) {
    if let Some(earlier) = &s.deleting {
        let actions = [
            button("Keep", ButtonVariant::Ghost, |s| s.deleting = None, k),
            button("Delete", ButtonVariant::Danger, App::delete_confirmed, k),
        ];
        Dialog::alert("delete-session", "Delete this session?")
            .open(true)
            .fit()
            .body_padded(true)
            .child(message(&earlier.title, k))
            .footer(buttons(actions))
            .on_close(|s: &mut App| s.deleting = None)
            .build(k, layer);
        return;
    }
    let Stage::Session(session) = &s.stage else {
        return;
    };
    if let Some(menu) = session.menu().filter(|menu| !menu.about_conversation) {
        Dialog::new("menu", menu.title.clone())
            .open(true)
            .width(620.0)
            .height(if menu.field.is_some() { 260.0 } else { 520.0 })
            .child(content(s, &menu, k))
            .footer(footer(&menu, k))
            .on_key(|s: &mut App, event, _| key(s, event))
            .on_close(|s: &mut App| s.act(MenuAction::Cancel))
            .build(k, layer);
        return;
    }
    if let Some(setup) = session.git_setup() {
        let error = setup
            .error
            .iter()
            .map(|error| message(error, k).color(k.c.danger.fg));
        let body = col()
            .w_full()
            .gap(12.0)
            .child(message(
                &format!("{} is not a Git repository yet.", setup.folder),
                k,
            ))
            .child(
                TextInput::new(&s.git_remote)
                    .label("Remote address")
                    .placeholder("Remote address, such as git@github.com:me/project.git (optional)")
                    .width(None)
                    .on_edit(|s: &mut App| &mut s.git_remote)
                    .on_submit(|s: &mut App, _| create_repository(s))
                    .build(k),
            )
            .children(error.collect::<Vec<_>>());
        let create = if setup.busy {
            "Creating…"
        } else {
            "Create repository"
        };
        Dialog::new("git-setup", "Start a Git repository")
            .open(true)
            .fit()
            .width(520.0)
            .body_padded(true)
            .child(body)
            .footer(buttons([button(
                create,
                ButtonVariant::Contrast,
                create_repository,
                k,
            )]))
            .on_close(|s: &mut App| {
                if let Some(session) = s.session() {
                    session.close_git_setup();
                }
            })
            .build(k, layer);
    }
}

fn create_repository(s: &mut App) {
    let remote = s.git_remote.text.trim().to_string();
    if let Some(session) = s.session() {
        session.set_up_git(&remote);
    }
}

fn message(content: &str, k: &Kit) -> El {
    text(content.to_string())
        .font(k.ty.ui)
        .color(k.c.text_muted)
        .w_full()
        .wrap()
        .selectable(true)
}

fn button(label: &str, variant: ButtonVariant, act: fn(&mut App), k: &Kit) -> El {
    Button::new(label)
        .variant(variant)
        .on_press(act)
        .build(k)
        .key(label.to_string())
}

/// What a menu shows between its title and its buttons.
pub(crate) fn content(s: &App, menu: &Menu, k: &Kit) -> El {
    if let Some(field) = &menu.field {
        return value(s, field, k);
    }
    let mut page = col().w_full().h_full().min_h(0.0);
    if menu.filter.is_some() {
        page = page.child(
            el().w_full().px(12.0).py(8.0).child(
                TextInput::new(&s.menu_text)
                    .label("Search")
                    .placeholder("Search")
                    .width(None)
                    .autofocus()
                    .on_edit(|s: &mut App| &mut s.menu_text)
                    .on_change(|s: &mut App, _| s.act(MenuAction::Filter(s.menu_text.text.clone())))
                    .on_key_preview(|s: &mut App, event, _| key(s, event))
                    .build(k)
                    .key("menu-filter"),
            ),
        );
    }
    if menu.rows.is_empty() {
        return page.child(
            el().w_full()
                .grow(1.0)
                .center()
                .child(text("Nothing matches").font(k.ty.ui).color(k.c.text_muted)),
        );
    }
    let kit = k.clone();
    page.child(
        col()
            .key(LIST)
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .px(8.0)
            .scroll(ScrollSpec::default())
            .child(
                col()
                    .key("menu-rows")
                    .w_full()
                    .growth(GrowthSpec::default())
                    .virtual_rows(
                        menu.rows.len(),
                        ROW,
                        |_: &App, index| row_key(index).into(),
                        move |s: &App, index| {
                            let menu = s.menu();
                            let shown = menu.as_ref().and_then(|menu| {
                                let row = menu.rows.get(index)?;
                                Some(choice(row, index, menu.selected == index, &kit))
                            });
                            shown.unwrap_or_else(el)
                        },
                    ),
            ),
    )
}

/// A menu in place of the composer, under the conversation it asks about.
pub(crate) fn inline(menu: &Menu, k: &Kit) -> El {
    let rows = menu.rows.iter().enumerate();
    let rows = rows.map(|(index, row)| choice(row, index, menu.selected == index, k));
    let title = text(menu.title.clone())
        .font(k.ty.body_medium)
        .color(k.c.text_base);
    card(k).child(
        col()
            .w_full()
            .padding(12.0)
            .gap(4.0)
            .child(el().px(10.0).py(4.0).child(title))
            .children(rows.collect::<Vec<_>>()),
    )
}

fn row_key(index: usize) -> String {
    format!("menu-row-{index}")
}

fn choice(shown: &MenuRow, index: usize, selected: bool, k: &Kit) -> El {
    let mut line = row()
        .w_full()
        .min_h(ROW - 4.0)
        .items_center()
        .gap(10.0)
        .px(10.0)
        .py(5.0)
        .radius(k.radius.md)
        .hover_fill(k.c.hover)
        .on_press(move |s: &mut App, _: &mut Tx| s.act(MenuAction::Choose(index)));
    if selected {
        line = line.fill(k.c.pressed);
    }
    if let Some([red, green, blue]) = shown.swatch {
        line = line.child(
            el().size(14.0, 14.0)
                .radius(4.0)
                .fill(Color::srgb_u8(red, green, blue)),
        );
    }
    let mut label = col().grow(1.0).min_w(0.0).gap(1.0).child(
        text(shown.label.clone())
            .font(k.ty.ui_medium)
            .color(k.c.text_base)
            .truncate(),
    );
    if !shown.description.is_empty() {
        label = label.child(
            text(shown.description.clone())
                .font(k.ty.small)
                .color(k.c.text_muted)
                .truncate(),
        );
    }
    line = line.child(label);
    let act = |icon, label: &str, action: MenuAction| {
        IconButton::new(icon)
            .variant(IconButtonVariant::GhostMuted)
            .control_size(ControlSize::Small)
            .label(label)
            .help(label)
            .on_press(move |s: &mut App| s.act(action.clone()))
            .build(k)
            .key(format!("{label}-{index}"))
    };
    if shown.can_move {
        line = line
            .child(act(
                &glyphs::CHEVRON_UP,
                "Move up",
                MenuAction::MoveUp(index),
            ))
            .child(act(
                &glyphs::CHEVRON_DOWN,
                "Move down",
                MenuAction::MoveDown(index),
            ));
    }
    if shown.can_edit {
        line = line.child(
            Button::new("Edit")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .on_press(move |s: &mut App| s.act(MenuAction::Edit(index)))
                .build(k)
                .key(format!("edit-{index}")),
        );
    }
    if shown.can_remove {
        line = line.child(act(&glyphs::CLOSE, "Remove", MenuAction::Remove(index)));
    }
    el().w_full().py(2.0).child(line.key(row_key(index)))
}

/// One value to type.
fn value(s: &App, field: &Field, k: &Kit) -> El {
    let changed = |s: &mut App, _: &mut Tx| s.act(MenuAction::Field(s.menu_text.text.clone()));
    let input = if field.multiline {
        TextArea::new(&s.menu_text)
            .auto_grow(3, 6)
            .width(None)
            .label(field.label.clone())
            .placeholder(field.placeholder.clone())
            .autofocus()
            .on_edit(|s: &mut App| &mut s.menu_text)
            .on_change(changed)
            .on_submit(|s: &mut App, _| s.act(MenuAction::Submit))
            .build(k)
    } else {
        let mut input = TextInput::new(&s.menu_text);
        if field.secret {
            input = input.secure();
        }
        input
            .width(None)
            .label(field.label.clone())
            .placeholder(field.placeholder.clone())
            .autofocus()
            .on_edit(|s: &mut App| &mut s.menu_text)
            .on_change(changed)
            .on_submit(|s: &mut App, _| s.act(MenuAction::Submit))
            .build(k)
    };
    let color = if field.invalid {
        k.c.danger.fg
    } else {
        k.c.text_muted
    };
    col()
        .w_full()
        .padding(16.0)
        .gap(10.0)
        .child(
            text(field.label.clone())
                .font(k.ty.ui_medium)
                .color(k.c.text_base),
        )
        .child(input.key("menu-field"))
        .child(message(&field.message, k).color(color))
}

pub(crate) fn footer(menu: &Menu, k: &Kit) -> El {
    let back = button(
        "Back",
        ButtonVariant::Ghost,
        |s| s.act(MenuAction::Cancel),
        k,
    );
    let confirm = |label| {
        button(
            label,
            ButtonVariant::Contrast,
            |s| s.act(MenuAction::Submit),
            k,
        )
    };
    let mut line = row()
        .w_full()
        .gap(8.0)
        .items_center()
        .child(back)
        .child(spacer());
    if menu.field.is_some() {
        line = line.child(confirm("Save"));
    } else if menu.multiple {
        line = line.child(confirm("Done"));
    }
    line
}

/// Moves through the open menu. Returns whether the key did something.
pub(crate) fn key(s: &mut App, event: &KeyEvent) -> bool {
    let Some(menu) = s.menu() else {
        return false;
    };
    if menu.field.is_some() {
        let cancel = event.key == Key::Escape;
        if cancel {
            s.act(MenuAction::Cancel);
        }
        return cancel;
    }
    let last = menu.rows.len().saturating_sub(1);
    let action = match event.key {
        Key::Up => MenuAction::Select(menu.selected.checked_sub(1).unwrap_or(last)),
        Key::Down if menu.selected >= last => MenuAction::Select(0),
        Key::Down => MenuAction::Select(menu.selected + 1),
        Key::PageUp => MenuAction::Select(menu.selected.saturating_sub(8)),
        Key::PageDown => MenuAction::Select((menu.selected + 8).min(last)),
        Key::Enter if menu.rows.is_empty() => return true,
        Key::Enter => MenuAction::Choose(menu.selected),
        Key::Escape => MenuAction::Cancel,
        _ => return false,
    };
    s.act(action);
    true
}

/// Scrolls the selected row into view.
pub(crate) fn reveal(s: &App, tx: &mut Tx) {
    if let Some(menu) = s.menu()
        && menu.field.is_none()
    {
        tx.scroll_into_view_in(LIST, row_key(menu.selected));
    }
}
