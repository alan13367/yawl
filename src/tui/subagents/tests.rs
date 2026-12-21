use std::sync::Arc;
use std::time::{Duration, Instant};

use super::takeover::*;
use super::*;
use crate::config::UiColor;
use crate::subagent::{
    LiveTool, QueuedSubagentMessage, RunOrigin, SubagentId, SubagentTranscriptItem,
};
use crate::tui::events::MouseKind;
use crate::tui::render::HIDDEN_CURSOR;

fn snapshot() -> SubagentSnapshot {
    let mut snapshot = SubagentSnapshot::new(
        SubagentId::new(1),
        "narrow dashboard row".into(),
        "default".into(),
        "inspect the project".into(),
        "test:model".into(),
        100,
    );
    snapshot.status = SubagentStatus::Running;
    snapshot.context_tokens = 50;
    snapshot
        .transcript
        .push(Arc::new(SubagentTranscriptItem::Assistant(
            "live transcript content".into(),
        )));
    snapshot.queued_messages.push(QueuedSubagentMessage {
        text: "queued private message".into(),
        origin: RunOrigin::PrivateUser,
    });
    snapshot
}

fn state(view: SubagentView) -> ViewState {
    ViewState {
        subagent_snapshots: vec![snapshot()],
        subagent_view: Some(view),
        ..ViewState::test_default()
    }
}

fn takeover(id: &str) -> SubagentView {
    SubagentView::Takeover(Takeover::new(id.into(), false))
}

/// Turns the wheel, and brings back the snapshots that the empty test manager
/// does not have.
fn scroll(view: &mut ViewState, amount: i32) {
    send(view, &mut Editor::default(), Event::MouseScroll(amount));
}

fn send(view: &mut ViewState, editor: &mut Editor, event: Event) {
    let snapshots = view.subagent_snapshots.clone();
    handle_event(view, editor, event);
    view.subagent_snapshots = snapshots;
}

/// Passes `event` to the open dashboard alone, which the empty test manager
/// would otherwise leave without its subagents.
fn press(view: &mut ViewState, event: Event) -> dashboard::Next {
    let Some(SubagentView::Dashboard(mut dashboard)) = view.subagent_view.take() else {
        panic!("the dashboard closed");
    };
    let next = dashboard.handle(view, event);
    view.subagent_view = Some(SubagentView::Dashboard(dashboard));
    next
}

fn numbered(count: u64) -> Vec<SubagentSnapshot> {
    let named = |sequence| {
        let mut snapshot = snapshot();
        snapshot.id = SubagentId::new(sequence);
        snapshot.name = format!("agent {sequence}");
        snapshot
    };
    (1..=count).map(named).collect()
}

fn dashboard(snapshots: Vec<SubagentSnapshot>) -> ViewState {
    let mut view = state(SubagentView::Dashboard(Dashboard::at(&snapshots, None)));
    view.subagent_snapshots = snapshots;
    view
}

fn item_style(width: usize, hide_reasoning: bool) -> ItemStyle {
    ItemStyle {
        width,
        hide_reasoning,
        expanded: false,
        accent: UiColor::WHITE,
    }
}

fn plain(lines: &[String]) -> String {
    lines
        .iter()
        .map(|line| markdown::strip_ansi(line))
        .collect::<Vec<_>>()
        .join("\n")
}

fn long_snapshot(items: usize) -> SubagentSnapshot {
    let mut snapshot = snapshot();
    snapshot.queued_messages.clear();
    snapshot.transcript = (1..=items)
        .map(|index| {
            Arc::new(SubagentTranscriptItem::Assistant(format!(
                "line {index:02}"
            )))
        })
        .collect();
    snapshot
}

