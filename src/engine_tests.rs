//! End-to-end tests run Studio windows with the Arko engine and Arko's mock
//! model server. The engine runs in real time on its own threads.
//! `wait_until` lets Studio process updates from those threads.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::component::WindowExt as _;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, TestAppContext};

use crate::backend::{ArkoBackend, SessionId};
use crate::live::{LiveSession, LiveSessions, Phase};
use crate::sidebar::Row;
use crate::testing::{self, Answer, Mock, reply, reply_after, wait_until};
use crate::tests::{act, open, open_title};
use crate::transcript::TranscriptView;
use crate::workspace::Workspace;
use crate::{Startup, menus};

/// A Studio app with an Arko data folder in a temporary directory. Sessions
/// use `mock` as the model server. The working directory for a new Agent
/// session is `work`.
struct App {
    _temp: tempfile::TempDir,
    root: PathBuf,
    work: PathBuf,
    window: AnyWindowHandle,
    workspace: Entity<Workspace>,
}

fn start(cx: &mut TestAppContext, mock: &Mock) -> App {
    start_with(cx, mock, |backend| backend)
}

/// Starts the app as in [`start`] but calls `backend` to customize the
/// default backend first.
fn start_with(
    cx: &mut TestAppContext,
    mock: &Mock,
    backend: impl FnOnce(ArkoBackend) -> ArkoBackend,
) -> App {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("arko");
    let work = temp.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    start_in_with(cx, mock, temp, root, work, backend)
}

fn start_in(
    cx: &mut TestAppContext,
    mock: &Mock,
    temp: tempfile::TempDir,
    root: PathBuf,
    work: PathBuf,
) -> App {
    start_in_with(cx, mock, temp, root, work, |backend| backend)
}

fn start_in_with(
    cx: &mut TestAppContext,
    mock: &Mock,
    temp: tempfile::TempDir,
    root: PathBuf,
    work: PathBuf,
    backend: impl FnOnce(ArkoBackend) -> ArkoBackend,
) -> App {
    // Allow the test scheduler to wait for the engine's threads to wake
    // Studio tasks, just as it would for real I/O.
    cx.executor().allow_parking();
    let backend = Arc::new(backend(
        ArkoBackend::new(&root).with_configure(mock.configure()),
    ));
    cx.update(|cx| crate::init(Startup::for_tests(backend), cx));
    let (window, workspace) = open(cx, 1300.);
    let view = cx.read(|cx| workspace.read(cx).session_view().clone());
    cx.update(|cx| view.update(cx, |view, cx| view.set_draft_folder(work.clone(), cx)));
    App {
        _temp: temp,
        root,
        work,
        window,
        workspace,
    }
}

impl App {
    fn shown(&self, cx: &mut TestAppContext) -> Option<Entity<LiveSession>> {
        cx.read(|cx| self.workspace.read(cx).live_session().cloned())
    }

    /// Types `text` in the composer and sends it with Enter.
    fn send(&self, cx: &mut TestAppContext, text: &str) {
        act(cx, self.window, |window, cx| window.input(text, cx));
        act(cx, self.window, |window, cx| window.press("enter", cx));
    }

    /// Returns the text of each item in the current session's feed.
    fn feed(&self, cx: &mut TestAppContext) -> Vec<String> {
        self.feed_of(self.shown(cx).as_ref(), cx)
    }

    fn feed_of(
        &self,
        session: Option<&Entity<LiveSession>>,
        cx: &mut TestAppContext,
    ) -> Vec<String> {
        cx.read(|cx| {
            session
                .and_then(|session| session.read(cx).feed().cloned())
                .map(|feed| {
                    feed.subscribe()
                        .0
                        .items
                        .into_iter()
                        .map(|item| item.text)
                        .collect()
                })
                .unwrap_or_default()
        })
    }

    fn wait_for_text(&self, cx: &mut TestAppContext, text: &str) {
        wait_until(cx, text, |cx| {
            self.feed(cx).iter().any(|item| item.contains(text))
        });
    }

    /// Draws the window and returns the current transcript if there is one.
    fn transcript(&self, cx: &mut TestAppContext) -> Option<Entity<TranscriptView>> {
        cx.update_window(self.window, |_, window, cx| window.render_frame(cx))
            .unwrap();
        cx.read(|cx| {
            self.workspace
                .read(cx)
                .session_view()
                .read(cx)
                .transcript(cx)
                .cloned()
        })
    }

    /// Waits until the current transcript has at least `rows` rows.
    fn wait_for_rows(&self, cx: &mut TestAppContext, rows: usize) {
        wait_until(cx, "the transcript's rows", |cx| {
            self.transcript(cx)
                .is_some_and(|view| cx.read(|cx| view.read(cx).row_count()) >= rows)
        });
    }

    fn composer_text(&self, cx: &mut TestAppContext) -> String {
        cx.read(|cx| {
            self.workspace
                .read(cx)
                .session_view()
                .read(cx)
                .composer()
                .read(cx)
                .text(cx)
        })
    }

    /// Closes all sessions as on quit and waits for them to end.
    fn close_all(&self, cx: &mut TestAppContext) {
        act(cx, self.window, |window, cx| {
            let sessions = LiveSessions::all(cx);
            crate::quit::close(sessions, false, window, cx);
        });
        wait_until(cx, "the sessions to end", |cx| {
            cx.read(|cx| LiveSessions::all(cx).is_empty())
        });
    }
}

/// Returns a mock reply after `delay` or immediately if `delay` is zero.
fn answer(text: &'static str, delay: Duration) -> Answer {
    if delay.is_zero() {
        reply("r1", text)
    } else {
        reply_after("r1", text, delay)
    }
}

#[gpui_kit::test]
fn a_first_message_starts_a_session_and_its_reply_arrives(cx: &mut TestAppContext) {
    let mock = Mock::start(|_, body| {
        if body.contains("Count the pears.") {
            answer("Seven pears.", Duration::ZERO)
        } else {
            answer("Hm.", Duration::ZERO)
        }
    });
    let app = start(cx, &mock);
    app.send(cx, "Count the pears.");
    // Studio immediately uses the first message as the session title and
    // clears the composer.
    assert_eq!(
        open_title(&app.workspace, cx).as_deref(),
        Some("Count the pears.")
    );
    assert_eq!(app.composer_text(cx), "");
    // With Last used, the next session also starts in Agent mode.
    assert_eq!(
        cx.read(|cx| crate::prefs::get(cx).new_sessions.last_mode),
        Some(crate::prefs::NewSessionMode::Agent)
    );
    app.wait_for_text(cx, "Seven pears.");
    assert!(mock.was_sent("Count the pears."));
    // The transcript shows the message and its reply.
    app.wait_for_rows(cx, 2);
    // The turn ends after the reply arrives. Wait for that final redraw
    // before measuring redraws during typing.
    wait_until(cx, "the turn to end", |cx| {
        app.shown(cx)
            .is_some_and(|session| cx.read(|cx| !session.read(cx).is_working()))
    });
    // Typing should redraw the composer but not the transcript.
    let transcript = app.transcript(cx).unwrap();
    let draw = |cx: &mut TestAppContext| {
        cx.run_until_parked();
        cx.update_window(app.window, |_, window, cx| window.draw(cx).clear(cx))
            .unwrap();
    };
    draw(cx);
    draw(cx);
    let drawn = cx.read(|cx| transcript.read(cx).render_count());
    for key in ["a", "b", "c", "backspace"] {
        // Dispatch the key as the platform does. The test helper `press`
        // would redraw the whole window around each keystroke.
        cx.update_window(app.window, |_, window, cx| {
            window.dispatch_keystroke(gpui_kit::Keystroke::parse(key).unwrap(), cx)
        })
        .unwrap();
        draw(cx);
    }
    assert_eq!(app.composer_text(cx), "ab");
    assert_eq!(cx.read(|cx| transcript.read(cx).render_count()), drawn);
    // Arko saves the session in its data folder. Studio lists it in the
    // sidebar and keeps the message in the input history.
    wait_until(cx, "the sidebar to list it", |cx| {
        cx.read(|cx| {
            app.workspace
                .read(cx)
                .sidebar()
                .read(cx)
                .rows()
                .iter()
                .any(|row| matches!(row, Row::Session { title, .. } if title == "Count the pears."))
        })
    });
    let sessions = arko::sessions::list(&app.root);
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].workspace.as_deref(), Some(app.work.as_path()));
    assert_eq!(
        cx.read(|cx| crate::history::InputHistory::entries(cx).to_vec()),
        ["Count the pears."]
    );
    // When a model or user renames an open but idle session, both the title
    // bar and the sidebar update.
    let shown = app.shown(cx).unwrap();
    cx.update(|cx| shown.update(cx, |session, cx| session.rename("Pears".into(), cx)));
    assert_eq!(open_title(&app.workspace, cx).as_deref(), Some("Pears"));
    wait_until(cx, "the sidebar to show the new name", |cx| {
        cx.read(|cx| {
            app.workspace
                .read(cx)
                .sidebar()
                .read(cx)
                .rows()
                .iter()
                .any(|row| matches!(row, Row::Session { title, .. } if title == "Pears"))
        })
    });
    app.close_all(cx);
    assert!(
        arko::sessions::list(&app.root)[0].holder.is_none(),
        "unlocked"
    );
}

/// Checks that dictation in the composer uses the session's feed and details
/// to favour words from that session.
#[gpui_kit::test]
fn a_recording_favours_the_words_of_its_session(cx: &mut TestAppContext) {
    use std::cell::RefCell;
    use std::rc::Rc;

    use arko::dictation::{DictationError, DictationOptions, Sink};
    use gpui_kit::component::speech::{AudioFormat, AudioInput, AudioSink, SpeechError};

    use crate::dictation::{Opened, Service, Speech};
    use crate::live::Link;

    /// A mock service that records whether each dictation request includes a
    /// session and refuses every request.
    struct Sessions(Rc<RefCell<Vec<bool>>>);

    impl Service for Sessions {
        fn open(
            &self,
            _: DictationOptions,
            _: Sink,
            session: Option<&Link>,
        ) -> Result<Box<dyn Opened>, DictationError> {
            self.0.borrow_mut().push(session.is_some());
            Err(DictationError::Busy)
        }

        fn downloads_without_asking(&self) -> bool {
            false
        }
    }

    struct Silence;

    impl AudioInput for Silence {
        fn start(
            &self,
            _: AudioFormat,
            _: AudioSink,
            _: &mut gpui_kit::App,
        ) -> Result<gpui_kit::Subscription, SpeechError> {
            Ok(gpui_kit::Subscription::new(|| {}))
        }
    }

    let mock = Mock::start(|_, _| answer("Seven pears.", Duration::ZERO));
    let app = start(cx, &mock);
    let opened = Rc::new(RefCell::new(Vec::new()));
    cx.update(|cx| {
        cx.set_global(Speech {
            service: Rc::new(Sessions(opened.clone())),
            input: Some(Rc::new(Silence)),
        })
    });
    app.send(cx, "Count the pears.");
    app.wait_for_text(cx, "Seven pears.");
    crate::tests::press_mouse(cx, app.window, "dictate", true);
    crate::tests::press_mouse(cx, app.window, "dictate", false);
    assert_eq!(*opened.borrow(), [true]);
    app.close_all(cx);
}

/// Checks that the sidebar and command palette update when the engine
/// reports a new name for a background session. For example, a model might
/// name the session after its first message. The window needn't regain
/// focus.
#[gpui_kit::test]
fn a_name_given_to_a_session_in_the_background_reaches_the_sidebar_and_the_palette(
    cx: &mut TestAppContext,
) {
    let mock = Mock::start(|_, _| answer("Done.", Duration::ZERO));
    let app = start(cx, &mock);
    app.send(cx, "Count the pears.");
    app.wait_for_text(cx, "Done.");
    let first = app.shown(cx).unwrap();
    wait_until(cx, "the first turn to end", |cx| {
        cx.read(|cx| !first.read(cx).is_working())
    });
    // Open a second session in the same window to put the first in the
    // background.
    act(cx, app.window, |window, cx| window.press("secondary-n", cx));
    app.send(cx, "Count the apples.");
    app.wait_for_text(cx, "Done.");
    assert_eq!(
        open_title(&app.workspace, cx).as_deref(),
        Some("Count the apples.")
    );
    cx.update(|cx| first.update(cx, |session, cx| session.rename("Pear count".into(), cx)));
    let listed = |cx: &mut TestAppContext| {
        cx.read(|cx| {
            let sidebar = app.workspace.read(cx).sidebar().read(cx);
            let row = sidebar
                .rows()
                .iter()
                .any(|row| matches!(row, Row::Session { title, .. } if title == "Pear count"));
            let entry = crate::palette::sections(sidebar.sessions())
                .iter()
                .filter(|section| section.title == "Go to session")
                .flat_map(|section| section.rows.iter())
                .any(|row| row.label == "Pear count");
            (row, entry)
        })
    };
    wait_until(cx, "the sidebar and the palette to list the name", |cx| {
        listed(cx) == (true, true)
    });
    app.close_all(cx);
}

