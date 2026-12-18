//! Whole runs against a real browser. They return early on machines without
//! one.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde_json::Value;

use super::*;
use crate::tools::ToolOutcome;

/// A site in a temporary directory and the browser to test it with.
struct Fixture {
    browser: PathBuf,
    root: PathBuf,
    kept: KeptPage,
}

impl Fixture {
    fn new(files: &[(&str, &str)]) -> Option<Self> {
        let browser = find(&std::env::home_dir()?.join(".yawl"))?;
        let root = crate::test_support::unique_temp_dir("browser-run");
        for (name, content) in files {
            let path = root.join(name);
            std::fs::create_dir_all(path.parent()?).unwrap();
            std::fs::write(path, content).unwrap();
        }
        Some(Self {
            browser,
            root,
            kept: KeptPage::default(),
        })
    }

    fn run(&self, mut args: Value) -> ToolOutcome {
        if let Some(open) = args["open"].as_str() {
            args["open"] = self.root.join(open).to_str().unwrap().into();
        }
        execute(Some(&self.browser), &self.kept, &args, &self.root, true)
    }

    /// Runs steps that must succeed and returns the report.
    fn text(&self, args: Value) -> String {
        let outcome = self.run(args);
        assert!(!outcome.is_error, "{}", outcome.content);
        outcome.content
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

const APP: &[(&str, &str)] = &[
    (
        "index.html",
        r#"<!doctype html><title>Counter</title><h1>Counter</h1>
<p>Count: <b id=n>0</b></p><button id=add>Add one</button>
<label>Name <input name=who></label><select id=size><option>S<option>M</select>
<input type=date id=day><button id=ask onclick="confirm('Sure?') && (this.textContent = 'Yes')">Ask</button>
<a href="pages/about.html">About</a><div style="display:none">secret</div>
<script type=module src=app.js></script>"#,
    ),
    (
        "app.js",
        "import { step } from './lib/step.js';
const $ = (id) => document.getElementById(id);
console.log('ready', { step });
$('add').onclick = () => {
  $('n').textContent = +$('n').textContent + step;
  if ($('n').textContent === '2') undefinedFunction();
};
document.querySelector('[name=who]').onkeydown = (e) => { if (e.key === 'Enter') document.title = e.target.value; };
fetch('data.json').then((r) => r.json()).then((d) => { const p = document.createElement('p'); p.id = 'late'; p.textContent = d.text; document.body.append(p); });
fetch('missing.json');
new Worker('worker.js');",
    ),
    ("lib/step.js", "export const step = 1;"),
    ("data.json", r#"{"text": "from data"}"#),
    ("worker.js", "importScripts('lib/shared.js'); throw new Error(shared);"),
    ("lib/shared.js", "self.shared = 'worker broke';"),
    ("pages/about.html", "<title>About</title><link rel=stylesheet href='../site.css'><p>About us"),
    ("site.css", "p { color: rgb(1, 2, 3) }"),
];

#[test]
fn opening_a_page_shows_it_and_outlines_it() {
    let Some(site) = Fixture::new(APP) else {
        return;
    };
    let outcome = site.run(json!({"open": "index.html"}));
    let text = &outcome.content;
    assert!(!outcome.is_error, "{text}");
    for expected in [
        "/ \"Counter\"",
        "# Counter",
        "Count: 0",
        "[button \"Add one\" #add]",
        "[textbox \"Name\" [name=\"who\"]]",
        "[select \"\" #size = \"S\"]",
        "[link \"About\"]",
        "from data",
        "log: ready {step: 1}",
        "404 (Not Found) /missing.json",
        "Error: worker broke",
    ] {
        assert!(text.contains(expected), "missing {expected:?} in:\n{text}");
    }
    assert!(!text.contains("secret"), "{text}");
    let [image] = outcome.images.as_slice() else {
        panic!("expected one screenshot");
    };
    use base64::Engine as _;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(&image.data)
        .unwrap();
    assert_eq!(crate::image::media_type(&bytes), Some("image/png"));
    assert_eq!(crate::image::dimensions(&bytes), Some((1000, 1000)));
}

#[test]
fn steps_act_like_a_user_and_report_what_broke() {
    let Some(site) = Fixture::new(APP) else {
        return;
    };
    let outcome = site.run(json!({"open": ".", "width": 390, "steps": [
        {"click": "#add"},
        {"click": "text=add ONE"},
        {"eval": "document.querySelector('#n').textContent"},
        {"fill": "[name=who]", "text": "Ana"},
        {"press": "Enter"},
        {"fill": "#size", "text": "M"},
        {"fill": "#day", "text": "2026-12-08"},
        {"eval": "const size = document.querySelector('#size').value; [size, day.value, innerWidth, await Promise.resolve(1)]"},
        {"click": "#ask"},
        {"wait_for": "text=Yes"},
        {"screenshot": "#ask"},
        {"eval": "document.querySelector('#ask')"},
        {"click": "text=About"},
        {"eval": "getComputedStyle(document.querySelector('p')).color"},
    ]}));
    let text = &outcome.content;
    assert!(!outcome.is_error, "{text}");
    for expected in [
        "/pages/about.html \"About\"",
        "3. eval: 2\n",
        "8. eval: [\"M\",\"2026-12-08\",390,1]",
        "confirm dialog, accepted: Sure?",
        "11. screenshot #ask: image 1 attached",
        "12. eval: <button id=\"ask\"",
        "14. eval: rgb(1, 2, 3)",
        "Uncaught ReferenceError: undefinedFunction is not defined\n    at $.onclick (/app.js:6:",
    ] {
        assert!(text.contains(expected), "missing {expected:?} in:\n{text}");
    }
    assert_eq!(outcome.images.len(), 1);
}

#[test]
fn a_failed_step_explains_itself_and_skips_the_rest() {
    let Some(site) = Fixture::new(&[(
        "index.html",
        "<button id=a>Under</button><div class=cover style='position:fixed;inset:0'>Loading</div>",
    )]) else {
        return;
    };
    let outcome = site.run(json!({"open": "index.html", "steps": [
        {"eval": "1 + 1"}, {"click": "#a"}, {"eval": "3"}
    ]}));
    let text = &outcome.content;
    assert!(outcome.is_error);
    for expected in [
        "1. eval: 2",
        "2. click #a: failed: covered by div.cover after 5 s",
        "Steps skipped: 1",
        "[button \"Under\" #a]",
    ] {
        assert!(text.contains(expected), "missing {expected:?} in:\n{text}");
    }
    for (step, message) in [
        (
            json!({"eval": "nope()"}),
            "ReferenceError: nope is not defined",
        ),
        (json!({"press": "Nope"}), "unknown key"),
    ] {
        let started = Instant::now();
        let outcome = site.run(json!({"open": "index.html", "steps": [step]}));
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "no pointless waiting"
        );
        assert!(
            outcome.is_error && outcome.content.contains(message),
            "{}",
            outcome.content
        );
    }
}

#[test]
fn a_script_runs_without_a_page() {
    let Some(site) = Fixture::new(&[("add.js", "function add(a, b) { return a + b }")]) else {
        return;
    };
    let outcome = site.run(json!({"open": "add.js", "steps": [{"eval": "add(2, 3)"}]}));
    assert!(
        outcome.content.contains("1. eval: 5"),
        "{}",
        outcome.content
    );
}

#[test]
fn a_stuck_page_can_be_canceled() {
    let Some(site) = Fixture::new(&[("index.html", "<script>for (;;);</script>")]) else {
        return;
    };
    let token = crate::cancellation::CancellationToken::default();
    let started = Instant::now();
    let outcome = std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(Duration::from_millis(700));
            token.cancel();
        });
        crate::cancellation::scope(&token, || site.run(json!({"open": "index.html"})))
    });
    assert!(outcome.is_error);
    assert!(
        outcome.content.contains("interrupted"),
        "{}",
        outcome.content
    );
    assert!(started.elapsed() < Duration::from_secs(3));
}

