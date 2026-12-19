//! The sessions of the project, and the way to other projects and settings.

use rune::{El, Icon, Tx, text};
use rune_kit::shell::{RowStatus, Sidebar, SidebarRow};
use rune_kit::{Kit, glyphs};
use yawl::desktop::Earlier;

use crate::{App, Stage, icons};

const ROW: f32 = 32.0;
const ACTION: f32 = 30.0;

pub(crate) fn view(s: &App, k: &Kit) -> El {
    let action = |label: &str, icon: &'static Icon, shortcut: &str, command: &'static str| {
        SidebarRow::new(label)
            .icon(icon)
            .detail(shortcut)
            .height(ACTION)
            .select_only()
            .on_select(move |s: &mut App, _| s.command(command))
            .build(k)
            .key(command)
    };
    let project = SidebarRow::new("Open project…")
        .icon(&glyphs::FOLDER)
        .detail("⌘O")
        .height(ACTION)
        .select_only()
        .on_select(App::choose_project)
        .build(k)
        .key("open-project");
    let sidebar = Sidebar::new().label("Sessions").row_gap(2.0);
    let Stage::Session(session) = &s.stage else {
        return sidebar.header(project).build(k);
    };
    let running = session.is_running();
    let sidebar = sidebar
        .header(action("New session", &glyphs::PLUS, "⌘N", "/new"))
        .header(project)
        .footer(action("Connect a provider", &icons::PLUG, "", "/connect"))
        .footer(action(
            "Control from another device",
            &icons::DEVICE,
            "",
            "/remote",
        ))
        .footer(action("Settings", &icons::GEAR, "⌘,", "/settings"));
    let rows = session
        .earlier()
        .iter()
        .map(|earlier| entry(earlier, running, k));
    if session.earlier().is_empty() {
        return sidebar.build(k);
    }
    let heading = text("Sessions")
        .key("sessions")
        .font(k.ty.text_xsmall_medium)
        .color(k.c.text_faint)
        .px(8.0)
        .pt(12.0)
        .pb(4.0);
    rows.fold(sidebar.child(heading), Sidebar::child).build(k)
}

fn entry(earlier: &Earlier, running: bool, k: &Kit) -> El {
    let id = earlier.id.clone();
    let mut row = SidebarRow::new(earlier.title.clone())
        .detail(earlier.age.trim_end_matches(" ago").to_string())
        .height(ROW)
        .selected(earlier.current)
        .select_only();
    if !earlier.current {
        row = row.on_select(move |s: &mut App, _: &mut Tx| s.resume(&id));
    }
    if running {
        if earlier.current {
            row = row.status(RowStatus::Busy);
        }
    } else {
        let earlier = earlier.clone();
        row = row.on_close(move |s: &mut App, _: &mut Tx| s.deleting = Some(earlier.clone()));
    }
    row.build(k).key(format!("session-{}", earlier.id))
}