#[test]
fn cached_transcript_matches_fresh_render_after_append_eviction_resize_and_hiding() {
    let mut snapshot = long_snapshot(3);
    let mut cache = SnapshotRenderCache::default();
    cache.update(item_style(60, false), &snapshot);
    let retained_line = cache.lines[cache.starts[1]].as_ptr();
    snapshot.transcript.remove(0);
    snapshot
        .transcript
        .push(Arc::new(SubagentTranscriptItem::Reasoning {
            kind: crate::provider::ReasoningKind::Full,
            text: "reasoning".into(),
            duration: None,
        }));
    cache.update(item_style(60, false), &snapshot);
    assert_eq!(
        cache.lines[0].as_ptr(),
        retained_line,
        "surviving entries must reuse rendering"
    );
    for (width, hidden) in [(60, false), (20, false), (20, true), (80, false)] {
        cache.update(item_style(width, hidden), &snapshot);
        let fresh = snapshot
            .transcript
            .iter()
            .flat_map(|item| render_snapshot_item(item, item_style(width, hidden), false))
            .collect::<Vec<_>>();
        assert_eq!(cache.lines, fresh);
    }
    snapshot.transcript.clear();
    cache.update(item_style(80, false), &snapshot);
    assert!(cache.lines.is_empty());
}

#[test]
fn dashboard_does_not_open_without_tracked_subagents() {
    let mut view = state(SubagentView::Dashboard(Dashboard::at(&[], None)));
    // The test manager tracks nothing, so refresh clears the seeded
    // snapshot and the command must not open the dashboard.
    open_dashboard(&mut view);
    assert!(view.subagent_view.is_none());
    assert_eq!(
        empty_dashboard_message(true),
        "No tracked subagents. The dashboard opens once the model spawns one."
    );
    assert_eq!(
        empty_dashboard_message(false),
        "Subagents are off. Enable them with /settings subagents on, then ask the model to spawn one."
    );
}

#[test]
fn dashboard_and_takeover_fit_narrow_terminals() {
    let mut dashboard = state(SubagentView::Dashboard(Dashboard::at(&[], None)));
    let (dashboard_frame, dashboard_cursor) = render(&mut dashboard, &Editor::default(), 20, 8);
    assert_eq!(dashboard_frame.len(), 8);
    assert_eq!(dashboard_cursor, HIDDEN_CURSOR);
    assert!(
        dashboard_frame
            .iter()
            .all(|line| markdown::visible_width(line) <= 20)
    );

    let mut takeover = state(takeover("sa-1"));
    let (takeover_frame, takeover_cursor) = render(&mut takeover, &Editor::default(), 20, 8);
    assert_eq!(takeover_frame.len(), 8);
    assert_eq!(takeover_cursor, (6, 4));
    assert!(
        takeover_frame
            .iter()
            .all(|line| markdown::visible_width(line) <= 20)
    );
    assert!(
        markdown::strip_ansi(&takeover_frame[0]).contains("Subagent"),
        "even a narrow takeover names itself a subagent: {:?}",
        takeover_frame[0]
    );
}

#[test]
fn takeover_arrow_keys_pin_and_step_the_transcript() {
    let mut view = state(takeover("sa-1"));
    view.subagent_snapshots = vec![long_snapshot(30)];
    let mut editor = Editor::default();
    let (tail, _) = render(&mut view, &editor, 80, 12);

    // handle_event refreshes snapshots from the (empty) test manager, so
    // restore the snapshot after each event like a live run would.
    handle_event(&mut view, &mut editor, Event::Key(Key::Up));
    view.subagent_snapshots = vec![long_snapshot(30)];
    assert!(matches!(
        &view.subagent_view,
        Some(SubagentView::Takeover(view)) if view.is_pinned()
    ));
    let (stepped, _) = render(&mut view, &editor, 80, 12);
    assert_eq!(
        stepped[2..8],
        tail[1..7],
        "Up must shift the window one line toward earlier content"
    );

    handle_event(&mut view, &mut editor, Event::Key(Key::Down));
    view.subagent_snapshots = vec![long_snapshot(30)];
    let (resumed, _) = render(&mut view, &editor, 80, 12);
    assert_eq!(
        resumed[1..8],
        tail[1..8],
        "stepping back to the tail window must restore the same lines"
    );
    assert!(matches!(
        &view.subagent_view,
        Some(SubagentView::Takeover(view)) if !view.is_pinned()
    ));
}

