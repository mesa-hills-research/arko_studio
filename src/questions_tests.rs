//! Tests the answer panel above the message box, the chips that represent
//! it, Alt+Q, and the question cards in the transcript. The session queues
//! input until it opens.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use arko::questions::{Answer, Answers, QuestionAnswer};
use arko::remote::{Activity, Reading};
use gpui_kit::Focusable as _;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, TestAppContext};

use crate::Startup;
use crate::backend::FakeBackend;
use crate::live::LiveSession;
use crate::questions::{asked, part};
use crate::tests::{act, open};
use crate::workspace::Workspace;

struct Window {
    window: AnyWindowHandle,
    workspace: Entity<Workspace>,
    session: Entity<LiveSession>,
}

/// Opens a window on a session that hasn't finished opening.
fn start(cx: &mut TestAppContext) -> Window {
    let backend = Arc::new(FakeBackend::sample("/arko", SystemTime::now()));
    cx.update(|cx| crate::init(Startup::for_tests(backend), cx));
    let (window, workspace) = open(cx, 1300.);
    let session = cx.new(|cx| LiveSession::for_tests("s1", cx));
    act(cx, window, |window, cx| {
        workspace.update(cx, |workspace, cx| {
            workspace.show_session(session.clone(), window, cx)
        })
    });
    Window {
        window,
        workspace,
        session,
    }
}

/// Returns three questions. Tabs or spaces has a single choice with a
/// default. The tests question allows multiple selections and the branch
/// question has no choices.
fn three() -> Vec<arko::questions::AgentQuestion> {
    vec![
        asked(serde_json::json!({
            "id": "q1", "question": "Tabs or spaces?", "choices": ["Tabs", "Spaces"],
            "default": "Spaces", "state": "open", "item": 7, "number": 1
        })),
        asked(serde_json::json!({
            "id": "q2", "question": "Which tests should I run?",
            "choices": ["Unit", "Integration", "Screenshots"], "multiple": true,
            "state": "open", "item": 7, "number": 2
        })),
        asked(serde_json::json!({
            "id": "q3", "question": "Which branch?", "default": "main", "state": "open", "item": 7,
            "number": 3
        })),
    ]
}

impl Window {
    /// Lists `questions` as open in the engine status.
    fn ask(&self, cx: &mut TestAppContext, questions: Vec<arko::questions::AgentQuestion>) {
        let reading = Reading {
            questions,
            ..Reading::default()
        };
        self.session.update(cx, |session, cx| {
            session.set_status(reading, Activity::default(), cx)
        });
        cx.run_until_parked();
    }

    fn shows(&self, cx: &mut TestAppContext, id: impl Into<gpui_kit::ElementId>) -> bool {
        let id = id.into();
        cx.update_window(self.window, |_, window, cx| {
            window.render_frame(cx);
            window.try_find(id).is_some()
        })
        .unwrap()
    }

    fn label(&self, cx: &mut TestAppContext, id: impl Into<gpui_kit::ElementId>) -> Option<String> {
        let id = id.into();
        cx.update_window(self.window, |_, window, cx| {
            window.render_frame(cx);
            window.find(id).label().map(str::to_string)
        })
        .unwrap()
    }

    /// Returns the accessible labels of the panel's questions.
    fn question_labels(&self, cx: &mut TestAppContext) -> Vec<String> {
        let ids: Vec<String> = self.panel(cx).read_with(cx, |panel, _| {
            panel.questions().iter().map(|q| q.id.clone()).collect()
        });
        ids.iter()
            .filter_map(|id| self.label(cx, part("answer-question", id, 0)))
            .collect()
    }

    /// Returns the ID of the question with a focused field.
    fn focused_question(&self, cx: &mut TestAppContext) -> Option<String> {
        let panel = self.panel(cx);
        cx.update_window(self.window, |_, window, cx| {
            panel.read(cx).focused_question(window, cx)
        })
        .unwrap()
    }

    fn type_text(&self, cx: &mut TestAppContext, text: &str) {
        act(cx, self.window, |window, cx| window.input(text, cx));
    }

    fn click(&self, cx: &mut TestAppContext, id: impl Into<gpui_kit::ElementId>) {
        let id = id.into();
        act(cx, self.window, |window, cx| window.click(id, cx));
    }

    fn press(&self, cx: &mut TestAppContext, key: &str) {
        act(cx, self.window, |window, cx| window.press(key, cx));
    }