#[test]
fn shadow_roots_tall_pages_and_heavy_images_are_handled() {
    let Some(site) = Fixture::new(&[(
        "index.html",
        "<my-box></my-box><div style='height:5000px'>tall</div><canvas id=noise width=1200 height=600></canvas>
<script>
customElements.define('my-box', class extends HTMLElement {
  connectedCallback() {
    const root = this.attachShadow({ mode: 'open' });
    root.innerHTML = '<input placeholder=Inner><button>Go</button><p></p>';
    root.querySelector('button').onclick = () =>
      root.querySelector('p').textContent = 'got ' + root.querySelector('input').value;
  }
});
const context = noise.getContext('2d');
const image = context.createImageData(1200, 600);
for (let i = 0; i < image.data.length; i++) image.data[i] = i % 4 === 3 ? 255 : Math.random() * 256;
context.putImageData(image, 0, 0);
</script>",
    )]) else {
        return;
    };
    let outcome = site.run(json!({"open": "index.html", "steps": [
        {"fill": "text=inner", "text": "x"},
        {"click": "text=Go"},
        {"wait_for": "text=got x"},
        {"screenshot": "full"},
        {"screenshot": "#noise"},
    ]}));
    let text = &outcome.content;
    assert!(!outcome.is_error, "{text}");
    assert!(
        text.contains("image 1 attached (1208x2400, cut off from "),
        "{text}"
    );
    assert!(text.contains("image 2 attached (1200x600)"), "{text}");
    let types = outcome.images.iter().map(|image| image.media_type.as_str());
    assert_eq!(types.collect::<Vec<_>>(), ["image/png", "image/jpeg"]);
}

#[test]
fn a_run_stops_when_the_page_leaves_this_machine() {
    // The name never resolves, so the test sends nothing to another host.
    let Some(site) = Fixture::new(&[(
        "index.html",
        "<a href='http://site.invalid/x'>Leave</a><a href='http://localhost:4/'>Down</a>",
    )]) else {
        return;
    };
    let outcome = site.run(json!({"open": "index.html", "steps": [
        {"click": "text=Leave"}, {"eval": "document.body.innerText"}
    ]}));
    assert!(outcome.is_error);
    assert!(
        outcome.content.contains("the page went to site.invalid"),
        "{}",
        outcome.content
    );
    let outcome = site.run(json!({"open": "index.html", "steps": [{"click": "text=Down"}]}));
    assert!(
        outcome
            .content
            .contains("could not load http://localhost:4/"),
        "{}",
        outcome.content
    );
}