#[test]
fn takeover_pinned_scrolling_freezes_and_resumes_at_the_bottom() {
    let mut view = state(takeover("sa-1"));
    view.subagent_snapshots = vec![long_snapshot(30)];
    let editor = Editor::default();
    let (before, _) = render(&mut view, &editor, 80, 12);

    scroll(&mut view, 2);
    let (pinned, _) = render(&mut view, &editor, 80, 12);
    assert_ne!(before[1..8], pinned[1..8], "pinning must move the window");

    // Streaming output appends below the pinned window.
    if let Some(snapshot) = view.subagent_snapshots.first_mut() {
        snapshot
            .transcript
            .push(Arc::new(SubagentTranscriptItem::Assistant(
                "newly generated tail".into(),
            )));
    }
    let (frozen, _) = render(&mut view, &editor, 80, 12);
    assert_eq!(
        pinned[1..8],
        frozen[1..8],
        "pinned window must hold still while output streams"
    );

    // Returning to the bottom releases the pin and follows again.
    scroll(&mut view, -2);
    let (resumed, _) = render(&mut view, &editor, 80, 12);
    assert_ne!(frozen[1..8], resumed[1..8]);
    assert!(resumed.iter().any(|line| line.contains("newly generated")));
    assert!(matches!(
        &view.subagent_view,
        Some(SubagentView::Takeover(view)) if !view.is_pinned()
    ));
}

#[test]
fn steers_name_their_sender_and_show_when_they_were_delivered() {
    let mut snapshot = snapshot();
    snapshot.queued_messages.clear();
    snapshot
        .transcript
        .push(Arc::new(SubagentTranscriptItem::Steer {
            text: "focus on the parser".into(),
            private: true,
        }));
    snapshot.pending_steers.push(QueuedSubagentMessage {
        text: "also check the lexer".into(),
        origin: RunOrigin::Model,
    });
    let style = item_style(80, false);
    let delivered = plain(&render_snapshot_item(
        snapshot.transcript.last().expect("steer item"),
        style,
        false,
    ));
    assert!(
        delivered.starts_with("✓ Steer from you · delivered"),
        "{delivered}"
    );
    assert!(delivered.contains("focus on the parser"));
    assert!(!delivered.contains("[steer]"));

    let tail = plain(&render_snapshot_tail(&snapshot, style, false, 0));
    assert!(
        tail.contains("Steer 1 from orchestrator · waiting for a safe boundary"),
        "{tail}"
    );
    assert!(!tail.contains("[steering]"));
}

#[test]
fn takeover_header_and_composer_identify_the_subagent() {
    let mut view = state(takeover("sa-1"));
    let (frame, _) = render(&mut view, &Editor::default(), 100, 20);
    let header = markdown::strip_ansi(&frame[0]);
    assert!(header.contains(" Subagent  narrow dashboard row · sa-1 · test:model"));
    assert!(
        header.trim_end().ends_with("running · 0s · 50% ctx"),
        "{header}"
    );
    assert_eq!(markdown::visible_width(&frame[0]), 100);
    let border = frame
        .iter()
        .map(|line| markdown::strip_ansi(line))
        .find(|line| line.starts_with('┌'))
        .expect("composer border");
    assert!(border.contains(" Steer narrow dashboard row "), "{border}");
    let body = plain(&frame);
    assert!(body.contains("From orchestrator") || body.contains("Queued 1 from you"));
    assert!(body.contains("Queued 1 from you · runs after the current turn"));

    view.subagent_snapshots[0].status = SubagentStatus::Done;
    view.subagent_snapshots[0].latest_outcome = Some(RunOutcome::Completed);
    view.subagent_snapshots[0].queued_messages.clear();
    view.subagent_snapshots[0].requests = 3;
    let (settled, _) = render(&mut view, &Editor::default(), 100, 20);
    let body = plain(&settled);
    assert!(body.contains(" Message narrow dashboard row "), "{body}");
    assert!(body.contains("✓ Done · 0s · 3 requests"), "{body}");
    assert!(markdown::strip_ansi(&settled[0]).contains("completed"));
}