    /// Focuses field `index` in the panel and types `text`.
    fn fill(&self, cx: &mut TestAppContext, index: usize, text: &str) {
        let panel = self.panel(cx);
        act(cx, self.window, |window, cx| {
            panel.update(cx, |panel, cx| panel.focus_field(index, window, cx))
        });
        self.type_text(cx, text);
    }

    fn panel(&self, cx: &mut TestAppContext) -> Entity<crate::questions::AnswerPanel> {
        cx.read(|cx| {
            self.workspace
                .read(cx)
                .session_view()
                .read(cx)
                .answer_panel()
                .cloned()
        })
        .expect("the answer panel shows")
    }

    /// Returns input queued until the session opens.
    fn sent(&self, cx: &mut TestAppContext) -> Vec<arko::Input> {
        cx.read(|cx| self.session.read(cx).queued().to_vec())
    }

    fn composer_focused(&self, cx: &mut TestAppContext) -> bool {
        let textarea = cx.read(|cx| {
            let view = self.workspace.read(cx).session_view().clone();
            view.read(cx).composer().read(cx).textarea().clone()
        });
        cx.update_window(self.window, |_, window, cx| {
            textarea.read(cx).focus_handle(cx).is_focused(window)
        })
        .unwrap()
    }

    fn panel_focused(&self, cx: &mut TestAppContext) -> bool {
        let panel = self.panel(cx);
        cx.update_window(self.window, |_, window, cx| {
            panel.read(cx).contains_focus(window, cx)
        })
        .unwrap()
    }
}

/// If the message box is empty and the user hasn't typed recently, incoming
/// questions open the panel without moving focus.
#[gpui_kit::test]
fn questions_open_the_panel_while_the_user_isnt_typing(cx: &mut TestAppContext) {
    let app = start(cx);
    app.ask(cx, three());
    assert!(app.shows(cx, "answer-panel"));
    assert!(!app.shows(cx, "questions-chip"));
    // Studio numbers questions within the batch instead of displaying the
    // agent's IDs.
    let labels: Vec<Option<String>> = ["q1", "q2", "q3"]
        .into_iter()
        .map(|id| app.label(cx, part("answer-question", id, 0)))
        .collect();
    assert_eq!(
        labels,
        [
            Some("1. Tabs or spaces?".into()),
            Some("2. Which tests should I run?, choose any".into()),
            Some("3. Which branch?".into())
        ]
    );
    assert!(!app.panel_focused(cx));
}

/// Questions that arrive while the user types appear in a chip without
/// taking focus. Clicking the chip opens the panel.
#[gpui_kit::test]
fn questions_that_come_while_typing_wait_in_a_chip(cx: &mut TestAppContext) {
    let app = start(cx);
    app.type_text(cx, "Half a thought");
    app.ask(cx, three());
    assert!(!app.shows(cx, "answer-panel"));
    assert_eq!(
        app.label(cx, "questions-open").as_deref(),
        Some("Arko asks 3 questions")
    );
    assert!(app.composer_focused(cx));
    // Recent typing still counts even after the user clears the box.
    act(cx, app.window, |window, cx| {
        for _ in 0.."Half a thought".len() {
            window.press("backspace", cx);
        }
    });
    app.ask(
        cx,
        three()
            .into_iter()
            .chain([asked(serde_json::json!({
                "id": "q4", "question": "Push now?", "state": "open"
            }))])
            .collect(),
    );
    assert!(!app.shows(cx, "answer-panel"));
    assert_eq!(
        app.label(cx, "questions-open").as_deref(),
        Some("Arko asks 4 questions")
    );
    app.click(cx, "questions-open");
    assert!(app.shows(cx, "answer-panel"));
    assert!(!app.shows(cx, "questions-chip"));
}

/// The panel sends selections, "You decide", and "Other" in one answer. It
/// preserves the order of the choices in each question, including those that
/// allow multiple selections.
#[gpui_kit::test]
fn the_panel_sends_what_is_filled_in(cx: &mut TestAppContext) {
    let app = start(cx);
    app.ask(cx, three());
    // In q1, Spaces replaces Tabs.
    app.click(cx, part("answer-choice", "q1", 0));
    app.click(cx, part("answer-choice", "q1", 1));
    // In q2, keep both Screenshots and Unit.
    app.click(cx, part("answer-choice", "q2", 2));
    app.click(cx, part("answer-choice", "q2", 0));
    // Choose “You decide” for q3 and add an explanation to q1.
    app.click(cx, part("answer-you-decide", "q3", 0));
    app.fill(cx, 0, "Two of them");
    app.click(cx, "answer-send");
    let answer = |choices: &[&str], text: Option<&str>, you_decide: bool| Answer {
        choices: choices.iter().map(|choice| choice.to_string()).collect(),
        text: text.map(str::to_string),
        you_decide,
    };
    assert_eq!(
        app.sent(cx),
        [arko::Input::AnswerQuestions(Answers {
            answers: vec![
                QuestionAnswer::new("q1", answer(&["Spaces"], Some("Two of them"), false)),
                QuestionAnswer::new("q2", answer(&["Unit", "Screenshots"], None, false)),
                QuestionAnswer::new("q3", answer(&[], None, true)),
            ],
        })]
    );
    assert!(!app.shows(cx, "answer-panel"));
    assert!(!app.shows(cx, "questions-chip"));
}