/// Checks what happens to a pending request for a model to name a session.
/// Closing the session leaves the request running and the new name appears
/// in subsequent listings. Quitting Studio cancels the request and discards
/// any late reply.
fn name_asked_after_the_session_closed(cx: &mut TestAppContext, quits: bool) {
    use arko::session_names::Way;
    use arko::testing::{NamingFake, NamingStep, name_sessions_with};
    let mock = Mock::start(|_, _| answer("Done.", Duration::ZERO));
    let app = start(cx, &mock);
    arko::session_names::save(&app.root, &[Way::ClaudePlan]).unwrap();
    let gate = Arc::new(tokio::sync::Notify::new());
    let fake = NamingFake::new(&[(
        Way::ClaudePlan,
        NamingStep::Gated(gate.clone(), "Pear count"),
    )]);
    name_sessions_with(&app.root, fake.clone());
    app.send(cx, "Count the pears.");
    app.wait_for_text(cx, "Done.");
    wait_until(cx, "the model to be asked", |_| {
        fake.ways_asked().len() == 1
    });
    app.close_all(cx);
    if quits {
        cx.quit();
    }
    gate.notify_one();
    let title = || arko::sessions::list(&app.root).remove(0).title;
    if quits {
        std::thread::sleep(Duration::from_millis(500));
        cx.run_until_parked();
        assert!(
            fake.given().is_empty(),
            "the answer was not taken after quitting"
        );
        assert_eq!(title(), "Count the pears.");
    } else {
        until_real(cx, "the name to come", || title() == "Pear count");
    }
}

/// Waits up to 10 seconds of real time for `done` to return true. The test
/// clock can advance faster than the engine threads can run.
fn until_real(cx: &mut TestAppContext, what: &str, mut done: impl FnMut() -> bool) {
    let started = std::time::Instant::now();
    while !done() {
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "timed out waiting for {what}"
        );
        std::thread::sleep(Duration::from_millis(20));
        cx.run_until_parked();
    }
}

#[gpui_kit::test]
fn a_name_still_being_asked_arrives_after_the_session_closed(cx: &mut TestAppContext) {
    name_asked_after_the_session_closed(cx, false);
}

#[gpui_kit::test]
fn quitting_the_app_ends_a_name_that_is_being_asked(cx: &mut TestAppContext) {
    name_asked_after_the_session_closed(cx, true);
}

#[gpui_kit::test]
fn escape_stops_a_turn_and_send_comes_back(cx: &mut TestAppContext) {
    let mock = Mock::start(|_, _| answer("Too late.", Duration::from_secs(20)));
    let app = start(cx, &mock);
    app.send(cx, "Think for a long time.");
    wait_until(cx, "the turn to start", |cx| {
        app.shown(cx)
            .is_some_and(|session| cx.read(|cx| session.read(cx).is_working()))
    });
    act(cx, app.window, |window, _| {
        assert!(window.try_find("stop").is_some(), "Stop instead of Send");
        assert!(window.try_find("send").is_none());
    });
    let view = cx.read(|cx| app.workspace.read(cx).session_view().clone());
    assert_eq!(
        cx.read(|cx| view.read(cx).placeholder(cx)),
        "Add to the task while Arko works"
    );
    act(cx, app.window, |window, cx| window.press("escape", cx));
    wait_until(cx, "the turn to stop", |cx| {
        app.shown(cx)
            .is_some_and(|session| cx.read(|cx| !session.read(cx).is_working()))
    });
    act(cx, app.window, |window, _| {
        assert!(window.try_find("send").is_some());
    });
    assert!(!app.feed(cx).iter().any(|item| item.contains("Too late.")));
    app.close_all(cx);
}

/// Starts a mock model that calls `ask_user` with `questions` and `wait` on
/// its first turn. It continues in the meantime and replies “Thanks.” when
/// the user answers.
fn asking(questions: serde_json::Value, wait: bool) -> Mock {
    Mock::start(move |_, body| {
        // Check for q1 because the tool description includes examples for q3
        // and q4.
        if body.contains("The user answered q1") || body.contains("This message answers q1") {
            answer("Thanks.", Duration::ZERO)
        } else if body.contains("Asked q1") {
            answer("I’ll go on meanwhile.", Duration::ZERO)
        } else {
            let parameters = serde_json::json!({ "questions": questions.clone(), "wait": wait });
            let call = arko::testing::tool_call("t1", "ask_user", parameters);
            Box::pin(async move { call })
        }
    })
}

impl App {
    /// Sends `text` and advances the clock so Studio no longer counts the
    /// user as typing when the questions arrive.
    fn send_and_rest(&self, cx: &mut TestAppContext, text: &str) {
        self.send(cx, text);
        cx.executor().advance_clock(Duration::from_secs(3));
    }

    /// Draws the window and returns whether `id` is visible.
    fn shows(&self, cx: &mut TestAppContext, id: &'static str) -> bool {
        cx.update_window(self.window, |_, window, cx| {
            window.render_frame(cx);
            window.try_find(id).is_some()
        })
        .unwrap()
    }
}

/// Checks that questions open the answer panel automatically when the
/// message box is empty. The agent receives one note with the user's
/// choices, “You decide”, and any text from Other. The user can add text
/// to either kind of answer. The answers remain in a user bubble below the
/// questions even after the session resumes.
#[gpui_kit::test]
fn the_agents_questions_are_answered_in_the_panel(cx: &mut TestAppContext) {
    let mock = asking(
        serde_json::json!([
            { "question": "Tabs or spaces?", "choices": ["Tabs", "Spaces"], "default": "Spaces" },
            { "question": "Push now?", "default": "not yet" },
            { "question": "Which branch?" },
        ]),
        false,
    );
    let app = start(cx, &mock);
    app.send_and_rest(cx, "Indent the file.");
    app.wait_for_text(cx, "I’ll go on meanwhile.");
    wait_until(cx, "the answer panel", |cx| app.shows(cx, "answer-panel"));
    act(cx, app.window, |window, cx| {
        window.click(crate::questions::part("answer-choice", "q1", 1), cx);
        window.click(crate::questions::part("answer-you-decide", "q2", 0), cx);
    });
    let panel = cx
        .read(|cx| {
            app.workspace
                .read(cx)
                .session_view()
                .read(cx)
                .answer_panel()
                .cloned()
        })
        .unwrap();
    for (field, words) in [(0, "2 wide"), (1, "after the review"), (2, "main")] {
        act(cx, app.window, |window, cx| {
            panel.update(cx, |panel, cx| panel.focus_field(field, window, cx));
            window.input(words, cx);
        });
    }
    act(cx, app.window, |window, cx| window.click("answer-send", cx));
    app.wait_for_text(cx, "Thanks.");
    assert!(mock.was_sent("The user answered q1, q2 and q3."));
    assert!(mock.was_sent("q1 Tabs or spaces? Spaces, plus “2 wide”"));
    assert!(mock.was_sent(
        "q2 Push now? You decide (you said you'd assume: not yet), plus “after the review”"
    ));
    assert!(mock.was_sent("q3 Which branch? main"));
    assert!(!app.shows(cx, "answer-panel"));
    assert!(!app.shows(cx, "questions-chip"));
    let session = app.shown(cx).unwrap();
    let card = cx.read(|cx| {
        session
            .read(cx)
            .feed()
            .unwrap()
            .questions()
            .into_iter()
            .map(|question| question.state)
            .collect::<Vec<_>>()
    });
    assert_eq!(
        card,
        [
            arko::questions::QuestionState::Answered {
                answer: "Spaces, plus “2 wide”".into()
            },
            arko::questions::QuestionState::Answered {
                answer: "You decide, plus “after the review”".into()
            },
            arko::questions::QuestionState::Answered {
                answer: "main".into()
            },
        ]
    );
    let bubble_shows = |cx: &mut TestAppContext| {
        let session = app.shown(cx).unwrap();
        let card = cx.read(|cx| session.read(cx).feed().unwrap().questions()[0].item);
        cx.update_window(app.window, |_, window, cx| {
            window.render_frame(cx);
            window.try_find(("question-answers", card)).is_some()
                && (0..3).all(|n| {
                    window.try_find(("answer", card * 8 + n)).is_some()
                        && window
                            .try_find(("question-outcome", card * 8 + n))
                            .is_none()
                })
        })
        .unwrap()
    };
    wait_until(cx, "the answer bubble", bubble_shows);
    let id = cx.read(|cx| session.read(cx).id().cloned()).unwrap();
    app.close_all(cx);
    act(cx, app.window, |window, cx| {
        let workspace = app.workspace.clone();
        workspace.update(cx, |workspace, cx| workspace.open_session(id, window, cx));
    });
    app.wait_for_text(cx, "Thanks.");
    wait_until(cx, "the resumed answer bubble", bubble_shows);
    app.close_all(cx);
}

/// Checks the approval tray when the main agent requests a worker billed
/// per token. If worker billing requires confirmation, the worker waits
/// until the user clicks Approve. The agent receives the user's typed
/// message and the worker's report.
#[gpui_kit::test]
fn a_worker_billed_per_token_starts_once_approved_in_the_tray(cx: &mut TestAppContext) {
    const RUN: &str = "You are agent run";
    let mock = Mock::start(|_, body| {
        if body.contains(&format!("{RUN} r1")) {
            let done = arko::testing::complete("w1", "Indented.");
            return Box::pin(async move { done });
        }
        if body.contains("Indented.") {
            return reply("m3", "Done.");
        }
        if body.contains("call_m1") {
            return reply("m2", "Started it.");
        }
        let call = arko::testing::tool_call(
            "m1",
            "start_agent",
            serde_json::json!({ "agent": "worker", "task": "Indent it." }),
        );
        Box::pin(async move { call })
    });
    let app = start(cx, &mock);
    cx.update(|cx| {
        crate::prefs::update(cx, |prefs| {
            prefs.new_sessions.worker_billing = Some(arko::WorkerBilling::Ask)
        })
    });
    app.send_and_rest(cx, "Indent the file.");
    wait_until(cx, "the approval tray", |cx| app.shows(cx, "approval-tray"));
    let session = app.shown(cx).unwrap();
    let request = cx.read(|cx| session.read(cx).approvals()[0].clone());
    assert!(
        matches!(
            request.approval,
            arko::approvals::Approval::WorkerBilling(_)
        ),
        "{request:?}"
    );
    assert!(request.approval.option().is_some());
    assert!(!app.shows(cx, "answer-panel"));
    assert!(!mock.was_sent(&format!("{RUN} r1")), "it waits for the OK");
    act(cx, app.window, |window, _| window.activate_window());
    act(cx, app.window, |window, cx| {
        window.input("Keep it short", cx)
    });
    // Approve becomes available once the user has had time to read the
    // request.
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(
            arko::approvals::ShownApprovals::READ_MS,
        ));
    act(cx, app.window, |window, cx| {
        window.click("approval-approve", cx)
    });
    app.wait_for_text(cx, "Done.");
    assert!(mock.was_sent(&format!("{RUN} r1")));
    assert!(mock.was_sent("Keep it short"), "the words reach the agent");
    assert!(!app.shows(cx, "approval-tray"));
    assert_eq!(app.composer_text(cx), "");
    app.close_all(cx);
}

/// Checks that Esc in the message box closes the panel and attaches the
/// questions to the message box. The next message answers them.
#[gpui_kit::test]
fn the_next_message_answers_the_questions_attached(cx: &mut TestAppContext) {
    let mock = asking(
        serde_json::json!([{ "question": "Tabs or spaces?" }, { "question": "Push now?" }]),
        false,
    );
    let app = start(cx, &mock);
    app.send_and_rest(cx, "Indent the file.");
    app.wait_for_text(cx, "I’ll go on meanwhile.");
    wait_until(cx, "the answer panel", |cx| app.shows(cx, "answer-panel"));
    act(cx, app.window, |window, cx| window.press("escape", cx));
    assert!(!app.shows(cx, "answer-panel"));
    assert!(app.shows(cx, "questions-replying"));
    let view = cx.read(|cx| app.workspace.read(cx).session_view().clone());
    assert_eq!(
        cx.read(|cx| view.read(cx).placeholder(cx)),
        "Answer Arko’s questions"
    );
    app.send(cx, "Spaces, and not yet.");
    app.wait_for_text(cx, "Thanks.");
    assert!(mock.was_sent("(This message answers q1 and q2.)"));
    wait_until(cx, "the questions to close", |cx| {
        !app.shows(cx, "questions-replying") && !app.shows(cx, "questions-chip")
    });
    app.close_all(cx);
}

