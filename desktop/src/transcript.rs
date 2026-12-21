//! The conversation: what the user wrote, the work of each turn in a quiet
//! list, and the answers. Rows are built only while they are near the screen.

use std::time::Duration;

use rune::{
    Color, El, GrowthSpec, Icon, ScrollSpec, SurfaceFit, TextStyle, Tx, col, el, icon, row, spacer,
    text,
};
use rune_kit::{
    Button, ButtonVariant, ControlSize, IconButton, IconButtonVariant, Kit, Markdown, Spinner,
    glyphs,
};
use yawl::desktop::{Brief, Entry, Line, Session, Tone, Tool, ToolKind, ToolStatus};

use crate::timeline::{Change, Changes, Row, Talk, Timeline, Work};
use crate::{App, COLUMN, Stage, card, icons, subagents};

pub(crate) const SCROLL: &str = "transcript";
/// Output shown in an opened item. The rest is in the saved session.
const OUTPUT_LINES: usize = 400;
const OUTPUT_HEIGHT: f32 = 320.0;
/// How much of an item comes into view when it opens.
const OPENED_HEIGHT: f32 = OUTPUT_HEIGHT + 60.0;
const PICTURE: f32 = 420.0;
const ICON: f32 = 15.0;
/// Files named under an answer before the rest are only counted.
const FILES_SHOWN: usize = 8;
/// A task for a subagent that is longer starts out closed.
const LONG_TASK: usize = 700;

pub(crate) fn view(s: &App, session: &Session, k: &Kit) -> El {
    if s.timeline.rows.is_empty() {
        return empty(session, k);
    }
    let count = s.timeline.rows.len();
    rows(SCROLL, "", count, main_conversation, k)
}

/// A conversation with how its items are laid out.
pub(crate) struct Conversation<'a> {
    pub(crate) talk: &'a dyn Talk,
    pub(crate) timeline: &'a Timeline,
    /// The space at its sides.
    pub(crate) margin: f32,
    /// The item that a search found.
    pub(crate) found: Option<usize>,
}

fn main_conversation(s: &App) -> Option<Conversation<'_>> {
    let Stage::Session(session) = &s.stage else {
        return None;
    };
    Some(Conversation {
        talk: &**session,
        timeline: &s.timeline,
        margin: 24.0,
        found: session.search_hit().map(|(index, ..)| index),
    })
}

/// The scrolling rows of the conversation that `find` gives, which only exist
/// near the screen. `name` tells apart the ones that take the same place.
pub(crate) fn rows(
    scroll: &'static str,
    name: &str,
    count: usize,
    find: fn(&App) -> Option<Conversation<'_>>,
    k: &Kit,
) -> El {
    let kit = k.clone();
    let rows = col()
        .key(format!("rows-{name}"))
        .w_full()
        .growth(GrowthSpec::default())
        .virtual_rows(
            count,
            44.0,
            move |s: &App, index| {
                let row = find(s).map(|it| key(it.timeline.rows.get(index)));
                row.unwrap_or_default().into()
            },
            move |s: &App, index| {
                find(s).map_or_else(el, |conversation| shown(s, &conversation, index, &kit))
            },
        );
    col()
        .key(scroll)
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec { stick_bottom: true })
        .child(rows)
}

fn key(row: Option<&Row>) -> String {
    match row {
        Some(Row::Item(index) | Row::Step(index)) => index.to_string(),
        Some(Row::Work(work)) => work.key.clone(),
        Some(Row::Changes(changes)) => changes.key.clone(),
        Some(Row::Live) => "live".into(),
        None => String::new(),
    }
}

