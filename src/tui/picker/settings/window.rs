//! Settings as a page of controls for a window. Each control stands for a row
//! of the settings picker and changes what that row would.

use super::color_picker;
use crate::config::{Config, Theme, UiColor};
use crate::desktop::{Control, Setting, SettingChange};
use crate::text::{Tabs, sanitize_line};
use crate::tui::picker::{Picker, PickerAction, PickerItem, SettingsCategory};

const THEMES: [Theme; 3] = [Theme::Auto, Theme::Dark, Theme::Light];

/// The sections, each with what is in it.
pub(in crate::tui) fn sections() -> Vec<(&'static str, &'static str)> {
    let all = SettingsCategory::ALL.iter();
    all.map(|section| match section {
        // The rest of that section only concerns the terminal app.
        SettingsCategory::Interface => (section.title(), "Colors, thinking, and the bell"),
        _ => (section.title(), section.description()),
    })
    .collect()
}

pub(in crate::tui) fn section(index: usize) -> SettingsCategory {
    let last = SettingsCategory::ALL.len() - 1;
    SettingsCategory::ALL[index.min(last)]
}

/// The picker's rows that mean something in a window, with their controls.
pub(in crate::tui) fn settings(picker: &Picker, config: &Config) -> Vec<(usize, Setting)> {
    let rows = picker.items.iter().enumerate();
    rows.filter_map(|(index, item)| Some((index, setting(item, config)?)))
        .collect()
}

fn setting(item: &PickerItem, config: &Config) -> Option<Setting> {
    let value = sanitize_line(&item.description, Tabs::Space);
    let value = value.split(" · Enter to ").next().unwrap_or_default();
    let mut label = item.label.trim_end_matches('…').to_string();
    let mut description = explain(&label).to_string();
    let control = match &item.action {
        // These only change how the terminal app looks.
        PickerAction::SetScrollBar(_)
        | PickerAction::SetScrollBarAutoHide(_)
        | PickerAction::OpenSelectionColor => return None,
        // Each of these holds the state the row would switch to.
        PickerAction::SetHideReasoning(hide) => Control::Switch(*hide),
        PickerAction::SetBell(next)
        | PickerAction::SetAutoCompact(next)
        | PickerAction::SetWebBrowsing(next)
        | PickerAction::SetWebSearchFallback(next)
        | PickerAction::SetBrowser(next)
        | PickerAction::SetSubagents(next) => Control::Switch(!next),
        PickerAction::SetTheme(_) => Control::Choice {
            options: vec!["System".into(), "Dark".into(), "Light".into()],
            selected: THEMES
                .iter()
                .position(|theme| *theme == config.theme)
                .unwrap_or(0),
        },
        PickerAction::OpenAccentColor => {
            let current = config.accent_color;
            let offered = color_picker(current).items.into_iter();
            Control::Colors {
                colors: offered
                    .filter_map(|item| match item.action {
                        PickerAction::SetAccentColor(color) => Some(rgb(color)),
                        _ => None,
                    })
                    .collect(),
                current: rgb(current),
            }
        }
        PickerAction::EditSetting { key, .. } if key == "skills add" => {
            Control::Action("Add…".into())
        }
        PickerAction::EditSetting { initial, .. } => Control::Value {
            value: sanitize_line(initial, Tabs::Space),
            secret: false,
        },
        PickerAction::EditSecretSetting { .. } => {
            description = value.to_string();
            Control::Value {
                value: String::new(),
                secret: true,
            }
        }
        PickerAction::ApplySetting { .. } => {
            if let Some(folder) = label.strip_prefix("Remove ") {
                label = sanitize_line(folder, Tabs::Space);
            }
            Control::Action("Remove".into())
        }
        PickerAction::OpenConnect { .. } => {
            description = value.to_string();
            let configured = value.starts_with("Configured");
            Control::Action(
                if configured {
                    "Update…"
                } else {
                    "Connect…"
                }
                .into(),
            )
        }
        PickerAction::Reload => Control::Action("Reload".into()),
        PickerAction::ShowSettings => Control::Action("Show".into()),
        _ => Control::Menu(value.to_string()),
    };
    Some(Setting {
        label,
        description,
        control,
    })
}

