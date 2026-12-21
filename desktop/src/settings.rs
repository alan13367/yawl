//! The settings page: sections on the left, and each setting with the control
//! that changes it.

use std::collections::HashMap;

use rune::{
    Color, El, Icon, Key, ScrollSpec, TextEdit, TextStyle, Tx, col, el, icon, row, spacer, text,
};
use rune_kit::{
    Button, ButtonVariant, ControlSize, Kit, SegmentedControl, Switch, TextInput, glyphs,
};
use yawl::desktop::{Control, Session, Setting, SettingChange};

use crate::{App, card, icons};

/// The key of the page.
pub(crate) const PAGE: &str = "settings";
const SECTIONS_WIDTH: f32 = 200.0;
const PAGE_WIDTH: f32 = 680.0;
const FIELD_WIDTH: f32 = 220.0;

/// In the order of the sections.
static GLYPHS: [&Icon; 8] = [
    &glyphs::SPARKLE,
    &glyphs::EYE,
    &icons::CHAT,
    &icons::PLUG,
    &icons::GLOBE,
    &icons::HELPER,
    &glyphs::FILE_TEXT,
    &icons::GEAR,
];

/// What is typed in the fields of the open section.
#[derive(Default)]
pub(crate) struct Fields {
    section: usize,
    /// The setting whose list is open.
    pub(crate) listed: Option<usize>,
    /// By setting: what the session has, and what is typed.
    values: HashMap<usize, (String, TextEdit)>,
}

impl Fields {
    pub(crate) fn open(&mut self, section: usize) {
        *self = Self {
            section,
            ..Self::default()
        };
    }

    /// Takes over values that changed, and keeps what is being typed.
    pub(crate) fn follow(&mut self, session: &Session) {
        for (index, setting) in session.settings(self.section) {
            let Control::Value { value, .. } = setting.control else {
                continue;
            };
            let known = self.values.get(&index);
            if known.is_none_or(|(before, _)| *before != value) {
                let edit = TextEdit::new(value.clone());
                self.values.insert(index, (value, edit));
            }
        }
    }

    fn typed(&self, index: usize) -> Option<&TextEdit> {
        Some(&self.values.get(&index)?.1)
    }

    fn is_changed(&self, index: usize) -> bool {
        let field = self.values.get(&index);
        field.is_some_and(|(before, edit)| edit.text.trim() != before)
    }
}

/// The key of the control that shows a setting chosen from a list.
pub(crate) fn list_key(index: usize) -> String {
    format!("menu-{index}")
}

fn change(s: &mut App, index: usize, change: SettingChange) {
    let section = s.settings.section;
    if let Some(session) = s.session() {
        session.change_setting(section, index, change);
    }
}

fn save(s: &mut App, index: usize) {
    if !s.settings.is_changed(index) {
        return;
    }
    let typed = s.settings.typed(index).map(|edit| edit.text.clone());
    change(s, index, SettingChange::Value(typed.unwrap_or_default()));
    // A key is never shown again, and a refused value gives way to the old one.
    s.settings.values.remove(&index);
}

/// With little room (`narrow`), the sections are icons alone.
pub(crate) fn view(s: &App, session: &Session, narrow: bool, k: &Kit) -> El {
    let sections = Session::settings_sections();
    let open = s.settings.section.min(sections.len().saturating_sub(1));
    let names = sections.iter().enumerate().map(|(index, (title, _))| {
        let selected = index == open;
        let ink = if selected {
            k.c.text_base
        } else {
            k.c.text_muted
        };
        let mut line = row()
            .key(format!("section-{index}"))
            .w_full()
            .h(32.0)
            .items_center()
            .gap(10.0)
            .px(10.0)
            .radius(k.radius.md)
            .on_press(move |s: &mut App, _: &mut Tx| s.open_settings(index))
            .label(*title)
            .child(icon(GLYPHS[index.min(GLYPHS.len() - 1)], 15.0).color(ink));
        line = if narrow {
            line.help(*title)
        } else {
            line.child(text(*title).font(k.ty.ui_medium).color(ink))
        };
        line = if selected {
            line.fill(k.c.pressed)
        } else {
            line.hover_fill(k.c.hover)
        };
        line
    });
    let (title, description) = sections.get(open).copied().unwrap_or_default();
    let settings = session.settings(open);
    let rows = settings
        .iter()
        .enumerate()
        .map(|(place, (index, setting))| line(s, place == 0, *index, setting, narrow, k));
    row()
        .key(PAGE)
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .items_stretch()
        .child(
            col()
                .key("settings-sections")
                .w(if narrow { 60.0 } else { SECTIONS_WIDTH })
                .h_full()
                .gap(2.0)
                .padding(12.0)
                .border_sides([0.0, 1.0, 0.0, 0.0], k.c.border_muted)
                .children(names.collect::<Vec<_>>()),
        )
        .child(
            col()
                .key(format!("settings-page-{open}"))
                .grow(1.0)
                .min_w(0.0)
                .h_full()
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(
                    row()
                        .w_full()
                        .justify_center()
                        .px(if narrow { 16.0 } else { 32.0 })
                        .py(28.0)
                        .child(
                            col()
                                .w_full()
                                .max_w(PAGE_WIDTH)
                                .child(
                                    text(title)
                                        .font(TextStyle::new(22.0, 600.0).lh(30.0))
                                        .color(k.c.text_base),
                                )
                                .child(
                                    text(format!("{description}."))
                                        .font(k.ty.ui)
                                        .color(k.c.text_muted)
                                        .wrap()
                                        .pb(18.0),
                                )
                                .child(
                                    card(k)
                                        .child(col().w_full().children(rows.collect::<Vec<_>>())),
                                ),
                        ),
                ),
        )
}