fn empty(session: &Session, k: &Kit) -> El {
    let welcome = session.welcome();
    let faint = |content: &String| text(content.clone()).font(k.ty.ui).color(k.c.text_faint);
    let facts = welcome.facts.iter().map(faint).collect::<Vec<_>>();
    let scratch = session.is_scratch();
    let title = if scratch {
        "What can I help with?"
    } else {
        "What should we build?"
    };
    let location = if scratch {
        "Scratch chat. Files stay in this chat's own folder.".to_string()
    } else {
        welcome.location.clone()
    };
    let idea = |glyph: &'static Icon, title: &'static str, prompt: &'static str| {
        col()
            .key(title)
            .grow(1.0)
            .min_w(0.0)
            .gap(10.0)
            .padding(14.0)
            .radius(k.radius.xl)
            .fill(k.c.layer_01)
            .border(1.0, k.c.border_muted)
            .hover_fill(k.c.layer_02)
            .on_press(move |s: &mut App, _: &mut Tx| s.suggest(prompt))
            .child(icon(glyph, 16.0).color(k.c.text_accent))
            .child(text(title).font(k.ty.ui_medium).color(k.c.text_base).wrap())
    };
    let ideas = if scratch {
        row()
            .key("ideas")
            .w_full()
            .pt(20.0)
            .gap(10.0)
            .child(idea(
                &glyphs::SEARCH,
                "Explain a concept",
                "Explain a concept I ask about, with a concrete example.",
            ))
            .child(idea(
                &icons::TERMINAL,
                "Build a small script",
                "Create a small script in this chat's scratch folder and show me how to run it.",
            ))
            .child(idea(
                &icons::BRANCH,
                "Review some code",
                "Review the code I share for bugs and suggest focused improvements.",
            ))
    } else {
        row()
            .key("ideas")
            .w_full()
            .pt(20.0)
            .gap(10.0)
            .child(idea(
                &glyphs::SEARCH,
                "Explain how this project works",
                "Explain how this project is structured and how its main parts work together.",
            ))
            .child(idea(
                &icons::BRANCH,
                "Review my uncommitted changes",
                "Review my uncommitted changes for bugs and anything I missed.",
            ))
            .child(idea(
                &icons::TERMINAL,
                "Run the tests and fix what fails",
                "Run the test suite and fix what fails.",
            ))
    };
    el().w_full().grow(1.0).min_h(0.0).px(24.0).center().child(
        col()
            .w_full()
            .max_w(COLUMN)
            .items_center()
            .gap(8.0)
            .child(icon(&icons::LOGO, 52.0).color(k.c.text_base))
            .child(
                text(title)
                    .font(TextStyle::new(26.0, 600.0).lh(34.0))
                    .color(k.c.text_base),
            )
            .child(faint(&location))
            .children(facts)
            .child(ideas),
    )
}

fn shown(s: &App, conversation: &Conversation<'_>, index: usize, k: &Kit) -> El {
    let Conversation {
        talk,
        timeline,
        margin,
        found,
    } = *conversation;
    let (spacing, content, item) = match timeline.rows.get(index) {
        Some(Row::Item(index)) => {
            let Some(entry) = talk.entry(*index) else {
                return el();
            };
            let spacing = match entry {
                Entry::User(_) => 14.0,
                Entry::Reasoning { .. } => 2.0,
                _ => 8.0,
            };
            let content = self::entry(s, &timeline.place(*index), entry, k);
            (spacing, content, Some(*index))
        }
        Some(Row::Step(index)) => {
            let Some(entry) = talk.entry(*index) else {
                return el();
            };
            let place = timeline.place(*index);
            (0.0, step(s, &place, entry, k), Some(*index))
        }
        Some(Row::Work(work)) => (4.0, work_head(work, k), None),
        Some(Row::Changes(changes)) => (6.0, changed(changes, k), None),
        Some(Row::Live) => (8.0, live(talk, k), None),
        None => return el(),
    };
    let streams = item.is_some_and(|item| {
        matches!(
            talk.entry(item),
            Some(
                Entry::Assistant {
                    streaming: true,
                    ..
                } | Entry::Reasoning {
                    streaming: true,
                    ..
                }
            )
        )
    });
    let last = index + 1 == timeline.rows.len();
    let found = found.is_some() && found == item;
    let mut column = col().w_full().max_w(COLUMN).child(content);
    if found {
        column = column.radius(k.radius.md).border(1.0, k.c.text_accent);
    }
    let row = row()
        .w_full()
        .justify_center()
        .px(margin)
        .py(spacing)
        .pb(if last { 28.0 } else { spacing })
        .child(column);
    // Only text that still streams needs its growth paced.
    if streams { row } else { row.arrives_whole() }
}