/// Text in Other accompanies either a selection or "You decide". Selecting a
/// choice preserves the text and typing preserves the selection. "You
/// decide" clears the selection but keeps the text.
#[gpui_kit::test]
fn the_words_in_other_go_with_a_pick_or_you_decide(cx: &mut TestAppContext) {
    let app = start(cx);
    app.ask(cx, three());
    let answer = |app: &Window, cx: &mut TestAppContext, index: usize| {
        let panel = app.panel(cx);
        cx.read(|cx| panel.read(cx).answers(cx).answers[index].answer.clone())
    };
    // For q1, type some text, select Tabs, and type more. Only one choice is
    // allowed.
    app.fill(cx, 0, "Two wide");
    app.click(cx, part("answer-choice", "q1", 0));
    app.fill(cx, 0, " in the tests");
    assert_eq!(
        answer(&app, cx, 0),
        Answer {
            choices: vec!["Tabs".into()],
            text: Some("Two wide in the tests".into()),
            you_decide: false,
        }
    );
    // Switching to Spaces also preserves the text.
    app.click(cx, part("answer-choice", "q1", 1));
    assert_eq!(
        answer(&app, cx, 0).text.as_deref(),
        Some("Two wide in the tests")
    );
    // “You decide” keeps the text for both questions.
    app.click(cx, part("answer-you-decide", "q1", 0));
    app.fill(cx, 2, "Not main");
    app.click(cx, part("answer-you-decide", "q3", 0));
    app.click(cx, "answer-send");
    let you_decide = |text: &str| Answer {
        text: Some(text.into()),
        you_decide: true,
        ..Answer::default()
    };
    assert_eq!(
        app.sent(cx),
        [arko::Input::AnswerQuestions(Answers {
            answers: vec![
                QuestionAnswer::new("q1", you_decide("Two wide in the tests")),
                QuestionAnswer::new("q2", Answer::default()),
                QuestionAnswer::new("q3", you_decide("Not main")),
            ],
        })]
    );
}

/// Send submits the completed answers and identifies unanswered questions.
/// They stay open in the quiet chip. "You decide" clears the selection.
#[gpui_kit::test]
fn a_partial_send_leaves_the_rest_open(cx: &mut TestAppContext) {
    let app = start(cx);
    app.ask(cx, three());
    app.click(cx, part("answer-choice", "q1", 0));
    app.click(cx, part("answer-you-decide", "q1", 0));
    app.click(cx, "answer-send");
    assert_eq!(
        app.sent(cx),
        [arko::Input::AnswerQuestions(Answers {
            answers: vec![
                QuestionAnswer::new(
                    "q1",
                    Answer {
                        you_decide: true,
                        ..Answer::default()
                    }
                ),
                QuestionAnswer::new("q2", Answer::default()),
                QuestionAnswer::new("q3", Answer::default()),
            ],
        })]
    );
    assert!(!app.shows(cx, "answer-panel"));
    assert_eq!(
        app.label(cx, "questions-open").as_deref(),
        Some("2 open questions")
    );
    app.click(cx, "questions-open");
    assert!(!app.shows(cx, part("answer-question", "q1", 0)));
    assert!(app.shows(cx, part("answer-question", "q2", 0)));
}

/// "Answer in chat" closes the panel and attaches the questions to the
/// message box so the next message answers them.
#[gpui_kit::test]
fn answer_in_chat_attaches_the_questions_to_the_next_message(cx: &mut TestAppContext) {
    let app = start(cx);
    app.ask(cx, three());
    app.click(cx, "answer-in-chat");
    assert!(!app.shows(cx, "answer-panel"));
    assert!(app.shows(cx, "questions-replying"));
    assert!(!app.shows(cx, "questions-chip"));
    assert!(app.composer_focused(cx));
    app.type_text(cx, "Spaces, all of them, main.");
    app.press(cx, "enter");
    assert_eq!(
        app.sent(cx),
        [arko::Input::Message(arko::Message {
            text: "Spaces, all of them, main.".into(),
            answers: vec!["q1".into(), "q2".into(), "q3".into()],
            ..Default::default()
        })]
    );
    assert!(!app.shows(cx, "questions-replying"));
}

