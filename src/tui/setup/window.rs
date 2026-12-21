//! Provider setup for a window.

use crate::config::Config;
use crate::desktop::{Menu, MenuAction, SetupPage};
use crate::error::Error;
use crate::tui::picker::{PickerAction, PickerKey};

use super::{ConnectContext, ConnectFlow, SETUP_STEPS, SetupRun};

/// Provider setup, shown as one menu after the other.
pub struct Setup {
    run: SetupRun,
    finished: bool,
}

impl Setup {
    pub(crate) fn new(config: &Config) -> Self {
        let flow = ConnectFlow::new(config, ConnectContext::Setup, None);
        Self {
            run: SetupRun::new(config, flow),
            finished: false,
        }
    }

    pub fn page(&self) -> SetupPage {
        let page = &self.run.page;
        SetupPage {
            title: page.backdrop.tagline.clone(),
            details: page.backdrop.details.clone(),
            steps: &SETUP_STEPS,
            done: page.backdrop.progress.unwrap_or(0),
            notice: page.notice.clone(),
            busy: page.busy,
        }
    }

    pub fn menu(&self) -> Menu {
        let picker = &self.run.page.picker;
        let mut menu = picker.menu("", |_| false);
        if self.run.config.model.is_none() {
            // Without a model there is nothing to go on to.
            let closes = |action: &PickerAction| matches!(action, PickerAction::CloseConnect);
            let kept = picker.items.iter().filter(|item| !closes(&item.action));
            menu.rows.truncate(kept.count());
            menu.leaves = !picker.parent.as_ref().is_some_and(closes);
        }
        menu
    }

    /// Returns whether the page changed. Call it regularly while
    /// [`SetupPage::busy`].
    pub fn poll(&mut self) -> bool {
        self.run.poll()
    }

    /// Whether setup is over, with or without a saved provider.
    pub fn is_finished(&self) -> bool {
        self.finished
    }

    pub fn act(&mut self, action: MenuAction) {
        let picker = &mut self.run.page.picker;
        let Some(key) = picker.key_for(action) else {
            return;
        };
        let chosen = match picker.handle_key(key) {
            PickerKey::Handled | PickerKey::Cancel(None) => return,
            PickerKey::Cancel(Some(action)) | PickerKey::Choose(action) => action,
        };
        match self.run.choose(chosen) {
            Ok(done) => self.finished = done.is_some(),
            Err(error) => self.notice(&error),
        }
    }

    fn notice(&mut self, error: &Error) {
        self.run.page.notice = Some(error.to_string());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_step_offers_no_way_out_that_leads_back_to_it() {
        let root = crate::test_support::unique_temp_dir("setup-window");
        let (home, project) = (root.join("home/.yawl"), root.join("project/.yawl"));
        let mut config = Config::load_from(home, project).expect("config");
        let mut setup = Setup::new(&config);
        let menu = setup.menu();
        assert!(!menu.leaves);
        assert!(menu.rows.iter().all(|row| row.label != "Skip for now"));
        setup.act(MenuAction::Choose(1));
        assert!(setup.menu().leaves, "the next step leads back");

        config.model = Some("local:model".into());
        let menu = Setup::new(&config).menu();
        assert!(menu.leaves);
        assert_eq!(menu.rows.last().expect("a row").label, "Keep current setup");
        let _ = std::fs::remove_dir_all(root);
    }
}