/// The line that stands for everything a turn did.
fn work_head(work: &Work, k: &Kit) -> El {
    let title = match (work.running, work.time) {
        (true, _) => "Working".to_string(),
        (false, Some(time)) if time.as_secs() > 0 => format!("Worked for {}", clock(time)),
        (false, _) => "Worked".to_string(),
    };
    let key = work.key.clone();
    let line = format!("head-{}", work.key);
    let mut head = row()
        .key(line.clone())
        .w_full()
        .min_w(0.0)
        .items_center()
        .gap(8.0)
        .h(30.0)
        .hover_group()
        .on_press(move |s: &mut App, tx: &mut Tx| unfold(s, &key, line.clone(), tx))
        .child(icon(chevron(work.open), 12.0).color(k.c.icon_muted))
        .child(text(title).font(k.ty.ui_medium).color(k.c.text_base))
        .child(
            text(work.parts.join(" · "))
                .font(k.ty.ui)
                .color(k.c.text_muted)
                .group_color(k.c.text_base)
                .truncate()
                .min_w(0.0)
                .shrink(),
        );
    if work.failed > 0 {
        head = head.child(
            text(format!("{} failed", work.failed))
                .font(k.ty.ui)
                .color(k.c.danger.fg),
        );
    }
    let line = |k: &Kit| el().h(1.0).grow(1.0).min_w(12.0).fill(k.c.border_muted);
    head.child(line(k))
}

/// Opens or closes an item at once, with the pressed line where it was. Rows
/// grow at the pace of streamed text otherwise, which makes long output slow
/// to open.
fn unfold(s: &mut App, key: &str, line: String, tx: &mut Tx) {
    tx.instant();
    tx.keep_on_screen(line);
    s.toggle(key);
}

fn chevron(open: bool) -> &'static Icon {
    if open {
        &glyphs::CHEVRON_DOWN
    } else {
        &glyphs::CHEVRON_RIGHT
    }
}

/// One step of a turn, on a line that ties the steps together.
fn step(s: &App, place: &str, entry: Entry, k: &Kit) -> El {
    let content = match entry {
        // Said on the way, so it must not look like the answer.
        Entry::Assistant { text, streaming } => {
            el().w_full()
                .px(8.0)
                .py(6.0)
                .child(markdown(&text, place, streaming, &quiet(k)))
        }
        entry => self::entry(s, place, entry, k),
    };
    el().w_full().pl(5.0).child(
        el().w_full()
            .pl(10.0)
            .py(1.0)
            .border_sides([0.0, 0.0, 0.0, 1.0], k.c.border_base)
            .child(content),
    )
}

/// Smaller and fainter, for what is not an answer.
fn quiet(k: &Kit) -> Kit {
    let mut quiet = k.clone();
    quiet.c.text_base = k.c.text_muted;
    quiet.ty.body = k.ty.ui;
    quiet.ty.body_medium = k.ty.ui_medium;
    quiet
}

fn live(talk: &dyn Talk, k: &Kit) -> El {
    let activity = talk.activity();
    let time = talk.time().map(clock).unwrap_or_default();
    row()
        .w_full()
        .min_w(0.0)
        .items_center()
        .gap(8.0)
        .child(
            Spinner::new()
                .size(14.0)
                .color(k.c.text_accent)
                .build(k)
                .key("live-spinner"),
        )
        .child(
            text(activity)
                .font(k.ty.ui)
                .color(k.c.text_muted)
                .truncate()
                .min_w(0.0)
                .shrink(),
        )
        .child(text(time).font(k.ty.ui).color(k.c.text_faint))
}