/// Arko refuses a reply sent just as the old model begins its report for a
/// switch. The questions reopen and the reply returns with those questions
/// attached so the next message answers them. If the user has typed more
/// text, Studio appends the reply without reattaching the questions. They
/// still reopen.
#[gpui_kit::test]
fn a_reply_arko_refused_comes_back_replying_to_its_questions(cx: &mut TestAppContext) {
    let app = start(cx);
    let refused = |cx: &mut TestAppContext| {
        app.session.update(cx, |session, _| {
            session.answer_sends(|_| {
                arko::Verdict::refused(
                    arko::RefusalKind::Reporting,
                    "Writing the report. Stopping skips it.",
                )
            })
        });
        cx.run_until_parked();
    };
    app.ask(cx, three());
    app.click(cx, "answer-in-chat");
    app.type_text(cx, "Spaces, all of them, main.");
    app.press(cx, "enter");
    assert!(!app.shows(cx, "questions-replying"));
    let reply = arko::Input::Message(arko::Message {
        text: "Spaces, all of them, main.".into(),
        answers: vec!["q1".into(), "q2".into(), "q3".into()],
        ..Default::default()
    });
    assert_eq!(app.sent(cx), std::slice::from_ref(&reply));
    refused(cx);
    assert!(app.shows(cx, "questions-replying"));
    assert!(!app.shows(cx, "questions-chip"));
    app.press(cx, "enter");
    assert_eq!(app.sent(cx), [reply]);

    assert!(!app.shows(cx, "questions-chip"));
    app.type_text(cx, "Wait.");
    refused(cx);
    let composer = cx.read(|cx| {
        let view = app.workspace.read(cx).session_view().clone();
        view.read(cx).composer().read(cx).text(cx)
    });
    // The original reply follows the new text without its attachments.
    assert_eq!(composer, "Wait.\n\nSpaces, all of them, main.");
    assert!(!app.shows(cx, "questions-replying"));
    assert_eq!(
        app.label(cx, "questions-open").as_deref(),
        Some("3 open questions")
    );
}

/// When questions are attached to the message box, a new question waits in
/// the chip even if the box is empty and the user isn't typing. The panel
/// stays closed, so "Answer in chat" can't attach the new question. The next
/// message answers only the earlier questions.
#[gpui_kit::test]
fn a_new_question_waits_while_others_are_attached(cx: &mut TestAppContext) {
    let app = start(cx);
    let questions = three();
    app.ask(cx, questions[..1].to_vec());
    assert!(app.shows(cx, "answer-panel"));
    app.click(cx, "answer-in-chat");
    assert!(app.shows(cx, "questions-replying"));

    app.ask(cx, questions[..2].to_vec());
    assert!(!app.shows(cx, "answer-panel"));
    assert_eq!(
        app.label(cx, "questions-open").as_deref(),
        Some("Arko asks a question")
    );
    assert!(app.shows(cx, "questions-replying"));

    app.type_text(cx, "Spaces.");
    app.press(cx, "enter");
    assert_eq!(
        app.sent(cx),
        [arko::Input::Message(arko::Message {
            text: "Spaces.".into(),
            answers: vec!["q1".into()],
            ..Default::default()
        })]
    );
    assert!(!app.shows(cx, "questions-replying"));
    assert_eq!(
        app.label(cx, "questions-open").as_deref(),
        Some("Arko asks a question")
    );
}

/// Esc in the panel acts like "Answer in chat" and focuses the message box.
#[gpui_kit::test]
fn escape_in_the_panel_attaches_the_questions(cx: &mut TestAppContext) {
    let app = start(cx);
    app.type_text(cx, "Half a thought");
    app.ask(cx, three());
    act(cx, app.window, |window, cx| {
        window.dispatch_action(Box::new(crate::transcript::FocusTranscript), cx)
    });
    app.press(cx, "alt-q");
    assert!(app.panel_focused(cx));
    app.press(cx, "escape");
    assert!(!app.shows(cx, "answer-panel"));
    assert!(app.shows(cx, "questions-replying"));
    assert!(app.composer_focused(cx));
    // A command leaves the attached questions unanswered.
    act(cx, app.window, |window, cx| {
        for _ in 0.."Half a thought".len() {
            window.press("backspace", cx);
        }
        window.input("/cost", cx);
        window.press("enter", cx);
    });
    match app.sent(cx).as_slice() {
        [arko::Input::Message(message)] => assert!(message.answers.is_empty()),
        sent => panic!("{sent:?}"),
    }
    assert!(app.shows(cx, "questions-replying"));
}

