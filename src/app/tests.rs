use super::actions::dropline_result;
use super::*;
use fletch_core::scripts::ScriptMode;
use iced::futures::StreamExt;
use iced::window;
use iced::{keyboard, mouse};
use iced_test::runtime::{self, Action};
use std::ops::{Deref, DerefMut};
use std::sync::atomic::{AtomicU32, Ordering};
use tokio::sync::oneshot;

struct TestApp {
    app: App,
    dir: PathBuf,
}

impl Deref for TestApp {
    type Target = App;

    fn deref(&self) -> &App {
        &self.app
    }
}

impl DerefMut for TestApp {
    fn deref_mut(&mut self) -> &mut App {
        &mut self.app
    }
}

impl Drop for TestApp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn test_app() -> TestApp {
    static COUNT: AtomicU32 = AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!(
        "fletch-app-{}-{}",
        std::process::id(),
        COUNT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).expect("create dir");
    let mut app = app_in(&dir);
    app.window_id = Some(window::Id::unique());
    app.scripts = ["Alpha", "Beta", "Gamma"].map(|t| script(&dir, t)).into();
    app.filter = SearchFilter::Scripts;
    app.recompute_search();
    TestApp { app, dir }
}

fn app_in(dir: &std::path::Path) -> App {
    let clipboard_path = dir.join("clipboard.json");
    App::new(
        ConfigFile::new(dir.join("config.json")),
        FrecencyStore::default(),
        dir.join("frecency.json"),
        ClipboardHistory::load_from(&clipboard_path),
        clipboard_path,
        mpsc::unbounded_channel().0,
        mpsc::unbounded_channel().0,
    )
}

fn script(dir: &std::path::Path, title: &str) -> ScriptCommand {
    ScriptCommand {
        id: format!("script:{title}"),
        title: title.to_string(),
        description: String::new(),
        mode: ScriptMode::Full,
        path: dir.join(format!("{title}.sh")),
        needs_arg: false,
        timeout_secs: 0,
    }
}

fn start_running(app: &mut App, title: &str, interactive: bool) -> oneshot::Receiver<()> {
    let (cancel, cancelled) = oneshot::channel();
    app.script_run_seq += 1;
    app.script_run = Some(ScriptRunState::started(
        app.script_run_seq,
        title.to_string(),
        interactive,
        Some(mpsc::unbounded_channel().0),
        cancel,
    ));
    cancelled
}

fn press(app: &mut App, focused: Option<&Id>, key: Key, modifiers: Modifiers) -> Task<Message> {
    let text = match &key {
        Key::Character(c) if modifiers.is_empty() => Some(c.clone()),
        _ => None,
    };
    let mut event = iced_test::simulator::press_key(key, text);
    if let iced::Event::Keyboard(keyboard::Event::KeyPressed {
        modifiers: held, ..
    }) = &mut event
    {
        *held = modifiers;
    }
    let id = window::Id::unique();
    let mut ui = iced_test::Simulator::with_size(
        iced::Settings::default(),
        (PALETTE_WIDTH, PALETTE_HEIGHT),
        app.view(id),
    );
    if let Some(field) = focused {
        ui.click(field.clone()).expect("field is on screen");
    }
    let status = ui.simulate([event.clone()])[0];
    let messages: Vec<_> = ui.into_messages().collect();
    let unhandled = unhandled_key(event, status, id);
    Task::batch(
        messages
            .into_iter()
            .chain(unhandled)
            .map(|message| app.update(message))
            .collect::<Vec<_>>(),
    )
}

fn key_event(key: Named) -> keyboard::Event {
    match iced_test::simulator::press_key(Key::Named(key), None) {
        iced::Event::Keyboard(event) => event,
        _ => unreachable!(),
    }
}

async fn finish(task: Task<Message>) -> Vec<Message> {
    let Some(actions) = runtime::task::into_stream(task) else {
        return Vec::new();
    };
    actions
        .filter_map(|action| async {
            match action {
                Action::Output(message) => Some(message),
                _ => None,
            }
        })
        .collect()
        .await
}