/// The files a turn changed, with the way to review them.
fn changed(changes: &Changes, k: &Kit) -> El {
    let count = changes.files.len();
    let first = changes.files.first().map(|change| change.path.clone());
    let title = if count == 1 {
        "1 file changed".to_string()
    } else {
        format!("{count} files changed")
    };
    let head = row()
        .key("changes-head")
        .w_full()
        .items_center()
        .gap(8.0)
        .pl(12.0)
        .pr(6.0)
        .h(38.0)
        .child(icon(&icons::PENCIL, ICON).color(k.c.icon_muted))
        .child(text(title).font(k.ty.ui_medium).color(k.c.text_base))
        .child(spacer())
        .child(
            Button::new("Review")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .on_press(move |s: &mut App| s.review(first.clone()))
                .build(k)
                .key("review"),
        );
    let file = |(index, change): (usize, &Change)| {
        let path = change.path.clone();
        row()
            .key(format!("changed-{index}"))
            .w_full()
            .min_w(0.0)
            .items_center()
            .gap(8.0)
            .px(12.0)
            .h(30.0)
            .border_sides([1.0, 0.0, 0.0, 0.0], k.c.border_muted)
            .hover_fill(k.c.hover)
            .on_press(move |s: &mut App, _: &mut Tx| s.review(Some(path.clone())))
            .child(file_name(&change.path, k))
            .child(spacer())
            .children(counts(change.lines, k))
    };
    let shown = changes.files.iter().enumerate().take(FILES_SHOWN);
    let mut list = card(k).clip_rounded(k.radius.xl).child(
        col()
            .w_full()
            .child(head)
            .children(shown.map(file).collect::<Vec<_>>())
            .children((count > FILES_SHOWN).then(|| {
                text(format!("and {} more", count - FILES_SHOWN))
                    .key("changed-more")
                    .font(k.ty.ui)
                    .color(k.c.text_faint)
                    .px(12.0)
                    .py(6.0)
            })),
    );
    list = list.key(changes.key.clone());
    list
}

/// A path with the name of the file first to the eye.
pub(crate) fn file_name(path: &str, k: &Kit) -> El {
    let trimmed = path.trim_end_matches(['/', '\\']);
    let cut = trimmed.rfind(['/', '\\']).map_or(0, |index| index + 1);
    let (folder, name) = path.split_at(cut);
    let mut line = row().min_w(0.0).shrink().items_center().gap(6.0).child(
        text(name.to_string())
            .font(k.ty.ui_medium)
            .color(k.c.text_base)
            .truncate()
            .min_w(0.0),
    );
    if !folder.is_empty() {
        line = line.child(
            text(folder.trim_end_matches(['/', '\\']).to_string())
                .font(k.ty.ui)
                .color(k.c.text_faint)
                .truncate()
                .min_w(0.0)
                .shrink(),
        );
    }
    line
}

/// `+12 −3` in the colors of a diff.
pub(crate) fn counts(lines: Option<(usize, usize)>, k: &Kit) -> Vec<El> {
    let Some((added, removed)) = lines else {
        return Vec::new();
    };
    let count = |sign: &str, count: usize, color: Color, key: &'static str| {
        (count > 0).then(|| {
            text(format!("{sign}{count}"))
                .key(key)
                .font(k.ty.mono)
                .color(color)
        })
    };
    let added = count("+", added, k.c.success.fg, "added");
    let removed = count("−", removed, k.c.danger.fg, "removed");
    added.into_iter().chain(removed).collect()
}