/// × detaches the questions from the message box. They wait in the quiet
/// chip instead of receiving the next message as an answer.
#[gpui_kit::test]
fn the_cross_detaches_the_questions(cx: &mut TestAppContext) {
    let app = start(cx);
    app.ask(cx, three());
    app.click(cx, "answer-in-chat");
    app.click(cx, "questions-detach");
    assert!(!app.shows(cx, "questions-replying"));
    assert_eq!(
        app.label(cx, "questions-open").as_deref(),
        Some("3 open questions")
    );
    app.type_text(cx, "Something else first.");
    app.press(cx, "enter");
    match app.sent(cx).as_slice() {
        [arko::Input::Message(message)] => assert!(message.answers.is_empty()),
        sent => panic!("{sent:?}"),
    }
}

/// "Not now" dismisses the questions the chip stands for.
#[gpui_kit::test]
fn not_now_dismisses_the_open_questions(cx: &mut TestAppContext) {
    let app = start(cx);
    app.ask(cx, three());
    app.click(cx, "answer-close");
    assert!(!app.shows(cx, "answer-panel"));
    assert!(app.shows(cx, "questions-chip"));
    app.click(cx, "questions-not-now");
    assert_eq!(
        app.sent(cx),
        [arko::Input::DismissQuestions(vec![
            "q1".into(),
            "q2".into(),
            "q3".into()
        ])]
    );
    assert!(!app.shows(cx, "questions-chip"));
}

/// Alt+Q opens and focuses the panel from anywhere. If there are no open
/// questions, Studio says so.
#[gpui_kit::test]
fn alt_q_opens_and_focuses_the_panel(cx: &mut TestAppContext) {
    let app = start(cx);
    app.press(cx, "alt-q");
    let notified = cx
        .update_window(app.window, |_, window, cx| {
            use gpui_kit::component::WindowExt as _;
            window.notifications(cx).len()
        })
        .unwrap();
    assert_eq!(notified, 1);
    app.ask(cx, three());
    app.click(cx, "answer-close");
    act(cx, app.window, |window, cx| {
        window.dispatch_action(Box::new(crate::transcript::FocusTranscript), cx)
    });
    app.press(cx, "alt-q");
    assert!(app.shows(cx, "answer-panel"));
    assert!(app.panel_focused(cx));
    // Pressing the shortcut again keeps focus in place within the panel.
    app.press(cx, "alt-q");
    assert!(app.panel_focused(cx));
}

/// Clicking empty space, a question, or a choice moves focus out of the
/// field but keeps it inside the panel. Panel shortcuts still work, so Esc
/// answers in chat.
#[gpui_kit::test]
fn a_click_beside_a_field_takes_the_keyboard_out_of_it(cx: &mut TestAppContext) {
    let app = start(cx);
    app.ask(cx, three());
    let left = |app: &Window, cx: &mut TestAppContext| {
        app.focused_question(cx).is_none() && app.panel_focused(cx)
    };
    app.fill(cx, 0, "Both");
    assert_eq!(app.focused_question(cx).as_deref(), Some("q1"));
    app.click(cx, "answer-panel-title");
    assert!(left(&app, cx));
    // Click near the start of the first question.
    app.fill(cx, 0, "");
    act(cx, app.window, |window, cx| {
        window.click_at(
            part("answer-question", "q1", 0),
            gpui_kit::point(gpui_kit::px(24.), gpui_kit::px(6.)),
            cx,
        )
    });
    assert!(left(&app, cx));
    app.fill(cx, 2, "");
    app.click(cx, part("answer-choice", "q1", 1));
    assert!(left(&app, cx));
    app.fill(cx, 2, "");
    app.click(cx, part("answer-you-decide", "q2", 0));
    assert!(left(&app, cx));
    // Moving focus preserves the text and the selection.
    let panel = app.panel(cx);
    let answers = cx.read(|cx| panel.read(cx).answers(cx));
    assert_eq!(answers.answers[0].answer.text.as_deref(), Some("Both"));
    assert_eq!(answers.answers[0].answer.choices, ["Spaces"]);
    assert!(answers.answers[1].answer.you_decide);
    app.press(cx, "escape");
    assert!(!app.shows(cx, "answer-panel"));
    assert!(app.shows(cx, "questions-replying"));
    assert!(app.composer_focused(cx));
}

