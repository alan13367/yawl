//! The one page of a run: loading, waiting, input, scripts, and screenshots.

use std::collections::HashSet;
use std::path::Path;
use std::time::{Duration, Instant};

use base64::Engine as _;
use serde_json::{Value, json};

use super::connection::Connection;
use super::keys;
use super::log::{Log, exception_text, format_argument, shorten};
use super::site::{ORIGIN, Site, elsewhere};
use super::steps::Size;
use crate::provider::ImageContent;

const HELPERS: &str = include_str!("helpers.js");
/// Resolves once fonts are ready and two frames were drawn, so the page shows
/// the effect of what ran before. The timer covers pages that draw no frames.
const NEXT_FRAMES: &str = "Promise.race([
  document.fonts.ready.then(() => new Promise((done) =>
    requestAnimationFrame(() => requestAnimationFrame(() => done())))),
  new Promise((done) => setTimeout(done, 500))]).then(() => 0)";

/// The whole run, so a stuck page cannot hold the turn.
const RUN_LIMIT: Duration = Duration::from_secs(90);
/// Development servers may compile on the first request.
const LOAD_LIMIT: Duration = Duration::from_secs(30);
/// How long a step waits for its element.
const ELEMENT_LIMIT: Duration = Duration::from_secs(5);
/// How long to wait for requests in flight before looking at the page.
const SETTLE_LIMIT: Duration = Duration::from_secs(3);
/// One exchange with the browser, or one `eval`.
const REPLY_LIMIT: Duration = Duration::from_secs(15);
/// The longest a script of the model's may run or wait.
const SCRIPT_LIMIT: Duration = Duration::from_secs(30);
const RETRY_DELAY: Duration = Duration::from_millis(50);
/// The browser scrolls the picture first and tells the page frames later.
const SCROLL_DELAY: Duration = Duration::from_millis(100);
const KEY_REPEAT_DELAY: Duration = Duration::from_millis(500);
const KEY_REPEAT: Duration = Duration::from_millis(33);
/// Each move takes about one frame.
const DRAG_MOVES: u8 = 10;

/// Vision models shrink tall images until text is unreadable.
const MAX_SCREENSHOT_HEIGHT: f64 = 2400.0;
/// PNG is sharp, small for flat interfaces, and the one format every terminal
/// previews. Past this many base64 characters, JPEG is several times smaller.
const MAX_PNG_CHARS: usize = 350_000;
const MAX_VALUE_CHARS: usize = 8_000;
const MAX_ERROR_CHARS: usize = 2_000;
const MAX_OUTLINE_CHARS: usize = 3_000;

#[derive(Debug)]
pub(super) enum Error {
    /// The step failed; the page is still usable.
    Step(String),
    /// The run cannot go on.
    Fatal(String),
}

impl From<String> for Error {
    fn from(message: String) -> Self {
        Self::Fatal(message)
    }
}

type Result<T> = std::result::Result<T, Error>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Button {
    None,
    Left,
    Right,
}

pub(super) struct Page {
    connection: Connection,
    session: Option<String>,
    /// The id of the page's main frame.
    frame: Value,
    size: Size,
    /// Where the mouse is, in viewport pixels.
    pointer: (f64, f64),
    site: Option<Site>,
    /// Requests the page is waiting for.
    in_flight: HashSet<String>,
    /// Whether the browser left the blank page it starts with.
    navigated: bool,
    loaded: bool,
    log: Log,
}

impl Page {
    /// Starts `browser` and attaches to its first tab.
    pub(super) fn start(browser: &Path, size: Size, site: Option<Site>) -> Result<Self> {
        let connection = Connection::start(browser, Instant::now() + RUN_LIMIT)?;
        let mut page = Self {
            connection,
            session: None,
            frame: Value::Null,
            size,
            pointer: (size.width as f64 / 2.0, size.height as f64 / 2.0),
            site,
            in_flight: HashSet::new(),
            navigated: false,
            loaded: false,
            log: Log::default(),
        };
        let targets = page.call("Target.getTargets", json!({}))?;
        let first = targets["targetInfos"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|target| target["type"] == "page")
            .map(|target| target["targetId"].clone());
        let target = match first {
            Some(target) => target,
            None => {
                page.call("Target.createTarget", json!({"url": "about:blank"}))?["targetId"].take()
            }
        };
        // For the whole browser, so workers and their imports are served too.
        page.connection.send(
            None,
            "Fetch.enable",
            json!({"patterns": [{"urlPattern": format!("{ORIGIN}/*")}]}),
        )?;
        let attached = page.call(
            "Target.attachToTarget",
            json!({"targetId": target, "flatten": true}),
        )?;
        page.session = attached["sessionId"].as_str().map(str::to_string);
        page.frame = target;
        // The browser runs these in order, so only the last needs a reply.
        for (method, params) in [
            ("Page.enable", json!({})),
            ("Runtime.enable", json!({})),
            ("Log.enable", json!({})),
            // Response bodies are never read back, so none are kept.
            (
                "Network.enable",
                json!({"maxTotalBufferSize": 0, "maxResourceBufferSize": 0}),
            ),
            // Workers and cross-origin frames report their own errors.
            (
                "Target.setAutoAttach",
                json!({"autoAttach": true, "waitForDebuggerOnStart": false, "flatten": true}),
            ),
        ] {
            page.send(method, params)?;
        }
        page.resize(size)?;
        Ok(page)
    }