/// One item, of this conversation or a subagent's. `place` tells it apart
/// from every other item.
pub(crate) fn entry(s: &App, place: &str, entry: Entry, k: &Kit) -> El {
    match entry {
        Entry::User(message) => row().w_full().justify_end().child(
            el().max_w(COLUMN * 0.8)
                .px(14.0)
                .py(9.0)
                .radius(14.0)
                .fill(k.c.layer_02)
                .child(
                    text(message)
                        .font(k.ty.body)
                        .color(k.c.text_base)
                        .min_w(0.0)
                        .shrink()
                        .wrap()
                        .wrap_anywhere()
                        .selectable(true),
                ),
        ),
        Entry::Assistant { text, streaming } => {
            let mut answer = col()
                .w_full()
                .gap(4.0)
                .child(markdown(&text, place, streaming, k));
            if !streaming {
                answer = answer.child(
                    IconButton::new(&glyphs::COPY)
                        .variant(IconButtonVariant::GhostMuted)
                        .control_size(ControlSize::Small)
                        .label("Copy")
                        .help("Copy as Markdown")
                        .on_press(move |_: &mut App, tx: &mut Tx| tx.copy(text.clone()))
                        .build(k)
                        .key(format!("copy-{place}")),
                );
            }
            answer
        }
        Entry::Reasoning {
            text,
            streaming,
            duration,
        } => {
            let verb = if streaming { "Thinking" } else { "Thought" };
            let target = match duration {
                Some(time) if streaming || time.as_secs() > 0 => format!("for {}", clock(time)),
                _ => String::new(),
            };
            let line = Headline {
                glyph: &icons::THOUGHT,
                verb,
                target,
                mono: false,
                busy: streaming,
                failed: false,
                extra: Vec::new(),
            };
            fold(s, place, line, false, k, || {
                el().w_full()
                    .px(8.0)
                    .pb(8.0)
                    .child(markdown(&text, place, streaming, &quiet(k)))
            })
        }
        Entry::Instruction(task) => {
            // Long ones open at a click, so the work is not pushed away.
            let opens = task.len() <= LONG_TASK;
            let first = task.lines().find(|line| !line.trim().is_empty());
            let line = Headline {
                glyph: &icons::CHAT,
                verb: "From the main agent",
                target: match first {
                    Some(first) if !opens => first.trim_start_matches(['#', ' ']).to_string(),
                    _ => String::new(),
                },
                mono: false,
                busy: false,
                failed: false,
                extra: Vec::new(),
            };
            fold(s, place, line, opens, k, || {
                el().w_full()
                    .px(12.0)
                    .py(9.0)
                    .radius(k.radius.lg)
                    .fill(k.c.layer_01)
                    .border(1.0, k.c.border_muted)
                    .child(markdown(&task, place, false, &quiet(k)))
            })
        }
        Entry::Tool(tool) => call(s, place, tool, k),
        Entry::Subagent {
            id,
            name,
            status,
            text,
        } => {
            let line = Headline {
                glyph: &icons::HELPER,
                verb: "Subagent",
                target: format!("{name} {status}"),
                mono: false,
                busy: false,
                failed: false,
                extra: id.map(|id| open_subagent(id, k)).into_iter().collect(),
            };
            fold(s, place, line, false, k, || {
                el().w_full()
                    .px(8.0)
                    .pb(8.0)
                    .child(markdown(&text, place, false, &quiet(k)))
            })
        }
        Entry::Notice(notice) => row()
            .w_full()
            .min_w(0.0)
            .gap(10.0)
            .px(12.0)
            .py(10.0)
            .radius(k.radius.lg)
            .fill(k.c.layer_01)
            .child(
                el().pt(2.0)
                    .child(icon(&glyphs::INFO, ICON).color(k.c.icon_muted)),
            )
            .child(
                el().grow(1.0)
                    .min_w(0.0)
                    .child(markdown(&notice, place, false, &quiet(k))),
            ),
        Entry::Diff { path, lines } => {
            let line = Headline {
                glyph: &icons::PENCIL,
                verb: "Changed",
                target: path,
                mono: false,
                busy: false,
                failed: false,
                extra: Vec::new(),
            };
            fold(s, place, line, true, k, || output(None, &lines, place, k))
        }
    }
}

fn glyph(kind: ToolKind) -> &'static Icon {
    match kind {
        ToolKind::Read => &glyphs::FILE_TEXT,
        ToolKind::Edit => &icons::PENCIL,
        ToolKind::Run => &icons::TERMINAL,
        ToolKind::Search => &glyphs::SEARCH,
        ToolKind::Web => &icons::GLOBE,
        ToolKind::Subagent => &icons::HELPER,
        ToolKind::Other => &icons::TOOL,
    }
}

/// Leads from a call to the log of the subagent it is about.
fn open_subagent(id: String, k: &Kit) -> El {
    let key = format!("open-{id}");
    Button::new("Open")
        .variant(ButtonVariant::Ghost)
        .control_size(ControlSize::Small)
        .help(format!("Show what this subagent does ({id})"))
        .on_press(move |s: &mut App| s.open_subagent(&id))
        .build(k)
        .key(key)
}