#[test]
fn thinking_collapses_to_a_tag_until_ctrl_o_expands_the_takeover() {
    let mut view = state(takeover("sa-1"));
    let mut snapshot = long_snapshot(1);
    snapshot
        .transcript
        .push(Arc::new(SubagentTranscriptItem::Reasoning {
            kind: crate::provider::ReasoningKind::Full,
            text: "secret plan".into(),
            duration: Some(Duration::from_millis(4_200)),
        }));
    view.subagent_snapshots = vec![snapshot.clone()];
    let mut editor = Editor::default();
    let (collapsed, _) = render(&mut view, &editor, 80, 20);
    let body = plain(&collapsed);
    assert!(body.contains("+ Thought: 4.2s"), "{body}");
    assert!(!body.contains("secret plan"));

    handle_event(&mut view, &mut editor, Event::Key(Key::Ctrl('o')));
    view.subagent_snapshots = vec![snapshot];
    let (expanded, _) = render(&mut view, &editor, 80, 20);
    let body = plain(&expanded);
    assert!(body.contains("- Thought: 4.2s"), "{body}");
    assert!(body.contains("secret plan"));
    assert!(body.contains("Ctrl+O collapse"));
}

#[test]
fn live_tail_shows_a_spinner_only_without_other_progress() {
    let mut snapshot = long_snapshot(1);
    snapshot.current_activity = "sending".into();
    let style = item_style(80, false);
    assert!(plain(&render_snapshot_tail(&snapshot, style, false, 0)).contains("Waiting…"));

    snapshot.current_activity = "running shell".into();
    snapshot.current_tool = Some(Arc::new(LiveTool {
        name: "shell".into(),
        arguments: r#"{"command":"cargo test"}"#.into(),
        started: Instant::now(),
    }));
    let running = plain(&render_snapshot_tail(&snapshot, style, false, 0));
    assert!(running.contains("$ cargo test  [running"), "{running}");
    assert!(!running.contains("Waiting…"));

    snapshot.current_tool = None;
    snapshot.status = SubagentStatus::Queued;
    let queued = plain(&render_snapshot_tail(&snapshot, style, false, 0));
    assert!(queued.contains("Queued · starts when a running subagent settles"));
}

#[test]
fn tool_output_keeps_its_lines_in_the_takeover() {
    let item = SubagentTranscriptItem::Tool {
        name: "shell".into(),
        arguments: r#"{"command":"ls"}"#.into(),
        output: "first\nsecond".into(),
        is_error: false,
    };
    let lines = render_snapshot_item(&item, item_style(60, false), false)
        .iter()
        .map(|line| markdown::strip_ansi(line).trim().to_string())
        .collect::<Vec<_>>();
    assert!(lines.iter().any(|line| line == "first"), "{lines:#?}");
    assert!(lines.iter().any(|line| line == "second"), "{lines:#?}");
}

fn click(view: &mut ViewState, editor: &mut Editor, row: usize) {
    for kind in [MouseKind::Press, MouseKind::Release] {
        handle_event(
            view,
            editor,
            Event::Mouse(crate::tui::events::MouseEvent {
                kind,
                column: 4,
                row,
            }),
        );
    }
}

fn row_of(frame: &[String], needle: &str) -> usize {
    frame
        .iter()
        .position(|line| markdown::strip_ansi(line).contains(needle))
        .unwrap_or_else(|| panic!("{needle:?} missing from {:#?}", plain(frame)))
}