#[test]
fn arrows_and_tab_move_through_results_while_a_script_runs() {
    for interactive in [false, true] {
        let mut app = test_app();
        let _cancelled = start_running(&mut app, "Backup", interactive);
        let focused = interactive.then(|| app.script_stdin_id.clone());
        let _ = press(
            &mut app,
            focused.as_ref(),
            Key::Named(Named::ArrowDown),
            Modifiers::empty(),
        );
        assert_eq!(app.selected_index, 1);
        assert!(!app.script_log_expanded());

        let search = app.search_input_id.clone();
        for (key, selected) in [(Named::ArrowDown, 2), (Named::ArrowUp, 1)] {
            let _ = press(&mut app, Some(&search), Key::Named(key), Modifiers::empty());
            assert_eq!(app.selected_index, selected);
        }

        let _ = app.update(Message::ToggleScriptLogSize);
        assert!(app.script_log_expanded());
        let _ = press(
            &mut app,
            focused.as_ref(),
            Key::Named(Named::Tab),
            Modifiers::empty(),
        );
        assert_eq!(app.filter, SearchFilter::All);
        assert_eq!(app.selected_index, 0);
        assert!(!app.script_log_expanded());
        assert!(app.script_run.as_ref().is_some_and(|run| run.running));
    }
}

#[test]
fn one_escape_hides_the_launcher_from_the_search_field() {
    let mut app = test_app();
    let search = app.search_input_id.clone();
    let _ = press(
        &mut app,
        Some(&search),
        Key::Character("a".into()),
        Modifiers::empty(),
    );
    assert_eq!(app.query, "a");
    let _ = press(
        &mut app,
        Some(&search),
        Key::Named(Named::Escape),
        Modifiers::empty(),
    );
    assert!(app.window_id.is_none());
}

#[tokio::test]
async fn starting_a_second_script_keeps_the_first_one_running() {
    let mut app = test_app();
    let mut cancelled = start_running(&mut app, "Backup", false);
    let _ = app.update(Message::ActivateResult(1));
    assert_eq!(
        cancelled.try_recv(),
        Err(oneshot::error::TryRecvError::Empty)
    );
    let run = app.script_run.as_ref().expect("still there");
    assert!(run.running && run.title == "Backup");
    assert!(
        app.toast
            .as_ref()
            .is_some_and(|t| t.is_error && t.text.starts_with("Backup is still running"))
    );
}

#[tokio::test]
async fn the_delete_shortcut_needs_two_presses_on_the_same_script() {
    let mut app = test_app();
    let search = app.search_input_id.clone();
    let delete = |app: &mut App| {
        press(
            app,
            Some(&search),
            Key::Named(Named::Delete),
            Modifiers::CTRL,
        )
    };
    assert!(finish(delete(&mut app)).await.is_empty());
    assert!(
        app.toast
            .as_ref()
            .is_some_and(|t| t.text.contains("again to delete \"Alpha\""))
    );

    app.selected_index = 1;
    assert!(finish(delete(&mut app)).await.is_empty());
    let mut held = key_event(Named::Delete);
    if let keyboard::Event::KeyPressed {
        modifiers, repeat, ..
    } = &mut held
    {
        *modifiers = Modifiers::CTRL;
        *repeat = true;
    }
    assert!(finish(app.handle_key(held)).await.is_empty());
    assert!(matches!(
        &finish(delete(&mut app)).await[..],
        [Message::ScriptDeleted { title, .. }] if title == "Beta"
    ));
}

fn select(app: &mut App, name: &str) -> usize {
    let position = app
        .cached_results
        .iter()
        .position(|r| matches!(&r.item, SearchItem::System(cmd) if cmd.name == name))
        .expect("listed");
    app.selected_index = position + usize::from(app.has_instant_card());
    position
}

fn power_app(name: &str) -> TestApp {
    let mut app = test_app();
    app.filter = SearchFilter::All;
    app.scripts.clear();
    let _ = app.update(Message::QueryChanged(name.to_string()));
    select(&mut app, name);
    app
}

fn enter(app: &mut App) {
    let _ = app.handle_key(key_event(Named::Enter));
}

fn asked(app: &App, text: &str) -> bool {
    app.window_id.is_some() && app.toast.as_ref().is_some_and(|t| t.text == text)
}

fn shows(app: &App, text: &str) -> bool {
    iced_test::Simulator::with_size(
        iced::Settings::default(),
        (PALETTE_WIDTH, PALETTE_HEIGHT),
        app.view(window::Id::unique()),
    )
    .find(text)
    .is_ok()
}