/// Selecting a choice with the keyboard keeps focus on it.
#[gpui_kit::test]
fn a_choice_pressed_with_a_key_keeps_the_keyboard(cx: &mut TestAppContext) {
    let app = start(cx);
    app.ask(cx, three());
    app.fill(cx, 0, "");
    // "You decide" comes before the field.
    act(cx, app.window, |window, cx| window.focus_prev(cx));
    app.press(cx, "space");
    let panel = app.panel(cx);
    let answers = cx.read(|cx| panel.read(cx).answers(cx));
    assert!(answers.answers[0].answer.you_decide);
    let focused = cx
        .update_window(app.window, |_, window, cx| {
            window.render_frame(cx);
            window.find(part("answer-you-decide", "q1", 0)).focused()
        })
        .unwrap();
    assert_eq!(focused, Some(true));
}

/// Questions answered elsewhere disappear from the panel. The panel closes
/// when none remain.
#[gpui_kit::test]
fn the_panel_follows_the_open_questions(cx: &mut TestAppContext) {
    let app = start(cx);
    app.ask(cx, three());
    app.ask(cx, three().into_iter().skip(1).collect());
    assert!(!app.shows(cx, part("answer-question", "q1", 0)));
    app.ask(cx, Vec::new());
    assert!(!app.shows(cx, "answer-panel"));
    assert!(!app.shows(cx, "questions-chip"));
    // Later questions reopen the panel.
    cx.executor().advance_clock(Duration::from_secs(3));
    app.ask(
        cx,
        vec![asked(serde_json::json!({
            "id": "q5", "question": "Push now?", "state": "open"
        }))],
    );
    assert!(app.shows(cx, "answer-panel"));
}

/// Like Arko, the panel numbers each batch of questions from 1 regardless
/// of the agent's IDs. For example, `q7` can appear as 1 in a later
/// conversation. A single question has no number.
#[gpui_kit::test]
fn the_panel_numbers_questions_in_their_ask_without_ids(cx: &mut TestAppContext) {
    let app = start(cx);
    app.ask(
        cx,
        vec![
            asked(serde_json::json!({
                "id": "q7", "question": "Tabs or spaces?", "state": "open", "item": 40, "number": 1
            })),
            asked(serde_json::json!({
                "id": "q8", "question": "Push now?", "state": "open", "item": 40, "number": 2
            })),
            asked(serde_json::json!({
                "id": "q9", "question": "Which branch?", "state": "open", "item": 44
            })),
        ],
    );
    assert_eq!(
        app.question_labels(cx),
        ["1. Tabs or spaces?", "2. Push now?", "Which branch?"]
    );
}

/// "Not now" dismisses only the questions in its chip. Questions attached to
/// the message box stay attached.
#[gpui_kit::test]
fn not_now_dismisses_only_the_questions_it_shows(cx: &mut TestAppContext) {
    let app = start(cx);
    app.ask(cx, three());
    app.click(cx, "answer-in-chat");
    app.type_text(cx, "Spaces");
    let mut four = three();
    four.push(asked(serde_json::json!({
        "id": "q4", "question": "Push now?", "state": "open", "item": 8
    })));
    app.ask(cx, four);
    assert_eq!(
        app.label(cx, "questions-open").as_deref(),
        Some("Arko asks a question")
    );
    app.click(cx, "questions-not-now");
    assert_eq!(
        app.sent(cx),
        [arko::Input::DismissQuestions(vec!["q4".into()])]
    );
    assert!(app.shows(cx, "questions-replying"));
}

/// The panel keeps unfinished answers while the window shows another
/// session. The user can send them on returning.
#[gpui_kit::test]
fn the_panel_keeps_what_is_filled_in_for_each_session(cx: &mut TestAppContext) {
    let app = start(cx);
    app.ask(cx, three());
    app.click(cx, part("answer-choice", "q1", 1));
    app.fill(cx, 2, "main");
    let other = cx.new(|cx| LiveSession::for_tests("s2", cx));
    let show = |session: &Entity<LiveSession>, cx: &mut TestAppContext| {
        act(cx, app.window, |window, cx| {
            app.workspace.update(cx, |workspace, cx| {
                workspace.show_session(session.clone(), window, cx)
            })
        });
    };
    show(&other, cx);
    assert!(!app.shows(cx, "answer-panel"));
    show(&app.session.clone(), cx);
    app.click(cx, "questions-open");
    app.click(cx, "answer-send");
    let sent = app.sent(cx);
    let [arko::Input::AnswerQuestions(answers)] = sent.as_slice() else {
        panic!("{sent:?}");
    };
    assert_eq!(
        answers.answers,
        [
            QuestionAnswer::new(
                "q1",
                Answer {
                    choices: vec!["Spaces".into()],
                    ..Answer::default()
                }
            ),
            QuestionAnswer::new("q2", Answer::default()),
            QuestionAnswer::new(
                "q3",
                Answer {
                    text: Some("main".into()),
                    ..Answer::default()
                }
            ),
        ]
    );
}