#[test]
fn clicking_a_thinking_tag_or_tool_card_toggles_only_that_item() {
    let mut view = state(takeover("sa-1"));
    let mut snapshot = long_snapshot(1);
    for item in [
        SubagentTranscriptItem::Reasoning {
            kind: crate::provider::ReasoningKind::Full,
            text: "first plan".into(),
            duration: Some(Duration::from_secs(1)),
        },
        SubagentTranscriptItem::Tool {
            name: "shell".into(),
            arguments: r#"{"command":"seq 20"}"#.into(),
            output: (1..=20)
                .map(|line| format!("out {line}"))
                .collect::<Vec<_>>()
                .join("\n"),
            is_error: false,
        },
        SubagentTranscriptItem::Reasoning {
            kind: crate::provider::ReasoningKind::Full,
            text: "second plan".into(),
            duration: Some(Duration::from_secs(2)),
        },
    ] {
        snapshot.transcript.push(Arc::new(item));
    }
    let mut editor = Editor::default();
    let render_frame = |view: &mut ViewState, editor: &Editor| {
        view.subagent_snapshots = vec![snapshot.clone()];
        render(view, editor, 80, 60).0
    };

    let frame = render_frame(&mut view, &editor);
    assert!(!plain(&frame).contains("first plan"));
    click(&mut view, &mut editor, row_of(&frame, "+ Thought: 1.0s"));
    let frame = render_frame(&mut view, &editor);
    let body = plain(&frame);
    assert!(body.contains("first plan"), "{body}");
    assert!(
        !body.contains("second plan"),
        "only the clicked block expands"
    );

    // Reasoning text is not a toggle target; only its tag row is.
    click(&mut view, &mut editor, row_of(&frame, "first plan"));
    let frame = render_frame(&mut view, &editor);
    assert!(plain(&frame).contains("first plan"));

    assert!(!plain(&frame).contains("out 20"));
    click(&mut view, &mut editor, row_of(&frame, "out 2"));
    let frame = render_frame(&mut view, &editor);
    assert!(
        plain(&frame).contains("out 20"),
        "tool cards expand from any row"
    );

    click(&mut view, &mut editor, row_of(&frame, "- Thought: 1.0s"));
    let frame = render_frame(&mut view, &editor);
    assert!(
        !plain(&frame).contains("first plan"),
        "a second click collapses"
    );
}

#[test]
fn clicking_the_live_thinking_tag_expands_it_and_keeps_it_open_once_settled() {
    let mut view = state(takeover("sa-1"));
    let mut snapshot = long_snapshot(1);
    snapshot.live_reasoning = "streaming plan".into();
    snapshot.live_reasoning_kind = Some(crate::provider::ReasoningKind::Full);
    snapshot.live_reasoning_started = Some(Instant::now());
    view.subagent_snapshots = vec![snapshot.clone()];
    let mut editor = Editor::default();
    let (frame, _) = render(&mut view, &editor, 80, 30);
    assert!(!plain(&frame).contains("streaming plan"));
    click(&mut view, &mut editor, row_of(&frame, "Thinking"));
    view.subagent_snapshots = vec![snapshot.clone()];
    let (frame, _) = render(&mut view, &editor, 80, 30);
    assert!(
        plain(&frame).contains("streaming plan"),
        "{}",
        plain(&frame)
    );

    snapshot.live_reasoning.clear();
    snapshot.live_reasoning_kind = None;
    snapshot
        .transcript
        .push(Arc::new(SubagentTranscriptItem::Reasoning {
            kind: crate::provider::ReasoningKind::Full,
            text: "streaming plan".into(),
            duration: Some(Duration::from_secs(3)),
        }));
    view.subagent_snapshots = vec![snapshot];
    let (frame, _) = render(&mut view, &editor, 80, 30);
    let body = plain(&frame);
    assert!(body.contains("- Thought: 3.0s"), "{body}");
    assert!(body.contains("streaming plan"));
}