#[tokio::test]
async fn power_actions_need_a_second_enter() {
    for (name, id, ask) in [
        ("Restart", "sys:reboot", "Press Enter again to restart"),
        (
            "Shut Down",
            "sys:shutdown",
            "Press Enter again to shut down",
        ),
        ("Log Out", "sys:logout", "Press Enter again to log out"),
    ] {
        let mut app = power_app(name);
        enter(&mut app);
        assert!(asked(&app, ask));
        assert!(!app.frecency.entries.contains_key(id));
        enter(&mut app);
        assert!(app.window_id.is_none());
        assert!(app.frecency.entries.contains_key(id));
    }
}

#[tokio::test]
async fn lock_and_sleep_run_on_the_first_enter() {
    for name in ["Lock Screen", "Sleep"] {
        let mut app = power_app(name);
        enter(&mut app);
        assert!(app.window_id.is_none());
    }
}

#[tokio::test]
async fn a_held_enter_does_not_restart() {
    let mut app = power_app("Restart");
    enter(&mut app);
    for _ in 0..3 {
        let mut held = key_event(Named::Enter);
        if let keyboard::Event::KeyPressed { repeat, .. } = &mut held {
            *repeat = true;
        }
        let _ = app.handle_key(held);
    }
    assert!(asked(&app, "Press Enter again to restart"));
    enter(&mut app);
    assert!(app.window_id.is_none());
}

#[tokio::test]
async fn leaving_restart_forgets_the_first_enter() {
    let ways: [fn(&mut App); 7] = [
        |app| {
            let _ = app.move_selection(1);
            let _ = app.move_selection(-1);
        },
        |app| {
            let _ = app.update(Message::QueryChanged("Restart".to_string()));
        },
        |app| {
            let _ = app.update(Message::FilterSelected(SearchFilter::All));
        },
        |app| {
            let _ = app.switch_mode(PaletteMode::Clipboard);
            let _ = app.switch_mode(PaletteMode::Search);
        },
        |app| {
            let _ = app.on_ipc(IpcCommand::Hide);
            let _ = app.on_ipc(IpcCommand::Show);
            app.window_id = Some(window::Id::unique());
        },
        |app| {
            for _ in 0..5 {
                let _ = app.handle_key(key_event(Named::Tab));
            }
        },
        |app| {
            let next = app.system_commands.iter().find(|c| c.name == "Next Track");
            let item = SearchItem::System(next.expect("listed").clone());
            let indices = Vec::new();
            app.cached_results.push(RankedItem { item, indices });
            let _ = app.update(Message::ActivateResult(app.cached_results.len() - 1));
        },
    ];
    for leave in ways {
        let mut app = power_app("Restart");
        enter(&mut app);
        leave(&mut app);
        app.toast = None;
        select(&mut app, "Restart");
        enter(&mut app);
        assert!(asked(&app, "Press Enter again to restart"));
    }
}

#[tokio::test]
async fn clicking_a_power_action_twice_runs_it() {
    for name in ["Restart", "Shut Down"] {
        let mut app = power_app(name);
        let _ = app.update(Message::QueryChanged("power".to_string()));
        let row = select(&mut app, name);
        app.selected_index = 0;
        let _ = app.update(Message::ActivateResult(row));
        let ask = format!("Press Enter again to {}", name.to_lowercase());
        assert!(asked(&app, &ask));
        assert_eq!(app.selected_index, row);
        let _ = app.update(Message::ActivateResult(row));
        assert!(app.window_id.is_none());
    }
}

#[tokio::test]
async fn clearing_the_clipboard_asks_with_the_real_count() {
    let mut app = test_app();
    for text in ["one", "two", "three"] {
        let _ = app.update(Message::ClipboardPolled(PolledClipboard::Text(text.into())));
    }
    let pinned = app
        .clipboard
        .items
        .iter()
        .find(|item| item.content == "one")
        .map(|item| item.id.clone())
        .expect("one is saved");
    let _ = app.update(Message::ClipboardTogglePin(pinned));
    let _ = app.switch_mode(PaletteMode::Clipboard);
    let _ = app.update(Message::QueryChanged("two".to_string()));
    assert_eq!(app.cached_clipboard_indices.len(), 1);
    let _ = app.update(Message::ClipboardClearUnpinned);
    assert_eq!(app.clipboard.items.len(), 3);
    assert!(asked(&app, "Click again to delete 2 unpinned items"));
    let _ = app.update(Message::ClipboardPolled(PolledClipboard::Text(
        "four".into(),
    )));
    let _ = app.update(Message::ClipboardClearUnpinned);
    let only_one_left =
        |app: &App| matches!(&app.clipboard.items[..], [item] if item.content == "one");
    assert!(only_one_left(&app));
    let _ = app.update(Message::ClipboardClearUnpinned);
    assert!(asked(&app, "Nothing to clear"));
    assert!(only_one_left(&app));
}