    pub(super) fn size(&self) -> Size {
        self.size
    }

    pub(super) fn resize(&mut self, size: Size) -> Result<()> {
        self.size = size;
        let (x, y) = self.pointer;
        self.pointer = (
            x.min(size.width as f64 - 1.0),
            y.min(size.height as f64 - 1.0),
        );
        self.call(
            "Emulation.setDeviceMetricsOverride",
            json!({"width": size.width, "height": size.height, "deviceScaleFactor": 1, "mobile": false}),
        )?;
        Ok(())
    }

    /// Stops the page's scripts between two calls, so the next one finds what
    /// the last one left. Unlike freezing the page, a debugger pause is
    /// invisible to it.
    pub(super) fn pause(&mut self) -> Result<()> {
        // The pause overtakes commands still waiting, so this one must be done.
        self.call("Debugger.enable", json!({}))?;
        self.call("Debugger.pause", json!({})).map(drop)
    }

    /// Undoes `pause` and starts a new run limit.
    pub(super) fn resume(&mut self) -> Result<()> {
        self.connection.set_deadline(Instant::now() + RUN_LIMIT);
        self.call("Debugger.disable", json!({})).map(drop)
    }

    /// Loads `url` and waits for its scripts, styles, and images.
    pub(super) fn open(&mut self, url: &str) -> Result<()> {
        if url.to_ascii_lowercase().starts_with("https:") {
            // Local development certificates are rarely trusted.
            self.send(
                "Security.setIgnoreCertificateErrors",
                json!({"ignore": true}),
            )?;
        }
        self.loaded = false;
        let until = Instant::now() + LOAD_LIMIT;
        let opened = self.call_until("Page.navigate", json!({"url": url}), until)?;
        if let Some(error) = opened["errorText"].as_str().filter(|text| !text.is_empty()) {
            let hint = if error.contains("CONNECTION_REFUSED") {
                "; nothing is listening there, so start the server with shell and background: true"
            } else {
                ""
            };
            return Err(Error::Fatal(format!("could not open {url}: {error}{hint}")));
        }
        self.wait_for_load(until)
    }

    /// Goes to another page in the same browser, which keeps its storage.
    pub(super) fn go(&mut self, url: &str, site: Option<Site>) -> Result<()> {
        // The browser would keep a page whose address differs only after `#`.
        self.open("about:blank")?;
        self.site = site;
        self.open(url)
    }

    pub(super) fn reload(&mut self) -> Result<()> {
        self.loaded = false;
        if let Some(site) = &mut self.site {
            site.forget();
        }
        self.call("Page.reload", json!({"ignoreCache": true}))?;
        self.wait_for_load(Instant::now() + LOAD_LIMIT)
    }

    /// What the page logged since the last time.
    pub(super) fn take_log(&mut self) -> String {
        self.read_log();
        std::mem::take(&mut self.log).render()
    }

    fn read_log(&mut self) {
        let (entries, dropped) = self.connection.take_log();
        for entry in entries {
            self.log.add(&entry);
        }
        self.log.omit(dropped);
    }

    /// Adds a line of Yawl's own after what the page logged so far.
    fn note(&mut self, is_error: bool, line: &str) {
        self.read_log();
        self.log.push(is_error, line);
    }

    /// The local files of this page that changed since it loaded them.
    pub(super) fn changed_files(&self) -> Vec<&str> {
        self.site.as_ref().map(Site::changed).unwrap_or_default()
    }

    fn wait_for_load(&mut self, until: Instant) -> Result<()> {
        while !self.loaded && Instant::now() < until {
            self.pump(until)?;
        }
        if !self.loaded {
            self.note(true, "The page did not finish loading within 30 s.");
        }
        Ok(())
    }