#[test]
fn ticks_animate_the_takeover_and_every_wheel_step_scrolls() {
    let mut view = state(takeover("sa-1"));
    let mut editor = Editor::default();
    let before = view.spinner_tick;
    handle_event(&mut view, &mut editor, Event::Tick);
    assert_eq!(view.spinner_tick, before + 1);

    view.subagent_snapshots = vec![long_snapshot(30)];
    let (tail, _) = render(&mut view, &editor, 80, 12);
    handle_event(&mut view, &mut editor, Event::MouseScroll(1));
    view.subagent_snapshots = vec![long_snapshot(30)];
    let (stepped, _) = render(&mut view, &editor, 80, 12);
    assert_eq!(
        stepped[2..8],
        tail[1..7],
        "a one-row wheel step (Ctrl+wheel, touch) moves one line"
    );
}

#[test]
fn the_dashboard_says_what_each_subagent_does_and_how_it_ended() {
    let mut snapshots = numbered(3);
    snapshots[0].current_tool = Some(Arc::new(LiveTool {
        name: "shell".into(),
        arguments: r#"{"command":"cargo test"}"#.into(),
        started: Instant::now(),
    }));
    snapshots[1].status = SubagentStatus::Failed;
    snapshots[1].latest_outcome = Some(RunOutcome::Failed);
    snapshots[1].error = "HTTP 400: no such model".into();
    snapshots[2].status = SubagentStatus::Done;
    snapshots[2].latest_outcome = Some(RunOutcome::Interrupted);
    let mut view = dashboard(snapshots);
    let (frame, _) = render(&mut view, &Editor::default(), 110, 30);
    let body = plain(&frame);
    let line = |name: &str| {
        let shown = body
            .lines()
            .find(|line| line.contains(name) && line.contains('■'));
        shown.unwrap_or_else(|| panic!("{name} missing from {body}"))
    };
    assert!(line("agent 1").contains("Running cargo test"), "{body}");
    assert!(
        line("agent 2").contains("HTTP 400: no such model"),
        "{body}"
    );
    assert!(line("agent 3").contains("interrupted"), "{body}");
    assert!(body.contains("Task    inspect the project"), "{body}");
    assert!(body.contains("agent 1 · sa-1 · test:model"), "{body}");
    assert!(
        body.contains("50% of 100 context tokens · 1 message queued"),
        "{body}"
    );
    assert!(
        frame
            .iter()
            .all(|line| markdown::visible_width(line) == 110)
    );
}

#[test]
fn every_dashboard_size_keeps_its_borders_and_the_selected_row() {
    for columns in 20..130 {
        for rows in [8, 12, 20, 40] {
            let mut view = dashboard(numbered(9));
            press(&mut view, Event::Key(Key::End));
            let (frame, _) = render(&mut view, &Editor::default(), columns, rows);
            assert_eq!(frame.len(), rows, "{columns}x{rows}");
            assert!(
                frame
                    .iter()
                    .all(|line| markdown::visible_width(line) == columns),
                "{columns}x{rows}: {}",
                plain(&frame)
            );
            assert!(
                plain(&frame).contains('›'),
                "{columns}x{rows}: {}",
                plain(&frame)
            );
        }
    }
}

#[test]
fn a_click_selects_a_subagent_and_a_second_click_opens_it() {
    let mut view = dashboard(numbered(4));
    let editor = Editor::default();
    let (frame, _) = render(&mut view, &editor, 100, 40);
    let row = frame
        .iter()
        .position(|line| line.contains("agent 3"))
        .expect("the third row");
    let click = Event::Mouse(crate::tui::events::MouseEvent {
        kind: MouseKind::Press,
        column: 20,
        row,
    });
    assert!(matches!(
        press(&mut view, click.clone()),
        dashboard::Next::Stay
    ));
    let (frame, _) = render(&mut view, &editor, 100, 40);
    let marked = frame.iter().find(|line| line.contains('›'));
    assert!(marked.expect("a selected row").contains("agent 3"));
    let next = press(&mut view, click);
    assert!(matches!(next, dashboard::Next::Open(id) if id == "sa-3"));
}