fn call(s: &App, place: &str, tool: Tool, k: &Kit) -> El {
    let Brief {
        kind,
        verb,
        target,
        lines,
        status,
    } = tool.brief;
    let mut extra = counts(lines, k);
    if let Some(time) = tool.elapsed.filter(|time| time.as_secs() > 1) {
        extra.push(
            text(clock(time))
                .key("elapsed")
                .font(k.ty.ui)
                .color(k.c.text_faint),
        );
    }
    extra.extend(tool.subagent.map(|id| open_subagent(id, k)));
    let line = Headline {
        glyph: glyph(kind),
        verb,
        target,
        mono: kind == ToolKind::Run,
        busy: status == ToolStatus::Running,
        failed: status == ToolStatus::Failed,
        extra,
    };
    let pictures = (0..tool.images).filter_map(|number| s.picture(place.parse().ok()?, number));
    let pictures = pictures.collect::<Vec<_>>();
    // Edits and images are worth seeing without a click.
    let edits = |line: &Line| matches!(line.tone, Tone::Added | Tone::Removed);
    let opens = !pictures.is_empty() || tool.lines.iter().any(edits);
    fold(s, place, line, opens, k, || {
        let mut content = col().w_full().gap(8.0);
        if !tool.lines.is_empty() || pictures.is_empty() {
            let command = (kind == ToolKind::Run).then_some(tool.title.as_str());
            content = content.child(output(command, &tool.lines, place, k));
        }
        for (number, picture) in pictures.iter().enumerate() {
            // The real size is known once the image is decoded.
            let [width, height] = picture.size().unwrap_or([4, 3]).map(|side| side as f32);
            let scale = (PICTURE / height).min((COLUMN - 48.0) / width).min(1.0);
            content = content.child(
                el().key(format!("picture-{number}"))
                    .w(width * scale)
                    .h(height * scale)
                    .radius(k.radius.lg)
                    .pixels_fit(picture.pixels(), SurfaceFit::Fit),
            );
        }
        content
    })
}

pub(crate) fn clock(time: Duration) -> String {
    match (time.as_secs() / 60, time.as_secs() % 60) {
        (0, seconds) => format!("{seconds}s"),
        (minutes, seconds) => format!("{minutes}m {seconds:02}s"),
    }
}

fn markdown(source: &str, place: &str, streaming: bool, k: &Kit) -> El {
    Markdown::new(source)
        .key(format!("markdown-{place}"))
        .streaming(streaming)
        .selectable(true)
        .wrap_anywhere(true)
        .on_link_tx(|_: &mut App, url, tx: &mut Tx| {
            let _ = tx.open_url(url);
        })
        .build(k)
        .w_full()
}

/// What a step did, on one line.
struct Headline {
    glyph: &'static Icon,
    verb: &'static str,
    target: String,
    mono: bool,
    busy: bool,
    failed: bool,
    extra: Vec<El>,
}

