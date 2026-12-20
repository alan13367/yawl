//! Provider setup for a window.

use crate::config::Config;
use crate::desktop::{Menu, MenuAction, SetupPage};
use crate::error::Error;
use crate::tui::picker::PickerKey;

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
        self.run.page.picker.menu("", |_| false)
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