/// Checks that open questions occupy a single line in the transcript.
/// Clicking that line opens the answer panel. After the user replies, the
/// transcript shows the questions below the line and the message as typed,
/// without Arko's labels. Resuming the session preserves that record.
#[gpui_kit::test]
fn a_question_card_is_a_line_then_a_record_that_a_resume_keeps(cx: &mut TestAppContext) {
    let mock = asking(
        serde_json::json!([{ "question": "Tabs or spaces?" }, { "question": "Push now?" }]),
        false,
    );
    let app = start(cx, &mock);
    app.send_and_rest(cx, "Indent the file.");
    app.wait_for_text(cx, "I’ll go on meanwhile.");
    wait_until(cx, "the answer panel", |cx| app.shows(cx, "answer-panel"));
    act(cx, app.window, |window, cx| window.press("escape", cx));
    let session = app.shown(cx).unwrap();
    let card = cx.read(|cx| session.read(cx).feed().unwrap().questions()[0].item);
    let shows = |cx: &mut TestAppContext, id: gpui_kit::ElementId| {
        cx.update_window(app.window, |_, window, cx| {
            window.render_frame(cx);
            window.try_find(id).is_some()
        })
        .unwrap()
    };
    assert!(shows(cx, ("question-line", card).into()));
    assert!(!shows(cx, ("question", card * 8).into()), "the panel's");
    act(cx, app.window, |window, cx| {
        window.click(("question-line", card), cx)
    });
    assert!(app.shows(cx, "answer-panel"));
    act(cx, app.window, |window, cx| window.press("escape", cx));
    app.send(cx, "Spaces, and not yet.");
    app.wait_for_text(cx, "Thanks.");
    wait_until(cx, "the record", |cx| {
        shows(cx, ("question", card * 8 + 1).into())
    });
    let id = cx.read(|cx| session.read(cx).id().cloned()).unwrap();
    app.close_all(cx);
    act(cx, app.window, |window, cx| {
        let workspace = app.workspace.clone();
        workspace.update(cx, |workspace, cx| workspace.open_session(id, window, cx));
    });
    app.wait_for_text(cx, "Thanks.");
    let resumed = app.shown(cx).unwrap();
    let items = cx.read(|cx| {
        resumed
            .read(cx)
            .feed()
            .map(|feed| feed.subscribe().0.items)
            .unwrap_or_default()
    });
    assert!(
        items.iter().any(|item| item.text == "Spaces, and not yet."),
        "{items:#?}"
    );
    assert!(
        !items
            .iter()
            .any(|item| item.text.contains("This message answers"))
    );
    let card = items
        .iter()
        .find(|item| item.kind == arko::remote::Kind::Question)
        .expect("the card");
    let states: Vec<_> = card
        .questions
        .iter()
        .flatten()
        .map(|question| (question.number, question.state.clone()))
        .collect();
    assert_eq!(
        states,
        [
            (Some(1), arko::questions::QuestionState::AnsweredInMessage),
            (Some(2), arko::questions::QuestionState::AnsweredInMessage)
        ]
    );
    let card = card.id;
    wait_until(cx, "the resumed record", |cx| {
        shows(cx, ("question", card * 8 + 1).into())
    });
    app.close_all(cx);
}

/// Checks that a command runs while the agent waits for an answer and leaves
/// the question open. Long questions scroll within the panel so the message
/// box stays visible.
#[gpui_kit::test]
fn a_command_typed_while_the_agent_waits_runs_and_the_question_stays(cx: &mut TestAppContext) {
    let plan: Vec<String> = (1..=60).map(|step| format!("{step}. A step.")).collect();
    let mock = asking(
        serde_json::json!(format!("Shall I go ahead?\n\n{}", plan.join("\n"))),
        true,
    );
    let app = start(cx, &mock);
    app.send_and_rest(cx, "Plan the work.");
    let session = app.shown(cx).unwrap();
    wait_until(cx, "the question", |cx| {
        cx.read(|cx| session.read(cx).question().is_some())
    });
    wait_until(cx, "the answer panel", |cx| app.shows(cx, "answer-panel"));
    act(cx, app.window, |window, _| {
        let panel = window.find("answer-panel").bounds();
        assert!(panel.size.height <= window.viewport_size().height * 0.6 + gpui_kit::px(0.5));
        let composer = window.find("composer-field").bounds();
        assert!(composer.bottom() <= window.viewport_size().height);
        assert!(panel.bottom() <= composer.top());
    });
    app.send(cx, "/cost");
    wait_until(cx, "the cost", |cx| {
        app.feed(cx).iter().any(|item| item.contains('$'))
    });
    assert!(
        cx.read(|cx| session.read(cx).question().is_some()),
        "still asked"
    );
    assert!(!mock.was_sent("/cost"), "not an answer");
    act(cx, app.window, |window, cx| window.press("escape", cx));
    assert!(app.shows(cx, "questions-replying"));
    assert!(cx.read(|cx| session.read(cx).is_working()));
    app.send(cx, "Go ahead.");
    app.wait_for_text(cx, "Thanks.");
    app.close_all(cx);
}

#[gpui_kit::test]
fn a_slash_command_is_completed_from_the_menu_and_runs(cx: &mut TestAppContext) {
    let mock = Mock::start(|_, _| answer("Hello.", Duration::ZERO));
    let app = start(cx, &mock);
    app.send(cx, "Say hello.");
    app.wait_for_text(cx, "Hello.");
    act(cx, app.window, |window, cx| window.input("/co", cx));
    act(cx, app.window, |window, _| {
        assert!(window.try_find("slash-menu").is_some());
        assert!(window.try_find(("slash-item", 0usize)).is_some());
    });
    act(cx, app.window, |window, cx| window.press("tab", cx));
    assert_eq!(app.composer_text(cx), "/cost");
    act(cx, app.window, |window, cx| window.press("enter", cx));
    assert_eq!(app.composer_text(cx), "");
    app.wait_for_text(cx, "/cost");
    wait_until(cx, "the cost", |cx| {
        app.feed(cx)
            .iter()
            .any(|item| item.contains('$') || item.to_lowercase().contains("cost"))
    });
    app.close_all(cx);
}

/// Returns the names of the tools offered in the request.
fn offered(body: &str) -> Vec<String> {
    let body: serde_json::Value = serde_json::from_str(body).unwrap();
    body["tools"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|tool| tool["name"].as_str().map(String::from))
        .collect()
}

/// Returns the names of the tools offered in the last request containing
/// `text`.
fn offered_with(mock: &Mock, text: &str) -> Vec<String> {
    let bodies = mock.bodies.lock().unwrap();
    let body = bodies
        .iter()
        .rfind(|body| body.contains(text))
        .unwrap_or_else(|| panic!("no request sent {text:?}"));
    offered(body)
}

/// Checks that entering `/tools both` in the composer enables `run_code` as
/// it does in the terminal. The default Classic mode omits `run_code`.
#[cfg(feature = "code-mode")]
#[gpui_kit::test]
fn a_session_offers_run_code_when_its_tools_ask_for_it(cx: &mut TestAppContext) {
    use arko::code_mode::{RUN_CODE, Tools};
    let mock = Mock::start(|_, _| answer("Done.", Duration::ZERO));
    let app = start(cx, &mock);
    // Select Classic explicitly to override ARKO_TOOLS in the environment.
    cx.update(|cx| {
        crate::prefs::update(cx, |prefs| prefs.new_sessions.tools = Some(Tools::Classic))
    });
    app.send(cx, "Count the files.");
    app.wait_for_text(cx, "Done.");
    let session = app.shown(cx).unwrap();
    wait_until(cx, "the turn to end", |cx| {
        cx.read(|cx| !session.read(cx).is_working())
    });
    let tools = offered_with(&mock, "Count the files.");
    assert!(tools.iter().any(|tool| tool == "shell"), "{tools:?}");
    assert!(!tools.iter().any(|tool| tool == RUN_CODE), "{tools:?}");
    app.send(cx, "/tools both");
    app.wait_for_text(cx, "Tools are set to both.");
    app.send(cx, "Count them again.");
    wait_until(cx, "the next request", |_| {
        mock.was_sent("Count them again.")
    });
    let tools = offered_with(&mock, "Count them again.");
    assert!(tools.iter().any(|tool| tool == RUN_CODE), "{tools:?}");
    assert!(tools.iter().any(|tool| tool == "shell"), "{tools:?}");
    wait_until(cx, "the turn to end", |cx| {
        cx.read(|cx| !session.read(cx).is_working())
    });
    app.close_all(cx);
}

/// Checks that new sessions use the tools selected in Settings › Sessions.
/// In Code mode, agents can use the shell only through code.
#[cfg(feature = "code-mode")]
#[gpui_kit::test]
fn a_new_session_takes_the_tools_of_its_preferences(cx: &mut TestAppContext) {
    use arko::code_mode::{RUN_CODE, Tools};
    let mock = Mock::start(|_, _| answer("Done.", Duration::ZERO));
    let app = start(cx, &mock);
    cx.update(|cx| crate::prefs::update(cx, |prefs| prefs.new_sessions.tools = Some(Tools::Code)));
    app.send(cx, "List the folders.");
    app.wait_for_text(cx, "Done.");
    let tools = offered_with(&mock, "List the folders.");
    assert!(tools.iter().any(|tool| tool == RUN_CODE), "{tools:?}");
    assert!(!tools.iter().any(|tool| tool == "shell"), "{tools:?}");
    app.close_all(cx);
}

/// Checks that users signed in with ChatGPT can increase the main agent's
/// context window from session info, even during a turn. Arko saves the size
/// in its data folder via `/context-window`. Studio displays the new size
/// once the session reports it in the status.
#[gpui_kit::test]
fn the_context_window_raises_the_main_agents_window(cx: &mut TestAppContext) {
    let (go, gone) = tokio::sync::watch::channel(false);
    let mock = Mock::start(move |_, body| {
        if !body.contains("Count them again.") {
            return reply("a1", "Counted.");
        }
        let mut gone = gone.clone();
        let counted = arko::testing::reply("a2", "Counted again.");
        Box::pin(async move {
            gone.wait_for(|go| *go).await.unwrap();
            counted
        })
    });
    let configure = mock.configure_chatgpt();
    let app = start_with(cx, &mock, move |backend| backend.with_configure(configure));
    app.send(cx, "Count the files.");
    app.wait_for_text(cx, "Counted.");
    let session = app.shown(cx).unwrap();
    let setting = |cx: &mut TestAppContext| {
        cx.read(|cx| session.read(cx).reading().settings.chatgpt_window.clone())
    };
    wait_until(cx, "the session's window", |cx| setting(cx).is_some());
    let luna = setting(cx).unwrap();
    assert_eq!(
        (luna.model.as_str(), luna.tokens, luna.default, luna.max),
        ("gpt-6-luna", 272_000, 272_000, 872_000)
    );
    let title = cx.read(|cx| app.workspace.read(cx).title_bar().clone());
    title.update(cx, |title, cx| title.toggle_info(cx));
    let shown = |cx: &mut TestAppContext| {
        cx.update_window(app.window, |_, window, cx| {
            window.render_frame(cx);
            window
                .try_find("context-window")
                .and_then(|found| found.label().map(str::to_string))
        })
        .unwrap()
    };
    assert_eq!(shown(cx).as_deref(), Some("Context window, 272k"));
    let choose = |cx: &mut TestAppContext, item: usize| {
        act(cx, app.window, |window, cx| {
            window.click("context-window", cx)
        });
        act(cx, app.window, |window, cx| {
            window.within("popup-menu").click(item, cx)
        });
    };
    // The last menu item selects the largest context window.
    choose(cx, 7);
    wait_until(cx, "the raised window", |cx| {
        shown(cx).as_deref() == Some("Context window, 872k")
    });
    assert_eq!(setting(cx).unwrap().tokens, 872_000);
    let file = app.root.join("context-windows.json");
    let kept: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(kept, serde_json::json!({ "gpt-6-luna": 872_000 }));
    // Change the size during a turn. Session info has focus, so send the
    // message directly to the session.
    session
        .update(cx, |session, cx| {
            let message = arko::Message {
                text: "Count them again.".into(),
                ..Default::default()
            };
            session.send(arko::Input::Message(message), cx)
        })
        .unwrap();
    wait_until(cx, "the turn", |cx| {
        cx.read(|cx| session.read(cx).is_working())
    });
    choose(cx, 3);
    wait_until(cx, "the window set while the turn works", |cx| {
        shown(cx).as_deref() == Some("Context window, 500k")
    });
    assert!(cx.read(|cx| session.read(cx).is_working()));
    go.send(true).unwrap();
    app.wait_for_text(cx, "Counted again.");
    app.close_all(cx);
}