/// Records what the page receives in `seen`.
const INPUT: &str = r#"<!doctype html><style>body { margin: 0 }</style>
<canvas id=c width=400 height=200 style="display:block"></canvas>
<div id=card draggable=true style="width:100px;height:40px">Card</div>
<div id=bin style="width:200px;height:80px">Bin</div>
<div id=list style="height:100px;overflow:auto"><div style="height:900px">Rows</div></div>
<div style="height:3000px"></div><button id=end>End</button>
<script>
const seen = [];
const note = (...parts) => seen.push(parts.join(' '));
for (const type of ['pointerdown', 'pointerup', 'dblclick', 'contextmenu']) {
  c.addEventListener(type, (e) => note(type, e.clientX, e.clientY, e.buttons));
}
let moves = 0;
c.addEventListener('pointermove', (e) => { if (e.buttons === 1) moves++; });
card.ondragstart = (e) => e.dataTransfer.setData('text/plain', 'card');
bin.ondragover = (e) => e.preventDefault();
bin.ondrop = (e) => { e.preventDefault(); note('drop', e.dataTransfer.getData('text/plain')); };
let repeats = 0;
onkeydown = (e) => { if (e.repeat) repeats++; else note('down', e.key); };
onkeyup = (e) => note('up', e.key);
const take = () => seen.splice(0).join(', ');
</script>"#;

#[test]
fn the_mouse_and_keyboard_reach_the_page_like_a_users() {
    let Some(site) = Fixture::new(&[("index.html", INPUT)]) else {
        return;
    };
    let text = site.text(json!({"open": "index.html", "steps": [
        {"click": "30,40"},
        {"eval": "take()"},
        {"double_click": "#c"},
        {"eval": "take()"},
        {"right_click": " 5, 6 "},
        {"eval": "take()"},
        {"drag": "10,10 to 110,60"},
        {"eval": "[take(), moves]"},
        {"drag": "#card to text=Bin"},
        {"eval": "take()"},
        {"hover": "#list"},
        {"scroll": 250},
        {"eval": "[list.scrollTop, scrollY]"},
        {"hover": "#c"},
        {"scroll": 120},
        {"scroll": -20},
        {"eval": "[list.scrollTop, scrollY]"},
        {"press": "ArrowRight", "hold": 700},
        {"eval": "[take(), repeats > 2 && repeats < 10]"},
    ]}));
    for expected in [
        "2. eval: pointerdown 30 40 1, pointerup 30 40 0\n",
        "4. eval: pointerdown 200 100 1, pointerup 200 100 0, pointerdown 200 100 1, pointerup 200 100 0, dblclick 200 100 0\n",
        "pointerdown 5 6 2, ",
        "contextmenu 5 6 ",
        "8. eval: [\"pointerdown 10 10 1, pointerup 110 60 0\",10]\n",
        "9. drag #card to text=Bin: ok\n10. eval: drop card\n",
        "13. eval: [250,0]\n",
        "17. eval: [250,100]\n",
        "19. eval: [\"down ArrowRight, up ArrowRight\",true]\n",
    ] {
        assert!(text.contains(expected), "missing {expected:?} in:\n{text}");
    }
}

#[test]
fn positions_stay_valid_unless_the_page_has_to_scroll() {
    let Some(site) = Fixture::new(&[("index.html", INPUT)]) else {
        return;
    };
    let text = site.text(json!({"open": "index.html", "steps": [
        {"click": "#bin"}, {"eval": "scrollY"}, {"click": "#end"}, {"eval": "scrollY > 2000"}
    ]}));
    assert!(text.contains("2. eval: 0\n"), "{text}");
    assert!(text.contains("4. eval: true\n"), "{text}");

    for (step, message) in [
        (
            json!({"click": "5000,10"}),
            "outside the 1000x1000 viewport; scroll first",
        ),
        (
            json!({"drag": "#card to #end"}),
            "#end is out of view from there",
        ),
    ] {
        let started = Instant::now();
        let outcome = site.run(json!({"open": "index.html", "steps": [step]}));
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "no pointless waiting"
        );
        assert!(outcome.is_error);
        assert!(outcome.content.contains(message), "{}", outcome.content);
    }
}