/// One line that opens to show `content`, and usually is when `opens`.
fn fold(
    s: &App,
    place: &str,
    line: Headline,
    opens: bool,
    k: &Kit,
    content: impl FnOnce() -> El,
) -> El {
    // Only a subagent's items are named after it.
    let scroll = if place.contains('/') {
        subagents::SCROLL
    } else {
        SCROLL
    };
    let key = place.to_string();
    let open = s.toggled.contains(place) != opens;
    let lead = if line.busy {
        Spinner::new()
            .size(ICON - 1.0)
            .color(k.c.text_accent)
            .build(k)
            .key("busy")
    } else {
        let color = if line.failed {
            k.c.danger.fg
        } else {
            k.c.icon_muted
        };
        icon(line.glyph, ICON).color(color)
    };
    let head_key = format!("line-{place}");
    let start_key = format!("start-{place}");
    let reveals = start_key.clone();
    let mut head = row()
        .key(head_key.clone())
        .w_full()
        .min_w(0.0)
        .items_center()
        .gap(8.0)
        .h(28.0)
        .px(8.0)
        .radius(k.radius.md)
        .hover_group()
        .hover_fill(k.c.hover)
        .on_press(move |s: &mut App, tx: &mut Tx| {
            if open {
                return unfold(s, &key, head_key.clone(), tx);
            }
            // Scrolls only when too little of it would show.
            tx.instant();
            tx.release_stick_bottom(scroll);
            tx.scroll_into_view_in(scroll, reveals.clone());
            s.toggle(&key);
        })
        .child(el().size(16.0, 16.0).center().child(lead))
        .child(text(line.verb).font(k.ty.ui).color(k.c.text_muted))
        .child(
            text(line.target)
                .font(if line.mono { k.ty.mono } else { k.ty.ui })
                .color(k.c.text_base)
                .truncate()
                .min_w(0.0)
                .shrink(),
        )
        .children(line.extra);
    if line.failed {
        head = head.child(text("failed").font(k.ty.ui).color(k.c.danger.fg));
    }
    head = head
        .child(spacer())
        .child(icon(chevron(open), 12.0).color(k.c.icon_faint));
    let mut fold = col().w_full().child(head);
    if open {
        // As much as should show when it opens: a long text starts at its top.
        let start = el()
            .key(start_key)
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .max_h(OPENED_HEIGHT);
        fold = fold.child(start).child(
            el().key(format!("body-{place}"))
                .w_full()
                .pt(2.0)
                .pb(6.0)
                .child(content()),
        );
    }
    fold
}

/// Output in a box: the command that made it on top, and edits tinted as in a
/// diff.
fn output(command: Option<&str>, lines: &[Line], place: &str, k: &Kit) -> El {
    let mut content = col().w_full().py(6.0);
    for (index, run) in lines[..lines.len().min(OUTPUT_LINES)]
        .chunk_by(|a, b| a.tone == b.tone)
        .enumerate()
    {
        let (color, tint) = match run[0].tone {
            Tone::Strong => (k.c.text_base, None),
            Tone::Normal => (k.c.text_muted, None),
            Tone::Muted => (k.c.text_faint, None),
            Tone::Added => (k.c.text_base, Some(k.c.success.fg)),
            Tone::Removed => (k.c.text_base, Some(k.c.danger.fg)),
            Tone::Error => (k.c.danger.fg, None),
        };
        let shown = run.iter().map(|line| line.text.as_str());
        let mut block = el()
            .key(format!("run-{index}"))
            .w_full()
            .px(12.0)
            .child(mono(shown.collect::<Vec<_>>().join("\n"), color, k));
        if let Some(tint) = tint {
            block = block
                .fill(k.alpha(tint, 0.12))
                .border_sides([0.0, 0.0, 0.0, 2.0], tint);
        }
        content = content.child(block);
    }
    let hidden = lines.len().saturating_sub(OUTPUT_LINES);
    let note = if lines.is_empty() {
        Some("No output".to_string())
    } else {
        (hidden > 0).then(|| format!("… {hidden} more lines"))
    };
    if let Some(note) = note {
        content = content.child(
            el().key("note")
                .px(12.0)
                .child(mono(note, k.c.text_faint, k)),
        );
    }
    let mut frame = col().w_full();
    if let Some(command) = command {
        frame = frame.child(
            el().key("command")
                .w_full()
                .px(12.0)
                .py(8.0)
                .border_sides([0.0, 0.0, 1.0, 0.0], k.c.border_muted)
                .child(mono(command.to_string(), k.c.text_base, k)),
        );
    }
    el().w_full()
        .radius(k.radius.lg)
        .fill(k.c.layer_01)
        .border(1.0, k.c.border_muted)
        .clip_rounded(k.radius.lg)
        .child(
            frame.child(
                col()
                    .key(format!("output-{place}"))
                    .w_full()
                    .max_h(OUTPUT_HEIGHT)
                    .scroll(ScrollSpec::default())
                    .child(content),
            ),
        )
}

fn mono(content: String, color: Color, k: &Kit) -> El {
    text(content)
        .font(k.ty.mono)
        .color(color)
        .w_full()
        .wrap()
        .wrap_anywhere()
        .selectable(true)
}