    /// Clicks `count` times with `button`.
    pub(super) fn click(&mut self, target: &str, button: Button, count: u8) -> Result<()> {
        self.hover(target)?;
        for click in 1..=count {
            self.mouse("mousePressed", button, click)?;
            self.mouse("mouseReleased", button, click)?;
        }
        Ok(())
    }

    /// What the mouse meets at `target`, when that is a position: one read off a
    /// screenshot may be wrong, and the model would not notice.
    pub(super) fn under(&mut self, target: &str) -> Result<Option<String>> {
        let Some((x, y)) = position(target) else {
            return Ok(None);
        };
        match self.helper("under", &[x.into(), y.into()]) {
            Ok(found) => Ok(found.as_str().map(str::to_string)),
            // The page is moving on.
            Err(Error::Step(_)) => Ok(None),
            Err(fatal) => Err(fatal),
        }
    }

    /// Clicks a checkbox unless it already is as wanted.
    pub(super) fn check(&mut self, target: &str, on: bool) -> Result<()> {
        if self.wait_for_helper("checked", &[target])?["on"] == on {
            return Ok(());
        }
        let toggle = self.find(&format!("toggled({})", json!(target)))?;
        self.click(target, Button::Left, 1)?;
        self.settle()?;
        if self.ask(&toggle, &format!("stays(this, {})", !on))? == true {
            let state = if on { "off" } else { "on" };
            return Err(Error::Step(format!("clicked, but it is still {state}")));
        }
        Ok(())
    }

    /// Moves the pointer to the middle of an element or to a position.
    pub(super) fn hover(&mut self, target: &str) -> Result<()> {
        self.pointer = self.locate("point", target)?;
        self.mouse("mouseMoved", Button::None, 0)
    }

    /// Drags with the left button. The pointer moves in small steps, since
    /// pages ignore a drag that jumps.
    pub(super) fn drag(&mut self, from: &str, to: &str) -> Result<()> {
        self.hover(from)?;
        let (from_x, from_y) = self.pointer;
        let (to_x, to_y) = self.locate("drop", to)?;
        self.mouse("mousePressed", Button::Left, 1)?;
        for step in 1..=DRAG_MOVES {
            let part = f64::from(step) / f64::from(DRAG_MOVES);
            self.pointer = (
                from_x + (to_x - from_x) * part,
                from_y + (to_y - from_y) * part,
            );
            self.mouse("mouseMoved", Button::Left, 0)?;
        }
        self.mouse("mouseReleased", Button::Left, 1)
    }

    /// Turns the wheel where the pointer is; positive scrolls down.
    pub(super) fn scroll(&mut self, pixels: i64) -> Result<()> {
        let (x, y) = self.pointer;
        self.call(
            "Input.dispatchMouseEvent",
            json!({"type": "mouseWheel", "x": x, "y": y, "deltaX": 0, "deltaY": pixels}),
        )?;
        self.wait(Instant::now() + SCROLL_DELAY)
    }

    /// A `120,340` position as it is, or where `helper` finds a selector.
    fn locate(&mut self, helper: &str, target: &str) -> Result<(f64, f64)> {
        let Some((x, y)) = position(target) else {
            let point = self.wait_for_helper(helper, &[target])?;
            return Ok((number(&point["x"]), number(&point["y"])));
        };
        let Size { width, height } = self.size;
        if x >= width as f64 || y >= height as f64 {
            return Err(Error::Step(format!(
                "outside the {width}x{height} viewport; scroll first"
            )));
        }
        Ok((x, y))
    }

    /// Sends a mouse event at the pointer.
    fn mouse(&mut self, kind: &str, button: Button, clicks: u8) -> Result<()> {
        let (x, y) = self.pointer;
        let (button, mask) = match button {
            Button::None => ("none", 0),
            Button::Left => ("left", 1),
            Button::Right => ("right", 2),
        };
        let held = if kind == "mouseReleased" { 0 } else { mask };
        self.call(
            "Input.dispatchMouseEvent",
            json!({
                "type": kind,
                "x": x,
                "y": y,
                "button": button,
                "buttons": held,
                "clickCount": clicks,
            }),
        )?;
        Ok(())
    }

    /// Fills in a field. Returns what it holds afterwards if that is not `text`.
    pub(super) fn fill(&mut self, selector: &str, text: &str) -> Result<Option<String>> {
        let filled = self.wait_for_helper("fill", &[selector, text])?;
        let instead = if filled["done"] == true {
            filled["instead"].clone()
        } else {
            let field = self.find("focused()")?;
            if text.is_empty() {
                self.inspect("document.execCommand('delete')")?;
            } else {
                self.call("Input.insertText", json!({"text": text}))?;
            }
            self.ask(&field, &format!("instead(this, {})", json!(text)))?
        };
        Ok(instead.as_str().map(str::to_string))
    }