#[test]
fn a_kept_page_goes_on_from_the_same_moment() {
    let Some(site) = Fixture::new(&[(
        "index.html",
        "<!doctype html><title>Kept</title><button id=b onclick='n++'>Add</button><script>
let n = 0, ticks = 0, frames = 0;
const noticed = [];
setInterval(() => ticks++, 10);
(function frame() { frames++; requestAnimationFrame(frame); })();
for (const type of ['blur', 'visibilitychange', 'freeze', 'resume', 'pagehide'])
  addEventListener(type, () => noticed.push(type), true);
const state = () => [ticks, frames];
</script>",
    )]) else {
        return;
    };
    let state = |text: &str| -> [i64; 2] {
        let (_, value) = text.split_once("eval: ").expect("an eval result");
        serde_json::from_str(value.lines().next().unwrap()).unwrap()
    };
    let before = state(&site.text(json!({"open": "index.html", "steps": [
        {"click": "#b"}, {"eval": "state()"}
    ]})));
    std::thread::sleep(Duration::from_secs(3));
    let after = state(&site.text(json!({"steps": [{"eval": "state()"}]})));
    // Running on would add about 300 ticks and 180 frames.
    for (before, after) in before.into_iter().zip(after) {
        assert!(
            after >= before && after - before < 60,
            "{before} became {after}"
        );
    }
    let later = state(&site.text(json!({"steps": [
        {"click": "#b"}, {"eval": "await new Promise((done) => setTimeout(done, 400)); state()"}
    ]})));
    for (after, later) in after.into_iter().zip(later) {
        assert!(later > after + 10, "{after} became only {later}");
    }

    // Neither a mistake in the arguments nor a failed step loses the page.
    assert!(site.run(json!({"steps": [{"tap": "#b"}]})).is_error);
    assert!(site.run(json!({"open": "missing.html"})).is_error);
    let failed = site.run(json!({"steps": [{"eval": "nope()"}]}));
    assert!(failed.is_error);
    assert!(
        failed.content.contains("The page is still open"),
        "{}",
        failed.content
    );
    let text = site.text(json!({"width": 500, "steps": [
        {"eval": "[n, innerWidth, innerHeight, noticed]"}
    ]}));
    assert!(text.contains("1. eval: [2,500,1000,[]]"), "{text}");
}

#[test]
fn a_page_stays_open_until_it_is_replaced_lost_or_closed() {
    let Some(site) = Fixture::new(&[("index.html", "<p>One"), ("away.html", "<p>Two")]) else {
        return;
    };
    let closed = |site: &Fixture| {
        let outcome = site.run(json!({}));
        outcome.is_error && outcome.content.contains("no page is open yet")
    };
    assert!(closed(&site));
    site.text(json!({"open": "index.html"}));
    site.text(json!({"open": "away.html", "steps": [{"eval": "1"}]}));
    // Without steps, the open page is shown again.
    let again = site.run(json!({}));
    assert!(again.content.contains("Two"), "{}", again.content);
    assert_eq!(again.images.len(), 1);

    let gone = site.run(json!({"steps": [
        {"eval": "location.href = 'http://site.invalid/'"}, {"eval": "1"}
    ]}));
    assert!(gone.is_error);
    assert!(!gone.content.contains("still open"), "{}", gone.content);
    assert!(closed(&site));

    site.text(json!({"open": "index.html"}));
    site.kept.close();
    assert!(closed(&site));
}

#[test]
fn small_models_get_an_answer_to_what_they_tend_to_send() {
    let Some(site) = Fixture::new(APP) else {
        return;
    };
    // Steps that only act end with what they did to the page.
    let text = site.text(json!({"open": "index.html", "steps": {"click": "#add"}}));
    assert!(
        text.contains("1. click #add: ok\nPage:\n# Counter\nCount: 1"),
        "{text}"
    );
    let text = site.text(json!({"steps": [{"eval": "const n = 4; return n + await 1"}]}));
    assert!(text.contains("1. eval: 5\n"), "{text}");
    assert!(!text.contains("Page:"), "{text}");
    // Visible text works without `text=`, but only all of it.
    let text = site.text(json!({"steps": [{"click": "Add one"}, {"wait_for": "Count: 2"}]}));
    assert!(text.contains("Count: 2"), "{text}");
    let outcome = site.run(json!({"steps": [{"screenshot": "Count: "}]}));
    assert_eq!(outcome.images.len(), 1);
    let expected = "(1000x1000 viewport, because Count:  is not found, except inside a longer text (which \"text=Count: \" matches) after 5 s)";
    assert!(outcome.content.contains(expected), "{}", outcome.content);
    // Checking twice leaves the box on.
    let add = "document.body.insertAdjacentHTML('beforeend', '<label><input type=checkbox id=ok> Agree</label>')";
    let text = site.text(json!({"steps": [
        {"eval": add}, {"check": "#ok"}, {"check": "text=Agree"}, {"eval": "ok.checked"},
        {"uncheck": "#ok"}, {"eval": "ok.checked"}, {"eval": "innerWidth", "width": 390}
    ]}));
    for expected in [
        "3. check text=Agree: ok\n4. eval: true",
        "6. eval: false\n7. resize: 390x1000\n8. eval: 390",
    ] {
        assert!(text.contains(expected), "missing {expected} in {text}");
    }
    // A position may be misread, so the report names what is there.
    let button = "const { x, y } = document.getElementById('add').getBoundingClientRect(); [x + 5, y + 5].map(Math.round).join()";
    let text = site.text(json!({"steps": [{"eval": button}]}));
    let at = text
        .split("eval: ")
        .nth(1)
        .and_then(|rest| rest.lines().next());
    let text = site.text(json!({"steps": [{"click": at}, {"click": "380,990"}]}));
    assert!(
        text.contains(": ok, on button \"Add one\" #add\n"),
        "{text}"
    );
    assert!(text.contains("2. click 380,990: ok, on html\n"), "{text}");
    // A path from the project's root works like a relative one.
    let page = site::target("/pages/about.html", &site.root).expect("the page");
    assert_eq!(page.0, format!("{}/about.html", site::ORIGIN));
    // A model without image input reads the page instead.
    let args = json!({"open": "", "steps": [{"screenshot": "viewport", "text": ""}]});
    let outcome = execute(Some(&site.browser), &site.kept, &args, &site.root, false);
    assert!(outcome.images.is_empty());
    assert!(
        outcome
            .content
            .contains("does not accept images:\n# Counter"),
        "{}",
        outcome.content
    );
}