#[tokio::test]
async fn an_empty_search_does_not_claim_the_list_is_empty() {
    let mut app = test_app();
    let _ = app.update(Message::QueryChanged("zzzz".to_string()));
    assert!(shows(&app, "No matching results"));
    assert!(!shows(&app, "No custom scripts yet"));
    app.scripts.clear();
    let _ = app.update(Message::QueryChanged(String::new()));
    assert!(shows(&app, "No custom scripts yet"));
    let _ = app.switch_mode(PaletteMode::Clipboard);
    assert!(shows(&app, "Clipboard history is empty"));
    let _ = app.update(Message::ClipboardPolled(PolledClipboard::Text(
        "one".into(),
    )));
    let _ = app.update(Message::QueryChanged("zzzz".to_string()));
    assert!(shows(&app, "No matching results"));
    assert!(!shows(&app, "Clipboard history is empty"));
    assert!(shows(&app, "1 items saved"));
}

#[test]
fn results_that_load_late_keep_the_selected_item() {
    let mut app = test_app();
    let _ = app.move_selection(1);
    let selected = |app: &App| app.selected_script().map(|s| s.title.clone());
    assert_eq!(selected(&app).as_deref(), Some("Beta"));
    let mut scripts = app.scripts.clone();
    scripts.push(script(&app.dir, "Aardvark"));
    let _ = app.update(Message::ScriptsLoaded(scripts));
    assert_eq!(selected(&app).as_deref(), Some("Beta"));
}

#[tokio::test]
async fn a_new_copy_keeps_the_selected_clipboard_entry() {
    let mut app = test_app();
    for text in ["one", "two", "three"] {
        let _ = app.update(Message::ClipboardPolled(PolledClipboard::Text(text.into())));
    }
    let _ = app.switch_mode(PaletteMode::Clipboard);
    let _ = app.move_selection(1);
    let _ = app.update(Message::ClipboardPolled(PolledClipboard::Text(
        "new".into(),
    )));
    let _ = app.handle_key(key_event(Named::Delete));
    let left: Vec<_> = app.clipboard.items.iter().map(|i| &*i.content).collect();
    assert_eq!(left, ["new", "three", "one"]);
}

#[test]
fn a_failed_save_keeps_the_script_form() {
    let mut app = test_app();
    let form = PaletteMode::AddScript(ScriptDraft {
        title: "Sync".to_string(),
        command: "rsync a b".to_string(),
        ..ScriptDraft::default()
    });
    app.mode = form.clone();
    let _ = app.update(Message::ScriptSaved {
        title: "Sync".to_string(),
        updated: false,
        result: Err("disk full".to_string()),
    });
    assert_eq!(app.mode, form);
    let toast = app.toast.as_ref().expect("toast shown");
    assert!(toast.is_error);
    assert!(toast.text.contains("disk full"));
}

#[tokio::test]
async fn an_argument_typed_while_another_script_runs_is_kept() {
    let mut app = test_app();
    let _cancelled = start_running(&mut app, "Backup", false);
    let form = PaletteMode::ScriptArg {
        script: script(&app.dir, "Alpha"),
        input: "photos".to_string(),
    };
    app.mode = form.clone();
    let _ = app.update(Message::ScriptArgSubmit);
    assert_eq!(app.mode, form);
    assert_eq!(app.script_run.as_ref().expect("running").title, "Backup");
}

#[test]
fn losing_focus_hides_the_launcher_but_not_a_half_written_form() {
    let mut app = test_app();
    app.config.close_on_blur = true;
    app.opened_at = Instant::now().checked_sub(Duration::from_secs(5));
    let id = app.window_id.expect("open");
    app.mode = PaletteMode::AddScript(ScriptDraft::default());
    let _ = app.update(Message::WindowUnfocused(id));
    assert_eq!(app.window_id, Some(id));
    app.mode = PaletteMode::Search;
    let _ = app.update(Message::WindowUnfocused(id));
    assert!(app.window_id.is_none());
}

