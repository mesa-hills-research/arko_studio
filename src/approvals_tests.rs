//! Tests the approval tray with one or more requests. Covers checkboxes, the
//! count on Approve, Reject all, row details and options, and sending the
//! message box text with an answer. Tests shortcuts with focus in the
//! message box and keyboard controls in the tray. The session queues input
//! until it opens.

use std::sync::Arc;
use std::time::SystemTime;

use arko::approvals::{
    Approval, ApprovalAnswers, ApprovalChoice, ApprovalRequest, Scope, SkillApproval, SkillFile,
    SkillUpdate,
};
use arko::remote::{Activity, Reading};
use gpui_kit::Focusable as _;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, TestAppContext, px};

use crate::Startup;
use crate::approvals::{part, request};
use crate::backend::FakeBackend;
use crate::live::LiveSession;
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
    // Requests count as read only in the active window.
    act(cx, window, |window, _| window.activate_window());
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

/// Builds request `id` to save the worker profile `name`.
pub(crate) fn profile(id: &str, name: &str) -> ApprovalRequest {
    request(serde_json::json!({
        "id": id, "batch": 1,
        "approval": {
            "kind": "profile", "name": name, "model": "sol", "effort": "high",
            "scope": "every project", "folder": "Arko's profiles folder",
            "description": "Judges 3D results",
            "instructions": "You judge 3D models.\nCompare them with the reference."
        }
    }))
}

/// Builds a request to add the `github` MCP server.
fn server(id: &str) -> ApprovalRequest {
    request(serde_json::json!({
        "id": id, "batch": 1,
        "approval": {
            "kind": "mcp_server", "name": "github", "scope": "project",
            "command": "npx -y @modelcontextprotocol/server-github",
            "env": [{"name": "GITHUB_TOKEN", "set": false}],
            "why": "Read the issues."
        }
    }))
}

/// Builds a request to start a worker on Opus 5.5 with per-token billing.
fn billing(id: &str) -> ApprovalRequest {
    request(serde_json::json!({
        "id": id, "batch": 1,
        "approval": {
            "kind": "worker_billing", "model": "Opus 5.5", "input_price": 5.0,
            "output_price": 25.0, "spent": 1.2, "task": "Review the parser"
        }
    }))
}

/// Builds a request to save the `release-notes` skill and a script.
fn skill(id: &str) -> ApprovalRequest {
    request(serde_json::json!({
        "id": id, "batch": 1,
        "approval": {
            "kind": "skill", "name": "release-notes", "scope": "user",
            "description": "Writes release notes from the git log",
            "source": {"from": "agent"}, "scripts": ["scripts/log.sh"],
            "why": "You asked for notes for each release.",
            "files": [
                {"path": "SKILL.md", "bytes": 40, "text": "# Release notes\nRead the log."},
                {"path": "scripts/log.sh", "bytes": 20, "text": "git log --oneline"}
            ]
        }
    }))
}

/// Builds a request to update the `release-notes` skill saved by an agent.
/// The update changes `SKILL.md` and the script and adds a checklist.
fn update(id: &str) -> ApprovalRequest {
    let file = |path: &str, text: &str| SkillFile {
        path: path.into(),
        bytes: text.len() as u64,
        text: Some(text.into()),
    };
    ApprovalRequest {
        id: id.into(),
        batch: 1,
        approval: Approval::Skill(SkillApproval {
            name: "release-notes".into(),
            scope: Scope::Project,
            description: "Writes release notes from the git log".into(),
            update: Some(SkillUpdate {
                saved: "26 Oct".into(),
                diff: "  # Release notes\n- Read the log.\n+ Read the log since the last tag."
                    .into(),
                added: vec!["checklist.md".into()],
                changed: vec!["scripts/log.sh".into()],
                ..SkillUpdate::default()
            }),
            why: "The notes missed the tag.".into(),
            files: vec![
                file(
                    "SKILL.md",
                    "# Release notes\nRead the log since the last tag.",
                ),
                file("checklist.md", "- Tag it."),
                file("scripts/log.sh", "git log --oneline \"$1\"..HEAD"),
            ],
            ..SkillApproval::default()
        }),
    }
}

/// Builds an [`update`] with 60 changed lines so they won't all fit in the
/// box at once.
fn long_update(id: &str) -> ApprovalRequest {
    let mut long = update(id);
    if let Approval::Skill(skill) = &mut long.approval {
        let diff: Vec<String> = (1..=60).map(|n| format!("+ Line {n}.")).collect();
        skill.update.as_mut().unwrap().diff = diff.join("\n");
    }
    long
}

/// Builds an answer from `choices` and `words`. Each choice pairs a request
/// ID with its approval decision.
pub(crate) fn answers(choices: &[(&str, bool)], words: Option<&str>) -> arko::Input {
    arko::Input::AnswerApprovals(ApprovalAnswers {
        choices: choices
            .iter()
            .map(|(id, approve)| ApprovalChoice {
                id: id.to_string(),
                approve: *approve,
                option: false,
            })
            .collect(),
        words: words.map(str::to_string),
    })
}

impl Window {
    /// Adds `requests` to the engine status and shows the tray long enough
    /// to read them.
    fn request(&self, cx: &mut TestAppContext, requests: Vec<ApprovalRequest>) {
        self.request_unread(cx, requests);
        self.read(cx);
    }

    /// Adds `requests` to the engine status and draws the tray.
    fn request_unread(&self, cx: &mut TestAppContext, requests: Vec<ApprovalRequest>) {
        let reading = Reading {
            approvals: requests,
            ..Reading::default()
        };
        self.session.update(cx, |session, cx| {
            session.set_status(reading, Activity::default(), cx)
        });
        cx.run_until_parked();
        cx.update_window(self.window, |_, window, cx| window.render_frame(cx))
            .unwrap();
    }