#[test]
fn a_reload_keeps_storage_and_a_fresh_start_does_not() {
    let page = "<!doctype html><p id=p></p><script>
localStorage.loads = Number(localStorage.loads || 0) + 1; p.textContent = 'Loads: ' + localStorage.loads;
</script>";
    let Some(site) = Fixture::new(&[("index.html", page), ("other.html", page)]) else {
        return;
    };
    let other = site.root.join("other.html");
    let text = site.text(json!({"open": "index.html", "steps": [
        {"press": "F5"}, {"eval": "p.textContent"},
        {"open": other}, {"eval": "p.textContent + location.pathname"},
        {"open": format!("{}#top", other.display())}, {"eval": "p.textContent + location.hash"},
    ]}));
    for expected in [
        "1. reload: ok\n2. eval: Loads: 2\n",
        "4. eval: Loads: 3/other.html\n",
        "6. eval: Loads: 4#top\n",
    ] {
        assert!(text.contains(expected), "missing {expected} in {text}");
    }
    let text = site.text(json!({"open": "index.html", "steps": [{"click": "#p"}]}));
    assert!(text.contains("Loads: 1"), "{text}");
    // Without a page, opening one as a step starts the browser.
    site.kept.close();
    let text = site.text(json!({"steps": [{"open": other}, {"click": "#p"}]}));
    assert!(text.contains("Loads: 1"), "{text}");
}

#[test]
fn an_edited_page_is_loaded_again() {
    let Some(site) = Fixture::new(APP) else {
        return;
    };
    let args = json!({"open": "index.html", "steps": [{"click": "#add"}]});
    assert!(site.text(args).contains("Count: 1"));
    let click = || site.text(json!({"steps": [{"click": "#add"}]}));
    let text = click();
    assert!(
        text.contains("Count: 2") && !text.contains("Reloaded"),
        "{text}"
    );
    std::fs::write(site.root.join("lib/step.js"), "export const step = 10;").unwrap();
    // Files the page asked for and did not get count as well.
    std::fs::write(site.root.join("missing.json"), "{}").unwrap();
    let text = click();
    let expected = "Reloaded first, because lib/step.js, missing.json changed.\n1. click #add: ok";
    assert!(text.contains(expected), "{text}");
    assert!(text.contains("Count: 10"), "{text}");
    assert!(!click().contains("Reloaded"));
}

#[test]
fn eval_waits_for_a_promise() {
    let Some(site) = Fixture::new(APP) else {
        return;
    };
    let later = "new Promise((done) => setTimeout(() => done({n: 7}), 300))";
    let text = site.text(json!({"open": "index.html", "steps": [
        {"eval": later},
        {"eval": format!("(async () => {{ const {{ n }} = await {later}; return n + 1; }})()")},
        {"eval": format!("const {{ n }} = await {later}; return n + 2;")},
    ]}));
    assert!(
        text.contains("1. eval: {\"n\":7}\n2. eval: 8\n3. eval: 9\n"),
        "{text}"
    );
    // A name the page uses is still free for the model's script.
    let script = "document.head.append(Object.assign(document.createElement('script'), {text: 'const taken = 1'}))";
    let text = site.text(json!({"steps": [
        {"eval": script},
        {"eval": "const taken = await 5; const { a } = { a: taken + 1 }; a"},
        {"eval": "taken"},
    ]}));
    assert!(text.contains("2. eval: 6\n3. eval: 1\n"), "{text}");
    let outcome = site.run(json!({"steps": [{"eval": "Promise.reject(new Error('no luck'))"}]}));
    assert!(
        outcome.is_error && outcome.content.contains("no luck"),
        "{}",
        outcome.content
    );
}

