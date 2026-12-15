//! Tests editing, regenerating, and branching with Arko's engine. The mock
//! server supplies the model's replies.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use arko::remote::Kind;
use gpui_kit::component::WindowExt as _;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, TestAppContext};

use crate::Startup;
use crate::backend::ArkoBackend;
use crate::live::LiveSessions;
use crate::session_view::SessionView;
use crate::testing::{Mock, reply, wait_until};
use crate::tests::{act, open};
use crate::workspace::Workspace;

struct App {
    _temp: tempfile::TempDir,
    root: PathBuf,
    window: AnyWindowHandle,
    workspace: Entity<Workspace>,
    view: Entity<SessionView>,
}

fn start(cx: &mut TestAppContext, mock: &Mock) -> App {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("arko");
    let work = temp.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    cx.executor().allow_parking();
    let backend = Arc::new(ArkoBackend::new(&root).with_configure(mock.configure()));
    cx.update(|cx| crate::init(Startup::for_tests(backend), cx));
    let (window, workspace) = open(cx, 1300.);
    let view = cx.read(|cx| workspace.read(cx).session_view().clone());
    cx.update(|cx| view.update(cx, |view, cx| view.set_draft_folder(work.clone(), cx)));
    App {
        _temp: temp,
        root,
        window,
        workspace,
        view,
    }
}

impl App {
    fn send(&self, cx: &mut TestAppContext, text: &str) {
        act(cx, self.window, |window, cx| window.input(text, cx));
        act(cx, self.window, |window, cx| window.press("enter", cx));
    }

    /// Returns the kind and text of each item in the displayed session's
    /// feed.
    fn feed(&self, cx: &mut TestAppContext) -> Vec<(Kind, String)> {
        cx.read(|cx| {
            self.view
                .read(cx)
                .live_session()
                .and_then(|session| session.read(cx).feed().cloned())
                .map(|feed| {
                    feed.subscribe()
                        .0
                        .items
                        .into_iter()
                        .map(|item| (item.kind, item.text))
                        .collect()
                })
                .unwrap_or_default()
        })
    }

    fn says(&self, cx: &mut TestAppContext, text: &str) -> bool {
        self.feed(cx).iter().any(|(_, said)| said.contains(text))
    }

    fn wait_for(&self, cx: &mut TestAppContext, text: &str) {
        wait_until(cx, text, |cx| self.says(cx, text));
    }

    /// Waits for the turn to end and the transcript to catch up.
    fn wait_idle(&self, cx: &mut TestAppContext) {
        wait_until(cx, "the turn to end", |cx| {
            cx.update_window(self.window, |_, window, cx| window.render_frame(cx))
                .unwrap();
            cx.read(|cx| {
                let view = self.view.read(cx);
                let idle = view
                    .live_session()
                    .is_some_and(|session| !session.read(cx).is_working());
                idle && view
                    .transcript(cx)
                    .is_some_and(|transcript| transcript.read(cx).busy_reason().is_none())
            })
        });
    }

    /// Returns the ID of the user's message `text` in the displayed
    /// session's feed.
    fn message(&self, cx: &mut TestAppContext, text: &str) -> u64 {
        cx.read(|cx| {
            let feed = self
                .view
                .read(cx)
                .live_session()
                .and_then(|session| session.read(cx).feed().cloned())
                .unwrap();
            feed.subscribe()
                .0
                .items
                .into_iter()
                .find(|item| item.kind == Kind::User && item.text == text)
                .map(|item| item.id)
                .unwrap()
        })
    }

    fn composer_text(&self, cx: &mut TestAppContext) -> String {
        cx.read(|cx| self.view.read(cx).composer().read(cx).text(cx))
    }

    fn set_composer(&self, cx: &mut TestAppContext, text: &str) {
        let composer = cx.read(|cx| self.view.read(cx).composer().clone());
        act(cx, self.window, |window, cx| {
            composer.update(cx, |composer, cx| composer.set_text(text, window, cx))
        });
    }

    /// Advances timers that wait for a pause in typing, including the draft
    /// save timer.
    fn rest(&self, cx: &mut TestAppContext) {
        for _ in 0..5 {
            cx.executor()
                .advance_clock(std::time::Duration::from_millis(100));
            cx.run_until_parked();
        }
    }