/// Checks the notification when a worker stops after a request fails with a
/// persistent error. Studio uses the same wording as Arko in the terminal
/// and includes the provider's reason. Stopping a worker from the workers
/// panel produces no notification.
#[gpui_kit::test]
fn a_worker_stopped_by_an_error_notifies_and_one_the_user_stops_doesnt(cx: &mut TestAppContext) {
    const RUN: &str = "You are agent run";
    let (go, gone) = tokio::sync::watch::channel(false);
    // Delay r1's failure until Studio lists it as active.
    let (refuse, refusing) = tokio::sync::watch::channel(false);
    let mock = Mock::start(move |_, body| {
        if body.contains(&format!("{RUN} r1")) {
            let body = r#"{"error":{"message":"Incorrect API key provided","type":"invalid_request_error","code":"invalid_api_key"}}"#;
            let refused = format!(
                "HTTP/1.1 401 Unauthorized\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let mut refusing = refusing.clone();
            return Box::pin(async move {
                refusing.wait_for(|refuse| *refuse).await.ok();
                refused
            });
        }
        if body.contains(&format!("{RUN} r2")) {
            // Keep r2 running until the user stops it.
            let mut gone = gone.clone();
            let done = arko::testing::complete("w1", "Reviewed.");
            return Box::pin(async move {
                gone.wait_for(|go| *go).await.ok();
                done
            });
        }
        let start = |id: &str, task: &str| {
            let call = arko::testing::tool_call(
                id,
                "start_agent",
                serde_json::json!({ "agent": "worker", "task": task }),
            );
            Box::pin(async move { call }) as Answer
        };
        if body.contains("call_m2") {
            reply(&format!("m3_{}", body.matches("Noted.").count()), "Noted.")
        } else if body.contains("call_m1") {
            start("m2", "Review it.")
        } else {
            start("m1", "Count the files.")
        }
    });
    let app = start(cx, &mock);
    app.send(cx, "Count and review.");
    wait_until(cx, "the session", |cx| app.shown(cx).is_some());
    let session = app.shown(cx).unwrap();
    let worker = |cx: &mut TestAppContext, id: &str| {
        cx.read(|cx| {
            session
                .read(cx)
                .workers()
                .iter()
                .find(|worker| worker.id == id)
                .cloned()
        })
    };
    let said = |cx: &mut TestAppContext| -> Vec<String> {
        cx.read(|cx| {
            crate::notifications::entries(cx)
                .iter()
                .map(|entry| entry.message.clone())
                .collect()
        })
    };
    wait_until(cx, "r1 to run", |cx| {
        worker(cx, "r1").is_some_and(|worker| worker.state.is_active())
    });
    refuse.send(true).unwrap();
    wait_until(cx, "r1's stop to notify", |cx| {
        said(cx).iter().any(|said| said.starts_with("r1 stopped ("))
    });
    let r1 = worker(cx, "r1").unwrap();
    assert_eq!(r1.state, arko::remote::WorkerState::Stopped);
    let notified = said(cx)
        .into_iter()
        .find(|said| said.starts_with("r1 stopped ("))
        .unwrap();
    assert!(
        notified.starts_with("r1 stopped (OpenAI request failed (invalid_api_key, status 401): Incorrect API key provided."),
        "{notified}"
    );

    wait_until(cx, "r2 to run", |cx| {
        worker(cx, "r2").is_some_and(|worker| worker.state.is_active())
    });
    act(cx, app.window, |window, cx| {
        window.dispatch_action(Box::new(menus::ToggleWorkersPanel), cx)
    });
    let panel = cx.read(|cx| app.workspace.read(cx).workers_panel().clone());
    act(cx, app.window, |window, cx| {
        panel.update(cx, |panel, cx| panel.show_worker("r2".into(), window, cx))
    });
    act(cx, app.window, |window, cx| window.click("worker-stop", cx));
    wait_until(cx, "r2 to stop", |cx| {
        worker(cx, "r2").is_some_and(|worker| worker.state == arko::remote::WorkerState::Stopped)
    });
    // Once the session reports no running workers, closing it no longer
    // requires confirmation.
    wait_until(cx, "no worker running", |cx| {
        cx.read(|cx| session.read(cx).reading().workers_running.is_empty())
    });
    let r2 = worker(cx, "r2").unwrap();
    assert_eq!(r2.error.as_deref(), Some("the user stopped the worker"));
    assert!(
        !said(cx).iter().any(|said| said.starts_with("r2")),
        "{:?}",
        said(cx)
    );
    go.send(true).unwrap();
    app.close_all(cx);
}

/// Checks that session info updates while open to show the handover size for
/// the workers' model alongside the general worker setting.
#[gpui_kit::test]
fn a_size_set_for_the_workers_model_shows_in_the_open_info(cx: &mut TestAppContext) {
    let mock = Mock::start(|_, _| answer("Checked.", Duration::ZERO));
    let configure = mock.configure();
    let app = start_with(cx, &mock, move |backend| {
        backend.with_configure(Arc::new(move |options| {
            configure(options);
            options.workers = Some(2);
            options.worker_model = Some("luna".into());
            options.workers_handover_at = Some(200_000);
        }))
    });
    app.send(cx, "Check it.");
    app.wait_for_text(cx, "Checked.");
    let session = app.shown(cx).unwrap();
    wait_until(cx, "the turn to end", |cx| {
        cx.read(|cx| !session.read(cx).is_working())
    });
    let title = cx.read(|cx| app.workspace.read(cx).title_bar().clone());
    let info = cx.read(|cx| title.read(cx).info().clone());
    title.update(cx, |title, cx| title.toggle_info(cx));
    wait_until(cx, "the info's facts", |cx| {
        cx.read(|cx| info.read(cx).facts().is_some())
    });
    let shown = |cx: &mut TestAppContext| {
        cx.update_window(app.window, |_, window, cx| {
            window.render_frame(cx);
            window.try_find("workers-model-size").is_some()
        })
        .unwrap()
    };
    assert!(!shown(cx), "no size is set for the model yet");
    session
        .update(cx, |session, cx| {
            session.send(arko::Input::Line("/handover-at luna 90k".into()), cx)
        })
        .unwrap();
    app.wait_for_text(cx, "Workers on luna hand over at 90k");
    wait_until(cx, "the size for the model", &shown);
    // Hide the model's handover size when it matches the general worker
    // setting. Show it again when the two differ.
    for (line, shows) in [
        ("/handover-at workers 90k", false),
        ("/handover-at workers 150k", true),
    ] {
        session
            .update(cx, |session, cx| {
                session.send(arko::Input::Line(line.into()), cx)
            })
            .unwrap();
        wait_until(cx, line, |cx| shown(cx) == shows);
    }
    app.close_all(cx);
}

/// Checks that the open workers panel updates a worker's handover size when
/// Arko reports the new size in its worker list.
#[gpui_kit::test]
fn a_size_set_for_a_worker_shows_in_its_view(cx: &mut TestAppContext) {
    const RUN: &str = "You are agent run";
    let mock = Mock::start(|_, body| {
        if body.contains(&format!("{RUN} r1")) {
            let done = arko::testing::complete("w1", "Indented.");
            return Box::pin(async move { done });
        }
        if body.contains("Indented.") {
            return reply("m3", "Done.");
        }
        if body.contains("call_m1") {
            return reply("m2", "Started it.");
        }
        let call = arko::testing::tool_call(
            "m1",
            "start_agent",
            serde_json::json!({ "agent": "worker", "task": "Indent it." }),
        );
        Box::pin(async move { call })
    });
    let app = start(cx, &mock);
    app.send(cx, "Indent the file.");
    app.wait_for_text(cx, "Done.");
    let session = app.shown(cx).unwrap();
    wait_until(cx, "the turn to end", |cx| {
        cx.read(|cx| !session.read(cx).is_working())
    });
    act(cx, app.window, |window, cx| {
        window.dispatch_action(Box::new(menus::ToggleWorkersPanel), cx)
    });
    let panel = cx.read(|cx| app.workspace.read(cx).workers_panel().clone());
    let line = |cx: &mut TestAppContext| cx.read(|cx| panel.read(cx).handover_line("r1"));
    let words = "hands over at 120k tokens of input";
    assert_eq!(line(cx), None);
    session
        .update(cx, |session, cx| {
            session.send(arko::Input::Line("/handover-at r1 120k".into()), cx)
        })
        .unwrap();
    wait_until(cx, "the size in r1's view", |cx| {
        line(cx).as_deref() == Some(words)
    });
    app.close_all(cx);
}

/// Checks that changing project skill review and Git settings updates the
/// open session's status on its web page without adding transcript entries.
/// The Git setting also applies to the project's `.arko` folder.
#[gpui_kit::test]
fn a_switch_changed_in_settings_reaches_the_open_session_silently(cx: &mut TestAppContext) {
    use crate::settings_page::{EXTENSIONS_PAGE, PROFILES_PAGE};
    let mock = Mock::start(|_, _| answer("Hello.", Duration::ZERO));
    let app = start(cx, &mock);
    let ignore = arko::arko_dir::ensure(&app.work, &app.root)
        .unwrap()
        .join(".gitignore");
    app.send(cx, "Say hello.");
    app.wait_for_text(cx, "Hello.");
    let session = app.shown(cx).unwrap();
    let live = |cx: &mut TestAppContext| cx.read(|cx| session.read(cx).reading().settings.clone());
    assert!(!live(cx).review_project_skills);
    assert!(live(cx).keep_agents_files_out_of_git);
    act(cx, app.window, |window, cx| window.press("secondary-,", cx));
    let settings = cx.read(|cx| app.workspace.read(cx).settings().unwrap().clone());
    let shows = |cx: &mut TestAppContext, id: &'static str| {
        cx.update_window(app.window, |_, window, cx| {
            window.render_frame(cx);
            window.try_find(id).is_some()
        })
        .unwrap()
    };
    cx.update(|cx| settings.update(cx, |settings, cx| settings.show_page(EXTENSIONS_PAGE, cx)));
    wait_until(cx, "the Approvals group", |cx| {
        shows(cx, "review-project-skills")
    });
    act(cx, app.window, |window, cx| {
        window.click("review-project-skills", cx)
    });
    wait_until(cx, "the session's status", |cx| {
        live(cx).review_project_skills
    });
    assert!(arko::extension_prefs::load(&app.root).review_project_skills);
    cx.update(|cx| settings.update(cx, |settings, cx| settings.show_page(PROFILES_PAGE, cx)));
    wait_until(cx, "the git switch", |cx| shows(cx, "keep-out-of-git"));
    act(cx, app.window, |window, cx| {
        window.click("keep-out-of-git", cx)
    });
    wait_until(cx, "the session's status", |cx| {
        !live(cx).keep_agents_files_out_of_git
    });
    assert!(!ignore.exists(), "the session's project follows it");
    let feed = app.feed_of(Some(&session), cx);
    assert!(
        !feed.iter().any(|item| {
            item.contains("/extensions")
                || item.contains("Review project skills")
                || item.contains("out of git")
        }),
        "{feed:?}"
    );
    app.close_all(cx);
}

#[gpui_kit::test]
fn a_session_streams_on_while_the_window_shows_another(cx: &mut TestAppContext) {
    let mock = Mock::start(|_, body| {
        if body.contains("The slow one.") {
            answer("Slow answer.", Duration::from_secs(6))
        } else {
            answer("Quick answer.", Duration::ZERO)
        }
    });
    let app = start(cx, &mock);
    app.send(cx, "The slow one.");
    let slow = app.shown(cx).unwrap();
    wait_until(cx, "the slow turn to start", |cx| {
        cx.read(|cx| slow.read(cx).is_working() && slow.read(cx).id().is_some())
    });
    let slow_id: SessionId = cx.read(|cx| slow.read(cx).id().cloned().unwrap());

    // The first session keeps working while a second opens in the same
    // window.
    act(cx, app.window, |window, cx| window.press("secondary-n", cx));
    assert_eq!(open_title(&app.workspace, cx), None);
    app.send(cx, "The quick one.");
    app.wait_for_text(cx, "Quick answer.");
    let indicator = |cx: &mut TestAppContext| cx.read(|cx| LiveSessions::indicator(&slow_id, cx));
    wait_until(cx, "the sidebar's spinner", |cx| {
        indicator(cx).working
            && cx
                .update_window(app.window, |_, window, cx| {
                    window.render_frame(cx);
                    (0..20usize).any(|row| window.try_find(("row-working", row)).is_some())
                })
                .unwrap()
    });
    // When the background turn ends, the sidebar shows a dot until the
    // window displays that session again.
    wait_until(cx, "the slow reply", |cx| {
        app.feed_of(Some(&slow), cx)
            .iter()
            .any(|item| item.contains("Slow answer."))
    });
    let has_news =
        |cx: &mut TestAppContext| cx.read(|cx| crate::notifications::has_news(&slow_id, cx));
    wait_until(cx, "the sidebar's dot", |cx| has_news(cx));
    act(cx, app.window, |window, cx| {
        let workspace = app.workspace.clone();
        workspace.update(cx, |workspace, cx| {
            workspace.open_session(slow_id.clone(), window, cx)
        });
    });
    assert!(!has_news(cx));
    assert_eq!(cx.read(|cx| LiveSessions::all(cx).len()), 2);
    // The transcript now includes the reply that arrived in the background.
    app.wait_for_rows(cx, 2);
    app.close_all(cx);
}

#[gpui_kit::test]
fn a_projects_mcp_servers_are_approved_in_a_dialog(cx: &mut TestAppContext) {
    let mock = Mock::start(|_, _| answer("Hello.", Duration::ZERO));
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("arko");
    let work = temp.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    std::fs::write(
        work.join(".mcp.json"),
        r#"{ "mcpServers": { "echo": { "command": "this-program-isnt-there" } } }"#,
    )
    .unwrap();
    let app = start_in(cx, &mock, temp, root, work);
    app.send(cx, "Say hello.");
    wait_until(cx, "the approval dialog", |cx| {
        cx.update_window(app.window, |_, window, cx| {
            window.render_frame(cx);
            window.try_find("mcp-approval").is_some()
        })
        .unwrap()
    });
    act(cx, app.window, |window, cx| window.click("mcp-refuse", cx));
    // The session opens without the project's MCP servers. Arko remembers
    // the refusal.
    app.wait_for_text(cx, "Hello.");
    let approvals = std::fs::read_to_string(app.root.join("mcp-approvals.json")).unwrap();
    assert!(approvals.contains("echo"), "{approvals}");
    app.close_all(cx);
}

#[gpui_kit::test]
fn a_session_closed_before_it_opened_never_sends_its_first_message(cx: &mut TestAppContext) {
    let mock = Mock::start(|_, _| answer("Hello.", Duration::ZERO));
    let app = start(cx, &mock);
    std::fs::write(
        app.work.join(".mcp.json"),
        r#"{ "mcpServers": { "echo": { "command": "this-program-isnt-there" } } }"#,
    )
    .unwrap();
    app.send(cx, "Say hello.");
    // Close the session while it waits for approval.
    wait_until(cx, "the approval dialog", |cx| {
        cx.update_window(app.window, |_, window, cx| {
            window.render_frame(cx);
            window.try_find("mcp-approval").is_some()
        })
        .unwrap()
    });
    let session = app.shown(cx).unwrap();
    act(cx, app.window, |window, cx| {
        crate::quit::close(LiveSessions::all(cx), false, window, cx);
    });
    // Studio answers the prompt so the session can end without waiting for
    // the user.
    wait_until(cx, "the session to end", |cx| {
        cx.read(|cx| !session.read(cx).is_running())
    });
    assert!(cx.read(|cx| LiveSessions::all(cx).is_empty()));
    assert!(
        mock.bodies.lock().unwrap().is_empty(),
        "nothing went to the model"
    );
    wait_until(cx, "the message back", |cx| {
        app.composer_text(cx) == "Say hello."
    });
}