    /// Presses a key, holds it, and releases it.
    pub(super) fn press(&mut self, key: &str, hold: Duration) -> Result<()> {
        let [mut down, up] = keys::events(key).map_err(Error::Step)?;
        let release = Instant::now() + hold;
        self.call("Input.dispatchKeyEvent", down.clone())?;
        // Keyboards repeat a held key, which some pages rely on.
        down["autoRepeat"] = true.into();
        let mut repeat = Instant::now() + KEY_REPEAT_DELAY;
        while Instant::now() < release {
            self.wait(repeat.min(release))?;
            if Instant::now() < release {
                self.call("Input.dispatchKeyEvent", down.clone())?;
                repeat = Instant::now() + KEY_REPEAT;
            }
        }
        self.call("Input.dispatchKeyEvent", up)?;
        Ok(())
    }

    pub(super) fn wait_for(&mut self, selector: &str) -> Result<()> {
        self.wait_for_helper("seen", &[selector]).map(drop)
    }

    /// Runs a script in the page and returns its value as text.
    pub(super) fn eval(&mut self, script: &str) -> Result<String> {
        self.settle()?;
        // An error without a stack means that the script did not compile, so
        // nothing of it ran yet.
        let refused = |error: &str, why: &str| {
            error.starts_with("Uncaught SyntaxError: ")
                && error.contains(why)
                && !error.contains("\n    at ")
        };
        let value = match self.finish(script) {
            // Many models write the body of a function.
            Err(Error::Step(error)) if refused(&error, "Illegal return statement") => {
                self.finish(&format!("(async () => {{{script}\n}})()"))?
            }
            // The page has a variable of that name. A block has its own.
            Err(Error::Step(error)) if refused(&error, "has already been declared") => {
                self.finish(&format!("{{{script}\n}}"))?
            }
            result => result?,
        };
        if value["objectId"].is_string() {
            let shown = self.object_call(&value, &format!("show(this, {MAX_VALUE_CHARS})"))?;
            return Ok(format_argument(&shown));
        }
        let text = format_argument(&value);
        Ok(shorten(&text, MAX_VALUE_CHARS).map_or(text, |text| text + " [truncated]"))
    }

    /// The visible text and controls of the page.
    pub(super) fn outline(&mut self) -> Result<String> {
        self.settle()?;
        let outline = self.helper("outline", &[MAX_OUTLINE_CHARS.into()])?;
        Ok(outline.as_str().unwrap_or_default().to_string())
    }

    /// The page's address and title, once the last step has taken effect.
    pub(super) fn location(&mut self) -> Result<String> {
        self.settle()?;
        let location = self.helper("place", &[])?;
        Ok(location.as_str().unwrap_or_default().to_string())
    }

