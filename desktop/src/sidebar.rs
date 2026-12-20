//! Every project with its sessions, and the way to settings.

use rune::{Color, El, Icon, Transition, Tx, el, row, text};
use rune_kit::shell::{RowStatus, Sidebar, SidebarRow};
use rune_kit::{
    Button, ButtonSkin, ButtonVariant, ControlSize, IconButton, IconButtonVariant, Kit, MenuItem,
    context_menu, glyphs,
};
use yawl::desktop::{Earlier, Project};

use crate::projects::{Line, Mark, Notice};
use crate::{App, Stage, icons};

const ROW: f32 = 31.0;
const ACTION: f32 = 30.0;

/// What opens a folder in the system's own file manager.
const REVEAL: &str = if cfg!(target_os = "macos") {
    "Show in Finder"
} else {
    "Show in file manager"
};

pub(crate) fn view(s: &App, k: &Kit, layer: &mut Vec<El>) -> El {
    let action = |label: &str, icon: &'static Icon, shortcut: &str| {
        SidebarRow::new(label)
            .icon(icon)
            .detail(shortcut)
            .height(ACTION)
            .select_only()
    };
    let command = |label: &str, icon: &'static Icon, shortcut: &str, command: &'static str| {
        action(label, icon, shortcut)
            .on_select(move |s: &mut App, _| s.command(command))
            .build(k)
            .key(command)
    };
    let mut sidebar = Sidebar::new().label("Projects");
    if let Some(notice) = &s.projects.notice {
        sidebar = sidebar.footer(notice_line(notice, k));
    }
    if matches!(s.stage, Stage::Session(_)) {
        let new = action("New session", &glyphs::PLUS, "⌘N")
            .on_select(|s: &mut App, _| s.new_session())
            .build(k)
            .key("new-session");
        sidebar = sidebar
            .header(new)
            .footer(command("Connect a provider", &icons::PLUG, "", "/connect"))
            .footer(command(
                "Control from another device",
                &icons::DEVICE,
                "",
                "/remote",
            ))
            .footer(command("Settings", &icons::GEAR, "⌘,", "/settings"));
    }
    let open = action("Open project…", &glyphs::FOLDER, "⌘O")
        .on_select(App::choose_project)
        .build(k)
        .key("open-project");
    sidebar = sidebar.header(open);
    if s.projects.count() == 0 {
        return sidebar.build(k);
    }
    let heading = text("Projects")
        .key("projects")
        .font(k.ty.text_xsmall_medium)
        .color(k.c.text_faint)
        .px(8.0)
        .pt(12.0);
    let kit = k.clone();
    let list = sidebar
        .header(heading)
        .row_height(ROW)
        .virtual_rows(
            s.projects.count(),
            |s: &App, index| match s.sidebar_line(index) {
                Some(Line::Project { project, .. }) => format!("project-{}", project.folder).into(),
                Some(Line::Session { session, .. }) => format!("session-{}", session.id).into(),
                Some(Line::Fold { project, .. }) => format!("fold-{}", project.folder).into(),
                None => "".into(),
            },
            move |s: &App, index| {
                s.sidebar_line(index)
                    .map_or_else(el, |line| line_of(line, &kit))
            },
        )
        .build(k);
    project_menu(s, list, k, layer)
}

/// The menu of the project that was clicked with the other button.
fn project_menu(s: &App, list: El, k: &Kit, layer: &mut Vec<El>) -> El {
    let menu = s.projects.menu.as_ref();
    let shown = context_menu("project-menu", list, menu.map(|(_, point)| *point));
    let Some((project, _)) = menu else {
        return shown.build(k, layer);
    };
    let item = |label: &str, icon: &'static Icon, act: fn(&mut App, &std::path::Path, &mut Tx)| {
        let project = project.clone();
        MenuItem::new(label)
            .key(label)
            .icon(icon)
            .on_select_tx(move |s: &mut App, tx| {
                s.projects.menu = None;
                act(s, &project, tx);
            })
    };
    let mut remove = item("Remove from sidebar", &glyphs::EYE_OFF, App::remove_project);
    if s.is_at_work(project) {
        remove = remove
            .aria_disabled(true)
            .description("A session is still at work");
    }
    shown
        .min_width(190.0)
        .item(item("New session", &glyphs::PLUS, |s, project, _| {
            s.start_in(project);
        }))
        .item(item(REVEAL, &glyphs::FOLDER, |_, project, tx| {
            let _ = tx.reveal_path(project);
        }))
        .separator()
        .item(remove)
        .on_close(|s: &mut App| s.projects.menu = None)
        .build(k, layer)
}

/// Says what happened to the list, where the eye already is.
fn notice_line(notice: &Notice, k: &Kit) -> El {
    let undo = notice.removal.as_ref().map(|_| {
        Button::new("Undo")
            .variant(ButtonVariant::Neutral)
            .control_size(ControlSize::Small)
            .on_press(App::undo_removal)
            .build(k)
            .key("undo")
    });
    let color = if undo.is_some() {
        k.c.text_muted
    } else {
        k.c.danger.fg
    };
    row()
        .key("notice")
        .role("status")
        .w_full()
        .min_h(ACTION)
        .pl(8.0)
        .pr(4.0)
        .py(4.0)
        .gap(8.0)
        .items_center()
        .on_hover_change(App::hold_notice)
        .child(
            text(notice.text.clone())
                .font(k.ty.ui)
                .color(color)
                .wrap()
                .grow(1.0)
                .shrink()
                .min_w(0.0),
        )
        .children(undo)
}