/// Makes the selected row do what `change` asks for when it is pressed.
/// Returns the text to type into the field the row opens, if it opens one.
pub(in crate::tui) fn prepare(
    picker: &mut Picker,
    index: usize,
    change: SettingChange,
) -> Option<String> {
    picker.selected = index.min(picker.items.len().saturating_sub(1));
    let item = picker.items.get_mut(picker.selected)?;
    match change {
        SettingChange::Press => None,
        SettingChange::Pick(index) => {
            if let Some(theme) = THEMES.get(index) {
                item.action = PickerAction::SetTheme(*theme);
            }
            None
        }
        SettingChange::Color([red, green, blue]) => {
            item.action = PickerAction::SetAccentColor(UiColor::new(red, green, blue));
            None
        }
        SettingChange::Value(value) => Some(value),
    }
}

/// Whether this is the list of sections or the rows of one, which a window
/// shows as a page instead.
pub(in crate::tui) fn is_page(picker: &Picker) -> bool {
    let sections = matches!(
        picker.items.first().map(|item| &item.action),
        Some(PickerAction::OpenSettingsCategory { .. })
    );
    let rows = matches!(picker.parent, Some(PickerAction::OpenSettingsRoot { .. }));
    (sections || rows) && picker.editing.is_none()
}

fn rgb(color: UiColor) -> [u8; 3] {
    [color.red, color.green, color.blue]
}

/// The terminal has no room for these.
fn explain(label: &str) -> &'static str {
    match label {
        "Default model" => "New sessions start with it.",
        "Max output tokens" => "The longest answer the model may give in one step.",
        "Reasoning effort" => "How long the model thinks before it acts.",
        "Reasoning display" => "Show what the model thinks in the conversation.",
        "Accent color" => "Links, focus, and highlights.",
        "Theme" => "System follows the appearance of your computer.",
        "Status bar" => "What the terminal app and the context tooltip show.",
        "Bell" => "Play a sound when a turn ends or asks you something.",
        "Automatic compaction" => "Summarize older messages before the context is full.",
        "Compaction threshold" => "How full the context gets before that happens.",
        "Current model context window" => "Set it when the provider does not report it.",
        "Web browsing" => "Let the model search the web and read pages.",
        "Search provider" => "Where web searches go first.",
        "Search fallback" => "Try the other configured providers when one fails.",
        "Maximum fetched characters" => "Longer pages are saved to a file instead.",
        "SearXNG URL" => "Your own search server.",
        "Headless browser" => "Let the model test local pages.",
        "Parallel subagents" => "Let the model hand work to helpers.",
        "Maximum active subagents" => "More wait until one finishes.",
        "Default subagent model" => "Used unless a preset names another one.",
        "Subagent request budget" => "Model requests each subagent may make.",
        "Subagent timeout" => "In seconds. 0 means no limit.",
        "Add or update provider" => "Guided sign-in and model discovery.",
        "Add directory" => "Another folder to search for skills.",
        "Reload configuration" => "Read the global and project files again.",
        "Configuration details" => "Paths, providers, and command forms, in the conversation.",
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use super::super::theme_description;
    use super::*;

    #[test]
    fn every_row_of_a_section_has_a_fitting_control() {
        let config = Config::test_default();
        let theme = PickerItem {
            label: "Theme".into(),
            description: format!("{} · Enter to change", theme_description(config.theme)),
            action: PickerAction::SetTheme(Theme::Dark),
        };
        let shown = setting(&theme, &config);
        assert!(matches!(
            shown.map(|setting| setting.control),
            Some(Control::Choice { .. })
        ));
        let bell = PickerItem {
            label: "Bell".into(),
            description: "On · Enter to toggle".into(),
            action: PickerAction::SetBell(false),
        };
        let shown = setting(&bell, &config);
        assert_eq!(
            shown.map(|setting| setting.control),
            Some(Control::Switch(true))
        );
    }
}