#[test]
fn output_of_an_earlier_script_stays_out_of_the_new_log() {
    let mut app = test_app();
    let _first = start_running(&mut app, "Backup", false);
    let old = app.script_run_seq;
    let _second = start_running(&mut app, "Sync", false);
    let new = app.script_run_seq;
    for ev in [
        ScriptEvent::Output("old line\n".to_string()),
        ScriptEvent::Finished {
            success: false,
            error: None,
        },
    ] {
        let _ = app.update(Message::External(ExternalEvent::Script(old, ev)));
    }
    let _ = app.update(Message::External(ExternalEvent::Script(
        new,
        ScriptEvent::Output("new line\n".to_string()),
    )));
    let run = app.script_run.as_ref().expect("running");
    assert!(run.running);
    assert_eq!(run.format_full_output().trim(), "new line");
}

#[tokio::test]
async fn enter_opens_the_highlighted_row_below_an_instant_result() {
    let mut app = test_app();
    let mut wanted = script(&app.dir, "10 km in mi");
    wanted.needs_arg = true;
    app.scripts = vec![wanted.clone()];
    app.filter = SearchFilter::All;
    let _ = app.update(Message::QueryChanged("10 km in mi".to_string()));
    assert!(app.instant_result.is_some());
    assert_eq!(app.cached_results.len(), 1);
    for key in [Named::ArrowDown, Named::Enter] {
        let _ = app.handle_key(key_event(key));
    }
    assert!(matches!(&app.mode, PaletteMode::ScriptArg { script, .. } if *script == wanted));
}

#[test]
fn hiding_before_the_delayed_window_opens_keeps_it_hidden() {
    let mut app = test_app();
    app.window_id = None;
    app.clipboard_live = false;
    let _ = app.on_ipc(IpcCommand::Show);
    assert!(app.open_pending && app.window_id.is_none());
    let _ = app.on_ipc(IpcCommand::Hide);
    let _ = app.update(Message::OpenWindow);
    assert!(app.window_id.is_none());
    let _ = app.on_ipc(IpcCommand::Show);
    let _ = app.update(Message::OpenWindow);
    assert!(app.window_id.is_some());
}

#[test]
fn a_copy_made_while_the_clipboard_is_read_is_not_missed() {
    let mut app = test_app();
    for _ in 0..2 {
        let _ = app.update(Message::ClipboardPollTick);
    }
    for reads_again in [true, false] {
        let _ = app.update(Message::ClipboardPolled(PolledClipboard::Unchanged));
        assert_eq!(app.clipboard_poll_busy, reads_again);
    }
}

#[test]
fn a_taken_shortcut_is_refused_and_escape_only_ends_the_recording() {
    let mut app = test_app();
    app.recording_keybind = Some(KeybindTarget::EditScript);
    let before = app.config.clone();
    let _ = app.handle_key(key_event(Named::Tab));
    assert_eq!(app.config, before);
    let toast = app.toast.as_ref().expect("toast shown");
    assert!(toast.is_error);
    assert!(toast.text.contains("already bound"));
    assert_eq!(app.recording_keybind, Some(KeybindTarget::EditScript));
    let _ = app.handle_key(key_event(Named::Escape));
    assert!(app.recording_keybind.is_none());
    assert!(app.window_id.is_some());
}

#[tokio::test]
async fn delete_edits_the_typed_filter_and_not_the_history() {
    let mut app = test_app();
    let _ = app.update(Message::ClipboardPolled(PolledClipboard::Text(
        "one".to_string(),
    )));
    let _ = app.switch_mode(PaletteMode::Clipboard);
    let search = app.search_input_id.clone();
    let _ = press(
        &mut app,
        Some(&search),
        Key::Character("o".into()),
        Modifiers::empty(),
    );
    assert_eq!(app.query, "o");
    let _ = press(
        &mut app,
        Some(&search),
        Key::Named(Named::Delete),
        Modifiers::empty(),
    );
    assert_eq!(app.clipboard.items.len(), 1);
    let _ = press(
        &mut app,
        Some(&search),
        Key::Named(Named::Delete),
        Modifiers::CTRL,
    );
    assert!(app.clipboard.items.is_empty());
}

#[test]
fn a_typed_answer_goes_to_the_running_script_once() {
    let mut app = test_app();
    let _cancelled = start_running(&mut app, "Upgrade", true);
    let (tx, mut answers) = mpsc::unbounded_channel();
    app.script_run.as_mut().expect("running").stdin = Some(tx);
    let field = app.script_stdin_id.clone();
    for key in [Key::Character("y".into()), Key::Named(Named::Enter)] {
        let _ = press(&mut app, Some(&field), key, Modifiers::empty());
    }
    assert_eq!(answers.try_recv().ok().as_deref(), Some(&b"y\n"[..]));
    assert!(answers.try_recv().is_err());
    assert!(app.query.is_empty());
    assert!(
        app.script_run
            .as_ref()
            .is_some_and(|run| run.input.is_empty())
    );
}