    /// Returns the saved draft for the displayed session.
    fn kept_draft(&self, cx: &mut TestAppContext) -> Option<String> {
        cx.read(|cx| {
            let session = self.view.read(cx).live_session()?;
            let key = session.read(cx).id()?.0.clone();
            crate::drafts::get(&key, cx).map(|draft| draft.text)
        })
    }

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

/// Creates a mock model that answers the latest question.
fn answers() -> Mock {
    Mock::start(|_, body| {
        let text = if body.contains("Count the apples.") {
            "Five apples."
        } else if body.contains("And the plums?") {
            "Three plums."
        } else {
            "Seven pears."
        };
        reply("a1", text)
    })
}

#[gpui_kit::test]
fn editing_a_message_cuts_the_conversation_back_after_asking(cx: &mut TestAppContext) {
    let mock = answers();
    let app = start(cx, &mock);
    app.send(cx, "Count the pears.");
    app.wait_for(cx, "Seven pears.");
    app.wait_idle(cx);
    app.send(cx, "And the plums?");
    app.wait_for(cx, "Three plums.");
    app.wait_idle(cx);
    // Start with an unsent draft in the composer.
    app.set_composer(cx, "a draft");
    let first = app.message(cx, "Count the pears.");
    // The test can click hover actions even while they are hidden.
    act(cx, app.window, |window, cx| {
        window.click(("edit-message", first), cx)
    });
    assert_eq!(app.composer_text(cx), "Count the pears.");
    act(cx, app.window, |window, _| {
        assert!(window.try_find("editing-strip").is_some());
    });
    app.set_composer(cx, "Count the apples.");
    act(cx, app.window, |window, cx| window.press("enter", cx));
    // The confirmation dialog explains which turns the edit would remove.
    act(cx, app.window, |window, _| {
        assert!(window.try_find("edit-dialog").is_some());
    });
    act(cx, app.window, |window, cx| {
        window.click("dont-ask-edit", cx)
    });
    act(cx, app.window, |window, cx| {
        window.click("edit-confirm", cx)
    });
    app.wait_for(cx, "Five apples.");
    app.wait_idle(cx);
    let said: Vec<String> = app.feed(cx).into_iter().map(|(_, text)| text).collect();
    assert!(
        !said.iter().any(|text| text.contains("Seven pears.")),
        "{said:?}"
    );
    assert!(
        !said.iter().any(|text| text.contains("And the plums?")),
        "{said:?}"
    );
    // Studio restores the draft and remembers “Don't ask again” after Edit.
    assert_eq!(app.composer_text(cx), "a draft");
    assert!(!cx.read(|cx| crate::prefs::get(cx).sessions.ask_before_edit));
    let last = mock.bodies.lock().unwrap().last().cloned().unwrap();
    assert!(!last.contains("Seven pears."), "the cut turns don't go");
    app.close_all(cx);
}

#[gpui_kit::test]
fn alt_up_in_the_empty_composer_edits_the_last_message_and_esc_gives_it_back(
    cx: &mut TestAppContext,
) {
    let mock = answers();
    let app = start(cx, &mock);
    app.send(cx, "Count the pears.");
    app.wait_for(cx, "Seven pears.");
    app.wait_idle(cx);
    // ↑ navigates input history as in a terminal. It leaves the conversation
    // intact.
    act(cx, app.window, |window, cx| window.press("up", cx));
    assert_eq!(app.composer_text(cx), "Count the pears.");
    assert!(!cx.read(|cx| app.view.read(cx).is_editing()));
    act(cx, app.window, |window, cx| window.press("down", cx));
    assert_eq!(app.composer_text(cx), "");
    act(cx, app.window, |window, cx| window.press("alt-up", cx));
    assert_eq!(app.composer_text(cx), "Count the pears.");
    assert!(cx.read(|cx| app.view.read(cx).is_editing()));
    act(cx, app.window, |window, cx| window.press("escape", cx));
    assert_eq!(app.composer_text(cx), "");
    assert!(!cx.read(|cx| app.view.read(cx).is_editing()));
    app.close_all(cx);
}

#[gpui_kit::test]
fn regenerate_sends_the_last_message_again_for_a_new_reply(cx: &mut TestAppContext) {
    let replies = Arc::new(AtomicUsize::new(0));
    let mock = Mock::start({
        let replies = replies.clone();
        move |_, _| {
            let n = replies.fetch_add(1, Ordering::SeqCst);
            reply("a1", if n == 0 { "First try." } else { "Second try." })
        }
    });
    let app = start(cx, &mock);
    app.send(cx, "Name a fruit.");
    app.wait_for(cx, "First try.");
    app.wait_idle(cx);
    let reply = cx.read(|cx| {
        app.view
            .read(cx)
            .transcript(cx)
            .and_then(|transcript| transcript.read(cx).last_reply())
    });
    let reply = reply.expect("the reply can be regenerated");
    act(cx, app.window, |window, cx| {
        window.click(("regenerate", reply), cx)
    });
    act(cx, app.window, |window, cx| {
        window.click("edit-confirm", cx)
    });
    app.wait_for(cx, "Second try.");
    app.wait_idle(cx);
    assert!(!app.says(cx, "First try."));
    let messages = app
        .feed(cx)
        .into_iter()
        .filter(|(kind, text)| *kind == Kind::User && text == "Name a fruit.")
        .count();
    assert_eq!(messages, 1, "the message once, sent again");
    app.close_all(cx);
}

#[gpui_kit::test]
fn branching_opens_a_new_session_with_the_conversation_before(cx: &mut TestAppContext) {
    let mock = answers();
    let app = start(cx, &mock);
    app.send(cx, "Count the pears.");
    app.wait_for(cx, "Seven pears.");
    app.wait_idle(cx);
    app.send(cx, "And the plums?");
    app.wait_for(cx, "Three plums.");
    app.wait_idle(cx);
    let original = cx.read(|cx| app.view.read(cx).live_session().cloned().unwrap());
    let second = app.message(cx, "And the plums?");
    act(cx, app.window, |window, cx| {
        window.click(("branch-message", second), cx)
    });
    // The branch opens in this window under a name based on the original
    // session. Its composer contains the message and its transcript contains
    // the conversation before that message.
    wait_until(cx, "the branch to open", |cx| {
        cx.read(|cx| {
            app.view.read(cx).live_session().is_some_and(|session| {
                session.entity_id() != original.entity_id()
                    && session.read(cx).title().starts_with("Branch of")
            })
        })
    });
    app.wait_for(cx, "Seven pears.");
    assert!(!app.says(cx, "Three plums."));
    assert_eq!(app.composer_text(cx), "And the plums?");
    // Both sessions appear in the list. The original conversation stays
    // intact.
    wait_until(cx, "both sessions listed", |cx| {
        cx.read(|cx| app.workspace.read(cx).sidebar().read(cx).sessions().len() == 2)
    });
    assert_eq!(arko::sessions::list(&app.root).len(), 2);
    app.close_all(cx);
}

#[gpui_kit::test]
fn branch_instead_goes_on_in_a_new_session_and_leaves_this_one(cx: &mut TestAppContext) {
    let mock = answers();
    let app = start(cx, &mock);
    app.send(cx, "Count the pears.");
    app.wait_for(cx, "Seven pears.");
    app.wait_idle(cx);
    app.send(cx, "And the plums?");
    app.wait_for(cx, "Three plums.");
    app.wait_idle(cx);
    let original = cx.read(|cx| app.view.read(cx).live_session().cloned().unwrap());
    act(cx, app.window, |window, cx| window.press("alt-up", cx));
    app.set_composer(cx, "Count the apples.");
    act(cx, app.window, |window, cx| window.press("enter", cx));
    // Only Edit remembers the checked "Don't ask again" option.
    act(cx, app.window, |window, cx| {
        window.click("dont-ask-edit", cx)
    });
    act(cx, app.window, |window, cx| window.click("edit-branch", cx));
    // The branch has the first exchange and the edited message's reply.
    wait_until(cx, "the branch's reply", |cx| {
        cx.read(|cx| {
            app.view
                .read(cx)
                .live_session()
                .is_some_and(|session| session.entity_id() != original.entity_id())
        }) && app.says(cx, "Five apples.")
    });
    assert!(app.says(cx, "Seven pears."));
    assert!(!app.says(cx, "Three plums."));
    // Branching leaves the original session and the Edit confirmation
    // setting unchanged.
    let kept: Vec<String> = cx.read(|cx| {
        original
            .read(cx)
            .feed()
            .unwrap()
            .subscribe()
            .0
            .items
            .into_iter()
            .map(|item| item.text)
            .collect()
    });
    assert!(kept.iter().any(|text| text.contains("Three plums.")));
    assert!(cx.read(|cx| crate::prefs::get(cx).sessions.ask_before_edit));
    app.close_all(cx);
}

#[gpui_kit::test]
fn a_reopened_conversation_keeps_turns_for_the_edit_count(cx: &mut TestAppContext) {
    let mock = answers();
    let app = start(cx, &mock);
    app.send(cx, "Count the pears.");
    app.wait_for(cx, "Seven pears.");
    app.wait_idle(cx);
    app.send(cx, "And the plums?");
    app.wait_for(cx, "Three plums.");
    app.wait_idle(cx);
    let id = cx.read(|cx| {
        app.view
            .read(cx)
            .live_session()
            .unwrap()
            .read(cx)
            .id()
            .cloned()
            .unwrap()
    });
    app.close_all(cx);
    act(cx, app.window, |window, cx| {
        app.workspace.update(cx, |workspace, cx| {
            workspace.open_session(id.clone(), window, cx)
        });
    });
    app.wait_for(cx, "Three plums.");
    app.wait_idle(cx);
    let first = app.message(cx, "Count the pears.");
    let (turns, after) = cx.read(|cx| {
        let transcript = app.view.read(cx).transcript(cx).unwrap().read(cx);
        let turns = transcript
            .export_items()
            .iter()
            .filter(|item| matches!(item.kind, Kind::User | Kind::Reply))
            .all(|item| item.turn.is_some());
        (turns, transcript.messages_after(first))
    });
    assert!(turns);
    assert_eq!(after, 3);
    app.close_all(cx);
}

#[gpui_kit::test]
fn the_sidebar_branches_a_closed_session_without_opening_the_original(cx: &mut TestAppContext) {
    let mock = answers();
    let app = start(cx, &mock);
    app.send(cx, "Count the pears.");
    app.wait_for(cx, "Seven pears.");
    app.wait_idle(cx);
    let original = cx.read(|cx| {
        app.view
            .read(cx)
            .live_session()
            .unwrap()
            .read(cx)
            .id()
            .cloned()
            .unwrap()
    });
    app.close_all(cx);
    let row = crate::tests::row_of(&app.workspace, "Count the pears.", cx);
    act(cx, app.window, |window, cx| {
        window.right_click(("row", row), cx)
    });
    act(cx, app.window, |window, cx| {
        window.within("popup-menu").click(2usize, cx)
    });
    wait_until(cx, "the saved branch", |cx| {
        cx.read(|cx| {
            app.view
                .read(cx)
                .live_session()
                .is_some_and(|session| session.read(cx).title().starts_with("Branch of "))
        })
    });
    app.wait_for(cx, "Seven pears.");
    assert!(cx.read(|cx| LiveSessions::find(&original, cx).is_none()));
    app.close_all(cx);
}

#[gpui_kit::test]
fn the_sidebar_branches_an_open_session_from_its_latest_message(cx: &mut TestAppContext) {
    let mock = answers();
    let app = start(cx, &mock);
    app.send(cx, "Count the pears.");
    app.wait_for(cx, "Seven pears.");
    app.wait_idle(cx);
    app.send(cx, "And the plums?");
    app.wait_for(cx, "Three plums.");
    app.wait_idle(cx);
    let original = cx.read(|cx| app.view.read(cx).live_session().cloned().unwrap());
    wait_until(cx, "the session's row", |cx| {
        cx.read(|cx| {
            app.workspace
                .read(cx)
                .sidebar()
                .read(cx)
                .rows()
                .iter()
                .any(|row| matches!(row, crate::sidebar::Row::Session { title, .. } if title == "Count the pears."))
        })
    });
    let row = crate::tests::row_of(&app.workspace, "Count the pears.", cx);
    act(cx, app.window, |window, cx| {
        window.right_click(("row", row), cx)
    });
    act(cx, app.window, |window, cx| {
        window.within("popup-menu").click(2usize, cx)
    });
    // The branch opens here with the whole conversation.
    wait_until(cx, "the branch to open", |cx| {
        cx.read(|cx| {
            app.view.read(cx).live_session().is_some_and(|session| {
                session.entity_id() != original.entity_id()
                    && session.read(cx).title().starts_with("Branch of")
            })
        })
    });
    app.wait_for(cx, "Three plums.");
    assert!(app.says(cx, "Seven pears."));
    assert!(cx.read(|cx| original.read(cx).is_running()), "it runs on");
    app.close_all(cx);
}

/// During an edit, the session saves the user's draft rather than the
/// message being edited. The draft survives quitting, closing the window, or
/// a crash.
#[gpui_kit::test]
fn the_draft_kept_while_editing_is_the_users_own(cx: &mut TestAppContext) {
    let mock = answers();
    let app = start(cx, &mock);
    app.send(cx, "Count the pears.");
    app.wait_for(cx, "Seven pears.");
    app.wait_idle(cx);
    act(cx, app.window, |window, cx| {
        window.input("my unsent draft", cx)
    });
    app.rest(cx);
    assert_eq!(app.kept_draft(cx).as_deref(), Some("my unsent draft"));
    let first = app.message(cx, "Count the pears.");
    act(cx, app.window, |window, cx| {
        window.click(("edit-message", first), cx)
    });
    assert!(cx.read(|cx| app.view.read(cx).is_editing()));
    app.set_composer(cx, "Count the apples.");
    app.rest(cx);
    assert_eq!(app.kept_draft(cx).as_deref(), Some("my unsent draft"));
    app.close_all(cx);
}

/// Creates the same mock as `answers` but delays the reply to "Slow one".
fn answers_with_a_slow_one() -> Mock {
    Mock::start(|_, body| {
        if body.contains("Slow one") {
            return crate::testing::reply_after(
                "a1",
                "Slow done.",
                std::time::Duration::from_secs(3),
            );
        }
        let text = if body.contains("And the plums?") {
            "Three plums."
        } else {
            "Seven pears."
        };
        reply("a1", text)
    })
}

/// Sends `text` to the session as if from the web page and waits for the
/// turn to start.
fn turn_from_elsewhere(app: &App, cx: &mut TestAppContext, text: &str) {
    let session = cx.read(|cx| app.view.read(cx).live_session().cloned().unwrap());
    cx.update(|cx| {
        session.update(cx, |session, cx| {
            session.send(
                arko::Input::Message(arko::Message {
                    text: text.into(),
                    ..Default::default()
                }),
                cx,
            )
        })
    })
    .unwrap();
    wait_until(cx, "the other turn", |cx| {
        cx.read(|cx| session.read(cx).is_working())
    });
}

/// If a turn starts during an edit, Studio explains why the edit must wait
/// instead of opening the confirmation dialog. If the dialog is already
/// open, Arko refuses “Branch instead”. In both cases the edit stays in
/// the composer.
#[gpui_kit::test]
fn an_edit_that_cant_go_yet_stays_in_the_composer(cx: &mut TestAppContext) {
    let mock = answers_with_a_slow_one();
    let app = start(cx, &mock);
    app.send(cx, "Count the pears.");
    app.wait_for(cx, "Seven pears.");
    app.wait_idle(cx);
    app.send(cx, "And the plums?");
    app.wait_for(cx, "Three plums.");
    app.wait_idle(cx);
    let original = cx.read(|cx| app.view.read(cx).live_session().cloned().unwrap());
    let editing = |cx: &mut TestAppContext| cx.read(|cx| app.view.read(cx).is_editing());
    // Another client starts a turn after the dialog opens. The branch fails
    // and the edit stays in place.
    act(cx, app.window, |window, cx| window.press("alt-up", cx));
    app.set_composer(cx, "The plums, carefully worded.");
    act(cx, app.window, |window, cx| window.press("enter", cx));
    act(cx, app.window, |window, _| {
        assert!(window.try_find("edit-dialog").is_some());
    });
    turn_from_elsewhere(&app, cx, "Slow one");
    act(cx, app.window, |window, cx| window.click("edit-branch", cx));
    wait_until(cx, "the refusal", |cx| {
        cx.update_window(app.window, |_, window, cx| {
            !window.notifications(cx).is_empty()
        })
        .unwrap()
    });
    assert!(cx.read(|cx| {
        app.view
            .read(cx)
            .live_session()
            .is_some_and(|session| session.entity_id() == original.entity_id())
    }));
    assert_eq!(app.composer_text(cx), "The plums, carefully worded.");
    assert!(editing(cx));
    // During a turn, sending the edit explains the delay without opening a
    // dialog.
    act(cx, app.window, |window, cx| window.press("enter", cx));
    act(cx, app.window, |window, cx| {
        assert!(!window.has_active_dialog(cx));
    });
    assert_eq!(app.composer_text(cx), "The plums, carefully worded.");
    assert!(editing(cx));
    app.close_all(cx);
}

/// Enter activates the primary button here as in other Studio dialogs.
#[gpui_kit::test]
fn enter_in_the_edit_dialog_edits(cx: &mut TestAppContext) {
    let mock = answers();
    let app = start(cx, &mock);
    app.send(cx, "Count the pears.");
    app.wait_for(cx, "Seven pears.");
    app.wait_idle(cx);
    act(cx, app.window, |window, cx| window.press("alt-up", cx));
    app.set_composer(cx, "Count the apples.");
    act(cx, app.window, |window, cx| window.press("enter", cx));
    act(cx, app.window, |window, cx| {
        assert!(window.has_active_dialog(cx));
        window.press("enter", cx)
    });
    app.wait_for(cx, "Five apples.");
    assert!(!cx.read(|cx| app.view.read(cx).is_editing()));
    app.close_all(cx);
}

/// When a turn stops before the reply, Regenerate appears on the turn's last
/// line in place of the reply. It resends the message.
#[gpui_kit::test]
fn a_stopped_turn_offers_regenerate_on_its_last_line(cx: &mut TestAppContext) {
    let mock = Mock::start(move |index, _| {
        if index == 0 {
            crate::testing::reply_after("a1", "First try.", std::time::Duration::from_secs(20))
        } else {
            reply("a2", "Second try.")
        }
    });
    let app = start(cx, &mock);
    app.send(cx, "Name a fruit.");
    let session = cx.read(|cx| app.view.read(cx).live_session().cloned().unwrap());
    wait_until(cx, "the turn", |cx| {
        cx.read(|cx| session.read(cx).is_working())
    });
    let regenerate_entry = |cx: &mut TestAppContext| {
        cx.read(|cx| {
            app.view
                .read(cx)
                .transcript(cx)
                .and_then(|transcript| transcript.read(cx).regenerate_entry())
        })
    };
    assert_eq!(regenerate_entry(cx), None);
    act(cx, app.window, |window, cx| window.press("escape", cx));
    app.wait_idle(cx);
    let message = app.message(cx, "Name a fruit.");
    let end = regenerate_entry(cx).expect("the stopped turn offers Regenerate");
    act(cx, app.window, |window, _| {
        // Regenerate belongs on the turn footer rather than the message.
        assert!(window.try_find(("turn", end)).is_some());
        assert!(window.try_find(("regenerate", message)).is_none());
    });
    act(cx, app.window, |window, cx| {
        window.click(("regenerate", end), cx)
    });
    act(cx, app.window, |window, cx| {
        window.click("edit-confirm", cx)
    });
    app.wait_for(cx, "Second try.");
    app.close_all(cx);
}

#[gpui_kit::test]
fn branching_instead_of_editing_the_first_message_uses_an_engine_branch(cx: &mut TestAppContext) {
    let mock = answers();
    let app = start(cx, &mock);
    app.send(cx, "Count the pears.");
    app.wait_for(cx, "Seven pears.");
    app.wait_idle(cx);
    let original = cx.read(|cx| app.view.read(cx).live_session().cloned().unwrap());
    act(cx, app.window, |window, cx| window.press("alt-up", cx));
    app.set_composer(cx, "Count the apples.");
    act(cx, app.window, |window, cx| window.press("enter", cx));
    act(cx, app.window, |window, cx| window.click("edit-branch", cx));
    wait_until(cx, "the branch's reply", |cx| app.says(cx, "Five apples."));
    let branch = cx.read(|cx| app.view.read(cx).live_session().cloned().unwrap());
    assert_ne!(original.entity_id(), branch.entity_id());
    assert!(cx.read(|cx| branch.read(cx).title().starts_with("Branch of ")));
    assert!(!app.says(cx, "Seven pears."));
    app.close_all(cx);
}