    /// Captures `area`: `viewport`, `full`, or the element a selector names.
    /// Returns the image and its size in words.
    pub(super) fn screenshot(&mut self, area: &str) -> Result<(ImageContent, String)> {
        let mut missing = String::new();
        let element = match area {
            "viewport" | "full" => None,
            selector => {
                // The last step may have brought the element.
                self.settle()?;
                match self.wait_for_helper("box", &[selector]) {
                    Ok(found) if found["label"] == true => {
                        missing = " viewport, no such element".into();
                        None
                    }
                    // Seeing the page helps after a wrong selector too.
                    Err(Error::Step(reason)) => {
                        missing = format!(" viewport, because {selector} is {reason}");
                        None
                    }
                    element => Some(element?),
                }
            }
        };
        self.settle()?;
        let mut metrics = self.call("Page.getLayoutMetrics", json!({}))?;
        let clip = match element {
            None if area != "full" => None,
            None => Some(metrics["cssContentSize"].take()),
            element => element,
        };
        let mut params = json!({"format": "png"});
        let mut described = format!("{}x{}", self.size.width, self.size.height);
        if let Some(clip) = clip {
            let width = number(&clip["width"]).ceil().max(1.0);
            let whole = number(&clip["height"]).ceil().max(1.0);
            let height = whole.min(MAX_SCREENSHOT_HEIGHT);
            described = format!("{width}x{height}");
            if height < whole {
                described.push_str(&format!(", cut off from {whole} px tall"));
            }
            // This resizes the page for a moment, which makes many a canvas
            // start over, so it must be needed.
            let view = &metrics["cssVisualViewport"];
            let outside = |start: &str, size: &str, view_start: &str, view_size: &str| {
                let (from, view_from) = (number(&clip[start]), number(&view[view_start]));
                from < view_from
                    || from + number(&clip[size]) > view_from + number(&view[view_size])
            };
            params["captureBeyondViewport"] = (outside("x", "width", "pageX", "clientWidth")
                || outside("y", "height", "pageY", "clientHeight"))
            .into();
            params["clip"] = json!({
                "x": number(&clip["x"]),
                "y": number(&clip["y"]),
                "width": width,
                "height": height,
                "scale": 1,
            });
        }
        let mut media_type = "image/png";
        let mut image = self.call("Page.captureScreenshot", params.clone())?;
        if image["data"]
            .as_str()
            .is_none_or(|data| data.len() > MAX_PNG_CHARS)
        {
            media_type = "image/jpeg";
            params["format"] = "jpeg".into();
            params["quality"] = 80.into();
            image = self.call("Page.captureScreenshot", params)?;
        }
        // The browser already sends base64, which is what providers take.
        let Value::String(data) = image["data"].take() else {
            return Err(Error::Step("the browser returned no image".into()));
        };
        if data.len() / 4 * 3 > crate::image::MAX_IMAGE_BYTES {
            return Err(Error::Step("the image is too large; capture less".into()));
        }
        let content = ImageContent {
            media_type: media_type.into(),
            data,
        };
        Ok((content, described + &missing))
    }

    /// Waits until the page has drawn and nothing is loading, so later steps
    /// see what earlier ones caused.
    fn settle(&mut self) -> Result<()> {
        let until = Instant::now() + SETTLE_LIMIT;
        loop {
            match self.inspect(NEXT_FRAMES) {
                // The page moved on; wait for the next one.
                Ok(_) | Err(Error::Step(_)) => {}
                Err(fatal) => return Err(fatal),
            }
            if self.loaded && self.in_flight.is_empty() {
                return Ok(());
            }
            while !(self.loaded && self.in_flight.is_empty()) {
                if Instant::now() >= until {
                    // Long-lived requests never finish; wait for them once.
                    self.in_flight.clear();
                    self.loaded = true;
                    return Ok(());
                }
                self.pump(until)?;
            }
        }
    }

    /// Calls a page helper until it stops reporting `miss`.
    fn wait_for_helper(&mut self, name: &str, arguments: &[&str]) -> Result<Value> {
        let until = Instant::now() + ELEMENT_LIMIT;
        let arguments = arguments.iter().map(|text| json!(text)).collect::<Vec<_>>();
        loop {
            let miss = match self.helper(name, &arguments) {
                Ok(result) => {
                    if let Some(reason) = result["fail"].as_str() {
                        return Err(Error::Step(reason.into()));
                    }
                    match result["miss"].as_str() {
                        Some(reason) => reason.to_string(),
                        None => return Ok(result),
                    }
                }
                // A navigation discards the page the helper ran in.
                Err(Error::Step(reason)) => reason,
                Err(fatal) => return Err(fatal),
            };
            if Instant::now() >= until {
                return Err(Error::Step(format!("{miss} after 5 s")));
            }
            self.wait(Instant::now() + RETRY_DELAY)?;
        }
    }

    fn helper(&mut self, name: &str, arguments: &[Value]) -> Result<Value> {
        let arguments = arguments
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join(",");
        self.inspect(&format!("({HELPERS}).{name}({arguments})"))
    }

    /// The value of a script of Yawl's own.
    fn inspect(&mut self, script: &str) -> Result<Value> {
        Ok(self.evaluate_apart(script, true)?["value"].take())
    }

    /// The element a page helper returns, to ask about later: after a step, its
    /// selector may find another one.
    fn find(&mut self, helper: &str) -> Result<Value> {
        self.evaluate_apart(&format!("({HELPERS}).{helper}"), false)
    }

    /// What a page helper says about `this`, an element from `find`, or null
    /// when the page it was on is gone.
    fn ask(&mut self, element: &Value, helper: &str) -> Result<Value> {
        match self.object_call(element, helper) {
            Ok(mut result) => Ok(result["value"].take()),
            Err(Error::Step(_)) => Ok(Value::Null),
            Err(fatal) => Err(fatal),
        }
    }

