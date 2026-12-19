//! Pickers as plain menus for a window, which draws them itself.

use crate::desktop::{Field, Menu, MenuAction, MenuRow};
use crate::text::{Tabs, sanitize_line};
use crate::tui::events::Key;

use super::{Picker, PickerAction, PickerEdit, PickerItem};

impl Picker {
    /// `draft` is the composer's text, which holds a queued message while it
    /// is edited.
    pub(in crate::tui) fn menu(&self, draft: &str) -> Menu {
        let field = self.editing.as_ref().map(|edit| match edit {
            PickerEdit::Field(field) => field.to_plain(),
            PickerEdit::Queued(index) => Field {
                label: format!("Waiting message {}", index + 1),
                message: String::new(),
                invalid: false,
                placeholder: String::new(),
                value: draft.to_string(),
                secret: false,
                multiline: true,
            },
        });
        Menu {
            title: plain(&self.title),
            rows: self.items.iter().map(row).collect(),
            selected: self.selected,
            filter: self.filter.as_ref().map(|filter| filter.query.clone()),
            field,
            about_conversation: super::picker_is_plan_handoff(self),
            multiple: self
                .items
                .iter()
                .any(|item| matches!(item.action, PickerAction::ConnectToggleReasoning(_))),
        }
    }

    /// Applies what happened to the menu. Returns the key that does the rest.
    pub(in crate::tui) fn key_for(&mut self, action: MenuAction) -> Option<Key> {
        let (index, key) = match action {
            MenuAction::Filter(query) => {
                self.set_filter(&query);
                return None;
            }
            MenuAction::Field(value) => {
                if let Some(PickerEdit::Field(field)) = &mut self.editing
                    && field.value() != value
                {
                    field.set_value(&value);
                }
                return None;
            }
            MenuAction::Submit => return Some(Key::Enter),
            MenuAction::Cancel => {
                self.set_filter("");
                return Some(Key::Escape);
            }
            MenuAction::Select(index) => {
                self.selected = index.min(self.items.len().saturating_sub(1));
                return None;
            }
            MenuAction::Choose(index) => (index, Key::Enter),
            MenuAction::Edit(index) => (index, Key::Char('e')),
            MenuAction::MoveUp(index) => (index, Key::Char('K')),
            MenuAction::MoveDown(index) => (index, Key::Char('J')),
            MenuAction::Remove(index) => (index, Key::Delete),
        };
        let item = self.items.get(index)?;
        let toggles = matches!(item.action, PickerAction::ConnectToggleReasoning(_));
        self.selected = index;
        if key != Key::Enter {
            // A search would take the key as text.
            self.filter = None;
        }
        Some(if toggles { Key::Char(' ') } else { key })
    }
}

fn row(item: &PickerItem) -> MenuRow {
    let queued = matches!(item.action, PickerAction::SendQueued(_));
    let status_item = matches!(item.action, PickerAction::OpenStatusBarItem { .. });
    let swatch = match item.action {
        PickerAction::SetAccentColor(color) | PickerAction::SetSelectionColor(Some(color)) => {
            Some([color.red, color.green, color.blue])
        }
        _ => None,
    };
    MenuRow {
        label: plain(&item.label),
        description: without_key_hint(&plain(&item.description)),
        swatch,
        can_edit: queued,
        can_move: queued || status_item,
        can_remove: queued
            || status_item
            || matches!(
                item.action,
                PickerAction::ResumeSession(_)
                    | PickerAction::SwitchModel(_)
                    | PickerAction::SaveModel(_)
            ),
    }
}

fn plain(text: &str) -> String {
    sanitize_line(text, Tabs::Space)
}

/// Rows are pressed here, so what Enter does needs no mention.
fn without_key_hint(description: &str) -> String {
    let end = description
        .find(" · Enter to ")
        .unwrap_or(description.len());
    description[..end].to_string()
}