fn line_of(line: Line, k: &Kit) -> El {
    match line {
        Line::Project {
            project,
            collapsed,
            mark,
            chosen,
        } => project_row(project, collapsed, mark, chosen, k),
        Line::Session {
            project,
            session,
            open,
            mark,
            deleting: false,
        } => session_row(project, session, open, mark, k),
        Line::Session {
            project,
            session,
            open,
            mark,
            deleting: true,
        } => deletion_row(project, session, open, mark, k),
        Line::Fold { project, all } => {
            let label = if all {
                "Show fewer".into()
            } else {
                format!("Show all {}", project.sessions.len())
            };
            let path = project.path.clone();
            SidebarRow::new(label)
                .title_style(k.ty.small)
                .depth(1)
                .height(ROW)
                .select_only()
                .on_select(move |s: &mut App, _: &mut Tx| s.toggle_all_sessions(&path))
                .build(k)
        }
    }
}

/// The name opens and closes the project. Its button starts a session there.
fn project_row(
    project: &Project,
    collapsed: bool,
    mark: Option<Mark>,
    chosen: bool,
    k: &Kit,
) -> El {
    let path = project.path.clone();
    let row = SidebarRow::new(project.name.clone())
        .icon(if collapsed {
            &glyphs::CHEVRON_RIGHT
        } else {
            &glyphs::CHEVRON_DOWN
        })
        .title_style(k.ty.ui_medium)
        .detail(project.sessions.len().to_string())
        .height(ROW)
        .selected(chosen)
        .select_only()
        .on_select(move |s: &mut App, _: &mut Tx| s.toggle_project(&path));
    let path = project.path.clone();
    let row = match mark {
        Some(mark) => row.status(status(mark, k)),
        None => row.trailing(
            IconButton::new(&glyphs::PLUS)
                .variant(IconButtonVariant::GhostMuted)
                .control_size(ControlSize::Small)
                .label("New session here")
                .help("New session here")
                .on_press(move |s: &mut App| s.start_in(&path))
                .build(k)
                .group_opacity(0.0, 1.0),
        ),
    };
    let path = project.path.clone();
    row.build(k)
        .help(project.folder.clone())
        .on_secondary_press(move |s: &mut App, point, _| {
            s.projects.menu = Some((path.clone(), point));
        })
}

fn session_row(
    project: &Project,
    session: &Earlier,
    open: bool,
    mark: Option<Mark>,
    k: &Kit,
) -> El {
    let (path, id) = (project.path.clone(), session.id.clone());
    let row = SidebarRow::new(session.title.clone())
        .depth(1)
        .detail(session.age.clone())
        .height(ROW)
        .selected(open)
        .select_only()
        .on_select(move |s: &mut App, _: &mut Tx| s.go_to(&path, &id));
    let row = match mark {
        Some(mark) => row.status(status(mark, k)),
        None => row,
    };
    let id = session.id.clone();
    row.on_close(move |s: &mut App, _: &mut Tx| s.ask_to_delete(&id))
        .build(k)
}

/// A session's line that asks before it deletes. The button comes out of the ✕,
/// which stays where it is and now means no, as do the rest of the line and
/// leaving it. So a double click on the ✕ deletes nothing.
fn deletion_row(
    project: &Project,
    session: &Earlier,
    open: bool,
    mark: Option<Mark>,
    k: &Kit,
) -> El {
    let label = match mark {
        Some(Mark::Alive | Mark::Running | Mark::Asking) => "Stop & delete",
        Some(Mark::Done) | None => "Delete",
    };
    let (path, id) = (project.path.clone(), session.id.clone());
    // Solid, because this one cannot be taken back.
    let skin = ButtonSkin::for_variant(k, ButtonVariant::Danger)
        .fill(Color::srgb_u8(204, 44, 48))
        .ink(Color::WHITE);
    let delete = Button::new(label)
        .skin(skin)
        .control_size(ControlSize::Small)
        .on_press(move |s: &mut App, tx: &mut Tx| s.delete_session(&path, &id, tx))
        .build(k)
        .key("delete")
        .transition(Transition::offset(14.0, 0.0).combined(Transition::opacity()));
    let id = session.id.clone();
    SidebarRow::new(session.title.clone())
        .depth(1)
        .height(ROW)
        .selected(open)
        .select_only()
        .trailing(delete)
        .on_select(|s: &mut App, _: &mut Tx| {
            s.keep_session();
        })
        .on_close(move |s: &mut App, _: &mut Tx| s.ask_to_delete(&id))
        .build(k)
        .on_hover_change(|s: &mut App, inside, _| {
            if !inside {
                s.keep_session();
            }
        })
}

fn status(mark: Mark, k: &Kit) -> RowStatus {
    match mark {
        Mark::Alive => RowStatus::Other(el().size(6.0, 6.0).radius(3.0).fill(k.c.icon_faint)),
        Mark::Running => RowStatus::Busy,
        Mark::Done => RowStatus::Unread,
        Mark::Asking => RowStatus::Attention,
    }
}