    /// Calls a page helper where `object`, its `this`, comes from.
    fn object_call(&mut self, object: &Value, helper: &str) -> Result<Value> {
        script_result(self.call(
            "Runtime.callFunctionOn",
            json!({
                "objectId": object["objectId"],
                "functionDeclaration": format!("function () {{ 'use strict'; return ({HELPERS}).{helper} }}"),
                "returnByValue": true,
            }),
        )?)
    }

    /// Evaluates a script of Yawl's own in a world that shares the document
    /// with the page but none of its variables. A page with a class `Node` or
    /// a replaced `setTimeout` would break it otherwise.
    fn evaluate_apart(&mut self, script: &str, by_value: bool) -> Result<Value> {
        // Each document has its own; asking again returns the same one.
        let world = self.call(
            "Page.createIsolatedWorld",
            json!({"frameId": self.frame, "worldName": "yawl"}),
        )?;
        script_result(self.call(
            "Runtime.evaluate",
            json!({
                "expression": script,
                "contextId": world["executionContextId"],
                "awaitPromise": true,
                "returnByValue": by_value,
            }),
        )?)
    }

    /// Runs a script of the model's to its end, including a promise it returns.
    fn finish(&mut self, script: &str) -> Result<Value> {
        let until = Instant::now() + SCRIPT_LIMIT;
        // As the browser's console does it, which allows `await` and repeated
        // `const`.
        let console = json!({"expression": script, "awaitPromise": true, "replMode": true, "userGesture": true});
        let value = self.finish_call("Runtime.evaluate", console, until)?;
        // The console awaits only what `await` names.
        if value["subtype"] != "promise" {
            return Ok(value);
        }
        let promise = json!({"promiseObjectId": value["objectId"]});
        self.finish_call("Runtime.awaitPromise", promise, until)
    }

    fn finish_call(&mut self, method: &str, params: Value, until: Instant) -> Result<Value> {
        let id = self.send(method, params)?;
        if let Some(reply) = self.reply(id, until)? {
            return script_result(reply);
        }
        // A page in an endless loop fails here. One that only waits is fine.
        self.inspect("0")?;
        Err(Error::Step(
            "still running after 30 s; it goes on in the page".into(),
        ))
    }

    fn send(&mut self, method: &str, params: Value) -> Result<u64> {
        Ok(self
            .connection
            .send(self.session.as_deref(), method, params)?)
    }

    fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        self.call_until(method, params, Instant::now() + REPLY_LIMIT)
    }

    /// Sends a command and handles events until its reply arrives.
    fn call_until(&mut self, method: &str, params: Value, until: Instant) -> Result<Value> {
        let id = self.send(method, params)?;
        self.reply(id, until)?.ok_or_else(|| {
            Error::Fatal("the page stopped responding, probably in an endless loop".into())
        })
    }

    /// Handles events until the reply to command `id` arrives, or `until`.
    fn reply(&mut self, id: u64, until: Instant) -> Result<Option<Value>> {
        loop {
            let Some(mut message) = self.connection.next(until)? else {
                if self.connection.expired() {
                    return Err(Error::Fatal("the run reached its 90 s limit".into()));
                }
                return Ok(None);
            };
            if message["id"] == id {
                if let Some(error) = message["error"]["message"].as_str() {
                    return Err(Error::Step(error.into()));
                }
                return Ok(Some(message["result"].take()));
            }
            self.handle(&message)?;
        }
    }

    /// Handles messages until `until`.
    pub(super) fn wait(&mut self, until: Instant) -> Result<()> {
        while Instant::now() < until {
            self.pump(until)?;
        }
        Ok(())
    }

    /// Handles one message, or returns at `until`.
    fn pump(&mut self, until: Instant) -> Result<()> {
        match self.connection.next(until)? {
            Some(message) => self.handle(&message),
            None if self.connection.expired() => {
                Err(Error::Fatal("the run reached its 90 s limit".into()))
            }
            None => Ok(()),
        }
    }

    fn handle(&mut self, message: &Value) -> Result<()> {
        let params = &message["params"];
        let text = |key: &str| params[key].as_str().unwrap_or_default().to_string();
        match message["method"].as_str().unwrap_or_default() {
            "Fetch.requestPaused" => self.serve(params)?,
            "Network.requestWillBeSent" => {
                if params["type"] != "EventSource" {
                    self.in_flight.insert(text("requestId"));
                }
            }
            "Network.loadingFinished" | "Network.loadingFailed" => {
                self.in_flight
                    .remove(params["requestId"].as_str().unwrap_or_default());
            }
            "Page.frameNavigated" if params["frame"]["parentId"].is_null() => {
                self.loaded = false;
                self.frame = params["frame"]["id"].clone();
                let frame = &params["frame"];
                let unreachable = frame["unreachableUrl"].as_str();
                let url = unreachable.or(frame["url"].as_str()).unwrap_or_default();
                self.navigated |= url != "about:blank";
                if unreachable.is_some() {
                    self.note(true, &format!("error: could not load {url}"));
                }
                // A link can lead anywhere.
                if let Some(host) = elsewhere(params) {
                    return Err(Error::Fatal(format!(
                        "the page went to {host}, and browser tests only local pages"
                    )));
                }
            }
            // The blank page may report its own load late.
            "Page.loadEventFired" => self.loaded = self.navigated,
            "Page.javascriptDialogOpening" => {
                // A dialog blocks the page until it is answered.
                self.send("Page.handleJavaScriptDialog", json!({"accept": true}))?;
                if params["type"] != "beforeunload" {
                    let line = format!("{} dialog, accepted: {}", text("type"), text("message"));
                    self.note(false, &line);
                }
            }
            "Page.windowOpen" => {
                let line = format!("opened a new window, not followed: {}", text("url"));
                self.note(false, &line);
            }
            "Target.attachedToTarget" => {
                let child = text("sessionId");
                for method in ["Runtime.enable", "Log.enable"] {
                    self.connection.send(Some(&child), method, json!({}))?;
                }
            }
            "Inspector.targetCrashed" => return Err(Error::Fatal("the page crashed".into())),
            _ => {}
        }
        Ok(())
    }

    fn serve(&mut self, params: &Value) -> Result<()> {
        let request = &params["request"];
        let url = request["url"].as_str().unwrap_or_default();
        let method = request["method"].as_str().unwrap_or_default();
        let (method, reply) = match &mut self.site {
            Some(site) => {
                let response = site.answer(method, url);
                let (name, value) = response.header;
                (
                    "Fetch.fulfillRequest",
                    json!({
                        "requestId": params["requestId"],
                        "responseCode": response.status,
                        "responseHeaders": [
                            {"name": name, "value": value},
                            {"name": "Cache-Control", "value": "no-store"},
                        ],
                        "body": base64::engine::general_purpose::STANDARD.encode(&response.body),
                    }),
                )
            }
            None => (
                "Fetch.failRequest",
                json!({"requestId": params["requestId"], "errorReason": "NameNotResolved"}),
            ),
        };
        // Interception is enabled on the browser, so it answers there.
        self.connection.send(None, method, reply)?;
        Ok(())
    }
}

fn script_result(mut reply: Value) -> Result<Value> {
    if let Some(details) = reply.get("exceptionDetails") {
        let text = exception_text(details);
        return Err(Error::Step(shorten(&text, MAX_ERROR_CHARS).unwrap_or(text)));
    }
    Ok(reply["result"].take())
}

/// Reads `120,340`, which no CSS selector can look like.
fn position(target: &str) -> Option<(f64, f64)> {
    let (x, y) = target.split_once(',')?;
    let side = |text: &str| text.trim().parse::<u32>().ok().map(f64::from);
    Some((side(x)?, side(y)?))
}

