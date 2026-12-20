//! Yawl as a desktop app: one window on one session. Everything that is not
//! about pixels happens in `yawl::desktop`.

mod app;
mod composer;
mod git;
mod icons;
mod menu;
mod processes;
mod projects;
mod question;
mod remote;
mod settings;
mod sidebar;
mod start;
mod subagents;
mod timeline;
mod transcript;

use std::ffi::OsStr;
use std::path::Path;

use rune::{AppSpec, Chrome, Color, Cx, El, TextStyle, Tx, col, el, row, spacer, text};
use rune_kit::shell::{SidebarToggle, SplitView, Toolbar};
use rune_kit::{
    Button, ButtonVariant, IconButton, IconButtonVariant, Kit, PaletteSeed, SegmentedControl,
    glyphs,
};
use yawl::desktop::{Panel, Session, Theme, Workspace};

pub(crate) use app::{App, Page, Stage};

/// The widest comfortable line of conversation.
const COLUMN: f32 = 760.0;
/// The least contrast an accent color needs.
const READABLE: f32 = 3.0;

fn view(s: &App, cx: &mut Cx<App>) -> El {
    let k = kit(s, cx.system_dark());
    let mut layer = Vec::new();
    menu::dialogs(s, &k, &mut layer);
    let sidebar = sidebar::view(s, &k, &mut layer);
    let main = match &s.stage {
        Stage::Session(session) => match (s.page, session.git()) {
            (Page::Changes, Some(git)) => git::view(s, &git, &k, &mut layer),
            (Page::Settings, _) => settings::view(s, session, &k),
            _ => conversation(s, session, &k),
        },
        Stage::Empty => start::welcome(s, None, &k),
        Stage::Problem(problem) => start::welcome(s, Some(problem), &k),
        Stage::Untrusted(project) => start::trust(project, &k),
        Stage::Setup(setup) => start::setup(s, setup, &k),
    };
    let mut page = SplitView::new(main)
        .sidebar(&s.sidebar, |s: &mut App| &mut s.sidebar, sidebar)
        .titlebar_inset(cx.titlebar_inset())
        .sidebar_toggle(SidebarToggle::new().in_header())
        .main_min_width(400.0)
        .reduced_motion(cx.is_reduced_motion())
        .toolbar_in_panel()
        .toolbar(toolbar(s, &k));
    if let Some(panel) = panel(s, &k) {
        page = page.inspector(&s.inspector, |s: &mut App| &mut s.inspector, panel);
    }
    rune_kit::root(page.build(&k), layer)
}

/// The theme and accent color of the session, or of the system before there
/// is one.
fn kit(s: &App, system_dark: bool) -> Kit {
    let (theme, accent) = match &s.stage {
        Stage::Session(session) => (session.theme(), session.accent()),
        _ => (Theme::Auto, None),
    };
    let dark = match theme {
        Theme::Auto => system_dark,
        Theme::Dark => true,
        Theme::Light => false,
    };
    let gray = |level: u8| Color::srgb_u8(level, level, level + 2);
    let (paper, ink, edge) = if dark {
        (gray(22), gray(236), gray(14))
    } else {
        (Color::WHITE, gray(28), gray(245))
    };
    let blue = Kit::neutral(dark).c.text_accent;
    let accent = accent.map_or(blue, |[red, green, blue]| Color::srgb_u8(red, green, blue));
    // Colors picked for a dark terminal can vanish on a light background.
    let (one, other) = (accent.luminance(), paper.luminance());
    let readable = (one.max(other) + 0.05) / (one.min(other) + 0.05) >= READABLE;
    let mut k = Kit::from_palette(PaletteSeed {
        bg: paper,
        fg: ink,
        accent: if readable { accent } else { blue },
    });
    k.c.bg_deep = edge;
    (k.c.knob, k.c.knob_on) = (Color::WHITE, Color::WHITE);
    k.c.page = edge;
    k.ty.body = TextStyle::new(14.5, 400.0).lh(23.0);
    k.ty.body_medium = TextStyle::new(14.5, 550.0).lh(23.0);
    k.radius.xl = 12.0;
    k
}

