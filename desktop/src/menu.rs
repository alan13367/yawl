//! Lists to choose from and values to type, as the session describes them.
//! Settings, models, sessions, queued messages, and provider setup all use
//! these.

use rune::{
    Color, El, GrowthSpec, Key, KeyEvent, ScrollSpec, Tx, col, el, icon, row, spacer, text,
};
use rune_kit::{
    Button, ButtonVariant, ControlSize, Dialog, IconButton, IconButtonVariant, Kit, Placement,
    Popover, TextArea, TextInput, glyphs,
};
use yawl::desktop::{Field, Menu, MenuAction, MenuRow, Pick, Session};

use crate::{App, Page, Stage, buttons, card, composer, settings};

const LIST: &str = "menu-list";
const ROW: f32 = 44.0;
/// The tallest list that opens from a button.
const LIST_HEIGHT: f32 = 340.0;

/// The open dialog, if there is one.
pub(crate) fn dialogs(s: &App, k: &Kit, layer: &mut Vec<El>) {
    let Stage::Session(session) = &s.stage else {
        return;
    };
    if let Some(menu) = session.menu().filter(|menu| !menu.about_conversation) {
        if let Some(button) = button_of(s, session, &menu) {
            return dropdown(s, &menu, button, k, layer);
        }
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

/// The key of the button on screen that `menu` belongs to.
fn button_of(s: &App, session: &Session, menu: &Menu) -> Option<String> {
    let picks = menu.picks?;
    if s.page == Page::Settings {
        return s.settings.listed.map(settings::list_key);
    }
    let composing = session.question().is_none()
        && session.remote().is_none_or(|remote| !remote.controlled)
        && (s.page == Page::Chat || session.git().is_none());
    composing.then(|| match picks {
        Pick::Reasoning if session.reasoning_effort().is_some() => composer::REASONING.into(),
        _ => composer::MODEL.into(),
    })
}

/// A short list that opens from its button.
fn dropdown(s: &App, menu: &Menu, button: String, k: &Kit, layer: &mut Vec<El>) {
    let body = if let Some(field) = &menu.field {
        let footer = el().w_full().px(16.0).pb(12.0).child(footer(menu, k));
        col().w_full().child(value(s, field, k)).child(footer)
    } else {
        let rows = menu.rows.iter().enumerate();
        let rows = rows.map(|(index, row)| pick(row, index, menu.selected == index, k));
        col()
            .w_full()
            .min_h(0.0)
            .shrink()
            .padding(5.0)
            .child(
                text(menu.title.clone())
                    .font(k.ty.small)
                    .color(k.c.text_faint)
                    .truncate()
                    .px(9.0)
                    .py(5.0),
            )
            .child(
                col()
                    .key(LIST)
                    .w_full()
                    .min_h(0.0)
                    .shrink()
                    .max_h(LIST_HEIGHT)
                    .scroll(ScrollSpec::default())
                    .child(col().w_full().children(rows.collect::<Vec<_>>())),
            )
    };
    let below = s.page == Page::Settings;
    Popover::new("dropdown")
        .anchor_key(button)
        .label(menu.title.clone())
        .open(true)
        .placement(if below {
            Placement::BottomEnd
        } else {
            Placement::TopEnd
        })
        .gutter(6.0)
        .width(340.0)
        .padding(0.0)
        // `App::follow_menu` gives it back.
        .focus_return(false)
        .on_close(App::close_menu)
        .child(body)
        .build_overlay(k, layer);
}

/// One line of a dropdown, with a mark at what is in use.
fn pick(shown: &MenuRow, index: usize, selected: bool, k: &Kit) -> El {
    let detail = |content: &str| {
        text(content.to_string())
            .font(k.ty.small)
            .color(k.c.text_faint)
    };
    // A model's ID repeats its name, so only its provider is worth the room.
    let detail = match shown.description.split_once(':') {
        Some((provider, _)) if shown.can_remove => detail(provider),
        _ => detail(&shown.description).truncate().min_w(0.0).shrink(),
    };
    let mark = shown
        .current
        .then(|| icon(&glyphs::CHECK, 13.0).color(k.c.text_accent));
    let mut line = row()
        .key(row_key(index))
        .w_full()
        .min_w(0.0)
        .h(32.0)
        .items_center()
        .gap(8.0)
        .px(8.0)
        .radius(k.radius.md)
        .hover_group()
        .hover_fill(k.c.hover)
        .on_press(move |s: &mut App, _: &mut Tx| s.act(MenuAction::Choose(index)))
        .child(el().size(14.0, 14.0).center().children(mark))
        .child(
            text(shown.label.clone())
                .font(k.ty.ui_medium)
                .color(k.c.text_base)
                .truncate()
                .min_w(0.0)
                .shrink(),
        )
        .child(spacer())
        .child(detail);
    if selected {
        line = line.fill(k.c.pressed);
    }
    if shown.can_remove {
        line = line.help(shown.description.clone()).child(
            IconButton::new(&glyphs::CLOSE)
                .variant(IconButtonVariant::GhostMuted)
                .control_size(ControlSize::Small)
                .label("Remove from the list")
                .help("Remove from the list")
                .on_press(move |s: &mut App| s.act(MenuAction::Remove(index)))
                .build(k)
                .key(format!("remove-{index}"))
                .group_opacity(0.0, 1.0),
        );
    }
    line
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
pub(crate) fn inline(s: &App, menu: &Menu, k: &Kit) -> El {
    if menu.field.is_some() {
        let foot = el().w_full().px(16.0).pb(12.0).child(footer(menu, k));
        let page = col().key("inline-field").w_full();
        return card(k).child(page.child(content(s, menu, k)).child(foot));
    }
    let rows = menu.rows.iter().enumerate();
    let rows = rows.map(|(index, row)| choice(row, index, menu.selected == index, k));
    let title = text(menu.title.clone())
        .font(k.ty.body_medium)
        .color(k.c.text_base);
    let close = IconButton::new(&glyphs::CLOSE)
        .variant(IconButtonVariant::GhostMuted)
        .control_size(ControlSize::Small)
        .label("Close")
        .on_press(|s: &mut App| s.act(MenuAction::Cancel))
        .build(k)
        .key("inline-close");
    let head = row()
        .w_full()
        .items_center()
        .px(10.0)
        .py(4.0)
        .child(title)
        .child(spacer())
        .child(close);
    let list = col()
        .key(LIST)
        .w_full()
        .max_h(LIST_HEIGHT)
        .scroll(ScrollSpec::default())
        .children(rows.collect::<Vec<_>>());
    let page = col().key("inline-rows").w_full().padding(12.0).gap(4.0);
    card(k).child(page.child(head).child(list))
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
        .children((!field.message.is_empty()).then(|| message(&field.message, k).color(color)))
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
        .children(menu.leaves.then_some(back))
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