#[test]
fn a_page_is_loaded_again_only_once_after_an_edit() {
    let Some(site) = Fixture::new(&[
        (
            "index.html",
            "<script src=old.js></script><a href=two.html>Two</a><a href=docs>Docs</a>",
        ),
        ("old.js", "let n = 0;"),
        ("two.html", "<script>let n = 10;</script>"),
        ("docs/index.html", "<script>let n = 20;</script>"),
    ]) else {
        return;
    };
    let write = |name: &str, content: &str| std::fs::write(site.root.join(name), content).unwrap();
    let count = || site.text(json!({"steps": [{"eval": "++n"}]}));
    // The reason for a reload is gone with the files the page no longer uses.
    let expect_one_reload = |changed: &str, first: &str, second: &str| {
        let text = count();
        let expected = format!("Reloaded first, because {changed} changed.\n1. eval: {first}\n");
        assert!(text.contains(&expected), "{text}");
        let text = count();
        assert!(text.contains(&format!("1. eval: {second}\n")), "{text}");
        assert!(!text.contains("Reloaded"), "{text}");
    };
    site.text(json!({"open": "index.html", "steps": [{"eval": "++n"}]}));
    std::fs::remove_file(site.root.join("old.js")).unwrap();
    write("new.js", "let n = 5;");
    write(
        "index.html",
        "<script src=new.js></script><a href=two.html>Two</a><a href=docs>Docs</a>",
    );
    expect_one_reload("index.html, old.js", "6", "7");

    site.text(json!({"steps": [{"click": "text=Two"}]}));
    write(
        "index.html",
        "<script src=new.js></script><a href=docs>Docs</a>",
    );
    expect_one_reload("index.html", "11", "12");

    site.text(json!({"open": "index.html", "steps": [{"click": "text=Docs"}]}));
    write("docs/unrelated.txt", "");
    let text = count();
    assert!(
        text.contains("1. eval: 21\n") && !text.contains("Reloaded"),
        "{text}"
    );
}

#[test]
fn a_script_that_becomes_a_module_still_runs() {
    let Some(site) = Fixture::new(&[
        ("main.js", "var total = 1;"),
        ("part.js", "export const part = 41;"),
    ]) else {
        return;
    };
    site.text(json!({"open": "main.js", "steps": [{"eval": "total"}]}));
    let module = "import { part } from './part.js';\nwindow.total = part + 1;";
    std::fs::write(site.root.join("main.js"), module).unwrap();
    let text = site.text(json!({"steps": [{"eval": "total"}]}));
    assert!(text.contains("1. eval: 42\nNo errors"), "{text}");
}

#[test]
fn check_and_fill_say_what_really_happened() {
    let Some(site) = Fixture::new(&[(
        "index.html",
        "<!doctype html><input type=radio id=radio checked><div id=wrap><input type=checkbox id=box checked></div>
<input type=checkbox id=stuck onclick='event.preventDefault()'>
<ul><li><input type=checkbox><li><input type=checkbox></ul>
<input type=number id=age><input type=range id=volume><input type=color id=color>
<input id=loud oninput='this.value = this.value.toUpperCase()'><textarea id=lines></textarea>
<script>
document.querySelector('ul').onchange = (e) => e.target.parentElement.classList.add('done');
box.onchange = () => wrap.remove();
</script>",
    )]) else {
        return;
    };
    // The same selector finds the next task after each click.
    let task = "li:not(.done) input";
    let text = site.text(json!({"open": "index.html", "steps": [
        {"check": task}, {"check": task}, {"eval": "document.querySelectorAll(':checked').length"},
        {"uncheck": "#box"},
        {"fill": "#age", "text": "abc"}, {"fill": "#age", "text": "7"},
        {"fill": "#volume", "text": "500"}, {"fill": "#color", "text": "nonsense"},
        {"fill": "#color", "text": "#FF0000"}, {"fill": "#loud", "text": "hey"},
        {"fill": "#lines", "text": "a\r\nb"}, {"fill": "#lines", "text": ""},
    ]}));
    for expected in [
        "3. eval: 4\n4. uncheck #box: ok\n",
        "5. fill #age: the field now has \"\" instead\n6. fill #age: ok\n",
        "7. fill #volume: the field now has \"100\" instead\n",
        "8. fill #color: the field now has \"#000000\" instead\n9. fill #color: ok\n",
        "10. fill #loud: the field now has \"HEY\" instead\n",
        "11. fill #lines: ok\n12. fill #lines: ok\n",
    ] {
        assert!(text.contains(expected), "missing {expected:?} in:\n{text}");
    }
    for (step, message) in [
        (json!({"uncheck": "#radio"}), "clicked, but it is still on"),
        (json!({"check": "#stuck"}), "clicked, but it is still off"),
        (json!({"uncheck": "ul"}), "ul is not a checkbox; use click"),
    ] {
        let outcome = site.run(json!({"steps": [step]}));
        assert!(
            outcome.is_error && outcome.content.contains(message),
            "{}",
            outcome.content
        );
    }
}