    /// Keeps the rows visible long enough to count as read.
    fn read(&self, cx: &mut TestAppContext) {
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(
                arko::approvals::ShownApprovals::READ_MS,
            ));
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

    /// Returns whether a screen reader reports request `id` as checked.
    fn checked(&self, cx: &mut TestAppContext, id: &str) -> Option<bool> {
        let id = part("approval-row", id);
        cx.update_window(self.window, |_, window, cx| {
            window.render_frame(cx);
            window.find(id).selected()
        })
        .unwrap()
    }

    fn click(&self, cx: &mut TestAppContext, id: impl Into<gpui_kit::ElementId>) {
        let id = id.into();
        act(cx, self.window, |window, cx| window.click(id, cx));
    }

    fn press(&self, cx: &mut TestAppContext, key: &str) {
        act(cx, self.window, |window, cx| window.press(key, cx));
    }

    fn type_text(&self, cx: &mut TestAppContext, text: &str) {
        act(cx, self.window, |window, cx| window.input(text, cx));
    }

    /// Returns input queued until the session opens.
    fn sent(&self, cx: &mut TestAppContext) -> Vec<arko::Input> {
        cx.read(|cx| self.session.read(cx).queued().to_vec())
    }

    fn composer_text(&self, cx: &mut TestAppContext) -> String {
        cx.read(|cx| {
            let view = self.workspace.read(cx).session_view().clone();
            view.read(cx).composer().read(cx).text(cx)
        })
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

    fn tray_focused(&self, cx: &mut TestAppContext) -> bool {
        let tray = cx.read(|cx| {
            let view = self.workspace.read(cx).session_view().clone();
            view.read(cx).approval_tray(cx).cloned()
        });
        let Some(tray) = tray else {
            return false;
        };
        cx.update_window(self.window, |_, window, cx| {
            tray.read(cx).contains_focus(window, cx)
        })
        .unwrap()
    }

    /// Returns whether Include message is on or `None` if it's hidden.
    fn include_message(&self, cx: &mut TestAppContext) -> Option<bool> {
        cx.update_window(self.window, |_, window, cx| {
            window.render_frame(cx);
            window
                .try_find("approval-message")
                .and_then(|found| found.checked())
        })
        .unwrap()
    }

    fn notifications(&self, cx: &mut TestAppContext) -> usize {
        cx.update_window(self.window, |_, window, cx| {
            use gpui_kit::component::WindowExt as _;
            window.notifications(cx).len()
        })
        .unwrap()
    }
}

/// A single request has one row with Reject and Approve but no checkbox.
/// Approve answers the request and closes the tray.
#[gpui_kit::test]
fn one_request_is_one_row_with_reject_and_approve(cx: &mut TestAppContext) {
    let app = start(cx);
    assert!(!app.shows(cx, "approval-tray"));
    app.request(cx, vec![profile("a1", "3d-judge")]);
    assert!(app.shows(cx, "approval-tray"));
    assert_eq!(
        app.label(cx, "approval-heading").as_deref(),
        Some("1 approval")
    );
    assert_eq!(
        app.label(cx, part("approval-row", "a1")).as_deref(),
        Some("Profile, 3d-judge, every project, sol high")
    );
    assert!(!app.shows(cx, part("approval-check", "a1")));
    assert_eq!(app.checked(cx, "a1"), None);
    assert_eq!(app.label(cx, "approval-reject").as_deref(), Some("Reject"));
    assert_eq!(
        app.label(cx, "approval-approve").as_deref(),
        Some("Approve")
    );
    let keys = if cfg!(target_os = "macos") {
        ["kbd:cmd-shift-a", "kbd:cmd-shift-r"]
    } else {
        ["kbd:ctrl-shift-a", "kbd:ctrl-shift-r"]
    };
    for key in keys {
        let shown = gpui_kit::VisualTestContext::from_window(app.window, cx).debug_bounds(key);
        assert!(shown.is_some(), "{key}");
    }
    app.click(cx, "approval-approve");
    assert_eq!(app.sent(cx), [answers(&[("a1", true)], None)]);
    // The row disappears on answer, before the next status update.
    assert!(!app.shows(cx, "approval-tray"));
}

/// Multiple requests share a tray. Each has a checkbox that starts checked.
/// Approve counts the checked requests and rejects the rest in the same
/// click.
#[gpui_kit::test]
fn approve_counts_the_checked_and_rejects_the_others(cx: &mut TestAppContext) {
    let app = start(cx);
    app.request(
        cx,
        vec![profile("a1", "3d-judge"), server("a2"), billing("a3")],
    );
    assert_eq!(
        app.label(cx, "approval-heading").as_deref(),
        Some("3 approvals")
    );
    for id in ["a1", "a2", "a3"] {
        assert_eq!(app.checked(cx, id), Some(true), "{id}");
    }
    assert_eq!(
        app.label(cx, "approval-approve").as_deref(),
        Some("Approve all")
    );
    assert_eq!(
        app.label(cx, "approval-reject").as_deref(),
        Some("Reject all")
    );
    app.click(cx, part("approval-check", "a2"));
    assert_eq!(app.checked(cx, "a2"), Some(false));
    assert_eq!(
        app.label(cx, "approval-approve").as_deref(),
        Some("Approve 2, reject 1")
    );
    app.click(cx, "approval-approve");
    assert_eq!(
        app.sent(cx),
        [answers(&[("a1", true), ("a2", false), ("a3", true)], None)]
    );
}

/// Reject all rejects every request, whatever is checked.
#[gpui_kit::test]
fn reject_all_rejects_every_request(cx: &mut TestAppContext) {
    let app = start(cx);
    app.request(cx, vec![profile("a1", "3d-judge"), server("a2")]);
    app.click(cx, part("approval-check", "a1"));
    app.click(cx, "approval-reject");
    assert_eq!(
        app.sent(cx),
        [answers(&[("a1", false), ("a2", false)], None)]
    );
    assert!(!app.shows(cx, "approval-tray"));
}

/// With none checked, the Approve button rejects them all and says so.
#[gpui_kit::test]
fn approve_with_none_checked_rejects_all(cx: &mut TestAppContext) {
    let app = start(cx);
    app.request(cx, vec![profile("a1", "3d-judge"), server("a2")]);
    app.click(cx, part("approval-check", "a1"));
    app.click(cx, part("approval-check", "a2"));
    assert_eq!(
        app.label(cx, "approval-approve").as_deref(),
        Some("Reject all")
    );
    app.click(cx, "approval-approve");
    assert_eq!(
        app.sent(cx),
        [answers(&[("a1", false), ("a2", false)], None)]
    );
}

/// New requests appear checked in the open tray without changing existing
/// selections.
#[gpui_kit::test]
fn new_requests_join_the_open_tray(cx: &mut TestAppContext) {
    let app = start(cx);
    app.request(cx, vec![profile("a1", "3d-judge")]);
    app.request(cx, vec![profile("a1", "3d-judge"), server("a2")]);
    app.click(cx, part("approval-check", "a1"));
    app.request(
        cx,
        vec![profile("a1", "3d-judge"), server("a2"), billing("a3")],
    );
    assert_eq!(app.checked(cx, "a1"), Some(false));
    assert_eq!(app.checked(cx, "a3"), Some(true));
    assert_eq!(
        app.label(cx, "approval-approve").as_deref(),
        Some("Approve 2, reject 1")
    );
    // Answering a request elsewhere removes it but preserves the remaining
    // selection.
    app.request(cx, vec![profile("a1", "3d-judge"), billing("a3")]);
    assert_eq!(
        app.label(cx, "approval-approve").as_deref(),
        Some("Approve 1, reject 1")
    );
    app.request(cx, Vec::new());
    assert!(!app.shows(cx, "approval-tray"));
    assert!(app.sent(cx).is_empty());
}

/// Sending an answer includes the message box text and clears the box.
#[gpui_kit::test]
fn the_message_box_words_go_with_the_answer(cx: &mut TestAppContext) {
    let app = start(cx);
    app.request(cx, vec![profile("a1", "3d-judge")]);
    app.type_text(cx, "Run it on opus instead");
    app.click(cx, "approval-reject");
    assert_eq!(
        app.sent(cx),
        [answers(&[("a1", false)], Some("Run it on opus instead"))]
    );
    assert_eq!(app.composer_text(cx), "");
}

/// Approve and Reject answer only requests visible for half a second. The
/// button labels count those requests. Later requests stay pending.
#[gpui_kit::test]
fn answers_take_only_the_requests_shown_long_enough_to_read(cx: &mut TestAppContext) {
    let app = start(cx);
    app.request_unread(cx, vec![profile("a1", "3d-judge")]);
    assert_eq!(
        app.label(cx, "approval-approve").as_deref(),
        Some("Approve")
    );
    app.click(cx, "approval-approve");
    assert!(
        app.sent(cx).is_empty(),
        "nothing goes before it can be read"
    );
    app.press(cx, "secondary-shift-a");
    assert!(app.sent(cx).is_empty());
    assert_eq!(app.notifications(cx), 1);
    app.read(cx);
    app.request_unread(cx, vec![profile("a1", "3d-judge"), server("a2")]);
    assert_eq!(
        app.label(cx, "approval-approve").as_deref(),
        Some("Approve 1")
    );
    assert_eq!(
        app.label(cx, "approval-reject").as_deref(),
        Some("Reject 1")
    );
    app.click(cx, "approval-approve");
    assert_eq!(app.sent(cx), [answers(&[("a1", true)], None)]);
}

/// Include message appears when the message box contains text. It starts off
/// for a draft that predates the newest request, so the draft stays in the
/// box. After the user clears the box, it starts on for new text. A click or
/// M in the tray toggles it.
#[gpui_kit::test]
fn include_message_starts_off_for_a_draft_older_than_the_request(cx: &mut TestAppContext) {
    let app = start(cx);
    app.type_text(cx, "Earlier draft");
    app.request(cx, vec![profile("a1", "3d-judge")]);
    assert_eq!(app.include_message(cx), Some(false));
    app.click(cx, "approval-approve");
    assert_eq!(app.sent(cx), [answers(&[("a1", true)], None)]);
    assert_eq!(app.composer_text(cx), "Earlier draft");

    app.request(cx, vec![server("a2")]);
    assert_eq!(app.include_message(cx), Some(false));
    app.press(cx, "alt-a");
    app.press(cx, "m");
    assert_eq!(app.include_message(cx), Some(true));
    app.click(cx, "approval-message");
    assert_eq!(app.include_message(cx), Some(false));
    assert_eq!(app.composer_text(cx), "Earlier draft");
    // Clearing the draft lets the user start a message to include with the
    // answer.
    let view = cx.read(|cx| app.workspace.read(cx).session_view().clone());
    act(cx, app.window, |window, cx| {
        let composer = view.read(cx).composer().clone();
        composer.update(cx, |composer, cx| composer.set_text("", window, cx));
    });
    assert_eq!(app.include_message(cx), None, "no text, no switch");
    act(cx, app.window, |window, cx| {
        view.update(cx, |view, cx| view.focus_composer(window, cx))
    });
    app.type_text(cx, "Use opus");
    assert_eq!(app.include_message(cx), Some(true));
    app.click(cx, "approval-reject");
    assert_eq!(
        app.sent(cx)[1..],
        [answers(&[("a2", false)], Some("Use opus"))]
    );
    assert_eq!(app.composer_text(cx), "");
}

/// If Arko refuses an ordinary message that predates the request, the draft
/// returns with Include message still off.
#[gpui_kit::test]
fn a_refused_message_keeps_include_message_as_it_was(cx: &mut TestAppContext) {
    let app = start(cx);
    app.type_text(cx, "Earlier draft");
    app.request(cx, vec![profile("a1", "3d-judge")]);
    assert_eq!(app.include_message(cx), Some(false));
    app.press(cx, "enter");
    assert_eq!(app.composer_text(cx), "");
    app.refuse(cx);
    assert_eq!(app.composer_text(cx), "Earlier draft");
    assert_eq!(app.include_message(cx), Some(false));
}

/// An answer includes the draft for the requests ready to answer while
/// another request waits. If the user starts a new draft and turns Include
/// message off, a refusal appends the original text without changing that
/// choice.
#[gpui_kit::test]
fn a_refused_answer_leaves_a_newer_drafts_choice(cx: &mut TestAppContext) {
    let app = start(cx);
    app.request(cx, vec![profile("a1", "3d-judge")]);
    app.request_unread(cx, vec![profile("a1", "3d-judge"), server("a2")]);
    app.type_text(cx, "Use opus");
    assert_eq!(app.include_message(cx), Some(true));
    app.click(cx, "approval-approve");
    assert_eq!(app.sent(cx), [answers(&[("a1", true)], Some("Use opus"))]);
    assert_eq!(app.composer_text(cx), "");
    app.type_text(cx, "Later draft");
    assert_eq!(app.include_message(cx), Some(true));
    app.click(cx, "approval-message");
    assert_eq!(app.include_message(cx), Some(false));
    app.refuse(cx);
    assert_eq!(app.composer_text(cx), "Later draft\n\nUse opus");
    assert_eq!(app.include_message(cx), Some(false));
}

/// Include message tracks the session's requests even while the window shows
/// another session. A request that arrives and disappears in the meantime
/// resets the draft's setting just as a visible request would.
#[gpui_kit::test]
fn include_message_follows_requests_while_another_session_shows(cx: &mut TestAppContext) {
    let app = start(cx);
    app.type_text(cx, "Earlier draft");
    app.request(cx, vec![profile("a1", "3d-judge")]);
    assert_eq!(app.include_message(cx), Some(false));
    app.click(cx, "approval-message");
    assert_eq!(app.include_message(cx), Some(true));
    let other = cx.new(|cx| LiveSession::for_tests("s2", cx));
    let show = |session: &Entity<LiveSession>, cx: &mut TestAppContext| {
        act(cx, app.window, |window, cx| {
            app.workspace.update(cx, |workspace, cx| {
                workspace.show_session(session.clone(), window, cx)
            })
        });
    };
    show(&other, cx);
    app.request_unread(cx, vec![profile("a1", "3d-judge"), server("a2")]);
    app.request_unread(cx, vec![profile("a1", "3d-judge")]);
    show(&app.session.clone(), cx);
    assert_eq!(app.composer_text(cx), "Earlier draft");
    assert_eq!(app.include_message(cx), Some(false));
}

/// Checks that a draft survives a switch between Chat and Agent. It predates
/// the new engine's requests, so Include message appears off and the draft
/// stays in the box after an answer. With `hidden`, the window shows another
/// session during the switch.
fn a_draft_kept_through_a_reopen_stays_out_of_the_next_answer(
    cx: &mut TestAppContext,
    hidden: bool,
) {
    let app = start(cx);
    app.type_text(cx, "Earlier draft");
    let other = cx.new(|cx| LiveSession::for_tests("s2", cx));
    let show = |session: &Entity<LiveSession>, cx: &mut TestAppContext| {
        act(cx, app.window, |window, cx| {
            app.workspace.update(cx, |workspace, cx| {
                workspace.show_session(session.clone(), window, cx)
            })
        });
    };
    if hidden {
        show(&other, cx);
    }
    app.session
        .update(cx, |session, _| session.reopen_for_tests());
    app.request(cx, vec![profile("a1", "3d-judge")]);
    if hidden {
        show(&app.session.clone(), cx);
        app.read(cx);
    }
    assert_eq!(app.composer_text(cx), "Earlier draft");
    assert_eq!(app.include_message(cx), Some(false));
    app.click(cx, "approval-approve");
    assert_eq!(app.sent(cx), [answers(&[("a1", true)], None)]);
    assert_eq!(app.composer_text(cx), "Earlier draft");
}

#[gpui_kit::test]
fn a_draft_kept_through_a_reopen_stays_out_of_its_answer(cx: &mut TestAppContext) {
    a_draft_kept_through_a_reopen_stays_out_of_the_next_answer(cx, false);
}

#[gpui_kit::test]
fn a_draft_kept_through_a_hidden_reopen_stays_out_of_its_answer(cx: &mut TestAppContext) {
    a_draft_kept_through_a_reopen_stays_out_of_the_next_answer(cx, true);
}

/// Each engine starts numbering requests at `a1`. After a switch between
/// Chat and Agent, the new `a1` starts checked regardless of the old
/// selection. It needs its own half second on screen.
#[gpui_kit::test]
fn a_new_engines_request_starts_over_whatever_its_id(cx: &mut TestAppContext) {
    let app = start(cx);
    app.request(cx, vec![profile("a1", "old-profile"), server("a2")]);
    app.click(cx, part("approval-check", "a1"));
    assert_eq!(app.checked(cx, "a1"), Some(false));
    app.session
        .update(cx, |session, _| session.reopen_for_tests());
    app.request_unread(cx, vec![profile("a1", "new-profile"), server("a2")]);
    let ready = cx.read(|cx| {
        let view = app.workspace.read(cx).session_view().clone();
        let tray = view.read(cx).approval_tray(cx).unwrap().clone();
        tray.read(cx).ready(cx).len()
    });
    assert_eq!(
        ready, 0,
        "another engine's request needs its own time to read"
    );
    assert_eq!(app.checked(cx, "a1"), Some(true));
}

/// Tab focuses the box of changed lines in a long update. ↓ and Page Down
/// scroll it. End shows the last line and Home shows the first. Esc closes
/// the details but leaves focus in the tray.
#[gpui_kit::test]
fn a_long_diff_scrolls_to_its_end_by_keyboard(cx: &mut TestAppContext) {
    let app = start(cx);
    app.request(cx, vec![long_update("a1")]);
    let view = cx.read(|cx| app.workspace.read(cx).session_view().clone());
    act(cx, app.window, |window, cx| {
        view.update(cx, |view, cx| view.focus_composer(window, cx))
    });
    app.press(cx, "alt-a");
    app.press(cx, "right");
    app.press(cx, "tab");
    let diff = part("approval-diff", "a1");
    let place = |cx: &mut TestAppContext| {
        cx.update_window(app.window, |_, window, cx| {
            window.render_frame(cx);
            let shown = window.find(diff.clone());
            assert_eq!(shown.focused(), Some(true));
            let lines = window.find(part("approval-diff-lines", "a1")).bounds();
            (shown.bounds(), lines)
        })
        .unwrap()
    };
    let (shown, start) = place(cx);
    assert_eq!(
        app.label(cx, diff.clone()).as_deref(),
        Some("Changed lines")
    );
    assert!(start.bottom() > shown.bottom() + px(500.), "{start:?}");
    let top = |cx: &mut TestAppContext| place(cx).1.top();
    app.press(cx, "down");
    let row = start.size.height / 60.;
    let after_row = start.top() - top(cx);
    assert!((after_row - row).abs() < px(1.), "{after_row:?} {row:?}");
    app.press(cx, "pagedown");
    let page = start.top() - top(cx) - after_row;
    assert!(
        page > row * 5. && page < shown.size.height,
        "{page:?} {shown:?}"
    );
    app.press(cx, "end");
    let (shown, end) = place(cx);
    // The last line should fit just inside the bottom of the focus ring.
    let below = shown.bottom() - end.bottom();
    assert!(below >= px(0.) && below < px(2.), "{below:?}");
    app.press(cx, "home");
    assert_eq!(top(cx), start.top());
    // Up and Down scroll the box without moving to a different row.
    assert!(app.shows(cx, part("approval-details", "a1")));
    app.press(cx, "escape");
    assert!(!app.shows(cx, part("approval-details", "a1")));
    assert!(app.tray_focused(cx));
}

/// The wheel scrolls only the text box under the pointer. Over the rest of
/// the details it scrolls the tray rows.
#[gpui_kit::test]
fn the_wheel_over_a_box_scrolls_the_box_alone(cx: &mut TestAppContext) {
    use gpui_kit::{InputEvent as _, ScrollDelta, ScrollWheelEvent, point};

    let app = start(cx);
    app.request(cx, vec![long_update("a1")]);
    app.click(cx, part("approval-row", "a1"));
    let tops = |cx: &mut TestAppContext| {
        cx.update_window(app.window, |_, window, cx| {
            window.render_frame(cx);
            let top = |name: &str| window.find(part(name, "a1")).bounds().top();
            (top("approval-question"), top("approval-diff-lines"))
        })
        .unwrap()
    };
    let wheel = |cx: &mut TestAppContext, name: &str| {
        let at = cx
            .update_window(app.window, |_, window, cx| {
                window.render_frame(cx);
                window.find(part(name, "a1")).bounds().center()
            })
            .unwrap();
        cx.update_window(app.window, |_, window, cx| {
            window.dispatch_event(
                ScrollWheelEvent {
                    position: at,
                    delta: ScrollDelta::Pixels(point(px(0.), px(-40.))),
                    ..Default::default()
                }
                .to_platform_input(),
                cx,
            );
        })
        .unwrap();
        cx.run_until_parked();
    };
    let (question, lines) = tops(cx);
    wheel(cx, "approval-diff");
    let (box_question, box_lines) = tops(cx);
    assert_eq!(box_question, question);
    assert!(box_lines < lines, "{box_lines:?} {lines:?}");
    wheel(cx, "approval-question");
    let (rows_question, rows_lines) = tops(cx);
    assert!(rows_question < box_question, "the rows scroll");
    assert_eq!(rows_question - box_question, rows_lines - box_lines);
}

/// If the message is too long to reach the agent, Arko refuses the answer.
/// Studio explains why and restores the text and requests.
#[gpui_kit::test]
fn words_arko_refuses_as_too_long_come_back_to_the_message_box(cx: &mut TestAppContext) {
    let app = start(cx);
    app.request(cx, vec![profile("a1", "3d-judge")]);
    let long = "word ".repeat(4000);
    let view = cx.read(|cx| app.workspace.read(cx).session_view().clone());
    act(cx, app.window, |window, cx| {
        let composer = view.read(cx).composer().clone();
        composer.update(cx, |composer, cx| composer.set_text(&long, window, cx));
    });
    app.click(cx, "approval-approve");
    assert_eq!(app.sent(cx).len(), 1);
    assert_eq!(app.composer_text(cx), "");
    assert!(!app.shows(cx, "approval-tray"));
    app.session.update(cx, |session, _| {
        session.answer_sends(|_| {
            arko::Verdict::refused(arko::RefusalKind::TooLong, "Shorten the words.")
        })
    });
    cx.run_until_parked();
    assert_eq!(app.notifications(cx), 1);
    assert!(app.shows(cx, "approval-tray"));
    assert_eq!(app.composer_text(cx), long);
}

impl Window {
    /// Simulates Arko refusing the queued input.
    fn refuse(&self, cx: &mut TestAppContext) {
        self.session.update(cx, |session, _| {
            session.answer_sends(|_| {
                arko::Verdict::refused(arko::RefusalKind::TooLong, "Shorten the words.")
            })
        });
        cx.run_until_parked();
    }
}

/// A refused answer restores each row's previous state. Unchecked requests
/// stay unchecked and enabled options stay on. Approving again sends the
/// same answer.
#[gpui_kit::test]
fn refused_answers_come_back_to_the_tray_as_they_were_set(cx: &mut TestAppContext) {
    let app = start(cx);
    app.request(cx, vec![billing("a1"), server("a2")]);
    app.click(cx, part("approval-row", "a1"));
    app.click(cx, part("approval-option", "a1"));
    app.click(cx, part("approval-check", "a2"));
    app.click(cx, "approval-approve");
    let sent = app.sent(cx);
    assert_eq!(sent.len(), 1);
    assert!(!app.shows(cx, "approval-tray"));
    app.refuse(cx);
    assert!(app.shows(cx, "approval-tray"));
    assert_eq!(app.checked(cx, "a1"), Some(true));
    assert_eq!(app.checked(cx, "a2"), Some(false));
    // The user already read these requests, so they're ready immediately.
    app.click(cx, "approval-approve");
    assert_eq!(app.sent(cx), sent);
}

/// If Arko refuses an answer, the text returns to the message box beside the
/// image that stayed there.
#[gpui_kit::test]
fn refused_words_come_back_beside_the_image_left_behind(cx: &mut TestAppContext) {
    let app = start(cx);
    app.request(cx, vec![profile("a1", "3d-judge")]);
    let view = cx.read(|cx| app.workspace.read(cx).session_view().clone());
    let composer = cx.read(|cx| view.read(cx).composer().clone());
    act(cx, app.window, |window, cx| {
        composer.update(cx, |composer, cx| {
            composer.set_text("Use opus", window, cx);
            composer.attach_image(
                crate::composer::Attached::new(
                    gpui_kit::ImageFormat::Png,
                    crate::testing::PNG.to_vec(),
                    Some("shot.png".into()),
                ),
                cx,
            );
        })
    });
    let images = |cx: &mut TestAppContext| cx.read(|cx| composer.read(cx).images().len());
    app.click(cx, "approval-approve");
    assert_eq!(app.composer_text(cx), "");
    assert_eq!(images(cx), 1);
    app.refuse(cx);
    assert_eq!(app.composer_text(cx), "Use opus");
    assert_eq!(images(cx), 1);
}

/// With focus in the message box, Mod+Shift+A approves checked requests and
/// Mod+Shift+R rejects all requests. Both shortcuts include the typed text
/// and keep focus in the box.
#[gpui_kit::test]
fn the_shortcuts_answer_from_the_message_box(cx: &mut TestAppContext) {
    let app = start(cx);
    app.request(cx, vec![profile("a1", "3d-judge"), server("a2")]);
    app.click(cx, part("approval-check", "a2"));
    let view = cx.read(|cx| app.workspace.read(cx).session_view().clone());
    act(cx, app.window, |window, cx| {
        view.update(cx, |view, cx| view.focus_composer(window, cx))
    });
    app.type_text(cx, "Use opus");
    app.press(cx, "secondary-shift-a");
    assert_eq!(
        app.sent(cx),
        [answers(&[("a1", true), ("a2", false)], Some("Use opus"))]
    );
    assert_eq!(app.composer_text(cx), "");
    assert!(app.composer_focused(cx));
    app.request(cx, vec![billing("a3")]);
    app.type_text(cx, "Too dear");
    app.press(cx, "secondary-shift-r");
    assert_eq!(
        app.sent(cx).last(),
        Some(&answers(&[("a3", false)], Some("Too dear")))
    );
    assert!(app.composer_focused(cx));
    // The shortcut notifies the user when no requests are pending.
    app.request(cx, Vec::new());
    app.press(cx, "secondary-shift-a");
    assert_eq!(app.sent(cx).len(), 2);
    assert_eq!(app.notifications(cx), 1);
}

/// Clicking a row shows the request, its lines, and any warning in place. A
/// second click hides the details.
#[gpui_kit::test]
fn a_row_opens_in_place_to_its_details(cx: &mut TestAppContext) {
    let app = start(cx);
    app.request(cx, vec![profile("a1", "3d-judge"), server("a2")]);
    assert!(!app.shows(cx, part("approval-details", "a2")));
    assert_eq!(
        cx.update_window(app.window, |_, window, cx| {
            window.render_frame(cx);
            window.find(part("approval-row", "a2")).expanded()
        })
        .unwrap(),
        Some(false)
    );
    app.click(cx, part("approval-row", "a2"));
    assert!(app.shows(cx, part("approval-details", "a2")));
    assert!(app.shows(cx, part("approval-question", "a2")));
    assert!(!app.shows(cx, part("approval-details", "a1")));
    // One row is open at a time.
    app.click(cx, part("approval-row", "a1"));
    assert!(app.shows(cx, part("approval-details", "a1")));
    assert!(app.shows(cx, part("approval-box", "a1")));
    assert!(!app.shows(cx, part("approval-details", "a2")));
    app.click(cx, part("approval-row", "a1"));
    assert!(!app.shows(cx, part("approval-details", "a1")));
    // Opening a row checks nothing.
    assert!(app.sent(cx).is_empty());
}

/// A skill's files show as chips, and the chosen one shows in the box.
#[gpui_kit::test]
fn a_skills_files_show_one_at_a_time_in_the_box(cx: &mut TestAppContext) {
    let app = start(cx);
    app.request(cx, vec![skill("a1")]);
    app.click(cx, part("approval-row", "a1"));
    let file = |n: usize| (gpui_kit::SharedString::from("approval-file-a1"), n);
    assert!(app.shows(cx, file(0)));
    assert!(app.shows(cx, file(1)));
    let shown = |cx: &mut TestAppContext| {
        cx.update_window(app.window, |_, window, cx| {
            window.render_frame(cx);
            window.find(file(1)).checked()
        })
        .unwrap()
    };
    assert_eq!(shown(cx), Some(false));
    app.click(cx, file(1));
    assert_eq!(shown(cx), Some(true));
    // For a new skill, SKILL.md appears only in the file preview.
    assert!(app.shows(cx, part("approval-box", "a1")));
    assert!(!app.shows(cx, part("approval-diff", "a1")));
}

/// The row identifies a skill update. Its details show changed lines from
/// SKILL.md in a separate box above the file list and preview.
#[gpui_kit::test]
fn an_update_shows_the_lines_it_changes(cx: &mut TestAppContext) {
    let app = start(cx);
    app.request(cx, vec![update("a1")]);
    assert_eq!(
        app.label(cx, part("approval-row", "a1")).as_deref(),
        Some("Update, release-notes, this project, changes SKILL.md and 2 more files")
    );
    app.click(cx, part("approval-row", "a1"));
    let top = |app: &Window, cx: &mut TestAppContext, id| {
        cx.update_window(app.window, |_, window, cx| {
            window.render_frame(cx);
            window.find(part(id, "a1")).bounds().top()
        })
        .unwrap()
    };
    let diff = top(&app, cx, "approval-diff");
    let files = top(&app, cx, "approval-box");
    assert!(diff < files, "{diff:?} {files:?}");
}

/// A worker billed per token has an option in its request details. An
/// approval includes the option when enabled. A rejection omits it.
#[gpui_kit::test]
fn the_option_goes_with_its_approval(cx: &mut TestAppContext) {
    let app = start(cx);
    app.request(cx, vec![billing("a1")]);
    assert!(!app.shows(cx, part("approval-option", "a1")));
    app.click(cx, part("approval-row", "a1"));
    assert_eq!(
        app.label(cx, part("approval-option", "a1")).as_deref(),
        Some("Allow Opus 5.5 for this session")
    );
    app.click(cx, part("approval-option", "a1"));
    app.click(cx, "approval-approve");
    assert_eq!(
        app.sent(cx),
        [arko::Input::AnswerApprovals(ApprovalAnswers {
            choices: vec![ApprovalChoice {
                id: "a1".into(),
                approve: true,
                option: true,
            }],
            words: None,
        })]
    );
    // Rejection omits the option even when enabled.
    app.request(cx, vec![billing("a2")]);
    app.click(cx, part("approval-row", "a2"));
    app.click(cx, part("approval-option", "a2"));
    app.click(cx, "approval-reject");
    assert_eq!(app.sent(cx).last(), Some(&answers(&[("a2", false)], None)));
}

/// Alt+A focuses the tray. Up and Down move between rows. Space toggles one
/// row, and A selects all or none. Right opens the details. Esc closes the
/// details and a second Esc returns focus. Enter approves the selection.
#[gpui_kit::test]
fn the_tray_keys(cx: &mut TestAppContext) {
    let app = start(cx);
    app.request(
        cx,
        vec![profile("a1", "3d-judge"), server("a2"), billing("a3")],
    );
    let view = cx.read(|cx| app.workspace.read(cx).session_view().clone());
    act(cx, app.window, |window, cx| {
        view.update(cx, |view, cx| view.focus_composer(window, cx))
    });
    app.press(cx, "alt-a");
    assert!(app.tray_focused(cx));
    app.press(cx, "down");
    app.press(cx, "space");
    assert_eq!(app.checked(cx, "a2"), Some(false));
    app.press(cx, "a");
    for id in ["a1", "a2", "a3"] {
        assert_eq!(app.checked(cx, id), Some(true), "{id}");
    }
    app.press(cx, "a");
    for id in ["a1", "a2", "a3"] {
        assert_eq!(app.checked(cx, id), Some(false), "{id}");
    }
    app.press(cx, "a");
    app.press(cx, "up");
    app.press(cx, "space");
    assert_eq!(app.checked(cx, "a1"), Some(false));
    app.press(cx, "right");
    assert!(app.shows(cx, part("approval-details", "a1")));
    app.press(cx, "escape");
    assert!(!app.shows(cx, part("approval-details", "a1")));
    assert!(app.tray_focused(cx));
    app.press(cx, "escape");
    assert!(app.composer_focused(cx));
    app.press(cx, "alt-a");
    assert!(app.tray_focused(cx));
    app.press(cx, "enter");
    assert_eq!(
        app.sent(cx),
        [answers(&[("a1", false), ("a2", true), ("a3", true)], None)]
    );
    assert!(app.composer_focused(cx));
}

/// Enter and Space activate only the focused button or checkbox in the tray.
#[gpui_kit::test]
fn enter_on_a_button_in_the_tray_presses_that_button(cx: &mut TestAppContext) {
    let app = start(cx);
    app.request(cx, vec![billing("a1")]);
    app.click(cx, part("approval-row", "a1"));
    // Move keyboard focus to the option checkbox.
    act(cx, app.window, |window, cx| {
        window.focus_next(cx);
    });
    let option_focused = |cx: &mut TestAppContext| {
        cx.update_window(app.window, |_, window, cx| {
            window.render_frame(cx);
            window.find(part("approval-option", "a1")).focused()
        })
        .unwrap()
    };
    assert_eq!(option_focused(cx), Some(true));
    app.press(cx, "space");
    assert!(app.sent(cx).is_empty());
    act(cx, app.window, |window, cx| {
        window.focus_next(cx);
    });
    // Keyboard focus is now on Reject.
    app.press(cx, "enter");
    assert_eq!(app.sent(cx), [answers(&[("a1", false)], None)]);
}

/// The tray keeps each session's selections while the window shows another
/// session.
#[gpui_kit::test]
fn the_tray_keeps_what_is_checked_for_each_session(cx: &mut TestAppContext) {
    let app = start(cx);
    app.request(cx, vec![profile("a1", "3d-judge"), server("a2")]);
    app.click(cx, part("approval-check", "a1"));
    let other = cx.new(|cx| LiveSession::for_tests("s2", cx));
    let show = |session: &Entity<LiveSession>, cx: &mut TestAppContext| {
        act(cx, app.window, |window, cx| {
            app.workspace.update(cx, |workspace, cx| {
                workspace.show_session(session.clone(), window, cx)
            })
        });
    };
    show(&other, cx);
    assert!(!app.shows(cx, "approval-tray"));
    show(&app.session.clone(), cx);
    assert_eq!(app.checked(cx, "a1"), Some(false));
    assert_eq!(app.checked(cx, "a2"), Some(true));
}

/// Switching sessions before a request counts as read resets its timer. It
/// needs another half second on screen when the user returns.
#[gpui_kit::test]
fn a_request_left_unread_waits_again_when_its_session_shows(cx: &mut TestAppContext) {
    let app = start(cx);
    app.request_unread(cx, vec![profile("a1", "3d-judge")]);
    let other = cx.new(|cx| LiveSession::for_tests("s2", cx));
    let show = |session: &Entity<LiveSession>, cx: &mut TestAppContext| {
        act(cx, app.window, |window, cx| {
            app.workspace.update(cx, |workspace, cx| {
                workspace.show_session(session.clone(), window, cx)
            })
        });
    };
    show(&other, cx);
    app.read(cx);
    show(&app.session.clone(), cx);
    app.click(cx, "approval-approve");
    assert!(app.sent(cx).is_empty(), "it wasn't read");
    app.read(cx);
    app.click(cx, "approval-approve");
    assert_eq!(app.sent(cx), [answers(&[("a1", true)], None)]);
}

/// Time behind Settings or in an inactive window doesn't count as reading
/// time. A request hidden before half a second has elapsed needs a full half
/// second on screen again, even after a longer absence.
#[gpui_kit::test]
fn time_out_of_sight_doesnt_count_as_reading(cx: &mut TestAppContext) {
    let app = start(cx);
    app.request_unread(cx, vec![profile("a1", "3d-judge")]);
    app.press(cx, "secondary-,");
    assert!(!app.shows(cx, "approval-tray"), "Settings shows instead");
    app.read(cx);
    app.press(cx, "escape");
    assert!(app.shows(cx, "approval-tray"));
    app.click(cx, "approval-approve");
    assert!(app.sent(cx).is_empty(), "it wasn't read behind Settings");

    gpui_kit::VisualTestContext::from_window(app.window, cx).deactivate_window();
    app.read(cx);
    act(cx, app.window, |window, _| window.activate_window());
    assert!(app.shows(cx, "approval-tray"));
    app.click(cx, "approval-approve");
    assert!(
        app.sent(cx).is_empty(),
        "it wasn't read in an inactive window"
    );
    app.read(cx);
    app.click(cx, "approval-approve");
    assert_eq!(app.sent(cx), [answers(&[("a1", true)], None)]);
}

/// A sample session can't send answers because it doesn't run. Studio
/// explains why and leaves the tray and message box unchanged.
#[gpui_kit::test]
fn an_answer_that_cant_go_leaves_the_tray(cx: &mut TestAppContext) {
    let app = start(cx);
    act(cx, app.window, |window, cx| {
        let id = crate::backend::SessionId("20261016-091200-a1b2".into());
        app.workspace
            .update(cx, |workspace, cx| workspace.open_session(id, window, cx));
    });
    let sample = cx.read(|cx| app.workspace.read(cx).live_session().unwrap().clone());
    sample.update(cx, |session, cx| {
        session.show_approvals(vec![profile("a1", "3d-judge")], cx)
    });
    cx.run_until_parked();
    assert!(app.shows(cx, "approval-tray"));
    app.read(cx);
    app.type_text(cx, "Use opus");
    app.click(cx, "approval-approve");
    assert_eq!(app.notifications(cx), 1);
    assert!(app.shows(cx, "approval-tray"));
    assert_eq!(app.composer_text(cx), "Use opus");
}

/// The answer panel floats above the tray, so both show.
#[gpui_kit::test]
fn the_answer_panel_shows_above_the_tray(cx: &mut TestAppContext) {
    let app = start(cx);
    let reading = Reading {
        approvals: vec![profile("a1", "3d-judge")],
        questions: vec![crate::questions::question("q1", "Tabs or spaces?")],
        ..Reading::default()
    };
    app.session.update(cx, |session, cx| {
        session.set_status(reading, Activity::default(), cx)
    });
    cx.run_until_parked();
    assert!(app.shows(cx, "answer-panel"));
    assert!(app.shows(cx, "approval-tray"));
    let (panel, tray) = cx
        .update_window(app.window, |_, window, cx| {
            window.render_frame(cx);
            (
                window.find("answer-panel").bounds(),
                window.find("approval-tray").bounds(),
            )
        })
        .unwrap();
    assert!(panel.bottom() <= tray.top(), "{panel:?} {tray:?}");
}
