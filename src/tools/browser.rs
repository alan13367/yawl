//! `browser`: tests local pages and scripts in headless Chromium.
//!
//! A call with `open` starts a fresh browser, so every test starts clean. The
//! page then waits, paused, for calls without `open`, until the turn ends.
//! Children own the arguments, running them, the page, the DevTools
//! connection, serving local files, and finding and installing a browser.

mod connection;
mod find;
mod install;
mod keys;
mod log;
mod page;
mod run;
mod site;
mod steps;

use std::sync::{Arc, Mutex, PoisonError};

use serde_json::json;

use crate::provider::ToolSpec;

use super::{ToolEntry, ToolImpl};

pub(crate) use find::find;
pub(crate) use install::{DOWNLOAD_MB, install};
use page::Page;
pub(super) use run::execute;
pub(crate) use site::file_url_path;

pub(super) const TOOL_NAME: &str = "browser";

/// The page one call leaves for the next. Each conversation has its own and
/// closes it when the turn ends.
#[derive(Clone, Default)]
pub(crate) struct KeptPage(Arc<Mutex<Option<Page>>>);

impl KeptPage {
    pub(crate) fn close(&self) {
        drop(self.take());
    }

    fn take(&self) -> Option<Page> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).take()
    }

    fn put(&self, page: Page) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(page);
    }
}

pub(super) fn entry() -> ToolEntry {
    let text = || json!({"type": "string"});
    ToolEntry::new(
        ToolSpec {
            name: TOOL_NAME.into(),
            description: "Open, use, and see a local page or script in headless Chromium, WebGL and 3D included. Use it to check web work after changing it. Returns each step's result, console output, uncaught errors, and failed requests. Without steps, shows the page as a screenshot and text; steps that only act return its text.".into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "open": {
                        "type": "string",
                        "description": "File or directory such as app/index.html or test.js, which needs no server, or a localhost URL. Starts a fresh browser with empty storage; omit to go on with the page already open."
                    },
                    "steps": {
                        "type": "array",
                        "description": "One action per step, such as [{\"fill\": \"#name\", \"text\": \"Ana\"}, {\"click\": \"text=Add\"}]. Targets are a CSS selector, text=Visible text, or for the mouse an x,y position in the viewport.",
                        "items": {
                            "type": "object",
                            "properties": {
                                "click": text(),
                                "double_click": text(),
                                "right_click": text(),
                                "hover": text(),
                                "drag": {"type": "string", "description": "#card to #bin, or 50,50 to 200,80"},
                                "scroll": {"type": "integer", "description": "Pixels down at the mouse; negative is up"},
                                "fill": {"type": "string", "description": "Selector of a field or select; needs text"},
                                "text": {"type": "string", "description": "What fill types"},
                                "press": {"type": "string", "description": "Enter, a, Control+k, or F5 to reload; add hold to keep it down"},
                                "hold": {"type": "integer", "description": "Milliseconds, in the same step as press"},
                                "wait_for": {"type": "string", "description": "Selector that should appear, or milliseconds"},
                                "eval": {"type": "string", "description": "JavaScript; awaits and returns its value"},
                                "screenshot": {"type": "string", "description": "viewport, full, or a selector; to check looks"}
                            }
                        }
                    },
                    "width": {"type": "integer", "description": "Default 1000; desktop 1280, phone 390"},
                    "height": {"type": "integer", "description": "Default 1000"}
                }
            }),
        },
        ToolImpl::Browser,
    )
}

#[cfg(test)]
mod tests;