#[gpui_kit::test]
fn a_session_open_elsewhere_says_who_has_it(cx: &mut TestAppContext) {
    let mock = Mock::start(|_, _| answer("Done.", Duration::ZERO));
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("arko");
    let work = temp.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    let id = testing::create_session(&root, &work, "Count the pears.");
    // Start a separate Arko session outside Studio to hold the lock.
    let mut options = arko::Options {
        root: Some(root.clone()),
        session: arko::SessionChoice::Resume(id.0.clone()),
        app: "arko",
        app_name: "Arko in a terminal",
        ..arko::Options::default()
    };
    (mock.configure())(&mut options);
    let other = arko::spawn(options, Arc::new(arko::NoPrompter));
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let seam = runtime
        .block_on(other.opened)
        .unwrap()
        .unwrap_or_else(|error| panic!("{error}"));
    let app = start_in(cx, &mock, temp, root, work);
    // The window reports the conflict and keeps the current view.
    act(cx, app.window, |window, cx| {
        let workspace = app.workspace.clone();
        workspace.update(cx, |workspace, cx| {
            workspace.open_session(id.clone(), window, cx)
        });
    });
    wait_until(cx, "the refusal", |cx| {
        cx.update_window(app.window, |_, window, cx| {
            !window.notifications(cx).is_empty()
        })
        .unwrap()
    });
    assert_eq!(open_title(&app.workspace, cx), None);
    // The error identifies the app and the process holding the lock.
    let entry = arko::sessions::list(&app.root)
        .into_iter()
        .map(|entry| crate::backend::SessionEntry {
            id: SessionId(entry.id),
            title: entry.title,
            mode: crate::backend::Mode::Agent,
            workspace: entry.workspace,
            model: entry.model,
            main_model: entry.main_model,
            created: entry.created.into(),
            last_active: None,
            conversations: Vec::new(),
            holder: None,
            had_workers: false,
        })
        .next()
        .unwrap();
    let session = cx.update(|cx| LiveSession::resume(&entry, cx));
    wait_until(cx, "the session to be refused", |cx| {
        cx.read(|cx| matches!(session.read(cx).phase(), Phase::Failed(_)))
    });
    let Phase::Failed(why) = cx.read(|cx| session.read(cx).phase().clone()) else {
        unreachable!()
    };
    assert!(
        why.starts_with(&format!(
            "It’s open in Arko in a terminal (process {})",
            std::process::id()
        )),
        "{why}"
    );
    seam.input
        .send(arko::Input::Quit(Some(Vec::new())))
        .unwrap();
    runtime.block_on(other.ended).unwrap();
}

#[gpui_kit::test]
fn closing_a_session_with_a_background_job_asks_first(cx: &mut TestAppContext) {
    let mock = Mock::start(|index, _| {
        if index == 0 {
            let call = arko::testing::tool_call(
                "j1",
                "terminal_start",
                serde_json::json!({ "command": "sleep 60", "terminal": "false" }),
            );
            Box::pin(async move { call })
        } else {
            answer("Started it.", Duration::ZERO)
        }
    });
    let app = start(cx, &mock);
    app.send(cx, "Start the long job.");
    app.wait_for_text(cx, "Started it.");
    let session = app.shown(cx).unwrap();
    wait_until(cx, "the job in the status", |cx| {
        cx.read(|cx| !session.read(cx).reading().jobs.is_empty())
    });
    act(cx, app.window, |window, cx| {
        window.dispatch_action(Box::new(menus::CloseSession), cx)
    });
    act(cx, app.window, |window, cx| {
        assert!(window.has_active_dialog(cx));
        assert!(window.try_find("quit-work").is_some());
        window.within("dialog").click("cancel", cx);
    });
    assert!(cx.read(|cx| session.read(cx).is_running()));
    act(cx, app.window, |window, cx| {
        window.dispatch_action(Box::new(menus::CloseSession), cx)
    });
    // “Don't ask again” takes effect only when the user confirms.
    act(cx, app.window, |window, cx| window.click("dont-ask", cx));
    assert!(cx.read(|cx| crate::prefs::get(cx).sessions.ask_before_quit));
    act(cx, app.window, |window, cx| {
        window.within("dialog").click("ok", cx)
    });
    assert!(!cx.read(|cx| crate::prefs::get(cx).sessions.ask_before_quit));
    wait_until(cx, "the session to end", |cx| {
        cx.read(|cx| *session.read(cx).phase() == Phase::Ended)
    });
    assert_eq!(
        open_title(&app.workspace, cx),
        None,
        "back to a new session"
    );
    // Closing the session also stopped the job.
    assert!(cx.read(|cx| LiveSessions::all(cx).is_empty()));
}

#[gpui_kit::test]
fn a_turn_that_ends_after_its_window_closed_gives_the_session_news(cx: &mut TestAppContext) {
    // Allow time for the window to close before the reply arrives even on a
    // busy machine.
    let mock = Mock::start(|_, _| answer("Slow answer.", Duration::from_secs(6)));
    let app = start(cx, &mock);
    let (second, _) = open(cx, 1300.);
    app.send(cx, "The slow one.");
    let slow = app.shown(cx).unwrap();
    wait_until(cx, "the slow turn", |cx| {
        cx.read(|cx| slow.read(cx).is_working() && slow.read(cx).id().is_some())
    });
    let id = cx.read(|cx| slow.read(cx).id().cloned().unwrap());
    // Close the session's window but leave the second window open.
    cx.update_window(app.window, |_, window, cx| {
        assert!(crate::chrome::can_close(window, cx));
        window.remove_window();
    })
    .unwrap();
    cx.run_until_parked();
    wait_until(cx, "the reply", |cx| {
        cx.read(|cx| !slow.read(cx).is_working())
    });
    assert!(cx.read(|cx| crate::notifications::has_news(&id, cx)));
    act(cx, second, |window, cx| {
        crate::quit::close(LiveSessions::all(cx), false, window, cx);
    });
    wait_until(cx, "the sessions to end", |cx| {
        cx.read(|cx| LiveSessions::all(cx).is_empty())
    });
}

/// Checks that moving a long command to the background from its row lets the
/// agent continue. The row tracks the background job and Stop ends it.
#[cfg(unix)]
#[gpui_kit::test]
fn a_running_command_moves_to_the_background_from_its_row(cx: &mut TestAppContext) {
    let mock = Mock::start(|index, _| {
        if index == 0 {
            let call = arko::testing::tool_call(
                "m1",
                "shell",
                serde_json::json!({ "command": "sleep 60" }),
            );
            Box::pin(async move { call })
        } else {
            answer("It goes on in the background.", Duration::ZERO)
        }
    });
    let app = start(cx, &mock);
    app.send(cx, "Build it.");
    let session = app.shown(cx).unwrap();
    wait_until(cx, "the command to be movable", |cx| {
        cx.read(|cx| !session.read(cx).reading().movable.is_empty())
    });
    let item = cx.read(|cx| session.read(cx).reading().movable[0]);
    let drawn = |cx: &mut TestAppContext, id: (&'static str, u64)| {
        cx.update_window(app.window, |_, window, cx| {
            window.render_frame(cx);
            window.try_find(id).is_some()
        })
        .unwrap()
    };
    wait_until(cx, "Move to background", |cx| {
        drawn(cx, ("move-call", item))
    });
    act(cx, app.window, |window, cx| {
        window.click(("move-call", item), cx)
    });
    app.wait_for_text(cx, "It goes on in the background.");
    assert!(mock.was_sent("in the background as job "));
    wait_until(cx, "Stop", |cx| drawn(cx, ("stop-job", item)));
    act(cx, app.window, |window, cx| {
        window.click(("stop-job", item), cx)
    });
    let outcome = |cx: &mut TestAppContext| {
        cx.read(|cx| {
            let feed = session.read(cx).feed().cloned().unwrap();
            let call = feed.subscribe().0.items.into_iter().find(|i| i.id == item);
            call.and_then(|call| call.outcome)
        })
    };
    wait_until(cx, "the job to stop", |cx| {
        outcome(cx).as_deref() == Some("stopped")
    });
    wait_until(cx, "Stop to go", |cx| !drawn(cx, ("stop-job", item)));
    app.close_all(cx);
}

/// Checks that the tool call row shows the agent's running monitor and a
/// Stop button. The quit dialog identifies the monitor by the command it
/// watches. Clicking Stop ends the monitor and updates the row.
#[cfg(unix)]
#[gpui_kit::test]
fn a_monitor_shows_on_its_calls_row_and_stops_from_it(cx: &mut TestAppContext) {
    let mock = Mock::start(|index, _| {
        if index == 0 {
            let call = arko::testing::tool_call(
                "w1",
                "monitor_start",
                serde_json::json!({ "command": "sleep 600", "pattern": "ERROR" }),
            );
            Box::pin(async move { call })
        } else {
            answer("Watching it.", Duration::ZERO)
        }
    });
    let app = start(cx, &mock);
    app.send(cx, "Watch the server.");
    app.wait_for_text(cx, "Watching it.");
    let session = app.shown(cx).unwrap();
    wait_until(cx, "the monitor in the status", |cx| {
        cx.read(|cx| !session.read(cx).reading().jobs.is_empty())
    });
    let work = cx.read(|cx| session.read(cx).running_work());
    assert_eq!(work.jobs.len(), 1);
    assert_eq!(work.jobs[0].command, "monitor · sleep 600");
    let call = |cx: &mut TestAppContext| {
        cx.read(|cx| {
            let feed = session.read(cx).feed().cloned().unwrap();
            let items = feed.subscribe().0.items;
            items
                .into_iter()
                .find(|item| item.tool.as_deref() == Some("monitor_start"))
                .unwrap()
        })
    };
    let item = call(cx).id;
    assert_eq!(call(cx).outcome.as_deref(), Some("monitoring"));
    let drawn = |cx: &mut TestAppContext, id: (&'static str, u64)| {
        cx.update_window(app.window, |_, window, cx| {
            window.render_frame(cx);
            window.try_find(id).is_some()
        })
        .unwrap()
    };
    wait_until(cx, "Stop", |cx| drawn(cx, ("stop-job", item)));
    let transcript = app.transcript(cx).unwrap();
    let said = |cx: &mut TestAppContext| cx.read(|cx| transcript.read(cx).job_text(item));
    assert_eq!(said(cx).as_deref(), Some("Monitoring · ends in 30 min"));
    act(cx, app.window, |window, cx| {
        window.dispatch_action(Box::new(menus::CloseSession), cx)
    });
    act(cx, app.window, |window, cx| {
        assert!(window.has_active_dialog(cx));
        assert!(window.try_find("quit-work").is_some());
        window.within("dialog").click("cancel", cx);
    });
    act(cx, app.window, |window, cx| {
        window.click(("stop-job", item), cx)
    });
    wait_until(cx, "the monitor to stop", |cx| {
        call(cx).outcome.as_deref() == Some("stopped")
    });
    wait_until(cx, "Stop to go", |cx| !drawn(cx, ("stop-job", item)));
    assert_eq!(said(cx).as_deref(), Some("Stopped"));
    app.close_all(cx);
}

/// Starts a session with a background job and waits for the sidebar to list
/// the session.
fn a_session_with_a_job(cx: &mut TestAppContext) -> (Mock, App, Entity<LiveSession>, SessionId) {
    let mock = Mock::start(|index, _| {
        if index == 0 {
            let call = arko::testing::tool_call(
                "j1",
                "terminal_start",
                serde_json::json!({ "command": "sleep 60", "terminal": "false" }),
            );
            Box::pin(async move { call })
        } else {
            answer("Started it.", Duration::ZERO)
        }
    });
    let app = start(cx, &mock);
    app.send(cx, "Start the long job.");
    app.wait_for_text(cx, "Started it.");
    let session = app.shown(cx).unwrap();
    wait_until(cx, "the job in the status", |cx| {
        cx.read(|cx| !session.read(cx).reading().jobs.is_empty())
    });
    let id = cx.read(|cx| session.read(cx).id().cloned().unwrap());
    wait_until(cx, "the sidebar to list it", |cx| {
        cx.read(|cx| {
            let sidebar = app.workspace.read(cx).sidebar().read(cx);
            sidebar.sessions().iter().any(|entry| entry.id == id)
        })
    });
    (mock, app, session, id)
}

impl App {
    /// Chooses Delete… for `id` in the sidebar and confirms with Delete in
    /// the dialog.
    fn delete(&self, id: &SessionId, cx: &mut TestAppContext) {
        act(cx, self.window, |window, cx| {
            let sidebar = self.workspace.read(cx).sidebar().clone();
            sidebar.update(cx, |sidebar, cx| {
                sidebar.confirm_delete(id.clone(), window, cx)
            });
        });
        wait_until(cx, "the delete dialog", |cx| {
            cx.update_window(self.window, |_, window, cx| {
                window.render_frame(cx);
                window.has_active_dialog(cx)
            })
            .unwrap()
        });
        act(cx, self.window, |window, cx| {
            window.within("dialog").click("ok", cx)
        });
    }
}

#[gpui_kit::test]
fn quitting_with_no_window_open_asks_about_the_work_in_a_new_one(cx: &mut TestAppContext) {
    let (_mock, app, session, _) = a_session_with_a_job(cx);
    // Simulate closing the last window on macOS. Sessions keep running.
    cx.update_window(app.window, |_, window, _| window.remove_window())
        .unwrap();
    cx.run_until_parked();
    assert!(cx.read(|cx| cx.windows().is_empty()));
    cx.update(crate::chrome::quit);
    cx.run_until_parked();
    let window = cx
        .read(|cx| cx.windows().first().copied())
        .expect("a window to ask in");
    act(cx, window, |window, cx| {
        assert!(window.try_find("quit-work").is_some());
        window.within("dialog").click("cancel", cx);
    });
    assert!(cx.read(|cx| session.read(cx).is_running()), "kept");
    act(cx, window, |window, cx| {
        crate::quit::close(LiveSessions::all(cx), false, window, cx);
    });
    act(cx, window, |window, cx| {
        window.within("dialog").click("ok", cx)
    });
    wait_until(cx, "the session to end", |cx| {
        cx.read(|cx| LiveSessions::all(cx).is_empty())
    });
}