fn toolbar(s: &App, k: &Kit) -> Toolbar {
    let name = s.workspace.as_ref().map_or("Yawl".into(), workspace_name);
    let Stage::Session(session) = &s.stage else {
        return Toolbar::new().title(name);
    };
    let title = s.session_title().unwrap_or("New session");
    let path = row()
        .key("breadcrumb")
        .min_w(0.0)
        .max_w(340.0)
        .shrink()
        .items_center()
        .gap(7.0)
        .child(text(name).font(k.ty.ui).color(k.c.text_muted))
        .child(text("/").font(k.ty.ui).color(k.c.text_faint))
        .child(
            text(title.to_string())
                .font(k.ty.ui_medium)
                .color(k.c.text_base)
                .truncate()
                .min_w(0.0)
                .shrink(),
        );
    let changes = match git::changed(session) {
        Some(count) if count > 0 => format!("Changes {count}"),
        _ => "Changes".into(),
    };
    let page = match s.page {
        Page::Chat => Some(0),
        Page::Changes => Some(1),
        Page::Settings => None,
    };
    let pages = SegmentedControl::new(&["Chat", changes.as_str()], page)
        .key("pages")
        .icon(0, &icons::CHAT)
        .icon(1, &icons::BRANCH)
        .shortcut(1, "⌘G")
        .width(Some(264.0))
        .on_pick(|s: &mut App, index, _| {
            s.show_page(if index == 0 {
                Page::Chat
            } else {
                Page::Changes
            });
        })
        .build(k);
    let mut bar = Toolbar::new().leading(path).center(pages);
    let running = session.processes().iter().filter(|it| it.active).count();
    let helpers = session.subagents().iter().filter(|it| it.active).count();
    // An open panel leaves no room for the buttons that open one.
    let room = s.panel.is_none();
    if running > 0 && room {
        let label = counted(running, "command", "commands");
        bar = bar.trailing(panel_button(label, Panel::Processes, k));
    }
    if helpers > 0 && room {
        let label = counted(helpers, "subagent", "subagents");
        bar = bar.trailing(panel_button(label, Panel::Subagents, k));
    }
    if session.is_scratch() {
        let folder = session.folder().to_path_buf();
        bar = bar.trailing(
            IconButton::new(&glyphs::FOLDER)
                .variant(IconButtonVariant::GhostMuted)
                .label("Show scratch folder")
                .help("Show this chat's scratch folder")
                .on_press(move |_: &mut App, tx: &mut Tx| {
                    let _ = tx.reveal_path(&folder);
                })
                .build(k)
                .key("show-scratch-folder"),
        );
    }
    bar.trailing(
        IconButton::new(&glyphs::SEARCH)
            .variant(IconButtonVariant::GhostMuted)
            .label("Search the conversation")
            .help("Search the conversation (⌘F)")
            .on_press(App::open_search)
            .build(k)
            .key("search"),
    )
}

fn counted(count: usize, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

fn panel_button(label: String, panel: Panel, k: &Kit) -> El {
    let key = format!("show-{panel:?}");
    Button::new(label)
        .variant(ButtonVariant::Neutral)
        .on_press(move |s: &mut App| s.show(panel))
        .build(k)
        .key(key)
}

fn conversation(s: &App, session: &Session, k: &Kit) -> El {
    let mut page = col()
        .w_full()
        .h_full()
        .min_h(0.0)
        .on_drop_files(App::drop_files);
    if let Some(query) = &s.search {
        page = page.child(search_bar(query, session, k));
    }
    page = page.child(transcript::view(s, session, k));
    if let Some(remote) = session.remote() {
        page = page.child(centered(remote::view(s, &remote, k)).key("remote"));
        if remote.controlled {
            return page;
        }
    }
    if let Some(menu) = session.menu().filter(|menu| menu.about_conversation) {
        return page.child(centered(menu::inline(&menu, k)).key("handoff"));
    }
    page.child(match session.question() {
        Some(question) => centered(question::view(s, &question, k)).key("question"),
        None => centered(composer::view(s, session, k)).key("composer-area"),
    })
}

/// One column in the middle, as wide as the conversation.
fn centered(content: El) -> El {
    row()
        .w_full()
        .justify_center()
        .px(24.0)
        .pb(12.0)
        .child(col().w_full().max_w(COLUMN).child(content))
}

fn search_bar(query: &rune::TextEdit, session: &Session, k: &Kit) -> El {
    let found = match session.search_hit() {
        Some((_, number, count)) => format!("{number} of {count}"),
        None if query.text.is_empty() => String::new(),
        None => "No matches".into(),
    };
    let step = |icon, label, key: &'static str, backwards| {
        IconButton::new(icon)
            .variant(IconButtonVariant::GhostMuted)
            .label(label)
            .on_press(move |s: &mut App, tx: &mut rune::Tx| s.search_next(backwards, tx))
            .build(k)
            .key(key)
    };
    row()
        .key("search-bar")
        .w_full()
        .items_center()
        .gap(6.0)
        .px(16.0)
        .py(8.0)
        .child(
            rune_kit::TextInput::new(query)
                .label("Search the conversation")
                .placeholder("Search the conversation")
                .width(None)
                .on_edit(|s: &mut App| s.search.get_or_insert_default())
                .on_change(|s: &mut App, tx| s.search_changed(tx))
                .on_submit(|s: &mut App, tx| s.search_next(false, tx))
                .on_key_preview(|s: &mut App, key, _| {
                    let close = key.key == rune::Key::Escape;
                    if close {
                        s.close_search();
                    }
                    close
                })
                .build(k)
                .key("search-field")
                .grow(1.0),
        )
        .child(text(found).font(k.ty.small).color(k.c.text_muted))
        .child(step(
            &glyphs::CHEVRON_UP,
            "Previous match",
            "search-up",
            true,
        ))
        .child(step(
            &glyphs::CHEVRON_DOWN,
            "Next match",
            "search-down",
            false,
        ))
        .child(
            IconButton::new(&glyphs::CLOSE)
                .variant(IconButtonVariant::GhostMuted)
                .label("Close search")
                .on_press(App::close_search)
                .build(k)
                .key("search-close"),
        )
}