fn line(s: &App, first: bool, index: usize, setting: &Setting, narrow: bool, k: &Kit) -> El {
    let mut label = col().grow(1.0).min_w(0.0).gap(2.0).child(
        text(setting.label.clone())
            .font(k.ty.ui_medium)
            .color(k.c.text_base)
            .truncate(),
    );
    if !setting.description.is_empty() {
        label = label.child(
            text(setting.description.clone())
                .font(k.ty.ui)
                .color(k.c.text_muted)
                .wrap(),
        );
    }
    let mut line = row()
        .key(format!("setting-{index}"))
        .w_full()
        .min_w(0.0)
        .min_h(58.0)
        .items_center()
        .gap(20.0)
        .px(16.0)
        .py(10.0);
    if !first {
        line = line.border_sides([1.0, 0.0, 0.0, 0.0], k.c.border_muted);
    }
    line.child(label)
        .child(el().child(control(s, index, setting, narrow, k)))
}

fn control(s: &App, index: usize, setting: &Setting, narrow: bool, k: &Kit) -> El {
    let width = if narrow { 150.0 } else { FIELD_WIDTH };
    match &setting.control {
        Control::Switch(on) => Switch::new(*on)
            .key(format!("switch-{index}"))
            .label(setting.label.clone())
            .hide_label()
            .on_toggle(move |s: &mut App| change(s, index, SettingChange::Press))
            .build(k),
        Control::Choice { options, selected } => SegmentedControl::new(options, Some(*selected))
            .key(format!("choice-{index}"))
            .width(Some(width))
            .on_pick(move |s: &mut App, picked, _| change(s, index, SettingChange::Pick(picked)))
            .build(k),
        Control::Colors { colors, current } => row()
            .gap(6.0)
            .items_center()
            .children(
                colors
                    .iter()
                    .map(|color| swatch(index, *color, color == current, k))
                    .collect::<Vec<_>>(),
            )
            .child(
                Button::new("Custom…")
                    .variant(ButtonVariant::Ghost)
                    .control_size(ControlSize::Small)
                    .on_press(move |s: &mut App| change(s, index, SettingChange::Press))
                    .build(k)
                    .key("custom-color"),
            ),
        Control::Value { secret, .. } => value(s, index, *secret, setting, width, k),
        Control::Menu(current) => row()
            .key(list_key(index))
            .max_w(width + 60.0)
            .min_w(0.0)
            .h(30.0)
            .items_center()
            .gap(8.0)
            .px(10.0)
            .radius(k.radius.md)
            .fill(k.c.layer_02)
            .hover_fill(k.c.layer_03)
            .focusable(true)
            .preserve_focus_on_press(true)
            .on_press(move |s: &mut App, _: &mut Tx| {
                change(s, index, SettingChange::Press);
                s.settings.listed = Some(index);
            })
            .child(
                text(current.clone())
                    .font(k.ty.ui)
                    .color(k.c.text_base)
                    .truncate()
                    .min_w(0.0)
                    .shrink(),
            )
            .child(icon(&glyphs::CHEVRON_DOWN, 12.0).color(k.c.icon_muted)),
        Control::Action(label) => Button::new(label.clone())
            .variant(ButtonVariant::Neutral)
            .on_press(move |s: &mut App| change(s, index, SettingChange::Press))
            .build(k)
            .key(format!("action-{index}")),
    }
}

fn swatch(index: usize, color: [u8; 3], current: bool, k: &Kit) -> El {
    let [red, green, blue] = color;
    let ring = if current {
        k.c.text_base
    } else {
        k.c.border_muted
    };
    el().key(format!("color-{red}-{green}-{blue}"))
        .size(22.0, 22.0)
        .center()
        .radius(11.0)
        .border(if current { 2.0 } else { 1.0 }, ring)
        .on_press(move |s: &mut App, _: &mut Tx| change(s, index, SettingChange::Color(color)))
        .child(
            el().size(14.0, 14.0)
                .radius(7.0)
                .fill(Color::srgb_u8(red, green, blue)),
        )
}

fn value(s: &App, index: usize, secret: bool, setting: &Setting, width: f32, k: &Kit) -> El {
    let Some(edit) = s.settings.typed(index) else {
        return spacer();
    };
    let mut input = TextInput::new(edit);
    if secret {
        input = input.secure();
    }
    let field = input
        .label(setting.label.clone())
        .placeholder(if secret { "Paste a new key" } else { "Not set" })
        .width(Some(width))
        .on_edit(move |s: &mut App| &mut s.settings.values.entry(index).or_default().1)
        .on_submit(move |s: &mut App, _| save(s, index))
        .on_key_preview(move |s: &mut App, event, _| {
            let cancel = event.key == Key::Escape && s.settings.is_changed(index);
            if cancel {
                s.settings.values.remove(&index);
            }
            cancel
        })
        .build(k)
        .key(format!("value-{index}"));
    let mut line = row().items_center().gap(8.0);
    if s.settings.is_changed(index) {
        line = line.child(
            Button::new("Save")
                .variant(ButtonVariant::Contrast)
                .control_size(ControlSize::Small)
                .on_press(move |s: &mut App| save(s, index))
                .build(k)
                .key("save"),
        );
    }
    line.child(field)
}