#[gpui_kit::test]
fn deleting_a_session_with_running_work_asks_to_stop_it_then_deletes_it(cx: &mut TestAppContext) {
    let (_mock, app, session, id) = a_session_with_a_job(cx);
    app.delete(&id, cx);
    // After the Delete dialog closes, Studio asks whether to stop the job.
    act(cx, app.window, |window, cx| {
        assert!(window.try_find("quit-work").is_some());
        window.within("dialog").click("ok", cx);
        assert!(!window.has_active_dialog(cx), "no dialog left behind");
    });
    wait_until(cx, "the session to end", |cx| {
        cx.read(|cx| *session.read(cx).phase() == Phase::Ended)
    });
    wait_until(cx, "the delete", |_| {
        arko::sessions::list(&app.root).is_empty()
    });
    wait_until(cx, "the sidebar to drop it", |cx| {
        cx.read(|cx| {
            let sidebar = app.workspace.read(cx).sidebar().read(cx);
            !sidebar.sessions().iter().any(|entry| entry.id == id)
        })
    });
}

#[gpui_kit::test]
fn a_cancelled_delete_leaves_nothing_behind_for_a_later_close(cx: &mut TestAppContext) {
    let (_mock, app, session, id) = a_session_with_a_job(cx);
    app.delete(&id, cx);
    act(cx, app.window, |window, cx| {
        assert!(window.try_find("quit-work").is_some());
        window.within("dialog").click("cancel", cx);
        assert!(!window.has_active_dialog(cx), "no dialog left behind");
    });
    assert!(cx.read(|cx| session.read(cx).is_running()));
    // Closing the session later leaves it on disk.
    act(cx, app.window, |window, cx| {
        window.dispatch_action(Box::new(menus::CloseSession), cx)
    });
    act(cx, app.window, |window, cx| {
        window.within("dialog").click("ok", cx)
    });
    wait_until(cx, "the session to end", |cx| {
        cx.read(|cx| *session.read(cx).phase() == Phase::Ended)
    });
    for _ in 0..20 {
        cx.run_until_parked();
        cx.executor().advance_clock(crate::live::FRAME);
    }
    assert_eq!(arko::sessions::list(&app.root).len(), 1, "still there");
}

#[gpui_kit::test]
fn an_agent_session_switches_to_chat_after_saying_what_it_costs(cx: &mut TestAppContext) {
    let mock = Mock::start(|_, body| {
        if body.contains("Now just talk.") {
            answer("Talking.", Duration::ZERO)
        } else {
            answer("Working.", Duration::ZERO)
        }
    });
    let app = start(cx, &mock);
    app.send(cx, "Start working.");
    app.wait_for_text(cx, "Working.");
    let session = app.shown(cx).unwrap();
    wait_until(cx, "the turn to end", |cx| {
        cx.read(|cx| !session.read(cx).is_working())
    });
    app.wait_for_rows(cx, 2);
    let before = app.transcript(cx).unwrap();
    act(cx, app.window, |window, cx| window.click("mode-model", cx));
    // Once the conversation has started, the switch says what it costs.
    wait_until(cx, "the cost of switching", |cx| {
        cx.update_window(app.window, |_, window, cx| {
            window.render_frame(cx);
            window.try_find("mode-about").is_some()
        })
        .unwrap()
    });
    act(cx, app.window, |window, cx| window.click("mode-chat", cx));
    wait_until(cx, "the switch dialog", |cx| {
        cx.update_window(app.window, |_, window, cx| {
            window.render_frame(cx);
            window.try_find("switch-mode").is_some()
        })
        .unwrap()
    });
    act(cx, app.window, |window, cx| {
        window.within("dialog").click("ok", cx)
    });
    // The engine closes the session and Studio reopens it as a chat. The
    // window keeps showing the same session.
    wait_until(cx, "the session to open again as a chat", |cx| {
        cx.read(|cx| {
            let session = session.read(cx);
            session.mode() == crate::backend::Mode::Chat
                && *session.phase() == Phase::Open
                && session.reading().models.started
        })
    });
    assert_eq!(
        app.shown(cx).map(|shown| shown.entity_id()),
        Some(session.entity_id())
    );
    // Studio drops the original feed and the tasks that read it.
    let feed_tasks = cx.read(|cx| session.read(cx).feed_tasks());
    assert_eq!(feed_tasks, 4);
    // The new feed has its own transcript of the conversation so far.
    app.wait_for_rows(cx, 2);
    assert_ne!(
        app.transcript(cx).map(|view| view.entity_id()),
        Some(before.entity_id())
    );
    app.send(cx, "Now just talk.");
    app.wait_for_text(cx, "Talking.");
    assert_eq!(
        arko::sessions::list(&app.root)[0].mode,
        arko::sessions::Mode::Chat
    );
    // With Last used, the next session starts in Chat mode.
    assert_eq!(
        cx.read(|cx| crate::prefs::get(cx).new_sessions.last_mode),
        Some(crate::prefs::NewSessionMode::Chat)
    );
    app.close_all(cx);
}

/// Checks that closing a session during a switch between Chat and Agent ends
/// the session. Once the engine shuts down, Studio can finish a pending
/// deletion instead of reopening the session.
#[gpui_kit::test]
fn a_close_during_a_switch_ends_the_session(cx: &mut TestAppContext) {
    let mock = Mock::start(|_, _| answer("Working.", Duration::ZERO));
    let app = start(cx, &mock);
    app.send(cx, "Start working.");
    app.wait_for_text(cx, "Working.");
    let session = app.shown(cx).unwrap();
    wait_until(cx, "the turn to end", |cx| {
        cx.read(|cx| !session.read(cx).is_working())
    });
    let closed = std::rc::Rc::new(std::cell::Cell::new(false));
    act(cx, app.window, |window, cx| {
        session
            .update(cx, |session, cx| {
                session.switch_mode(crate::backend::Mode::Chat, None, cx)
            })
            .detach();
        let closed = closed.clone();
        crate::quit::close_then(
            vec![session.clone()],
            "It wasn’t deleted.",
            window,
            cx,
            move |_, _| closed.set(true),
        );
    });
    wait_until(cx, "the session to end, or to open again", |cx| {
        cx.read(|cx| {
            let session = session.read(cx);
            *session.phase() == Phase::Ended
                || (*session.phase() == Phase::Open && session.opening() == 2)
        })
    });
    assert_eq!(cx.read(|cx| session.read(cx).phase().clone()), Phase::Ended);
    wait_until(cx, "the close to finish", |_| closed.get());
    assert_eq!(
        arko::sessions::list(&app.root)[0].mode,
        arko::sessions::Mode::Chat
    );
}

/// Checks that Studio ends the session and notifies the user if the engine
/// stops without reporting why, as it might after a panic.
#[gpui_kit::test]
fn a_session_whose_engine_stops_unsaid_ends(cx: &mut TestAppContext) {
    let mock = Mock::start(|_, _| answer("Working.", Duration::ZERO));
    let app = start_with(cx, &mock, ArkoBackend::with_ends_unsaid);
    app.send(cx, "Start working.");
    app.wait_for_text(cx, "Working.");
    let session = app.shown(cx).unwrap();
    wait_until(cx, "the turn to end", |cx| {
        cx.read(|cx| !session.read(cx).is_working())
    });
    act(cx, app.window, |window, cx| {
        crate::quit::close(vec![session.clone()], false, window, cx);
    });
    wait_until(cx, "the session to end", |cx| {
        cx.read(|cx| *session.read(cx).phase() == Phase::Ended)
    });
    assert!(cx.read(|cx| LiveSessions::all(cx).is_empty()));
    act(cx, app.window, |window, cx| {
        assert_eq!(window.notifications(cx).len(), 1, "Arko stopped")
    });
}

/// Checks that the session ends if the engine stops without reporting why
/// immediately after startup. Studio receives the shutdown before it can
/// process the startup result.
#[gpui_kit::test]
fn a_session_whose_engine_stops_as_it_opens_ends(cx: &mut TestAppContext) {
    use std::sync::atomic::Ordering::SeqCst;

    let mock = Mock::start(|_, _| answer("Working.", Duration::ZERO));
    let held = Arc::new(crate::backend::HeldStart::default());
    let app = start_with(cx, &mock, |backend| backend.with_held_start(held.clone()));
    act(cx, app.window, |window, cx| {
        window.input("Start working.", cx)
    });
    let waiting = testing::attempts_waiting();
    cx.update_window(app.window, |_, window, cx| window.press("enter", cx))
        .unwrap();
    // Run the scheduler just until the task is waiting for the session to
    // open.
    while testing::attempts_waiting() == waiting {
        assert!(
            cx.dispatcher.tick(false),
            "the attempt should be able to run"
        );
    }
    let session = app.shown(cx).unwrap();
    assert_eq!(
        cx.read(|cx| session.read(cx).phase().clone()),
        Phase::Opening
    );
    held.release.store(true, SeqCst);
    let until = std::time::Instant::now() + testing::WAIT;
    while !held.forwarded.load(SeqCst) {
        assert!(std::time::Instant::now() < until, "the opening and the end");
        std::thread::sleep(Duration::from_millis(1));
    }
    cx.run_until_parked();
    assert_eq!(cx.read(|cx| session.read(cx).phase().clone()), Phase::Ended);
}

#[gpui_kit::test]
fn an_image_goes_with_the_message(cx: &mut TestAppContext) {
    let mock = Mock::start(|_, _| answer("A single pixel.", Duration::ZERO));
    let app = start(cx, &mock);
    let composer = cx.read(|cx| {
        app.workspace
            .read(cx)
            .session_view()
            .read(cx)
            .composer()
            .clone()
    });
    cx.update(|cx| {
        composer.update(cx, |composer, cx| {
            composer.attach_image(
                crate::composer::Attached::new(
                    gpui_kit::ImageFormat::Png,
                    testing::PNG.to_vec(),
                    Some("pixel.png".into()),
                ),
                cx,
            )
        })
    });
    app.send(cx, "What is this?");
    app.wait_for_text(cx, "A single pixel.");
    assert!(mock.was_sent("What is this?"));
    assert!(
        mock.was_sent("data:image/png;base64,"),
        "the image went to the model"
    );
    // The message retains the image for the transcript thumbnail.
    let session = app.shown(cx);
    let images = cx.read(|cx| {
        session
            .and_then(|session| session.read(cx).feed().cloned())
            .map(|feed| {
                feed.subscribe()
                    .0
                    .items
                    .iter()
                    .find(|item| item.text == "What is this?")
                    .map(|item| item.images.len())
            })
    });
    assert_eq!(images, Some(Some(1)));
    assert!(cx.read(|cx| composer.read(cx).images().is_empty()), "sent");
    app.close_all(cx);
}

/// Checks that a new session skips missing or invalid MCP config files
/// listed in Settings › Advanced. The session opens, sends the message, and
/// reports each file it skipped.
#[gpui_kit::test]
fn a_session_opens_without_the_mcp_config_files_it_cant_read(cx: &mut TestAppContext) {
    let mock = Mock::start(|_, _| answer("Hello.", Duration::ZERO));
    let app = start(cx, &mock);
    let folder = app.root.parent().unwrap().to_path_buf();
    let invalid = folder.join("notes.json");
    std::fs::write(&invalid, "{}").unwrap();
    let files = vec![folder.join("gone.json"), invalid];
    cx.update(|cx| crate::prefs::update(cx, |prefs| prefs.advanced.mcp_config = files));
    app.send(cx, "Say hello.");
    app.wait_for_text(cx, "Hello.");
    let session = app.shown(cx).unwrap();
    assert_eq!(cx.read(|cx| session.read(cx).phase().clone()), Phase::Open);
    assert!(mock.was_sent("Say hello."));
    let notes = cx.read(|cx| {
        session
            .read(cx)
            .feed()
            .unwrap()
            .subscribe()
            .0
            .items
            .into_iter()
            .filter(|item| item.kind == arko::remote::Kind::Notice)
            .map(|item| item.text)
            .collect::<Vec<_>>()
    });
    for file in ["gone.json", "notes.json"] {
        assert_eq!(
            notes.iter().filter(|note| note.contains(file)).count(),
            1,
            "{notes:?}"
        );
    }
    app.close_all(cx);
}