fn number(value: &Value) -> f64 {
    value.as_f64().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    /// Asks the page helpers directly, since a failing step waits 5 seconds.
    struct Opened {
        page: Page,
        root: PathBuf,
    }

    impl Opened {
        /// `None` on machines without a browser.
        fn new(html: &str) -> Option<Self> {
            let browser = super::super::find(&std::env::home_dir()?.join(".yawl"))?;
            let root = crate::test_support::unique_temp_dir("browser-page");
            std::fs::create_dir_all(&root).unwrap();
            std::fs::write(root.join("index.html"), html).unwrap();
            let (url, site) = super::super::site::target("index.html", &root).unwrap();
            let mut page = Page::start(&browser, Size::DEFAULT, site).unwrap();
            page.open(&url).unwrap();
            Some(Self { page, root })
        }

        /// Why `helper` would keep waiting or give up, or "" if it is content.
        fn problem(&mut self, helper: &str, arguments: &[&str]) -> String {
            let arguments = arguments.iter().map(|text| json!(text)).collect::<Vec<_>>();
            let result = self.page.helper(helper, &arguments).unwrap();
            let reason = result["miss"].as_str().or(result["fail"].as_str());
            reason.unwrap_or_default().to_string()
        }
    }

    impl Drop for Opened {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn a_click_must_reach_its_element() {
        let Some(mut opened) = Opened::new(
            "<!doctype html><style>.over { position: relative } .over::after { content: ''; position: absolute; inset: 0 }</style>
<a id=dead href=#x style='pointer-events:none'>Dead link</a>
<div class=over><button id=under>Under</button></div>
<fieldset disabled><button id=off>Off</button><label id=offlabel>Name <input id=offinput></label></fieldset>
<button id=icon><svg width=20 height=20 style='pointer-events:none'><rect width=20 height=20 /></svg></button>
<label><input type=checkbox id=styled style='position:absolute;opacity:0'><span style='position:relative;background:red'>Styled box</span></label>
<x-outer id=nested></x-outer><x-slot>Slotted</x-slot><h2 style='text-transform:uppercase'>Two<br>lines</h2>
<button id=save>Save<span hidden>Saved</span></button><p style='display:none'>Stored</p>
<div style='position:relative;width:0;height:0;margin-bottom:50px'><button id=free style='position:absolute'>Free</button></div>
<div style='height:0;overflow:hidden'><div id=fixed style='position:fixed;right:0;top:0'>Fixed</div></div>
<div id=panel style='height:0;overflow:hidden'><button id=closed>Closed</button><p>Panel text</p></div>
<script>
customElements.define('x-inner', class extends HTMLElement {
  connectedCallback() { this.attachShadow({ mode: 'open' }).innerHTML = '<button>Deep</button>'; }
});
customElements.define('x-slot', class extends HTMLElement {
  connectedCallback() { this.attachShadow({ mode: 'open' }).innerHTML = '<button><slot></slot></button>'; }
});
customElements.define('x-outer', class extends HTMLElement {
  connectedCallback() { this.attachShadow({ mode: 'open' }).innerHTML = '<x-inner></x-inner>'; }
});
</script>",
        ) else {
            return;
        };
        for (selector, problem) in [
            ("#dead", "covered by body"),
            ("#under", "covered by div.over"),
            ("#off", "disabled"),
            ("#offlabel", "disabled"),
            ("#closed", "found but hidden"),
            ("text=Panel text", "not found"),
            ("text=Saved", "not found"),
            ("text=Stored", "not found"),
            ("text=", "not found"),
            (
                "Styled",
                "not found, except inside a longer text (which \"text=Styled\" matches)",
            ),
            ("two li!", "neither a valid selector nor text on the page"),
            ("Stored", "not found"),
            ("text=save", ""),
            ("text=Slotted", ""),
            ("text=two lines", ""),
            ("#icon svg", ""),
            ("#styled", ""),
            ("text=Styled box", ""),
            ("#nested", ""),
            ("text=Deep", ""),
            ("#free", ""),
            ("#fixed", ""),
        ] {
            assert_eq!(opened.problem("point", &[selector]), problem, "{selector}");
        }
        assert_eq!(opened.problem("seen", &["#closed"]), "found but hidden");
        let outline = opened.page.outline().unwrap();
        assert!(
            outline.contains("[button \"Off\" #off disabled]"),
            "{outline}"
        );
        assert!(!outline.contains("Panel text"), "{outline}");
        opened.page.inspect("panel.style.height = 'auto'").unwrap();
        assert_eq!(opened.problem("point", &["#closed"]), "");
        assert!(opened.page.outline().unwrap().contains("Panel text"));
    }

    #[test]
    fn a_field_must_take_what_is_typed() {
        let Some(mut opened) = Opened::new(
            "<!doctype html><input id=free><fieldset disabled><input id=off></fieldset>
<input id=moves onfocus='free.focus()'><div contenteditable><p id=inner>Old</p></div>
<select id=list></select>
<script>for (let i = 0; i < 3000; i++) list.add(new Option(`Choice ${i}`)); list.options[1].disabled = true;</script>",
        ) else {
            return;
        };
        for (selector, text, problem) in [
            ("#off", "two", "disabled"),
            ("#moves", "two", "it does not take the focus"),
            ("#list", "Choice 1", "option \"Choice 1\" is disabled"),
            ("#free", "two", ""),
            ("#inner", "two", ""),
            ("#list", "Choice 2", ""),
        ] {
            assert_eq!(opened.problem("fill", &[selector, text]), problem);
        }
        let missing = opened.problem("fill", &["#list", "Nothing"]);
        assert!(missing.starts_with("no option \"Nothing\"; it has Choice 0, Choice 1,"));
        assert!(missing.chars().count() < 600, "{missing}");

        assert_eq!(opened.page.fill("#inner", "New").unwrap(), None);
        let inner = opened
            .page
            .inspect("document.getElementById('inner').textContent");
        assert_eq!(inner.unwrap(), "New");
    }
}
