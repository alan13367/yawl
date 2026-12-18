//! Runs the steps of one call and reports what they did.

use std::path::Path;
use std::time::Instant;

use serde_json::Value;

use super::page::{Button, Error, Page};
use super::steps::{Call, NewSize, Size, Step};
use super::{KeptPage, site};
use crate::provider::ImageContent;
use crate::tools::ToolOutcome;

/// Each image stays in the conversation, so one call cannot add many.
const MAX_SCREENSHOTS: usize = 4;
/// Changed files named in the report.
const MAX_CHANGED: usize = 5;

pub(in crate::tools) fn execute(
    browser: Option<&Path>,
    kept: &KeptPage,
    args: &Value,
    work_dir: &Path,
    supports_images: bool,
) -> ToolOutcome {
    let Some(browser) = browser else {
        return ToolOutcome::error("no Chromium browser is available");
    };
    // A mistake in the arguments leaves the open page alone.
    let mut call = match Call::parse(args, work_dir) {
        Ok(call) => call,
        // Models take the page for open and leave out `open` when they retry.
        Err(error) if error.starts_with("nothing ran") && args["open"].is_string() => {
            return ToolOutcome::error(format!("{error}\nThe page was not opened either."));
        }
        Err(error) => return ToolOutcome::error(error),
    };
    let previous = kept.take();
    // Without a page to go on with, opening one as a step starts the browser.
    if previous.is_none()
        && call.open.is_none()
        && let Some(Step::Open(open)) = call.steps.first()
    {
        match site::target(open, work_dir) {
            Ok(target) => call.open = Some(target),
            Err(error) => return ToolOutcome::error(error),
        }
        call.steps.remove(0);
    }
    let mut report = Vec::new();
    let (started, url) = match (call.open, previous) {
        (Some((url, site)), previous) => {
            drop(previous);
            let size = call.size.over(Size::DEFAULT);
            (Page::start(browser, size, site), Some(url))
        }
        (None, Some(page)) => (resume(page, call.size, &mut report), None),
        (None, None) => {
            return ToolOutcome::error("no page is open yet; pass 'open' with a file or URL");
        }
    };
    let mut page = match started {
        Ok(page) => page,
        Err(Error::Step(error) | Error::Fatal(error)) => return ToolOutcome::error(error),
    };
    let mut run = Run {
        page: &mut page,
        work_dir,
        supports_images,
        report,
        images: Vec::new(),
    };
    let result = run.all(url.as_deref(), &call.steps);
    let Run { report, images, .. } = run;
    let mut sections = report;
    let is_error = result.is_err();
    let usable = !matches!(result, Err(Error::Fatal(_)));
    if let Err(Error::Step(error) | Error::Fatal(error)) = result {
        sections.push(error);
    }
    sections.push(page.take_log());
    if usable && page.pause().is_ok() {
        kept.put(page);
        if is_error {
            sections.push("The page is still open and earlier steps took effect. Omit 'open' and send only the remaining steps.".into());
        }
    }
    ToolOutcome {
        // Local addresses read better, and cheaper, as plain paths.
        content: sections
            .join("\n")
            .replace(&format!("{}/", site::ORIGIN), "/"),
        images,
        is_error,
    }
}

fn resume(mut page: Page, size: NewSize, report: &mut Vec<String>) -> Result<Page, Error> {
    page.resume()?;
    let wanted = size.over(page.size());
    if wanted != page.size() {
        page.resize(wanted)?;
    }
    // After an edit, the old page would hide what the edit did.
    let changed = page.changed_files();
    if !changed.is_empty() {
        let mut names = changed[..changed.len().min(MAX_CHANGED)].join(", ");
        if changed.len() > MAX_CHANGED {
            names.push_str(&format!(" and {} more", changed.len() - MAX_CHANGED));
        }
        page.reload()?;
        report.push(format!("Reloaded first, because {names} changed."));
    }
    Ok(page)
}

fn reached(met: Option<String>) -> String {
    met.map_or("ok".into(), |met| format!("ok, on {met}"))
}

struct Run<'a> {
    page: &'a mut Page,
    work_dir: &'a Path,
    supports_images: bool,
    report: Vec<String>,
    images: Vec<ImageContent>,
}