/// Checks delivery of a direct message while two workers run. The user
/// chooses Message for r1 in the workers panel and sends the message from
/// the composer. Only r1 receives it directly. The main agent gets one
/// copy in its news if copies are enabled. Worker r2 never receives it.
/// In every view the message appears only in r1's transcript.
#[gpui_kit::test]
fn a_message_to_a_worker_reaches_it_and_shows_in_its_transcript_only(cx: &mut TestAppContext) {
    use crate::prefs::TranscriptView as View;

    const RUN: &str = "You are agent run";
    let (go, gone) = tokio::sync::watch::channel(false);
    let mock = Mock::start(move |_, body| {
        // Pause both workers until the user sends a message to r1. Each
        // worker then takes one step and reports.
        for (run, step, report) in [("r1", "w", "Indented."), ("r2", "v", "Tested.")] {
            if body.contains(&format!("{RUN} {run}")) {
                if body.contains(&format!("call_{step}1")) {
                    let done = arko::testing::complete(&format!("{step}2"), report);
                    return Box::pin(async move { done });
                }
                let mut gone = gone.clone();
                let call = arko::testing::tool_call(
                    &format!("{step}1"),
                    "shell",
                    serde_json::json!({ "command": "echo hi" }),
                );
                return Box::pin(async move {
                    gone.wait_for(|go| *go).await.unwrap();
                    call
                });
            }
        }
        let start = |id: &str, task: &str| {
            let call = arko::testing::tool_call(
                id,
                "start_agent",
                serde_json::json!({ "agent": "worker", "task": task }),
            );
            Box::pin(async move { call }) as Answer
        };
        if body.contains("Indented.") || body.contains("Tested.") {
            reply(&format!("m4_{}", body.matches("Noted.").count()), "Noted.")
        } else if body.contains("call_m2") {
            reply("m3", "Started them.")
        } else if body.contains("call_m1") {
            start("m2", "Test it.")
        } else {
            start("m1", "Indent it.")
        }
    });
    let app = start(cx, &mock);
    // New sessions send copies only if the preference is enabled.
    cx.update(|cx| crate::prefs::update(cx, |prefs| prefs.new_sessions.message_copies = true));
    app.send(cx, "Indent and test.");
    app.wait_for_text(cx, "Started them.");
    act(cx, app.window, |window, cx| {
        window.dispatch_action(Box::new(menus::ToggleWorkersPanel), cx)
    });
    let bodies = |run: &str| -> Vec<String> {
        let head = format!("{RUN} {run}");
        let bodies = mock.bodies.lock().unwrap();
        bodies
            .iter()
            .filter(|b| b.contains(&head))
            .cloned()
            .collect()
    };
    wait_until(cx, "the workers to run", |_| {
        !bodies("r1").is_empty() && !bodies("r2").is_empty()
    });

    let panel = cx.read(|cx| app.workspace.read(cx).workers_panel().clone());
    let view = cx.read(|cx| app.workspace.read(cx).session_view().clone());
    act(cx, app.window, |window, cx| {
        panel.update(cx, |panel, cx| panel.show_worker("r1".into(), window, cx))
    });
    act(cx, app.window, |window, cx| {
        window.click("worker-message", cx)
    });
    assert_eq!(
        cx.read(|cx| view.read(cx).target().cloned()).as_deref(),
        Some("r1")
    );
    app.send(cx, "Use tabs.");
    let session = app.shown(cx).unwrap();
    let items = |cx: &mut TestAppContext| {
        cx.read(|cx| session.read(cx).feed().unwrap().subscribe().0.items)
    };
    wait_until(cx, "the message in the feed", |cx| {
        items(cx).iter().any(|item| item.text == "Use tabs.")
    });
    // The docked panel already shows the message in r1's transcript, so
    // Studio skips the notification.
    act(cx, app.window, |window, cx| {
        assert!(gpui_kit::component::WindowExt::notifications(window, cx).is_empty())
    });
    go.send(true).unwrap();
    // Closing requires confirmation while the session still reports running
    // workers.
    wait_until(cx, "the lead to hear both reports", |cx| {
        let lead = mock.bodies.lock().unwrap().iter().any(|body| {
            !body.contains(RUN) && body.contains("Indented.") && body.contains("Tested.")
        });
        lead && cx.read(|cx| {
            let session = session.read(cx);
            !session.is_working() && session.running_work().workers.is_empty()
        })
    });

    let read = bodies("r1").pop().unwrap();
    assert!(
        read.contains("The user sent you a message directly.") && read.contains(":\\n  Use tabs."),
        "{read}"
    );
    for body in bodies("r2") {
        assert!(!body.contains("Use tabs."), "{body}");
    }
    let lead = mock
        .bodies
        .lock()
        .unwrap()
        .iter()
        .rfind(|body| !body.contains(RUN))
        .unwrap()
        .clone();
    assert_eq!(lead.matches("Use tabs.").count(), 1, "{lead}");
    let at = lead.find("Use tabs.").unwrap();
    let copy = "The user sent r1 a message directly (a copy for you):";
    let heading = lead[..at].rfind(copy).expect(&lead);
    assert!(at - heading - copy.len() <= "\\n\\n".len(), "{lead}");
    // The feed records a user message for r1.
    let sent: Vec<_> = items(cx)
        .into_iter()
        .filter(|item| item.text.contains("Use tabs."))
        .map(|item| (item.agent, item.kind))
        .collect();
    assert_eq!(sent, [("r1".to_string(), arko::remote::Kind::User)]);

    let shown = |cx: &mut TestAppContext, worker: Option<&str>| {
        if let Some(worker) = worker {
            act(cx, app.window, |window, cx| {
                panel.update(cx, |panel, cx| panel.show_worker(worker.into(), window, cx))
            });
        }
        cx.update_window(app.window, |_, window, cx| window.render_frame(cx))
            .unwrap();
        cx.read(|cx| {
            let transcript = match worker {
                Some(_) => panel.read(cx).transcript().unwrap().clone(),
                None => view.read(cx).transcript(cx).unwrap().clone(),
            };
            transcript.read(cx).shown_user_messages()
        })
    };
    for each in [View::Full, View::Quiet, View::Messages] {
        cx.update(|cx| crate::prefs::update(cx, |prefs| prefs.view = each));
        assert_eq!(shown(cx, None), ["Indent and test."], "{each:?}");
        assert_eq!(shown(cx, Some("r1")), ["Use tabs."], "{each:?}");
        assert!(shown(cx, Some("r2")).is_empty(), "{each:?}");
    }
    let exported = cx.read(|cx| {
        view.read(cx)
            .transcript(cx)
            .unwrap()
            .read(cx)
            .export_items()
    });
    assert!(!exported.iter().any(|item| item.text.contains("Use tabs.")));
    app.close_all(cx);
}

/// Measures frame times and counts redraws of the session view and
/// transcript. The workspace, sidebar, status bar, composer, session view,
/// and transcript each request frames in turn. The test runs 40 turns, so
/// it is ignored by default.
///
/// ```sh
/// cargo test --lib frames_around_a_long_session -- --ignored --nocapture
/// ```
///
/// Each step requests a frame and draws one more, so the time per step
/// covers two draws of the window. The test platform skips text shaping.
/// Timing varies with system load, so the test reports the fastest batch.
#[gpui_kit::test]
#[ignore]
fn frames_around_a_long_session(cx: &mut TestAppContext) {
    use std::time::Instant;

    let mock = Mock::start(|_, body| {
        let n = body.matches("Question ").count();
        let text = format!(
            "Answer {n}, the first paragraph, with `code` and **bold** words in it.\n\nThe second paragraph of answer {n} goes on a while, so that it wraps over a couple of lines in the column.\n\n- a list item\n- another one\n\n```rust\nfn answer_{n}() {{}}\n```\n\nAnd a last paragraph."
        );
        Box::pin(async move { arko::testing::reply("r1", &text) })
    });
    let app = start(cx, &mock);
    for n in 0..40 {
        app.send(cx, &format!("Question {n}"));
        app.wait_for_text(cx, &format!("Answer {}", n + 1));
        wait_until(cx, "the turn to end", |cx| {
            app.shown(cx)
                .is_some_and(|session| cx.read(|cx| !session.read(cx).is_working()))
        });
    }
    let transcript = app.transcript(cx).unwrap();
    let (sidebar, status, view) = cx.read(|cx| {
        let workspace = app.workspace.read(cx);
        (
            workspace.sidebar().clone(),
            workspace.status_bar().clone(),
            workspace.session_view().clone(),
        )
    });
    let composer = cx.read(|cx| view.read(cx).composer().clone());
    let draw = |cx: &mut TestAppContext| {
        cx.update_window(app.window, |_, window, cx| window.draw(cx).clear(cx))
            .unwrap();
    };
    for _ in 0..5 {
        cx.run_until_parked();
        draw(cx);
    }
    eprintln!("{} rows", cx.read(|cx| transcript.read(cx).row_count()));
    let draws = |cx: &mut TestAppContext| {
        cx.read(|cx| {
            (
                view.read(cx).render_count(),
                transcript.read(cx).render_count(),
            )
        })
    };
    let frames = |cx: &mut TestAppContext, name: &str, ask: &dyn Fn(&mut TestAppContext)| {
        const BATCHES: usize = 15;
        const STEPS: usize = 20;
        let (session_view, rows) = draws(cx);
        let mut times = Vec::new();
        for _ in 0..BATCHES {
            let start = Instant::now();
            for _ in 0..STEPS {
                ask(cx);
                draw(cx);
            }
            times.push(start.elapsed());
        }
        times.sort();
        let (session_view_after, rows_after) = draws(cx);
        eprintln!(
            "{name}: {:.2} ms a step (the fastest of {BATCHES} batches), the session view drew {} times and the transcript {} times in {} steps",
            times[0].as_secs_f64() * 1000. / STEPS as f64,
            session_view_after - session_view,
            rows_after - rows,
            BATCHES * STEPS
        );
    };
    for _ in 0..2 {
        frames(cx, "the workspace", &|cx| {
            app.workspace.update(cx, |_, cx| cx.notify())
        });
        frames(cx, "the sidebar", &|cx| {
            sidebar.update(cx, |_, cx| cx.notify())
        });
        frames(cx, "the status bar", &|cx| {
            status.update(cx, |_, cx| cx.notify())
        });
        frames(cx, "the composer", &|cx| {
            composer.update(cx, |_, cx| cx.notify())
        });
        frames(cx, "the session view", &|cx| {
            view.update(cx, |_, cx| cx.notify())
        });
        frames(cx, "the transcript", &|cx| {
            transcript.update(cx, |_, cx| cx.notify())
        });
    }
    app.close_all(cx);
}

/// Runs 40 turns with a mock model. The model responds to “The last
/// question” by starting a long-running shell command.
fn a_long_session(cx: &mut TestAppContext) -> (App, Mock) {
    let mock = Mock::start(|_, body| {
        if body.contains("The last question") {
            if body.contains("call_m1") {
                return reply("r1", "Done.");
            }
            let call = arko::testing::tool_call(
                "m1",
                "shell",
                serde_json::json!({ "command": "sleep 30" }),
            );
            return Box::pin(async move { call });
        }
        let n = body.matches("Question ").count();
        let text = format!(
            "Answer {n}, the first paragraph, with `code` and **bold** words in it.\n\nThe second paragraph of answer {n} goes on a while, so that it wraps over a couple of lines in the column.\n\n- a list item\n- another one\n\n```rust\nfn answer_{n}() {{}}\n```\n\nAnd a last paragraph."
        );
        Box::pin(async move { arko::testing::reply("r1", &text) })
    });
    let app = start(cx, &mock);
    cx.update(|cx| {
        crate::prefs::update(cx, |prefs| {
            prefs.appearance.motion = crate::prefs::Motion::On
        });
        cx.set_reduce_motion(false);
    });
    for n in 0..40 {
        app.send(cx, &format!("Question {n}"));
        app.wait_for_text(cx, &format!("Answer {}", n + 1));
        wait_until(cx, "the turn to end", |cx| {
            app.shown(cx)
                .is_some_and(|session| cx.read(|cx| !session.read(cx).is_working()))
        });
    }
    (app, mock)
}

/// Measures CPU time per second of spinner animation. The test platform
/// draws a frame every 1/60 second of simulated time without shaping text.
/// The test reports the lowest CPU time over 12 simulated seconds and the
/// average number of redraws per second for the session view and transcript.
fn spinner_seconds(cx: &mut TestAppContext, app: &App, name: &str) {
    // Use thread CPU time rather than wall time to exclude time spent
    // waiting for other programs to release the CPU.
    fn cpu_time() -> Duration {
        std::fs::read_to_string("/proc/thread-self/schedstat")
            .ok()
            .and_then(|stat| stat.split_whitespace().next()?.parse::<u64>().ok())
            .map(Duration::from_nanos)
            .unwrap_or_default()
    }

    let transcript = app.transcript(cx).unwrap();
    let view = cx.read(|cx| app.workspace.read(cx).session_view().clone());
    for _ in 0..30 {
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_millis(17));
    }
    let draws = |cx: &mut TestAppContext| {
        cx.read(|cx| {
            (
                view.read(cx).render_count(),
                transcript.read(cx).render_count(),
            )
        })
    };
    const SECONDS: usize = 12;
    crate::testing::count_renders();
    let (session_view, rows_drawn) = draws(cx);
    let mut times = Vec::new();
    for _ in 0..SECONDS {
        let start = cpu_time();
        for _ in 0..60 {
            cx.executor().advance_clock(Duration::from_micros(16_667));
            // The spinners advance once per display frame.
            cx.update_window(app.window, |_, window, cx| {
                window.simulate_next_frame(cx);
            })
            .unwrap();
            cx.run_until_parked();
        }
        times.push(cpu_time() - start);
    }
    times.sort();
    let (session_view_after, rows_drawn_after) = draws(cx);
    let per_second = |name: &str| {
        crate::testing::renders()
            .get(name)
            .copied()
            .unwrap_or_default() as f64
            / SECONDS as f64
    };
    eprintln!(
        "{name}: {:.2} ms a second (the fastest of {SECONDS}). A second draws the workspace {:.1} times, the sidebar {:.1}, the session view {:.1} and the transcript {:.1}",
        times[0].as_secs_f64() * 1000.,
        per_second("Workspace"),
        per_second("Sidebar"),
        (session_view_after - session_view) as f64 / SECONDS as f64,
        (rows_drawn_after - rows_drawn) as f64 / SECONDS as f64,
    );
}