/// Clicking the card's line in the transcript opens the answer panel for
/// that card and focuses the first question.
#[gpui_kit::test]
fn a_cards_line_opens_the_panel_on_that_card(cx: &mut TestAppContext) {
    let app = start(cx);
    app.type_text(cx, "About the split");
    let mut four = three();
    four.push(asked(serde_json::json!({
        "id": "q4", "question": "Push now?", "state": "open", "item": 8
    })));
    app.ask(cx, four);
    assert!(!app.shows(cx, "answer-panel"));
    let view = cx.read(|cx| app.workspace.read(cx).session_view().clone());
    act(cx, app.window, |window, cx| {
        view.update(cx, |view, cx| view.open_panel(Some(8), window, cx))
    });
    assert!(app.shows(cx, "answer-panel"));
    assert_eq!(app.focused_question(cx).as_deref(), Some("q4"));
    act(cx, app.window, |window, cx| {
        view.update(cx, |view, cx| view.open_panel(Some(7), window, cx))
    });
    assert_eq!(app.focused_question(cx).as_deref(), Some("q1"));
}

/// If someone answers the question being edited elsewhere, the panel closes
/// with an explanation. Typing doesn't move to a different question.
/// Removing another question leaves focus alone.
#[gpui_kit::test]
fn the_question_typed_in_leaving_closes_the_panel(cx: &mut TestAppContext) {
    let app = start(cx);
    app.ask(cx, three());
    app.fill(cx, 2, "ma");
    // Simulate answering q1 on the web page.
    app.ask(cx, three().into_iter().skip(1).collect());
    assert!(app.shows(cx, "answer-panel"));
    assert_eq!(app.focused_question(cx).as_deref(), Some("q3"));
    // Now answer q3 elsewhere while the user is typing.
    app.ask(cx, three().into_iter().skip(1).take(1).collect());
    assert!(!app.shows(cx, "answer-panel"));
    let notified = cx
        .update_window(app.window, |_, window, cx| {
            use gpui_kit::component::WindowExt as _;
            window.notifications(cx).len()
        })
        .unwrap();
    assert_eq!(notified, 1);
    assert!(app.composer_focused(cx));
    assert!(app.sent(cx).is_empty());
}

/// If the question with a focused chip is answered elsewhere, the panel
/// closes with an explanation and focus returns to the message box.
#[gpui_kit::test]
fn the_question_of_a_focused_chip_leaving_closes_the_panel(cx: &mut TestAppContext) {
    let app = start(cx);
    app.ask(cx, three());
    app.fill(cx, 0, "");
    // "You decide" comes before the field.
    act(cx, app.window, |window, cx| window.focus_prev(cx));
    assert_eq!(app.focused_question(cx).as_deref(), Some("q1"));
    // Simulate answering q1 on the web page.
    app.ask(cx, three().into_iter().skip(1).collect());
    assert!(!app.shows(cx, "answer-panel"));
    assert_eq!(app.notifications(cx), 1);
    assert!(app.composer_focused(cx));
    assert!(app.sent(cx).is_empty());
}

/// Only questions that allow multiple selections show "Choose any".
#[gpui_kit::test]
fn choose_any_follows_a_question_that_takes_several(cx: &mut TestAppContext) {
    let app = start(cx);
    app.ask(
        cx,
        vec![
            asked(serde_json::json!({
                "id": "q1", "question": "Which tests?", "choices": ["Unit", "Screenshots"],
                "multiple": true, "state": "open", "item": 7, "number": 1
            })),
            asked(serde_json::json!({
                "id": "q2", "question": "Which files?", "multiple": true, "state": "open",
                "item": 7, "number": 2
            })),
        ],
    );
    assert_eq!(
        app.question_labels(cx),
        ["1. Which tests?, choose any", "2. Which files?"]
    );
}

impl Window {
    fn notifications(&self, cx: &mut TestAppContext) -> usize {
        cx.update_window(self.window, |_, window, cx| {
            use gpui_kit::component::WindowExt as _;
            window.notifications(cx).len()
        })
        .unwrap()
    }
}