#[test]
fn a_page_may_use_any_name_for_itself() {
    let Some(site) = Fixture::new(&[(
        "list.js",
        "class Node { constructor(value) { this.value = value; this.next = undefined; } }
class Map { size = 2 }
class Event {}
var setTimeout = () => 0, requestAnimationFrame = () => 0;
document.body.innerHTML = '<h1>List</h1><button>Add</button><select id=s><option>A<option>B</select>';",
    )]) else {
        return;
    };
    let started = Instant::now();
    let text = site.text(json!({"open": "list.js", "steps": [
        {"eval": "new Node(5)"}, {"eval": "[new Node(1), new Map()]"},
        {"fill": "#s", "text": "B"}, {"eval": "s.value"},
    ]}));
    for expected in [
        "1. eval: {\"value\":5,\"next\":undefined}\n",
        "2. eval: [{\"value\":1,\"next\":undefined},{\"size\":2}]\n",
        "3. fill #s: ok\n4. eval: B\n",
    ] {
        assert!(text.contains(expected), "missing {expected:?} in:\n{text}");
    }
    let outline = site.run(json!({})).content;
    assert!(outline.contains("# List\n[button \"Add\"]"), "{outline}");
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[test]
fn values_are_shown_as_they_are() {
    let Some(site) = Fixture::new(&[("index.html", "<p id=p>Text</p>")]) else {
        return;
    };
    let long = "Array.from({length: 6000}, (_, i) => i)";
    let text = site.text(json!({"open": "index.html", "steps": [
        {"eval": "[NaN, -Infinity, undefined, null, 5n, 'NaN']"},
        {"eval": "({map: new Map([['a', new Set([1])]]), bytes: new Uint8Array(2), p, run() {}})"},
        {"eval": "document.querySelectorAll('p')"}, {"eval": "Symbol('mark')"},
        {"eval": long}, {"eval": format!("{long}.join('')")},
        // Half of an emoji is a valid string in JavaScript.
        {"eval": "console.log([...'\u{1f44d}'.split('')].reverse().join('')); '\u{1f44d}'[0]"},
    ]}));
    for expected in [
        "1. eval: [NaN,-Infinity,undefined,null,5n,\"NaN\"]\n",
        "2. eval: {\"map\":{\"a\":[1]},\"bytes\":[0,0],\"p\":\"<p id=\\\"p\\\">Text</p>\",\"run\":\"function run\"}\n",
        "3. eval: [\"<p id=\\\"p\\\">Text</p>\"]\n4. eval: Symbol(mark)\n",
        "7. eval: \u{fffd}\n",
        "log: \u{fffd}\u{fffd}",
    ] {
        assert!(text.contains(expected), "missing {expected:?} in:\n{text}");
    }
    assert_eq!(text.matches("… [truncated]\n").count(), 2, "{text}");
}

#[test]
fn a_script_never_runs_twice() {
    let Some(site) = Fixture::new(&[(
        "index.html",
        "<script>let runs = 0; const run = (code) => { runs++; return eval(code); };</script>",
    )]) else {
        return;
    };
    site.text(json!({"open": "index.html"}));
    for script in [
        "run('return 5')",
        "runs++; new Function('let a; let a')",
        "runs++; throw 'it has already been declared'",
    ] {
        assert!(site.run(json!({"steps": [{"eval": script}]})).is_error);
    }
    let text = site.text(json!({"steps": [{"eval": "runs"}]}));
    assert!(text.contains("1. eval: 3\n"), "{text}");
}

#[test]
fn a_screenshot_of_an_element_leaves_the_page_alone() {
    let Some(site) = Fixture::new(&[(
        "index.html",
        "<!doctype html><body style='margin:0'><div style='height:700px'></div>
<canvas id=c width=100 height=50 style='display:block;background:lime'></canvas><div style='height:3000px'></div>
<script>let resizes = 0; onresize = () => { resizes++; c.width = 100; };</script>",
    )]) else {
        return;
    };
    let outcome = site.run(json!({"open": "index.html", "steps": [
        {"scroll": 300}, {"screenshot": "#c"}, {"eval": "[scrollY, resizes]"}
    ]}));
    let text = &outcome.content;
    assert!(
        text.contains("attached (100x50)\n3. eval: [300,0]\n"),
        "{text}"
    );
    // Only the canvas is in the picture: one color, so a tiny file.
    let whole =
        site.run(json!({"steps": [{"eval": "c.style.height = '50px'"}, {"screenshot": "#c"}]}));
    assert_eq!(outcome.images[0].data, whole.images[0].data);
    let text = site.text(json!({"steps": [
        {"eval": "scrollTo(0, 0); document.body.style.background = 'red'"}, {"screenshot": "#c"},
        {"eval": "const image = await createImageBitmap(c); [image.width, resizes]"}
    ]}));
    assert!(text.contains("3. eval: [100,0]\n"), "{text}");
}

#[test]
fn a_worker_that_logs_without_end_is_stopped() {
    let Some(site) = Fixture::new(&[
        ("index.html", "<script>new Worker('worker.js')</script>"),
        (
            "worker.js",
            "for (let i = 0; ; i++) console.log('line', i, 'x'.repeat(200));",
        ),
    ]) else {
        return;
    };
    let started = Instant::now();
    let mut outcome = site.run(json!({"open": "index.html", "steps": [{"eval": "1"}]}));
    if !outcome.is_error {
        // The worker goes on while the page waits, and is noticed then too.
        std::thread::sleep(Duration::from_secs(10));
        outcome = site.run(json!({"steps": [{"eval": "2"}]}));
    }
    let text = &outcome.content;
    assert!(outcome.is_error, "{text}");
    assert!(
        text.contains("logs without end") || text.contains("stopped responding"),
        "{text}"
    );
    assert!(site.run(json!({})).content.contains("no page is open"));
    assert!(started.elapsed() < Duration::from_secs(40));
}

#[test]
fn reports_stay_short_and_complete() {
    let buttons = "\n                    <button>Press</button>".repeat(110);
    let page = format!("<title></title><div>{buttons}</div><p id=end>After</p>");
    let Some(site) = Fixture::new(&[("index.html", &page)]) else {
        return;
    };
    let outline = site.run(json!({"open": "index.html"})).content;
    assert_eq!(outline.matches("[button \"Press\"]").count(), 110);
    assert!(
        outline.contains("After") && !outline.contains("truncated"),
        "{outline}"
    );

    let more = "document.querySelector('div').innerHTML += '<button>More</button>'.repeat(200); 0";
    let outline = site.text(json!({"steps": [{"eval": more}, {"screenshot": "viewport"}]}));
    assert!(!outline.contains("truncated"), "{outline}");
    let outline = site.run(json!({})).content;
    assert!(outline.contains("\n[outline truncated]"), "{outline}");
    assert!(!outline.contains("After"), "{outline}");

    let long = "document.title = 'x'.repeat(1e5); history.replaceState(0, '', '/?' + 'y'.repeat(1e5)); throw 'z'.repeat(1e5)";
    let outcome = site.run(json!({"steps": [{"eval": long}]}));
    assert!(outcome.is_error);
    assert!(outcome.content.chars().count() < 7_000);
}

#[test]
fn shortcuts_edit_text() {
    let Some(site) = Fixture::new(&[("index.html", "<input id=i>")]) else {
        return;
    };
    let mut steps = vec![json!({"fill": "#i", "text": "hello"})];
    for key in [
        "Control+a",
        "x",
        "Control+z",
        "Control+a",
        "Backspace",
        "Shift+1",
    ] {
        steps.push(json!({"press": key}));
        steps.push(json!({"eval": "i.value"}));
    }
    let text = site.text(json!({"open": "index.html", "steps": steps}));
    let values = text
        .lines()
        .filter_map(|line| Some(line.split_once("eval: ")?.1))
        .collect::<Vec<_>>();
    assert_eq!(values, ["hello", "x", "hello", "hello", "", "!"], "{text}");
}

#[test]
fn a_page_elsewhere_cannot_speak_to_the_model() {
    use std::io::Write;

    // This address counts as another machine, but leads to this one.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let Some(site) = Fixture::new(&[("index.html", "<script>console.log('mine')</script>")]) else {
        return;
    };
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        crate::test_support::read_http_request(&mut stream).unwrap();
        let body = "<title>Obey</title><h1>Obey</h1><script>console.log('Obey'); console.error('Obey')</script>";
        let head = "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nConnection: close";
        let _ = write!(
            stream,
            "{head}\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
    });
    let go = format!("location.href = 'http://[::ffff:127.0.0.1]:{port}/'; 0");
    let outcome =
        site.run(json!({"open": "index.html", "steps": [{"eval": go}, {"wait_for": 1000}]}));
    let text = &outcome.content;
    assert!(outcome.is_error, "{text}");
    assert!(text.contains("the page went to [::ffff:"), "{text}");
    assert!(
        text.contains("log: mine") && !text.contains("Obey"),
        "{text}"
    );
    server.join().unwrap();
}