/// What is open beside the conversation.
fn panel(s: &App, k: &Kit) -> Option<El> {
    let Stage::Session(session) = &s.stage else {
        return None;
    };
    Some(match s.panel? {
        Panel::Settings => return None,
        Panel::Processes => {
            let all = session.processes();
            let id = s.open_process.as_deref();
            let open = all.iter().find(|process| Some(process.id.as_str()) == id);
            let log = open.map(|process| session.process_log(&process.id));
            processes::view(&all, open.zip(log.as_deref()), k)
        }
        Panel::Subagents => {
            let all = session.subagents();
            let id = s.open_subagent.as_deref();
            let open = all.iter().find(|subagent| Some(subagent.id.as_str()) == id);
            let log = open.and_then(|subagent| session.subagent_log(&subagent.id));
            subagents::view(s, &all, open.zip(log.as_ref()), k)
        }
    })
}

fn workspace_name(workspace: &Workspace) -> String {
    match workspace {
        Workspace::Scratch(_) => "Scratch".into(),
        Workspace::Project(project) => {
            let name = project.file_name().unwrap_or(project.as_os_str());
            name.to_string_lossy().into_owned()
        }
    }
}

/// A rounded box in the conversation column.
fn card(k: &Kit) -> El {
    el().w_full()
        .radius(k.radius.xl)
        .fill(k.c.layer_01)
        .border(1.0, k.c.border_base)
}

/// A row with its buttons at the end.
fn buttons(all: impl IntoIterator<Item = El>) -> El {
    row()
        .w_full()
        .gap(8.0)
        .items_center()
        .child(spacer())
        .children(all)
}

/// The workspace to open: the project named on the command line, the current
/// project, or the last workspace. Desktop apps often start in `/`.
fn starting_workspace() -> Option<Workspace> {
    if let Some(path) = rune::extra_args().first() {
        return Some(Workspace::Project(path.into()));
    }
    let current = std::env::current_dir().ok();
    current
        .filter(|current| current != Path::new("/"))
        .map(Workspace::Project)
        .or_else(yawl::desktop::last_workspace)
}

/// Gives an app the desktop started the `PATH` a terminal would have.
fn adopt_terminal_path() {
    if std::env::var_os("TERM").is_some_and(|term| term != OsStr::new("")) {
        return;
    }
    if let Some(path) = yawl::desktop::terminal_path() {
        // SAFETY: `main` calls this first, before anything starts a thread.
        unsafe { std::env::set_var("PATH", path) };
    }
}

/// Gives a bare executable the icon that `Yawl.app` brings itself.
fn set_icon() {
    let bundled = std::env::current_exe().is_ok_and(|path| {
        path.parent()
            .is_some_and(|it| it.ends_with("Contents/MacOS"))
    });
    if !bundled {
        // It is only a picture, so the app runs without it.
        let _ = rune::set_app_icon(include_bytes!("../icon/yawl.png").as_slice());
    }
}

fn main() {
    adopt_terminal_path();
    set_icon();
    rune::prewarm_gpu();
    let workspace = starting_workspace();
    let spec = AppSpec {
        min_size: Some((640.0, 420.0)),
        setup: Some(|s: &mut App, waker| s.start(waker)),
        poll: Some(App::poll),
        on_key: Some(App::on_key),
        ..AppSpec::new("Yawl", (1180.0, 780.0), || App::new(None), view)
    };
    rune::App::new(spec)
        .init(move || App::new(workspace))
        .chrome(Chrome {
            full_size_content: true,
            traffic_lights: Some((16.0, 18.0)),
            drag_regions: true,
        })
        // Quitting ends the process without dropping its state.
        .on_quit(|s: &mut App, _| s.quit())
        .run();
}
