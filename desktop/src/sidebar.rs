//! Every project with its sessions, and the way to settings.

use rune::{El, Icon, Tx, el, text};
use rune_kit::shell::{RowStatus, Sidebar, SidebarRow};
use rune_kit::{ControlSize, IconButton, IconButtonVariant, Kit, glyphs};
use yawl::desktop::{Earlier, Project};

use crate::projects::{Deletion, Line, Mark};
use crate::{App, Stage, icons};

const ROW: f32 = 31.0;
const ACTION: f32 = 30.0;

pub(crate) fn view(s: &App, k: &Kit) -> El {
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
    sidebar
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
        .build(k)
}

fn line_of(line: Line, k: &Kit) -> El {
    match line {
        Line::Project {
            project,
            collapsed,
            mark,
        } => project_row(project, collapsed, mark, k),
        Line::Session {
            project,
            session,
            open,
            mark,
        } => session_row(project, session, open, mark, k),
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
fn project_row(project: &Project, collapsed: bool, mark: Option<Mark>, k: &Kit) -> El {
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
    row.build(k).help(project.folder.clone())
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
    let (path, session) = (project.path.clone(), session.clone());
    let row = match mark {
        // Nothing at work can be deleted.
        Some(mark) => row.status(status(mark, k)),
        None => row.on_close(move |s: &mut App, _: &mut Tx| {
            s.deleting = Some(Deletion {
                project: path.clone(),
                session: session.clone(),
                problem: None,
            });
        }),
    };
    row.build(k)
}

fn status(mark: Mark, k: &Kit) -> RowStatus {
    match mark {
        Mark::Alive => RowStatus::Other(el().size(6.0, 6.0).radius(3.0).fill(k.c.icon_faint)),
        Mark::Running => RowStatus::Busy,
        Mark::Done => RowStatus::Unread,
        Mark::Asking => RowStatus::Attention,
    }
}