#[test]
fn arrows_move_between_subagents_only_while_nothing_is_typed() {
    let mut view = state(takeover("sa-1"));
    view.subagent_snapshots = numbered(3);
    let mut editor = Editor::default();
    let open = |view: &ViewState| match &view.subagent_view {
        Some(SubagentView::Takeover(takeover)) => takeover.id().to_string(),
        _ => panic!("the takeover closed"),
    };
    let (frame, _) = render(&mut view, &editor, 110, 20);
    assert!(plain(&frame).contains("Subagent 1/3"));
    assert!(plain(&frame).contains("←→ other agents"));
    send(&mut view, &mut editor, Event::Key(Key::Left));
    assert_eq!(open(&view), "sa-3");
    send(&mut view, &mut editor, Event::Key(Key::Right));
    assert_eq!(open(&view), "sa-1");
    send(&mut view, &mut editor, Event::Key(Key::Char('a')));
    send(&mut view, &mut editor, Event::Key(Key::Right));
    assert_eq!(
        (open(&view).as_str(), editor.text().as_str()),
        ("sa-1", "a")
    );
}

#[test]
fn a_refused_message_goes_back_to_the_composer_with_the_reason() {
    let mut view = state(takeover("sa-1"));
    let mut editor = Editor::default();
    editor.set_text("look at the lexer", 17);
    send(&mut view, &mut editor, Event::Key(Key::Enter));
    assert_eq!(editor.text(), "look at the lexer");
    let (frame, _) = render(&mut view, &editor, 100, 20);
    let hint = markdown::strip_ansi(frame.last().expect("the hint line"));
    assert!(hint.contains("Not sent: "), "{hint}");
    assert!(
        view.chat.transcript.is_empty(),
        "a notice there would hide behind this view"
    );
    send(&mut view, &mut editor, Event::Key(Key::Left));
    let (frame, _) = render(&mut view, &editor, 100, 20);
    assert!(!plain(&frame).contains("Not sent"));
}

#[test]
fn key_hints_give_way_to_the_ones_that_matter() {
    let mut view = state(takeover("sa-1"));
    view.subagent_snapshots = numbered(2);
    for columns in 40..120 {
        let (frame, _) = render(&mut view, &Editor::default(), columns, 20);
        let hint = markdown::strip_ansi(frame.last().expect("the hint line"));
        assert!(hint.contains("Esc back"), "{columns}: {hint}");
        assert!(hint.contains("Ctrl+C stop"), "{columns}: {hint}");
    }
}

#[test]
fn a_log_keeps_its_indexes_as_old_items_leave_and_live_ones_settle() {
    use crate::desktop::{Entry, Step};
    use window::SubagentLog;

    let mut snapshot = long_snapshot(2);
    snapshot.dropped_items = 5;
    snapshot
        .transcript
        .push(Arc::new(SubagentTranscriptItem::User {
            text: "Do this".into(),
            private: false,
        }));
    snapshot.live_assistant = "so far".into();
    let log = SubagentLog::from_snapshot(snapshot, true);
    assert_eq!((log.first_entry(), log.entry_count()), (5, 9));
    assert!(log.entry(4).is_none() && log.step(9).is_none());
    assert_eq!(log.step(5), Some((Step::Answer, false)));
    assert_eq!(log.entry(7), Some(Entry::Instruction("Do this".into())));
    assert_eq!(log.step(8), Some((Step::Answer, true)));
    let streaming = log.entry(8);
    assert!(
        matches!(&streaming, Some(Entry::Assistant { text, streaming: true }) if text == "so far"),
        "{streaming:?}"
    );
}

#[test]
fn an_interrupt_asks_about_the_shown_subagent_alone() {
    let mut editor = Editor::default();
    let mut view = state(takeover("sa-1"));
    let snapshots = view.subagent_snapshots.clone();
    assert!(handle_interrupt(&mut view, &mut editor));
    view.subagent_snapshots = snapshots;
    let (frame, _) = render(&mut view, &editor, 100, 20);
    assert!(plain(&frame).contains("Stop this run?"));
    view.subagent_view = None;
    assert!(
        !handle_interrupt(&mut view, &mut editor),
        "the turn gets it"
    );
}
