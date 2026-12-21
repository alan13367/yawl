//! Focused tests for the corresponding TUI responsibility.

use super::*;

#[test]
fn new_and_clear_are_new_session_commands() {
    let command = |text: &str| super::commands::parse_command(text).and_then(|typed| typed.command);
    assert_eq!(command("/new"), Some(Command::New));
    assert_eq!(command("/clear"), Some(Command::New));
    assert_eq!(command("/compact"), Some(Command::Compact));
}

#[test]
fn init_accepts_no_arguments_and_keeps_the_literal_command() {
    let input = super::commands::init("").expect("bare init should run");
    assert_eq!(input.text, "/init");
    assert!(input.images.is_empty());
    assert_eq!(
        super::commands::init("replace").unwrap_err(),
        "Usage: /init"
    );
}

#[test]
fn goal_submission_expands_long_pastes_for_the_agent() {
    let mut editor = Editor::default();
    let pasted = "goal detail ".repeat(50);
    editor.paste(&pasted);
    let placeholder = editor.text();

    let (agent_argument, displayed) = prepare_goal_submission(&editor, &placeholder);

    assert_eq!(agent_argument, pasted);
    assert_eq!(displayed, pasted);
}

#[test]
fn shell_submissions_start_a_shell_job() {
    let root = crate::test_support::unique_temp_dir("tui-shell-command");
    let agent = super::test_support::agent_in(&root);
    let mut state = ViewState::from_agent(&agent);
    let mut editor = Editor::default();

    editor.paste("!echo hello");
    let EditAction::Submit(input) = editor.handle_key(Key::Enter) else {
        panic!("expected a submission");
    };
    assert!(matches!(
        handle_shell_submission(&mut editor, &input, &mut state),
        Some(Submitted::Start(Job::Shell { script })) if script == "echo hello"
    ));

    // An empty command is noticed and restored to the draft instead.
    editor.paste("!");
    let EditAction::Submit(input) = editor.handle_key(Key::Enter) else {
        panic!("expected a submission");
    };
    assert!(matches!(
        handle_shell_submission(&mut editor, &input, &mut state),
        Some(Submitted::Handled)
    ));
    assert_eq!(editor.text(), "!");
    assert!(
        state
            .chat
            .transcript
            .entries()
            .iter()
            .any(|entry| matches!(entry, Entry::Notice(text) if text.contains("after !")))
    );

    // Ordinary prompts are left to the rest of the submission flow, and so
    // is a `!` after spaces: the composer did not show it as shell mode.
    for prompt in ["a plain prompt", "  !echo hi"] {
        editor.clear();
        editor.paste(prompt);
        assert!(!editor.shell_mode());
        let EditAction::Submit(input) = editor.handle_key(Key::Enter) else {
            panic!("expected a submission");
        };
        assert!(handle_shell_submission(&mut editor, &input, &mut state).is_none());
    }

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn turning_the_browser_on_without_one_offers_the_download() {
    let root = crate::test_support::unique_temp_dir("tui-browser-setting");
    let mut agent = super::test_support::agent_in(&root);
    let mut state = ViewState::from_agent(&agent);
    // A browser installed on this machine is found from any home directory.
    let missing = crate::tools::browser::find(&agent.config().home_dir).is_none();

    assert!(settings(&mut agent, "browser on", &mut state));
    assert!(agent.config().browser);
    assert_eq!(state.picker.is_some(), missing);

    super::commands::activate_picker_action(
        &mut agent,
        &mut state,
        super::picker::PickerAction::DownloadBrowser,
    );
    assert!(state.pending_browser_download);

    state.picker = None;
    assert!(settings(&mut agent, "browser off", &mut state));
    assert!(!agent.config().browser);
    assert!(state.picker.is_none());
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn direct_web_settings_apply_and_validate() {
    let root = crate::test_support::unique_temp_dir("tui-web-settings");
    let mut agent = super::test_support::agent_in(&root);
    let mut state = ViewState::from_agent(&agent);

    assert!(settings(&mut agent, "web_browsing on", &mut state));
    assert!(settings(
        &mut agent,
        "web_search_provider brave",
        &mut state
    ));
    assert!(settings(
        &mut agent,
        "web_fetch_max_chars 12345",
        &mut state
    ));
    assert!(settings(
        &mut agent,
        "brave_api_key test-secret",
        &mut state
    ));
    assert!(settings(
        &mut agent,
        "searxng_url http://localhost:8080",
        &mut state
    ));
    assert_eq!(
        agent.config().searxng_url.as_deref(),
        Some("http://localhost:8080")
    );
    assert!(settings(&mut agent, "searxng_url -", &mut state));
    assert_eq!(agent.config().searxng_url, None);
    assert!(settings(&mut agent, "web_search_fallback off", &mut state));
    assert!(!agent.config().web_search_fallback);
    assert!(agent.config().web_browsing);
    assert_eq!(
        agent.config().web_search_provider,
        crate::config::WebSearchProvider::Brave
    );
    assert_eq!(agent.config().web_fetch_max_chars, 12_345);
    assert_eq!(agent.config().brave_api_key.as_deref(), Some("test-secret"));
    assert!(
        state.chat.transcript.entries().is_empty(),
        "successful configuration changes should not add system notices"
    );
    assert!(!settings(
        &mut agent,
        "web_fetch_max_chars 50001",
        &mut state
    ));
    assert!(!settings(&mut agent, "searxng_url nope", &mut state));

    activate_picker_action(&mut agent, &mut state, PickerAction::OpenWebSearchProviders);
    assert_eq!(
        state.picker.as_ref().map(|picker| picker.items.len()),
        Some(4)
    );
    activate_picker_action(
        &mut agent,
        &mut state,
        PickerAction::SetWebSearchProvider(crate::config::WebSearchProvider::Firecrawl),
    );
    assert_eq!(
        agent.config().web_search_provider,
        crate::config::WebSearchProvider::Firecrawl
    );
    assert_eq!(state.picker.as_ref().map(|picker| picker.selected), Some(1));

    activate_picker_action(
        &mut agent,
        &mut state,
        PickerAction::SetWebSearchFallback(true),
    );
    assert!(agent.config().web_search_fallback);
    let picker = state.picker.as_ref().expect("settings picker");
    assert_eq!(picker.items[picker.selected].label, "Search fallback");

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn status_bar_editor_discards_drafts_and_saves_once() {
    let root = crate::test_support::unique_temp_dir("tui-status-settings");
    let mut agent = super::test_support::agent_in(&root);
    let mut state = ViewState::from_agent(&agent);

    activate_picker_action(
        &mut agent,
        &mut state,
        PickerAction::OpenStatusBarEditor { selected: 0 },
    );
    state
        .status_bar_draft
        .as_mut()
        .expect("editor should create a draft")
        .items
        .clear();
    activate_picker_action(&mut agent, &mut state, PickerAction::CancelStatusBarEditor);
    assert!(state.status_bar_draft.is_none());
    assert_eq!(
        agent.config().status_bar,
        crate::config::StatusBarConfig::default()
    );
    assert!(!agent.config().global_config_path().exists());

    activate_picker_action(
        &mut agent,
        &mut state,
        PickerAction::OpenStatusBarEditor { selected: 0 },
    );
    let draft = state
        .status_bar_draft
        .as_mut()
        .expect("editor should create a second draft");
    draft.items.clear();
    draft.style = crate::config::StatusBarStyle::Plain;
    activate_picker_action(&mut agent, &mut state, PickerAction::SaveStatusBar);

    assert!(agent.config().status_bar.items.is_empty());
    assert!(state.status_bar.items.is_empty());
    assert!(state.status_bar_draft.is_none());
    let saved: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(agent.config().global_config_path())
            .expect("saved config should be readable"),
    )
    .expect("saved config should be JSON");
    assert_eq!(saved["status_bar"]["style"], "plain");

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn queue_editor_removes_a_selected_message_and_keeps_the_rest() {
    let mut state = ViewState {
        chat: Chat {
            queued_inputs: ["first".into(), "second".into()].into(),
            ..Chat::test_default()
        },
        ..ViewState::test_default()
    };
    open_queue_picker(&mut state);
    let mut editor = Editor::default();

    let action = take_picker_action(&mut state, &mut editor, Key::Char('d'));
    let remaining = action.and_then(|action| handle_queue_picker_action(&mut state, action));

    assert!(remaining.is_none());
    assert_eq!(
        state.chat.queued_inputs,
        std::collections::VecDeque::from(["second".into()])
    );
    assert!(state.picker.is_some());
    assert_eq!(state.chat.activity, "removed queued message 1");

    state.chat.queued_inputs.push_back("third".into());
    open_queue_picker(&mut state);
    assert!(take_picker_action(&mut state, &mut editor, Key::Char('e')).is_none());
    assert_eq!(editor.text(), "second");
    editor.clear();
    editor.paste("edited second");
    let action = take_picker_action(&mut state, &mut editor, Key::Enter)
        .expect("saving a queue edit returns an action");
    assert!(handle_queue_picker_action(&mut state, action).is_none());
    assert_eq!(state.chat.queued_inputs[0].text, "edited second");

    let action = take_picker_action(&mut state, &mut editor, Key::Char('J'))
        .expect("queue reorder returns an action");
    assert!(handle_queue_picker_action(&mut state, action).is_none());
    assert_eq!(
        state.chat.queued_inputs,
        std::collections::VecDeque::from(["third".into(), "edited second".into()])
    );

    let send = take_picker_action(&mut state, &mut editor, Key::Enter)
        .expect("Enter requests immediate delivery");
    let PickerAction::SendQueued(index) = send else {
        panic!("queue Enter should request immediate delivery");
    };
    state.chat.queue_paused = true;
    assert!(super::commands::promote_queued(&mut state, index));
    assert!(!state.chat.queue_paused);
    assert_eq!(state.chat.queued_inputs[0].text, "edited second");

    state.chat.queued_inputs.clear();
    editor.insert_image(crate::chat::StagedImage {
        id: 1,
        path: "/unused/image.png".into(),
        media_type: "image/png".into(),
    });
    let EditAction::Queue(input) = editor.queue() else {
        panic!("expected queued image");
    };
    state.chat.queued_inputs.push_back(input);
    open_queue_picker(&mut state);
    assert!(take_picker_action(&mut state, &mut editor, Key::Char('e')).is_none());
    editor.handle_key(Key::Home);
    editor.paste("caption ");
    let action = take_picker_action(&mut state, &mut editor, Key::Enter)
        .expect("saving a queue edit returns an action");
    assert!(handle_queue_picker_action(&mut state, action).is_none());
    assert_eq!(state.chat.queued_inputs[0].text, "caption [Image #1]");
    assert!(state.chat.queued_inputs[0].has_images());

    assert!(take_picker_action(&mut state, &mut editor, Key::Char('e')).is_none());
    editor.handle_key(Key::End);
    editor.handle_key(Key::Backspace);
    editor.paste("[Image #1]");
    let action = take_picker_action(&mut state, &mut editor, Key::Enter)
        .expect("saving a queue edit returns an action");
    assert!(handle_queue_picker_action(&mut state, action).is_none());
    assert_eq!(state.chat.queued_inputs[0].text, "caption [Image #1]");
    assert!(!state.chat.queued_inputs[0].has_images());

    let long = "queued paste ".repeat(40);
    assert!(take_picker_action(&mut state, &mut editor, Key::Char('e')).is_none());
    editor.paste(&long);
    let action = take_picker_action(&mut state, &mut editor, Key::Enter)
        .expect("saving a queue edit returns an action");
    assert!(handle_queue_picker_action(&mut state, action).is_none());
    assert_eq!(
        state.chat.queued_inputs[0].text,
        format!("caption [Image #1]{long}"),
        "queue edits expand long pastes like other queued messages"
    );
    state.picker = None;
    editor.handle_key(Key::Up);
    assert_eq!(
        editor.text(),
        "[Image #1]",
        "queue edits must not become new prompt history"
    );
}

#[test]
fn resume_picker_is_scoped_but_explicit_ids_search_other_projects() {
    let root = crate::test_support::unique_temp_dir("tui-resume-picker");
    let config = Config {
        model: Some("claude".into()),
        home_dir: root.join("home/.yawl"),
        project_dir: root.join("project/.yawl"),
        ..Config::test_default()
    };
    let cwd = crate::config::working_dir();
    let dirs = config.session_dirs(&cwd);
    let mut session = crate::session::Session::create(&dirs.project, &cwd, "claude")
        .expect("test session should be created");
    let session_id = session.id.clone();
    session
        .append_message(crate::provider::Message::user("fix the bug"))
        .expect("message should append");
    // A mid-session switch is what the picker and resume must report.
    session
        .append_model_switch("openai-codex:gpt-5.6-sol")
        .expect("model switch should append");
    let other_dir = config.sessions_dir().join("projects/other");
    std::fs::create_dir_all(&other_dir).expect("other project directory should be created");
    std::fs::write(
        other_dir.join("other-session.jsonl"),
        r#"{"type":"meta","id":"other-session","created_unix":1,"cwd":"/other","model":"claude"}"#,
    )
    .expect("other project session should be written");

    let mut agent = Agent::new(config, "claude".into(), session);
    let mut state = ViewState::from_agent(&agent);

    open_resume_picker(&agent, &mut state);
    let picker = state.picker.as_ref().expect("picker should be open");
    assert_eq!(picker.items.len(), 1);
    assert_eq!(picker.items[0].label, "fix the bug");
    assert_eq!(
        picker.items[0].description,
        format!("openai-codex:gpt-5.6-sol · {session_id}")
    );

    resume(&mut agent, "other-session", &mut state);
    assert_eq!(agent.session_id(), "other-session");
    // The other log never switched, so its header model is restored.
    assert_eq!(agent.model(), "claude");
    assert_eq!(state.chat.model, "claude");

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn welcome_details_are_only_gathered_for_an_empty_transcript() {
    let root = crate::test_support::unique_temp_dir("tui-welcome-lazy");
    let config = Config {
        model: Some("claude".into()),
        home_dir: root.join("home/.yawl"),
        project_dir: root.join("project/.yawl"),
        ..Config::test_default()
    };
    let cwd = crate::config::working_dir();
    let dirs = config.session_dirs(&cwd);
    let mut used = crate::session::Session::create(&dirs.project, &cwd, "claude")
        .expect("used session should be created");
    let used_id = used.id.clone();
    used.append_message(crate::provider::Message::user("hello"))
        .expect("message should append");
    drop(used);
    let empty = crate::session::Session::create(&dirs.project, &cwd, "claude")
        .expect("empty session should be created");
    let mut agent = Agent::new(config, "claude".into(), empty);

    let mut state = ViewState::from_agent(&agent);
    assert_ne!(state.welcome, Default::default());

    resume(&mut agent, &used_id, &mut state);
    assert_eq!(state.welcome, Default::default());

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn resume_picker_deletes_the_selected_session() {
    let root = crate::test_support::unique_temp_dir("tui-resume-delete");
    let config = Config {
        model: Some("claude".into()),
        home_dir: root.join("home/.yawl"),
        project_dir: root.join("project/.yawl"),
        ..Config::test_default()
    };
    let cwd = crate::config::working_dir();
    let dirs = config.session_dirs(&cwd);
    let mut keep = crate::session::Session::create(&dirs.project, &cwd, "claude")
        .expect("keep session should be created");
    keep.append_message(crate::provider::Message::user("keep me"))
        .expect("message should append");
    let keep_id = keep.id.clone();
    drop(keep);
    let mut remove = crate::session::Session::create(&dirs.project, &cwd, "claude")
        .expect("remove session should be created");
    let remove_id = remove.id.clone();
    remove
        .append_message(crate::provider::Message::user("delete me"))
        .expect("message should append");
    drop(remove);

    let active = crate::session::Session::create(&dirs.project, &cwd, "claude")
        .expect("active session should be created");
    let mut agent = Agent::new(config, "claude".into(), active);
    let mut state = ViewState::from_agent(&agent);
    let mut editor = Editor::default();

    open_resume_picker(&agent, &mut state);
    assert_eq!(state.picker.as_ref().map(|p| p.items.len()), Some(2));
    // Newest message-bearing session is first.
    assert!(take_picker_action(&mut state, &mut editor, Key::Char('d')).is_none());
    let confirm = state
        .picker
        .as_ref()
        .expect("delete confirmation should open");
    assert_eq!(confirm.title, "Delete session?");
    assert_eq!(confirm.selected, 0);
    assert!(matches!(
        confirm.items[1].action,
        PickerAction::DeleteSession(ref id) if id == &remove_id
    ));

    let cancel = take_picker_action(&mut state, &mut editor, Key::Escape)
        .expect("escape should return to the resume picker");
    assert!(matches!(cancel, PickerAction::OpenResume { selected: 0 }));
    activate_picker_action(&mut agent, &mut state, cancel);
    assert_eq!(state.picker.as_ref().map(|p| p.items.len()), Some(2));

    assert!(take_picker_action(&mut state, &mut editor, Key::Char('d')).is_none());
    assert!(take_picker_action(&mut state, &mut editor, Key::Down).is_none());
    let confirmed = take_picker_action(&mut state, &mut editor, Key::Enter)
        .expect("enter on Delete should confirm");
    assert!(matches!(
        confirmed,
        PickerAction::DeleteSession(ref id) if id == &remove_id
    ));
    activate_picker_action(&mut agent, &mut state, confirmed);

    assert!(!dirs.project.join(format!("{remove_id}.jsonl")).exists());
    assert!(dirs.project.join(format!("{keep_id}.jsonl")).exists());
    let picker = state.picker.as_ref().expect("picker should stay open");
    assert_eq!(picker.items.len(), 1);
    assert!(picker.items[0].description.contains(&keep_id));
    assert!(
        state
            .chat
            .transcript
            .entries()
            .iter()
            .any(|entry| matches!(entry, Entry::Notice(text) if text.contains("Deleted session")))
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn help_lists_undo_and_copy_commands() {
    assert!(help().contains("/undo"));
    assert!(help().contains("/copy"));
    assert!(help().contains("/copy-all"));
    assert!(help().contains("/usage"));
    assert!(help().contains("/ps"));
    assert!(help().contains("/git"));
    assert!(help().contains("/reasoning"));
    assert!(help().contains("/hotkeys"));
    assert!(help().contains("/diff"));
    assert!(help().contains("/init"));
    assert!(help().contains("| Command | Description |"));

    let rendered = crate::tui::markdown::render(&help(), 80);
    assert!(
        rendered
            .iter()
            .any(|line| line.contains('┌') && line.contains('┬'))
    );
    assert!(
        rendered
            .iter()
            .any(|line| line.contains('└') && line.contains('┴'))
    );
    assert_eq!(rendered.iter().filter(|line| line.contains('┼')).count(), 5);
}

#[test]
fn hotkeys_lists_the_key_reference_sections() {
    for fragment in [
        "Input",
        "Ctrl+G",
        "Editing",
        "Ctrl+W",
        "Transcript",
        "Ctrl+F",
        "Viewer",
        "Questions",
        "Queue",
        "K` / `J",
        "/ps",
        "/subagents",
        "/git",
        "| Area | Key | Action |",
        "| --- | --- | --- |",
    ] {
        assert!(HOTKEYS.contains(fragment), "HOTKEYS is missing {fragment}");
    }
    assert!(!HOTKEYS.contains("Bell"));

    let rendered = crate::tui::markdown::render(HOTKEYS, 80);
    assert!(
        rendered
            .iter()
            .any(|line| line.contains('┌') && line.contains('┬'))
    );
    assert_eq!(
        rendered.iter().filter(|line| line.contains('┼')).count(),
        10
    );
    assert!(
        rendered
            .iter()
            .any(|line| line.contains('└') && line.contains('┴'))
    );
}

#[test]
fn bell_setting_round_trips_through_settings_and_picker() {
    let root = crate::test_support::unique_temp_dir("tui-bell-settings");
    let mut agent = super::test_support::agent_in(&root);
    let mut state = ViewState::from_agent(&agent);
    assert!(state.bell);

    assert!(settings(&mut agent, "bell off", &mut state));
    assert!(!agent.config().bell);
    assert!(!state.bell);
    assert!(!settings(&mut agent, "bell maybe", &mut state));

    activate_picker_action(&mut agent, &mut state, PickerAction::SetBell(true));
    assert!(agent.config().bell);
    assert!(state.bell);
    let picker = state.picker.as_ref().expect("interface picker reopens");
    assert_eq!(picker.title, "Settings · Interface");
    assert!(picker.items.iter().any(|item| item.label == "Bell"));

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn show_diff_explains_when_nothing_was_tracked() {
    let root = crate::test_support::unique_temp_dir("tui-diff-empty");
    let agent = super::test_support::agent_in(&root);
    let mut state = ViewState::from_agent(&agent);

    show_diff(&agent, &mut state);

    assert!(
        state.chat.transcript.entries().iter().any(|entry| matches!(
            entry,
            Entry::Notice(text) if text.contains("No file changes recorded")
        )),
        "expected the no-changes notice"
    );

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn show_diff_renders_modified_created_and_deleted_files_from_disk() {
    let root = crate::test_support::unique_temp_dir("tui-diff-files");
    let work = root.join("work");
    std::fs::create_dir_all(&work).expect("work dir should be created");
    let modified = work.join("modified.txt");
    let created = work.join("created.txt");
    let deleted = work.join("deleted.txt");
    let unchanged = work.join("unchanged.txt");
    let binary = work.join("binary.bin");
    std::fs::write(&modified, "after").expect("modified file should be written");
    std::fs::write(&created, "new content").expect("created file should be written");
    std::fs::write(&unchanged, "same").expect("unchanged file should be written");
    std::fs::write(&binary, [0xff, 0xfe]).expect("binary file should be written");
    // `deleted` stays missing on disk so it reads as a removal.

    let files = vec![
        crate::checkpoint::TouchedFile {
            path: modified.to_string_lossy().into_owned(),
            existed: true,
            previous: Some(b"before".to_vec()),
        },
        crate::checkpoint::TouchedFile {
            path: created.to_string_lossy().into_owned(),
            existed: false,
            previous: None,
        },
        crate::checkpoint::TouchedFile {
            path: deleted.to_string_lossy().into_owned(),
            existed: true,
            previous: Some(b"gone".to_vec()),
        },
        crate::checkpoint::TouchedFile {
            path: unchanged.to_string_lossy().into_owned(),
            existed: true,
            previous: Some(b"same".to_vec()),
        },
        crate::checkpoint::TouchedFile {
            path: binary.to_string_lossy().into_owned(),
            existed: true,
            previous: Some(b"old".to_vec()),
        },
    ];

    let agent = super::test_support::agent_in(&root);
    let mut state = ViewState::from_agent(&agent);

    super::commands::show_diff_files(&mut state, &work, &files);

    let diffs: Vec<(&String, String)> = state
        .chat
        .transcript
        .entries()
        .iter()
        .filter_map(|entry| match entry {
            Entry::Diff { path, .. } => Some((path, entry.copy_text())),
            _ => None,
        })
        .collect();
    assert_eq!(diffs.len(), 3, "expected cards for {diffs:?}");
    assert!(
        diffs
            .iter()
            .any(|(path, _)| path.as_str() == "modified.txt")
    );
    assert!(diffs.iter().any(|(path, _)| path.as_str() == "created.txt"));
    assert!(diffs.iter().any(|(path, _)| path.as_str() == "deleted.txt"));
    assert!(!diffs.iter().any(|(path, _)| path.contains("unchanged")));
    assert!(!diffs.iter().any(|(path, _)| path.contains("binary")));

    let modified_text = diffs
        .iter()
        .find(|(path, _)| path.as_str() == "modified.txt")
        .map(|(_, text)| text)
        .expect("modified card");
    assert!(modified_text.contains("- before"), "{modified_text}");
    assert!(modified_text.contains("+ after"), "{modified_text}");

    let deleted_text = diffs
        .iter()
        .find(|(path, _)| path.as_str() == "deleted.txt")
        .map(|(_, text)| text)
        .expect("deleted card");
    assert!(deleted_text.contains("- gone"), "{deleted_text}");

    let created_text = diffs
        .iter()
        .find(|(path, _)| path.as_str() == "created.txt")
        .map(|(_, text)| text)
        .expect("created card");
    assert!(created_text.contains("+ new content"), "{created_text}");

    assert!(
        state.chat.transcript.entries().iter().any(|entry| matches!(
            entry,
            Entry::Notice(text) if text.contains("binary.bin")
        )),
        "expected the non-UTF-8 file in the skipped notice"
    );

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn reasoning_command_shows_model_levels_and_sets_them_directly() {
    let root = crate::test_support::unique_temp_dir("tui-reasoning");
    let config = Config {
        model: Some("openai-codex:gpt-5.4".into()),
        home_dir: root.join("home/.yawl"),
        project_dir: root.join("project/.yawl"),
        ..Config::test_default()
    };
    let cwd = root.join("project");
    let dirs = config.session_dirs(&cwd);
    let session = crate::session::Session::create(&dirs.project, &cwd, "openai-codex:gpt-5.4")
        .expect("session should be created");
    let mut agent = Agent::new(config, "openai-codex:gpt-5.4".into(), session);
    let mut state = ViewState::from_agent(&agent);

    reasoning(&mut agent, "", &mut state);
    let picker = state.picker.as_ref().expect("reasoning picker should open");
    assert!(picker.title.contains("gpt-5.4"));
    assert_eq!(
        picker
            .items
            .iter()
            .map(|item| item.label.as_str())
            .collect::<Vec<_>>(),
        [
            "Provider default",
            "Minimal",
            "Low",
            "Medium",
            "High",
            "Xhigh"
        ]
    );

    state.picker = None;
    reasoning(&mut agent, "High", &mut state);
    assert_eq!(agent.config().reasoning_effort.as_deref(), Some("high"));
    assert_eq!(state.chat.reasoning_effort.as_deref(), Some("high"));

    reasoning(&mut agent, "max", &mut state);
    assert_eq!(
        agent.config().reasoning_effort.as_deref(),
        Some("high"),
        "an unsupported level must not change the effort"
    );
    assert!(
        state
            .chat
            .transcript
            .entries()
            .iter()
            .any(|entry| matches!(entry, Entry::Notice(text) if text.contains("supports default")))
    );

    reasoning(&mut agent, "default", &mut state);
    assert!(agent.config().reasoning_effort.is_none());
    assert!(state.chat.reasoning_effort.is_none());

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn reasoning_status_only_shows_an_effort_supported_by_the_active_model() {
    let root = crate::test_support::unique_temp_dir("tui-reasoning-status");
    let config = Config {
        model: Some("claude".into()),
        reasoning_effort: Some("high".into()),
        home_dir: root.join("home/.yawl"),
        project_dir: root.join("project/.yawl"),
        ..Config::test_default()
    };
    let cwd = root.join("project");
    let dirs = config.session_dirs(&cwd);
    let session = crate::session::Session::create(&dirs.project, &cwd, "claude")
        .expect("session should be created");
    let mut agent = Agent::new(config, "claude".into(), session);
    let mut state = ViewState::from_agent(&agent);

    assert!(state.chat.reasoning_effort.is_none());
    assert_eq!(agent.config().reasoning_effort.as_deref(), Some("high"));

    activate_picker_action(
        &mut agent,
        &mut state,
        PickerAction::SwitchModel("openai-codex:gpt-5.4".into()),
    );
    assert_eq!(state.chat.reasoning_effort.as_deref(), Some("high"));

    activate_picker_action(
        &mut agent,
        &mut state,
        PickerAction::SwitchModel("claude".into()),
    );
    assert!(state.chat.reasoning_effort.is_none());
    assert_eq!(agent.config().reasoning_effort.as_deref(), Some("high"));

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn reasoning_command_reports_models_without_levels() {
    let root = crate::test_support::unique_temp_dir("tui-reasoning-none");
    let config = Config {
        model: Some("claude".into()),
        home_dir: root.join("home/.yawl"),
        project_dir: root.join("project/.yawl"),
        ..Config::test_default()
    };
    let cwd = root.join("project");
    let dirs = config.session_dirs(&cwd);
    let session = crate::session::Session::create(&dirs.project, &cwd, "claude")
        .expect("session should be created");
    let mut agent = Agent::new(config, "claude".into(), session);
    let mut state = ViewState::from_agent(&agent);

    reasoning(&mut agent, "", &mut state);
    assert!(state.picker.is_none());
    reasoning(&mut agent, "high", &mut state);
    assert!(agent.config().reasoning_effort.is_none());
    assert!(
        state
            .chat
            .transcript
            .entries()
            .iter()
            .any(|entry| matches!(entry, Entry::Notice(text) if text.contains("does not expose reasoning levels")))
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn last_assistant_reply_skips_empty_tool_only_messages() {
    let messages = [
        crate::provider::Message::user("hi"),
        crate::provider::Message::assistant(
            String::new(),
            vec![crate::provider::ToolCall {
                id: "1".into(),
                name: "shell".into(),
                arguments: "{}".into(),
            }],
        ),
        crate::provider::Message::assistant("final answer".into(), vec![]),
    ];
    assert_eq!(last_assistant_reply(&messages, None), Some("final answer"));
    assert_eq!(
        last_assistant_reply(&messages, Some("streaming")),
        Some("streaming")
    );
    assert_eq!(last_assistant_reply(&[], None), None);
}

#[test]
fn format_copy_all_keeps_user_and_assistant_and_drops_tools_and_reasoning() {
    let mut assistant = crate::provider::Message::assistant(
        "done".into(),
        vec![crate::provider::ToolCall {
            id: "1".into(),
            name: "shell".into(),
            arguments: "{}".into(),
        }],
    );
    assistant.reasoning.push(crate::provider::Reasoning {
        kind: crate::provider::ReasoningKind::Summary,
        content: "secret thoughts".into(),
    });
    let summary = crate::provider::Message::summary("earlier work", Vec::new(), None);
    let messages = [
        summary,
        crate::provider::Message::user("please edit"),
        assistant,
        crate::provider::Message::tool_result("1", "shell", "ok".into(), false),
        crate::provider::Message::assistant(String::new(), vec![]),
    ];
    let text = format_copy_all(&messages, None);
    assert!(text.contains("User:\n[conversation summary]"));
    assert!(text.contains("User:\nplease edit"));
    assert!(text.contains("Assistant:\ndone"));
    assert!(!text.contains("secret thoughts"));
    assert!(!text.contains("ok"));
    assert_eq!(format_copy_all(&[], None), "");
}

#[test]
fn format_copy_all_drops_a_user_turn_with_only_an_empty_assistant() {
    let messages = [
        crate::provider::Message::user("keep this"),
        crate::provider::Message::assistant("answer".into(), vec![]),
        crate::provider::Message::user("failed turn"),
        crate::provider::Message::assistant(String::new(), vec![]),
        crate::provider::Message::summary("earlier work", Vec::new(), None),
    ];
    let text = format_copy_all(&messages, None);
    assert!(text.contains("User:\nkeep this"));
    assert!(text.contains("Assistant:\nanswer"));
    assert!(!text.contains("failed turn"));
    assert!(text.contains("User:\n[conversation summary]"));
}

#[test]
fn new_then_resume_does_not_reuse_submitted_image_numbers() {
    let root = crate::test_support::unique_temp_dir("image-numbering");
    let config = Config {
        model: Some("claude".into()),
        home_dir: root.join("home/.yawl"),
        project_dir: root.join("project/.yawl"),
        ..Config::test_default()
    };
    let cwd = crate::config::working_dir();
    let dirs = config.session_dirs(&cwd);
    let mut session = crate::session::Session::create(&dirs.project, &cwd, "claude").unwrap();
    let session_id = session.id.clone();
    let mut editor = Editor::default();
    editor.insert_image(crate::chat::StagedImage {
        id: editor.next_image_id(),
        path: root.join("first.png"),
        media_type: "image/png".into(),
    });
    let EditAction::Submit(input) = editor.handle_key(Key::Enter) else {
        panic!("expected image submission");
    };
    session
        .append_message(crate::provider::Message::user(&input.text))
        .unwrap();
    let mut agent = Agent::new(config, "claude".into(), session);
    let mut state = ViewState::from_agent(&agent);

    super::commands::new_session(&mut agent, &mut state);
    assert_ne!(agent.session_id(), session_id);
    resume(&mut agent, &session_id, &mut state);
    assert_eq!(agent.session_id(), session_id);
    assert_eq!(editor.next_image_id(), 2);

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn model_selection_follows_up_with_only_the_models_supported_reasoning_levels() {
    for save in [false, true] {
        for levels in [vec!["low", "ultra"], vec![]] {
            let root = crate::test_support::unique_temp_dir(&format!(
                "model-reasoning-{save}-{}",
                levels.len()
            ));
            let mut config = Config {
                model: Some("test".into()),
                reasoning_effort: Some("high".into()),
                home_dir: root.join("home/.yawl"),
                project_dir: root.join("project/.yawl"),
                ..Config::test_default()
            };
            config.providers.insert(
                "local".into(),
                crate::config::ProviderConfig {
                    models: vec![crate::config::ModelConfig {
                        reasoning_efforts: levels.iter().map(|level| (*level).into()).collect(),
                        ..crate::config::ModelConfig::named("listed")
                    }],
                    ..crate::config::ProviderConfig::test_openai_compatible("http://127.0.0.1:9/v1")
                },
            );
            // Saved model changes reload the provider metadata from disk.
            std::fs::create_dir_all(&config.home_dir).unwrap();
            std::fs::write(
                config.home_dir.join("config.json"),
                serde_json::to_vec(&serde_json::json!({"providers": {"local": {"baseUrl": "http://127.0.0.1:9/v1", "api": "openai-completions", "models": [{"id": "listed", "reasoning_efforts": levels}]}}})).unwrap(),
            )
            .unwrap();
            let cwd = root.join("project");
            let session =
                crate::session::Session::create(&config.session_dirs(&cwd).project, &cwd, "test")
                    .unwrap();
            let mut agent = Agent::new(config, "test".into(), session);
            let mut state = ViewState::from_agent(&agent);
            let action = if save {
                PickerAction::SaveModel("local:listed".into())
            } else {
                PickerAction::SwitchModel("local:listed".into())
            };
            activate_picker_action(&mut agent, &mut state, action);
            assert_eq!(agent.model(), "local:listed");
            if levels.is_empty() {
                assert!(
                    !state
                        .picker
                        .as_ref()
                        .is_some_and(|picker| picker.title.starts_with("Reasoning"))
                );
            } else {
                let picker = state.picker.as_ref().expect("reasoning picker should open");
                assert_eq!(picker.title, "Reasoning · listed");
                assert_eq!(
                    picker.selected, 0,
                    "unsupported prior effort uses provider default"
                );
                let choices = picker
                    .items
                    .iter()
                    .map(|item| {
                        let PickerAction::SetReasoning {
                            effort,
                            save: choice_save,
                        } = &item.action
                        else {
                            panic!("expected reasoning choice");
                        };
                        assert_eq!(*choice_save, save);
                        effort.as_deref()
                    })
                    .collect::<Vec<_>>();
                assert_eq!(choices, [None, Some("low"), Some("ultra")]);
                let action = picker.items[2].action.clone();
                state.picker = None;
                activate_picker_action(&mut agent, &mut state, action);
                assert_eq!(agent.config().reasoning_effort.as_deref(), Some("ultra"));
                assert_eq!(state.chat.reasoning_effort.as_deref(), Some("ultra"));
            }
            std::fs::remove_dir_all(root).unwrap();
        }
    }
}

#[test]
fn new_connection_session_activation_prompts_for_just_saved_reasoning_levels() {
    use crate::config::ConfigChange;
    use crate::onboarding::provider::{ConnectionActivation, ConnectionPlan};

    for activation in [
        ConnectionActivation::Session,
        ConnectionActivation::ConnectionOnly,
    ] {
        for levels in [vec!["low".to_string(), "ultra".to_string()], vec![]] {
            let root = crate::test_support::unique_temp_dir("connect-reasoning");
            let config = Config {
                model: Some("test".into()),
                home_dir: root.join("home/.yawl"),
                project_dir: root.join("project/.yawl"),
                ..Config::test_default()
            };
            let cwd = root.join("project");
            let session =
                crate::session::Session::create(&config.session_dirs(&cwd).project, &cwd, "test")
                    .unwrap();
            let mut agent = Agent::new(config, "test".into(), session);
            let mut state = ViewState::from_agent(&agent);
            let plan = ConnectionPlan {
                changes: vec![
                    ConfigChange::Provider {
                        name: "local".into(),
                        base_url: "http://127.0.0.1:9/v1".into(),
                        api_key: None,
                    },
                    ConfigChange::ProviderModel {
                        name: "local".into(),
                        model: "new-model".into(),
                        reasoning_efforts: levels.clone(),
                        context_window: None,
                        alias: None,
                    },
                ],
                model: "local:new-model".into(),
                activation,
                provider_label: "Local".into(),
            };
            activate_picker_action(
                &mut agent,
                &mut state,
                PickerAction::ApplyConnectionPlan(plan),
            );
            if activation == ConnectionActivation::Session {
                assert_eq!(agent.model(), "local:new-model");
                if !levels.is_empty() {
                    let picker = state.picker.as_ref().expect("reasoning picker should open");
                    assert_eq!(picker.title, "Reasoning · new-model");
                    let efforts = picker
                        .items
                        .iter()
                        .map(|item| {
                            let PickerAction::SetReasoning {
                                effort,
                                save: false,
                            } = &item.action
                            else {
                                panic!("expected a session reasoning choice");
                            };
                            effort.as_deref()
                        })
                        .collect::<Vec<_>>();
                    assert_eq!(efforts, [None, Some("low"), Some("ultra")]);
                    let action = picker.items[2].action.clone();
                    state.picker = None;
                    activate_picker_action(&mut agent, &mut state, action);
                    assert_eq!(agent.config().reasoning_effort.as_deref(), Some("ultra"));
                } else {
                    assert!(state.picker.is_none());
                }
            } else {
                assert_eq!(agent.model(), "test");
                assert!(state.picker.is_none());
            }
            assert_eq!(
                agent.config().providers["local"].models[0].reasoning_efforts,
                levels
            );
            std::fs::remove_dir_all(root).unwrap();
        }
    }
}

#[test]
fn tools_listing_separates_custom_tools_and_explains_skipped_manifests() {
    let root = crate::test_support::unique_temp_dir("tui-tools");
    let tools = root.join("home/.yawl/tools");
    std::fs::create_dir_all(&tools).expect("tools dir");
    std::fs::write(
        tools.join("greet.json"),
        r#"{"description": "Greet someone", "command": "echo hi"}"#,
    )
    .expect("manifest");
    std::fs::write(tools.join("broken.json"), "{").expect("broken manifest");
    let mut agent = super::test_support::agent_in(&root);
    let mut state = ViewState::from_agent(&agent);

    super::commands::show_tools(&mut agent, &mut state);

    let text = state
        .chat
        .transcript
        .entries()
        .iter()
        .find_map(|entry| match entry {
            Entry::Notice(text) => Some(text.clone()),
            _ => None,
        })
        .expect("tools notice");
    let builtin = text.find("Builtin tools").expect("builtin section");
    let custom = text.find("Custom tools").expect("custom section");
    let greet = text
        .find("`greet` (global tool")
        .expect("custom tool listed");
    assert!(builtin < custom && custom < greet, "{text}");
    assert!(text[builtin..custom].contains("`define_tool`"));
    assert!(text.contains("Skipped"));
    assert!(text.contains("broken.json: invalid manifest"));
    let _ = std::fs::remove_dir_all(&root);
}

/// An agent whose session already holds a plan: a ready one, or a draft.
fn agent_with_plan(root: &std::path::Path, ready: bool) -> Agent {
    let config = crate::config::Config {
        model: Some("test".into()),
        home_dir: root.join("home/.yawl"),
        project_dir: root.join("project/.yawl"),
        ..crate::config::Config::test_default()
    };
    let cwd = root.join("project");
    let mut session =
        crate::session::Session::create(&config.session_dirs(&cwd).project, &cwd, "test")
            .expect("test session should be created");
    let start = crate::provider::Message::user("add planning mode");
    session
        .append_plan_start("add planning mode", start)
        .expect("plan start");
    if ready {
        let plan = crate::provider::Message::assistant("# Plan".into(), Vec::new());
        session
            .append_plan_ready("# Plan", plan)
            .expect("plan ready");
    }
    Agent::new(config, "test".into(), session)
}

fn last_notice(state: &ViewState) -> String {
    state
        .chat
        .transcript
        .entries()
        .iter()
        .rev()
        .find_map(|entry| match entry {
            Entry::Notice(text) => Some(text.clone()),
            _ => None,
        })
        .unwrap_or_default()
}

#[test]
fn revision_text_matches_only_the_revise_subcommand() {
    use super::commands::revision_text;
    assert_eq!(revision_text("revise rename step 2"), Some("rename step 2"));
    assert_eq!(revision_text("revise"), Some(""));
    assert_eq!(revision_text("revise\n  tighten it "), Some("tighten it"));
    assert_eq!(revision_text("Revise tighten it"), Some("tighten it"));
    assert_eq!(revision_text("revision of the docs"), None);
    assert_eq!(revision_text("implement"), None);
}

#[test]
fn plan_implement_and_revise_act_only_on_a_ready_plan() {
    use super::commands::{PlanAction, plan};
    let root = crate::test_support::unique_temp_dir("tui-plan-subcommands");

    let mut agent = super::test_support::agent_in(&root.join("none"));
    let mut state = ViewState::from_agent(&agent);
    assert!(matches!(
        plan(&mut agent, "implement", &mut state),
        PlanAction::None
    ));
    assert_eq!(last_notice(&state), "No active plan.");
    assert!(matches!(
        plan(&mut agent, "revise", &mut state),
        PlanAction::None
    ));
    assert_eq!(last_notice(&state), "Usage: /plan revise TEXT");
    assert!(agent.plan_state().is_none(), "no plan may be started");
    // With no plan to revise, an objective may start with "revise".
    assert!(matches!(
        plan(&mut agent, "revise our CI caching", &mut state),
        PlanAction::Start
    ));
    assert!(matches!(
        agent.plan_state(),
        Some(crate::session::PlanState::Draft { objective, .. })
            if objective == "revise our CI caching"
    ));

    let mut agent = agent_with_plan(&root.join("draft"), false);
    let mut state = ViewState::from_agent(&agent);
    assert!(matches!(
        plan(&mut agent, "implement", &mut state),
        PlanAction::None
    ));
    assert!(last_notice(&state).contains("/plan resume"));
    assert!(matches!(
        plan(&mut agent, "revise rename step 2", &mut state),
        PlanAction::None
    ));
    assert!(last_notice(&state).contains("/plan resume"));
    assert!(matches!(
        agent.plan_state(),
        Some(crate::session::PlanState::Draft { objective, .. }) if objective == "add planning mode"
    ));

    let mut agent = agent_with_plan(&root.join("ready"), true);
    let mut state = ViewState::from_agent(&agent);
    assert!(matches!(
        plan(&mut agent, "revise", &mut state),
        PlanAction::None
    ));
    assert_eq!(last_notice(&state), "Usage: /plan revise TEXT");
    assert!(matches!(
        plan(&mut agent, "Implement", &mut state),
        PlanAction::Implement
    ));
    assert!(matches!(
        plan(&mut agent, "revise rename step 2", &mut state),
        PlanAction::Revise(text) if text == "rename step 2"
    ));
    assert_eq!(agent.active_plan(), Some("# Plan"), "the plan stays ready");

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn starting_a_plan_over_a_ready_one_says_undo_restores_it() {
    use super::commands::{PlanAction, plan};
    let root = crate::test_support::unique_temp_dir("tui-plan-replace");
    let mut agent = agent_with_plan(&root, true);
    let mut state = ViewState::from_agent(&agent);

    assert!(matches!(
        plan(&mut agent, "build something else", &mut state),
        PlanAction::Start
    ));
    assert!(last_notice(&state).contains("/undo restores"));
    assert!(agent.active_plan().is_none());

    agent.undo_last_turn().expect("undo");
    assert_eq!(agent.active_plan(), Some("# Plan"));

    let mut agent = super::test_support::agent_in(&root.join("fresh"));
    let mut state = ViewState::from_agent(&agent);
    assert!(matches!(
        plan(&mut agent, "build something", &mut state),
        PlanAction::Start
    ));
    assert!(!last_notice(&state).contains("/undo"));

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn plan_implement_and_revise_wait_for_a_busy_turn() {
    let root = crate::test_support::unique_temp_dir("tui-plan-busy");
    let agent = super::test_support::agent_in(&root);
    let mut state = ViewState::from_agent(&agent);
    super::commands::plan_while_busy("implement", &mut state);
    assert!(last_notice(&state).contains("/plan implement"));
    super::commands::plan_while_busy("revise tighten it", &mut state);
    assert!(last_notice(&state).contains("before changing the plan"));
    state.chat.active_plan = Some("# Plan".into());
    super::commands::plan_while_busy("revise tighten it", &mut state);
    assert!(last_notice(&state).contains("/plan revise TEXT"));
    super::commands::plan_while_busy("something new", &mut state);
    assert!(last_notice(&state).contains("before changing the plan"));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn the_queue_menu_stays_with_the_conversation_and_offers_what_makes_sense() {
    let mut state = ViewState::test_default();
    let menu = |state: &mut ViewState| {
        open_queue_picker(state);
        let picker = state.picker.as_ref().expect("a queue");
        picker.menu("", |_| false)
    };
    state.chat.queued_inputs.push_back("first".into());
    let one = menu(&mut state);
    assert!(one.about_conversation);
    assert_eq!(one.rows.len(), 1, "removing it clears the queue");
    let row = &one.rows[0];
    assert!(row.can_edit && row.can_remove && !row.can_move);

    state.chat.queued_inputs.push_back("second".into());
    let two = menu(&mut state);
    assert_eq!(two.rows.len(), 3);
    assert!(two.rows[1].can_move && !two.rows[2].can_move);
}