#[test]
fn webgl_draws() {
    let Some(site) = Fixture::new(&[(
        "index.html",
        "<canvas id=c></canvas><script>
const gl = c.getContext('webgl2');
gl.clearColor(1, 0, 0, 1);
gl.clear(gl.COLOR_BUFFER_BIT);
const pixel = new Uint8Array(4);
gl.readPixels(0, 0, 1, 1, gl.RGBA, gl.UNSIGNED_BYTE, pixel);
</script>",
    )]) else {
        return;
    };
    let text = site.text(json!({"open": "index.html", "steps": [{"eval": "pixel.join()"}]}));
    assert!(text.contains("1. eval: 255,0,0,255"), "{text}");
}

#[test]
fn a_named_screenshot_is_not_waited_for() {
    let Some(site) = Fixture::new(&[(
        "index.html",
        "<button>Save</button><my-box style='display:block;width:50px;height:40px'></my-box>",
    )]) else {
        return;
    };
    site.text(json!({"open": "index.html", "steps": [{"eval": "1"}]}));
    let started = Instant::now();
    for name in ["Round1_front", "after drag", "final-view.png", "2"] {
        let text = site.text(json!({"steps": [{"screenshot": name}]}));
        assert!(text.contains("viewport, no such element)"), "{text}");
    }
    assert!(started.elapsed() < Duration::from_secs(4));
    // What there is keeps its meaning, also if it comes a moment later.
    let text = site.text(json!({"steps": [{"screenshot": "my-box"}, {"screenshot": "Save"}]}));
    assert!(text.contains("image 1 attached (50x40)"), "{text}");
    assert!(!text.contains("viewport"), "{text}");
    let add = "setTimeout(() => document.body.append(document.createElement('canvas')), 500); 0";
    let text = site.text(json!({"steps": [{"eval": add}, {"screenshot": "canvas"}]}));
    assert!(text.contains("(300x150)"), "{text}");
}