impl Run<'_> {
    /// Loads `url`, if any, and runs every step, stopping at the first that
    /// fails. An error describes the failure and says whether the page is
    /// still usable; what was learned before it stays in the report.
    fn all(&mut self, url: Option<&str>, steps: &[Step]) -> Result<(), Error> {
        if let Some(url) = url {
            self.page.open(url)?;
        }
        for (index, step) in steps.iter().enumerate() {
            let label = format!("{}. {}", index + 1, step.label());
            match self.step(step) {
                Ok(result) => self.report.push(format!("{label}: {result}")),
                Err(Error::Fatal(error)) => {
                    return Err(Error::Fatal(format!("{label}: failed: {error}")));
                }
                Err(Error::Step(error)) => {
                    let mut failure = format!("{label}: failed: {error}");
                    let skipped = steps.len() - index - 1;
                    if skipped > 0 {
                        failure.push_str(&format!("\nSteps skipped: {skipped}"));
                    }
                    // What is there instead explains a missing element.
                    if !matches!(step, Step::Press { .. })
                        && let Ok(location) = self.page.location()
                        && let Ok(outline) = self.page.outline()
                    {
                        failure.push_str(&format!("\nPage {location}:\n{outline}"));
                    }
                    return Err(Error::Step(failure));
                }
            }
        }
        if steps.is_empty() && self.supports_images {
            let shown = self.screenshot("viewport")?;
            self.report.push(format!("Screenshot: {shown}"));
        }
        // Without a look at the page, the model would have to guess what its
        // steps did. One that gets no images guesses at selectors as well.
        let looked = |step: &Step| match step {
            Step::Screenshot(_) => true,
            Step::Eval(_) => self.supports_images,
            _ => false,
        };
        if !steps.iter().any(looked) {
            let outline = self.page.outline()?;
            self.report.push(format!("Page:\n{outline}"));
        }
        let location = self.page.location()?;
        self.report.insert(0, location);
        Ok(())
    }

    fn step(&mut self, step: &Step) -> Result<String, Error> {
        let done = |()| "ok".to_string();
        match step {
            Step::Open(open) => {
                let (url, site) = site::target(open, self.work_dir).map_err(Error::Step)?;
                self.page.go(&url, site).map(done)
            }
            Step::Reload => self.page.reload().map(done),
            Step::Resize(size) => {
                let size = size.over(self.page.size());
                self.page.resize(size)?;
                Ok(format!("{}x{}", size.width, size.height))
            }
            Step::Click(target) => self.click(target, Button::Left, 1),
            Step::Check { target, on } => self.page.check(target, *on).map(done),
            Step::DoubleClick(target) => self.click(target, Button::Left, 2),
            Step::RightClick(target) => self.click(target, Button::Right, 1),
            Step::Hover(target) => self.page.hover(target).map(done),
            Step::Drag { from, to } => {
                let met = self.page.under(from)?;
                self.page.drag(from, to)?;
                Ok(reached(met))
            }
            Step::Scroll(pixels) => self.page.scroll(*pixels).map(done),
            Step::Fill { field, text } => Ok(match self.page.fill(field, text)? {
                None => "ok".into(),
                Some(instead) => format!("the field now has \"{instead}\" instead"),
            }),
            Step::Press { key, hold } => self.page.press(key, *hold).map(done),
            Step::Wait(time) => self.page.wait(Instant::now() + *time).map(done),
            Step::WaitFor(selector) => self.page.wait_for(selector).map(done),
            Step::Eval(script) => self.page.eval(script),
            Step::Screenshot(area) => self.screenshot(area),
        }
    }

    fn click(&mut self, target: &str, button: Button, count: u8) -> Result<String, Error> {
        let met = self.page.under(target)?;
        self.page.click(target, button, count)?;
        Ok(reached(met))
    }

    fn screenshot(&mut self, area: &str) -> Result<String, Error> {
        if !self.supports_images {
            let outline = self.page.outline()?;
            return Ok(format!(
                "as text, because this model does not accept images:\n{outline}"
            ));
        }
        if self.images.len() >= MAX_SCREENSHOTS {
            return Err(Error::Step(format!(
                "a call returns at most {MAX_SCREENSHOTS} screenshots"
            )));
        }
        let (image, size) = self.page.screenshot(area)?;
        self.images.push(image);
        Ok(format!("image {} attached ({size})", self.images.len()))
    }
}