#[tokio::test]
async fn copied_text_is_still_there_after_a_restart() {
    let mut app = test_app();
    let _ = app.update(Message::ClipboardPolled(PolledClipboard::Text(
        "keep me".to_string(),
    )));
    tokio::time::timeout(Duration::from_secs(10), async {
        while !app.clipboard_path.exists() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("history is saved");
    assert_eq!(app_in(&app.dir).clipboard.items[0].content, "keep me");
}

#[test]
fn a_toast_that_waits_for_the_window_expires_only_after_it_is_shown() {
    let later = Instant::now() + Duration::from_secs(60);
    assert!(Toast::new("Copied".to_string(), false, false).has_expired(later));

    let mut waiting = Toast::new("Backup failed".to_string(), true, true);
    assert!(!waiting.has_expired(later));
    waiting.start_timer();
    assert!(!waiting.has_expired(Instant::now()));
    assert!(waiting.has_expired(later));
}

fn scroll_offsets(lines: f32, between: Option<iced::Event>) -> Vec<f32> {
    let mut app = test_app();
    for i in 0..40 {
        app.clipboard.push_text(format!("copied text {i}"), 100);
    }
    app.mode = PaletteMode::Clipboard;
    app.recompute_clipboard_filter();
    let mut ui = iced_test::Simulator::with_size(
        iced::Settings::default(),
        (PALETTE_WIDTH, PALETTE_HEIGHT),
        app.view(window::Id::unique()),
    );
    let start = Instant::now();
    let frame = |ms| {
        iced::Event::Window(window::Event::RedrawRequested(
            start + Duration::from_millis(ms),
        ))
    };
    ui.point_at((200.0, 300.0));
    let delta = mouse::ScrollDelta::Lines { x: 0.0, y: lines };
    ui.simulate([
        frame(0),
        iced::Event::Mouse(mouse::Event::WheelScrolled { delta }),
    ]);
    ui.simulate((1..=4).map(|i| frame(i * 16)));
    ui.simulate(between);
    ui.simulate((5..=40).map(|i| frame(i * 16)));
    ui.into_messages()
        .filter_map(|message| match message {
            Message::ResultsScrolled { offset_y, .. } if offset_y > 0.0 => Some(offset_y),
            _ => None,
        })
        .collect()
}

#[test]
fn a_wheel_notch_glides_over_several_frames() {
    let offsets = scroll_offsets(-1.0, None);
    assert!(offsets.len() > 5, "{offsets:?}");
    assert!(offsets.is_sorted());
    let largest = offsets.windows(2).map(|w| w[1] - w[0]).fold(0.0, f32::max);
    assert!(offsets[0] < 20.0 && largest < 20.0, "{offsets:?}");
    assert!((offsets.last().unwrap() - 60.0).abs() < 0.1, "{offsets:?}");
}

#[test]
fn small_touchpad_steps_scroll_at_once() {
    assert_eq!(scroll_offsets(-0.25, None), [15.0]);

    let delta = mouse::ScrollDelta::Lines { x: 0.0, y: -0.5 };
    let small = iced::Event::Mouse(mouse::Event::WheelScrolled { delta });
    let end = scroll_offsets(-1.0, Some(small)).last().copied().unwrap();
    assert!((end - 90.0).abs() < 0.1, "{end}");
}

#[test]
fn a_key_press_stops_the_wheel_glide() {
    let down = iced_test::simulator::press_key(Key::Named(Named::ArrowDown), None);
    let offsets = scroll_offsets(-1.0, Some(down));
    assert!(!offsets.is_empty());
    assert!(*offsets.last().unwrap() < 50.0, "{offsets:?}");
}

#[cfg(unix)]
#[test]
fn a_failed_dropline_send_is_reported() {
    let run = |script: &str| {
        let mut shell = std::process::Command::new("sh");
        dropline_result(shell.args(["-c", script]).output())
    };
    assert_eq!(run("exit 0"), Ok(()));
    assert_eq!(
        run("echo 'error: peer not found' >&2; exit 1"),
        Err("Dropline failed: peer not found".to_owned())
    );
    assert_eq!(
        run("exit 1"),
        Err("Dropline failed: it stopped early".to_owned())
    );
}