impl Window {
    /// Simulates Arko refusing the input because it's too long.
    fn refuse_too_long(&self, cx: &mut TestAppContext) {
        self.session.update(cx, |session, _| {
            session.answer_sends(|_| {
                arko::Verdict::refused(arko::RefusalKind::TooLong, "Shorten the answers.")
            })
        });
        cx.run_until_parked();
    }
}

/// If the answers are too long to reach the agent in one note, Arko refuses
/// them. The panel reopens with the answers restored and the window explains
/// why.
#[gpui_kit::test]
fn answers_arko_refuses_as_too_long_come_back_to_the_panel(cx: &mut TestAppContext) {
    let app = start(cx);
    app.ask(cx, three());
    let long = "word ".repeat(3500);
    let panel = app.panel(cx);
    act(cx, app.window, |window, cx| {
        panel.update(cx, |panel, cx| panel.set_field(0, &long, window, cx))
    });
    app.click(cx, "answer-send");
    assert_eq!(app.sent(cx).len(), 1);
    assert!(!app.shows(cx, "answer-panel"));
    app.refuse_too_long(cx);
    assert_eq!(app.notifications(cx), 1);
    assert!(app.shows(cx, "answer-panel"));
    let kept = app.panel(cx).read_with(cx, |panel, cx| panel.answers(cx));
    assert_eq!(kept.answers[0].answer.text.as_deref(), Some(long.trim()));
}

/// If Arko refuses a reply because it's too long, the message returns to the
/// box with the same questions attached.
#[gpui_kit::test]
fn a_reply_arko_refuses_as_too_long_comes_back_to_the_message_box(cx: &mut TestAppContext) {
    let app = start(cx);
    app.ask(cx, three());
    app.click(cx, "answer-in-chat");
    let long = "word ".repeat(3500);
    let view = cx.read(|cx| app.workspace.read(cx).session_view().clone());
    act(cx, app.window, |window, cx| {
        let composer = view.read(cx).composer().clone();
        composer.update(cx, |composer, cx| composer.set_text(&long, window, cx));
    });
    app.press(cx, "enter");
    assert_eq!(app.sent(cx).len(), 1);
    app.refuse_too_long(cx);
    assert_eq!(app.notifications(cx), 1);
    assert!(app.shows(cx, "questions-replying"));
    let text = cx.read(|cx| view.read(cx).composer().read(cx).text(cx));
    assert_eq!(text.trim(), long.trim());
}

/// Arko can stop before confirming delivery. The feed determines which
/// questions stay settled. Questions still open in the feed reappear with
/// their answers filled in. Answered questions stay settled.
#[gpui_kit::test]
fn answers_whose_outcome_isnt_known_follow_the_feed(cx: &mut TestAppContext) {
    use arko::questions::QuestionState;

    let app = start(cx);
    let feed = arko::remote::Feed::new("main");
    crate::questions::ask(
        &feed,
        &[("q1", "Tabs or spaces?"), ("q2", "Which branch?")],
        false,
    );
    app.session
        .update(cx, |session, cx| session.follow_feed(feed.clone(), cx));
    app.ask(cx, feed.open_questions());
    let open = |cx: &mut TestAppContext| -> Vec<String> {
        cx.read(|cx| {
            app.session
                .read(cx)
                .open_questions()
                .iter()
                .map(|question| question.id.clone())
                .collect()
        })
    };
    // The engine sends no verdict and the feed still lists both questions as
    // open.
    app.fill(cx, 0, "Spaces");
    app.click(cx, "answer-send");
    assert!(!app.shows(cx, "answer-panel"));
    assert_eq!(open(cx), ["q2"]);
    drop(app.session.update(cx, |session, _| session.read_sends()));
    cx.run_until_parked();
    assert_eq!(open(cx), ["q1", "q2"]);
    assert!(app.shows(cx, "answer-panel"));
    let kept = app.panel(cx).read_with(cx, |panel, cx| panel.answers(cx));
    assert_eq!(kept.answers[0].answer.text.as_deref(), Some("Spaces"));
    assert_eq!(app.notifications(cx), 1);
    // This time the feed has the answer even though the verdict is missing.
    app.click(cx, "answer-send");
    feed.set_question_state(
        "q1",
        QuestionState::Answered {
            answer: "Spaces".into(),
        },
    );
    drop(app.session.update(cx, |session, _| session.read_sends()));
    cx.run_until_parked();
    assert_eq!(open(cx), ["q2"]);
}