/// Measures the cost of animating a running command's spinner on every frame
/// in a long session. The test runs 40 turns, so it's ignored by default.
///
/// ```sh
/// cargo test --lib frames_while_a_command_runs -- --ignored --nocapture
/// ```
#[gpui_kit::test]
#[ignore]
fn frames_while_a_command_runs(cx: &mut TestAppContext) {
    let (app, _mock) = a_long_session(cx);
    app.send(cx, "The last question");
    let session = app.shown(cx).unwrap();
    wait_until(cx, "the command to run", |cx| {
        cx.read(|cx| !session.read(cx).reading().movable.is_empty())
    });
    spinner_seconds(cx, &app, "a command running in the shown session");
    // The command is still running when the app closes the session.
    app.close_all(cx);
}

/// Measures the cost of updating a background session's sidebar spinner on
/// every frame while a long session is open. The test runs 40 turns, so it's
/// ignored by default.
///
/// ```sh
/// cargo test --lib frames_while_another_session_works -- --ignored --nocapture
/// ```
#[gpui_kit::test]
#[ignore]
fn frames_while_another_session_works(cx: &mut TestAppContext) {
    let (app, _mock) = a_long_session(cx);
    let long = app.shown(cx).unwrap();
    // Start a command in a second session, then return to the long one.
    act(cx, app.window, |window, cx| window.click("new-session", cx));
    let view = cx.read(|cx| app.workspace.read(cx).session_view().clone());
    cx.update(|cx| view.update(cx, |view, cx| view.set_draft_folder(app.work.clone(), cx)));
    app.send(cx, "The last question");
    let other = app.shown(cx).unwrap();
    wait_until(cx, "the command to run", |cx| {
        cx.read(|cx| !other.read(cx).reading().movable.is_empty())
    });
    // The sidebar lists the group and both sessions.
    wait_until(cx, "the sidebar's rows", |cx| {
        cx.update_window(app.window, |_, window, cx| {
            window.render_frame(cx);
            window.try_find(("row", 2usize)).is_some()
        })
        .unwrap()
    });
    for row in 1..3usize {
        act(cx, app.window, |window, cx| window.click(("row", row), cx));
        if app.shown(cx).map(|shown| shown.entity_id()) == Some(long.entity_id()) {
            break;
        }
    }
    assert_eq!(
        app.shown(cx).map(|shown| shown.entity_id()),
        Some(long.entity_id())
    );
    app.wait_for_rows(cx, 40);
    let spinning = cx
        .update_window(app.window, |_, window, cx| {
            window.render_frame(cx);
            (0..3usize).any(|row| window.try_find(("row-working", row)).is_some())
        })
        .unwrap();
    assert!(spinning, "the sidebar shows no spinner");
    spinner_seconds(
        cx,
        &app,
        "a spinner in the sidebar next to the long session",
    );
    app.close_all(cx);
}

/// Measures frame times for the whole window at the end of a long
/// conversation. The test groups frames by the views they redraw. It first
/// times a running command alone, then the same command while a worker
/// writes. `TURNS` sets the conversation length and defaults to 300. The
/// test is ignored by default.
///
/// ```sh
/// TURNS=300 cargo test --lib frames_at_the_end_of_a_long_conversation -- --ignored --nocapture
/// ```
#[gpui_kit::test]
#[ignore]
fn frames_at_the_end_of_a_long_conversation(cx: &mut TestAppContext) {
    use std::time::Instant;

    let mock = Mock::start(|_, body| {
        if body.contains("Wait a while") {
            return reply_after("r3", "Waited.", Duration::from_secs(60));
        }
        if body.contains("The last question") {
            if body.contains("call_m1") {
                return reply("r2", "Done.");
            }
            let call = arko::testing::tool_call(
                "m1",
                "shell",
                serde_json::json!({ "command": "sleep 30" }),
            );
            return Box::pin(async move { call });
        }
        reply("r1", "Hello.")
    });
    let app = start(cx, &mock);
    cx.update(|cx| {
        crate::prefs::update(cx, |prefs| {
            prefs.appearance.motion = crate::prefs::Motion::On;
            if std::env::var("VIEW").as_deref() == Ok("quiet") {
                prefs.view = crate::prefs::TranscriptView::Quiet;
            }
        });
        cx.set_reduce_motion(false);
    });
    app.send(cx, "Hi");
    app.wait_for_text(cx, "Hello.");
    let session = app.shown(cx).unwrap();
    wait_until(cx, "the turn to end", |cx| {
        cx.read(|cx| !session.read(cx).is_working())
    });
    let turns = std::env::var("TURNS")
        .ok()
        .and_then(|turns| turns.parse().ok())
        .unwrap_or(300);
    let feed = cx.read(|cx| session.read(cx).feed().cloned().unwrap());
    crate::transcript::frame_tests::long_conversation(&feed, turns, 8);
    app.wait_for_rows(cx, turns * 10);
    let transcript = app.transcript(cx).unwrap();
    let view = cx.read(|cx| app.workspace.read(cx).session_view().clone());
    let step = |cx: &mut TestAppContext| {
        cx.executor().advance_clock(Duration::from_micros(16_667));
        cx.update_window(app.window, |_, window, cx| {
            window.simulate_next_frame(cx);
        })
        .unwrap();
        cx.run_until_parked();
    };
    let settle = |cx: &mut TestAppContext| {
        for _ in 0..240 {
            step(cx);
        }
    };
    settle(cx);
    eprintln!(
        "{turns} turns: {} rows",
        cx.read(|cx| transcript.read(cx).row_count())
    );
    let draws = |cx: &mut TestAppContext| {
        cx.read(|cx| {
            (
                view.read(cx).render_count(),
                transcript.read(cx).render_count(),
            )
        })
    };
    let frames = |cx: &mut TestAppContext, name: &str, before: &dyn Fn(usize)| {
        let ms = |d: Duration| d.as_secs_f64() * 1000.;
        let mut kinds: std::collections::BTreeMap<&str, Vec<Duration>> = Default::default();
        crate::testing::count_renders();
        let mut workspace = 0;
        for n in 0..300 {
            before(n);
            let drawn = draws(cx);
            let start = Instant::now();
            step(cx);
            let took = start.elapsed();
            let after = draws(cx);
            let workspaces = crate::testing::renders()
                .get("Workspace")
                .copied()
                .unwrap_or_default();
            let kind = if after.1 > drawn.1 {
                "the transcript"
            } else if after.0 > drawn.0 {
                "the session view"
            } else if workspaces > workspace {
                "the workspace"
            } else {
                "nothing"
            };
            workspace = workspaces;
            kinds.entry(kind).or_default().push(took);
        }
        eprintln!("{name}:");
        for (kind, mut times) in kinds {
            times.sort();
            eprintln!(
                "  {} frames drawing {kind}: median {:.3} ms, p90 {:.3} ms, max {:.3} ms",
                times.len(),
                ms(times[times.len() / 2]),
                ms(times[times.len() * 9 / 10]),
                ms(*times.last().unwrap())
            );
        }
    };
    app.send(cx, "The last question");
    wait_until(cx, "the command to run", |cx| {
        cx.read(|cx| !session.read(cx).reading().movable.is_empty())
    });
    settle(cx);
    frames(cx, "a command runs", &|_| {});
    feed.worker("r9", "Fix the parser", arko::remote::WorkerChange::Started);
    settle(cx);
    let words = |n: usize| {
        let event = arko_workflows::WorkflowEvent {
            timestamp: chrono::Utc::now(),
            workflow_run_id: uuid::Uuid::nil(),
            agent_name: "r9".into(),
            agent_run_id: uuid::Uuid::nil(),
            event: arko_agents::AgentEvent::AssistantResponseChunk(format!("word {n} ")),
        };
        feed.event(&event, Some("r9"));
    };
    frames(cx, "a command runs and a worker writes", &|n| words(n));
    feed.worker(
        "r9",
        "",
        arko::remote::WorkerChange::Finished { report: "Done." },
    );
    app.close_all(cx);
}

/// Checks that the window's text selection receives the drop event at the
/// end of a sidebar resize. Otherwise the selection keeps following the
/// pointer over the transcript.
#[gpui_kit::test]
fn resizing_the_sidebar_leaves_no_selection_following_the_pointer(cx: &mut TestAppContext) {
    use gpui_kit::{Modifiers, MouseMoveEvent, PlatformInput, Point, px};

    let mock = Mock::start(|_, _| answer("Seven pears, ripe and green.", Duration::ZERO));
    let app = start(cx, &mock);
    app.send(cx, "Count the pears.");
    app.wait_for_text(cx, "Seven pears");
    app.wait_for_rows(cx, 2);
    act(cx, app.window, |window, cx| {
        let from = window.find("sidebar-resize").bounds().center();
        window.drag(from, Point::new(px(320.), from.y), cx);
    });
    // The pointer crosses the transcript with the button up.
    act(cx, app.window, |window, cx| {
        let view = window.find("session-view").bounds();
        let mut y = view.top();
        while y < view.bottom() {
            let mut x = view.left();
            while x < view.right() {
                window.dispatch_event(
                    PlatformInput::MouseMove(MouseMoveEvent {
                        position: Point::new(x, y),
                        pressed_button: None,
                        modifiers: Modifiers::default(),
                    }),
                    cx,
                );
                x += px(12.);
            }
            y += px(12.);
        }
        assert!(!gpui_kit::base::TextSelection::has_selection(window, cx));
    });
    app.close_all(cx);
}

/// Checks that Stop skips the report requested by `/new continue`. The
/// session stays busy while the agent writes the report. After Stop, the new
/// conversation opens with its marker.
#[gpui_kit::test]
fn stop_skips_the_report_for_a_new_conversation(cx: &mut TestAppContext) {
    const REQUEST: &str = "a new conversation that goes on from a report you write now";
    let mock = Mock::start(|_, body| {
        if body.contains(REQUEST) {
            answer("The report.", Duration::from_secs(60))
        } else {
            answer("Hello.", Duration::ZERO)
        }
    });
    let app = start(cx, &mock);
    let working = |cx: &mut TestAppContext| {
        app.shown(cx)
            .is_some_and(|session| cx.read(|cx| session.read(cx).is_working()))
    };
    app.send(cx, "Say hello.");
    app.wait_for_text(cx, "Hello.");
    wait_until(cx, "the turn to end", |cx| !working(cx));
    app.send(cx, "/new continue");
    wait_until(cx, "the report to be asked for", |cx| {
        mock.was_sent(REQUEST) && working(cx)
    });
    act(cx, app.window, |window, cx| {
        assert_eq!(window.find("stop").label(), Some("Stop"));
        window.click("stop", cx);
    });
    app.wait_for_text(cx, "report.");
    wait_until(cx, "the new conversation", |cx| {
        app.feed(cx).iter().any(|text| text == "New conversation")
    });
    wait_until(cx, "the switch to end", |cx| !working(cx));
    assert!(
        app.feed(cx).iter().any(|text| text.starts_with("Skipped")),
        "{:?}",
        app.feed(cx)
    );
    app.close_all(cx);
}

/// Checks that Arko refuses messages to the main agent while the previous
/// model writes its report. Studio restores the message to the composer.
/// Sending directly to the session returns the refusal as the verdict.
#[gpui_kit::test]
fn a_message_waits_for_the_report_on_arkos_engine(cx: &mut TestAppContext) {
    use std::cell::RefCell;
    use std::rc::Rc;
    const REQUEST: &str = "a new conversation that goes on from a report you write now";
    let mock = Mock::start(|_, body| {
        if body.contains(REQUEST) {
            answer("The report.", Duration::from_secs(60))
        } else {
            answer("Hello.", Duration::ZERO)
        }
    });
    let app = start(cx, &mock);
    let state = |cx: &mut TestAppContext| {
        app.shown(cx).map_or((false, false), |session| {
            cx.read(|cx| {
                let session = session.read(cx);
                (session.is_working(), session.is_reporting())
            })
        })
    };
    app.send(cx, "Say hello.");
    app.wait_for_text(cx, "Hello.");
    wait_until(cx, "the turn to end", |cx| !state(cx).0);
    app.send(cx, "/new continue");
    wait_until(cx, "the report", |cx| state(cx) == (true, true));
    app.send(cx, "Carry on.");
    wait_until(cx, "the message to come back", |cx| {
        app.composer_text(cx) == "Carry on."
    });
    let session = app.shown(cx).unwrap();
    let message = arko::Input::Message(arko::Message {
        text: "Straight in.".into(),
        ..Default::default()
    });
    let sent = session
        .update(cx, |session, cx| session.send(message, cx))
        .unwrap();
    let verdict: Rc<RefCell<Option<arko::Verdict>>> = Rc::default();
    cx.spawn({
        let verdict = verdict.clone();
        async move |_| *verdict.borrow_mut() = sent.verdict.await.ok()
    })
    .detach();
    wait_until(cx, "the verdict", |_| verdict.borrow().is_some());
    assert!(
        matches!(
            verdict.borrow().as_ref(),
            Some(arko::Verdict::Refused(refusal)) if refusal.kind == arko::RefusalKind::Reporting
        ),
        "{verdict:?}"
    );
    act(cx, app.window, |window, cx| window.click("stop", cx));
    wait_until(cx, "the switch to end", |cx| state(cx) == (false, false));
    assert_eq!(app.composer_text(cx), "Carry on.");
    assert!(!mock.was_sent("Carry on.") && !mock.was_sent("Straight in."));
    app.close_all(cx);
}
