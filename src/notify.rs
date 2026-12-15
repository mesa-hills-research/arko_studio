//! When Studio is in the background, it posts system notifications and
//! requests window attention for events enabled in Settings ›
//! Notifications. Events include the end of a turn, a new question or
//! approval request, and a worker report, failure, or stop. In the
//! foreground, Studio shows questions from other sessions in the app.
//! Notifications can also play a sound.

use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::notification::{Notification, NotificationType};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, WindowExt as _, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::live::{Ended, LiveEvent, LiveSession, WorkerEnd};
use crate::prefs;
use crate::workspace::Workspace;

/// A callback that brings a notification's session to the front.
pub type Opens = Rc<dyn Fn(&mut Window, &mut App)>;

/// Returns a callback that shows `session` in the given window.
pub fn opens(session: &Entity<LiveSession>) -> Opens {
    let session = session.clone();
    Rc::new(move |window, cx| open_in(&session, window, cx))
}

/// A link on the first line of a card. Clicking the session title brings
/// the session to the front. A screen reader announces it as "Open
/// session Fonts", for example.
#[derive(Clone)]
pub struct SessionLink {
    key: u64,
    title: SharedString,
    opens: Opens,
}

impl SessionLink {
    /// Creates a link with `key` and `title` that calls `opens`.
    pub fn new(key: u64, title: impl Into<SharedString>, opens: Opens) -> Self {
        Self {
            key,
            title: title.into(),
            opens,
        }
    }

    /// Returns the callback that opens the session.
    pub fn opens(&self) -> Opens {
        self.opens.clone()
    }

    /// Creates a link for `session`.
    pub fn of(session: &Entity<LiveSession>, cx: &App) -> Self {
        let live = session.read(cx);
        Self::new(live.key(), live.title().clone(), opens(session))
    }

    /// Builds a link button activated by a click or Enter. A click on the
    /// link also closes a card that dismisses on click.
    pub fn button(&self) -> Button {
        let opens = self.opens.clone();
        Button::new(("open-session", self.key))
            .link()
            .small()
            // A long title gives way to the card's width.
            .flex_shrink(1.)
            .min_w_0()
            .child(div().min_w_0().truncate().child(self.title.clone()))
            .accessibility_label(format!("Open session {}", self.title))
            .on_click(move |_, window, cx| opens(window, cx))
    }
}

/// Displays `text` below the session link. Preserves line breaks and uses
/// smaller, muted text after the first line.
pub fn lines(text: &str, cx: &App) -> impl IntoElement {
    let muted = cx.theme().muted_foreground;
    v_flex()
        .gap_0p5()
        .children(text.lines().enumerate().map(move |(index, line)| {
            div()
                .text_sm()
                .when(index > 0, |this| this.text_xs().text_color(muted))
                .child(line.to_string())
        }))
}

/// Builds a card with the session link and `text`.
pub fn card(link: &SessionLink, text: &str, cx: &App) -> AnyElement {
    v_flex()
        .min_w_0()
        .gap_0p5()
        .child(div().flex().min_w_0().child(link.button()))
        .child(lines(text, cx))
        .into_any_element()
}

/// Creates an in-app notification of type `kind` with `text` below the
/// link to `session`.
pub fn session_note(
    session: &Entity<LiveSession>,
    kind: NotificationType,
    text: impl Into<String>,
    cx: &App,
) -> Notification {
    let link = SessionLink::of(session, cx);
    let text = text.into();
    Notification::new()
        .with_type(kind)
        .content(move |_, _, cx| card(&link, &text, cx))
}

/// Returns the workspace for each window.
pub fn workspaces(cx: &App) -> Vec<(AnyWindowHandle, Entity<Workspace>)> {
    cx.windows()
        .into_iter()
        .filter_map(|handle| {
            let root = handle.downcast::<gpui_kit::base::Root>()?;
            let view = root.read(cx).ok()?.view().clone();
            Some((handle, view.downcast::<Workspace>().ok()?))
        })
        .collect()
}

/// Lists the windows showing `session`.
pub fn windows_showing(session: &Entity<LiveSession>, cx: &App) -> Vec<AnyWindowHandle> {
    workspaces(cx)
        .into_iter()
        .filter(|(_, workspace)| {
            workspace
                .read(cx)
                .live_session()
                .is_some_and(|shown| shown.entity_id() == session.entity_id())
        })
        .map(|(window, _)| window)
        .collect()
}

/// Checks whether the active window shows `session`.
pub fn shown_in_front(session: &Entity<LiveSession>, cx: &App) -> bool {
    cx.active_window()
        .is_some_and(|active| windows_showing(session, cx).contains(&active))
}

/// Chooses the window for a notification about `session`. Uses the active
/// window while the app has focus. Otherwise prefers a window showing the
/// session so a click can bring it forward. Falls back to the first
/// window.
pub fn window_for(session: &Entity<LiveSession>, cx: &App) -> Option<AnyWindowHandle> {
    cx.active_window()
        .or_else(|| windows_showing(session, cx).first().copied())
        .or_else(|| cx.windows().first().copied())
}

/// Returns whether any app window has focus.
pub fn app_focused(cx: &App) -> bool {
    cx.active_window().is_some()
}

/// Plays the system notification sound off the UI thread if sounds are
/// enabled.
pub fn play_sound(cx: &App) {
    if !prefs::get(cx).notifications.sound {
        return;
    }
    cx.background_spawn(async move { sound() }).detach();
}

/// Plays the system's message sound if a player is available.
fn sound() {
    use std::process::{Command, Stdio};
    let quiet = |command: &mut Command| {
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    };
    if cfg!(target_os = "macos") {
        quiet(Command::new("afplay").arg("/System/Library/Sounds/Glass.aiff"));
    } else if cfg!(target_os = "windows") {
        let mut command = Command::new("powershell");
        command.args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "[System.Media.SystemSounds]::Asterisk.Play()",
        ]);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt as _;
            // No console window flashes up.
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        quiet(&mut command);
    } else {
        // libcanberra's player knows the theme's sounds, PulseAudio's plays
        // the freedesktop one.
        let _ = quiet(Command::new("canberra-gtk-play").args(["-i", "message-new-instant"]))
            || quiet(
                Command::new("paplay")
                    .arg("/usr/share/sounds/freedesktop/stereo/message-new-instant.oga"),
            );
    }
}

/// Where to show a notice in addition to recording it in the history.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Delivery {
    /// History only. The window already shows the event in the sidebar or
    /// on a question card.
    History,
    /// A card in the app.
    InApp,
    /// The OS's notification center (the app is in the background).
    System,
}

/// A notification about a session event.
#[derive(Debug, Clone, PartialEq)]
pub struct Notice {
    /// The session's title.
    pub title: String,
    pub body: String,
    pub delivery: Delivery,
}

/// Returns the notice for `event` in the session named `title` if enabled
/// in Settings › Notifications. `focused` indicates whether the app has
/// focus. `shown` indicates whether the active window shows the session.
///
/// In the foreground, questions from other sessions appear in the app.
/// Completed turns appear in the sidebar and only generate system
/// notifications in the background. History also records notices that
/// don't appear on screen.
pub fn notice(
    event: &LiveEvent,
    title: &str,
    question: Option<&str>,
    focused: bool,
    shown: bool,
    settings: &prefs::Notifications,
) -> Option<Notice> {
    match event {
        LiveEvent::TurnEnded if settings.turn_ended => Some(Notice {
            title: title.to_string(),
            body: "Arko finished its turn.".to_string(),
            delivery: if focused {
                Delivery::History
            } else {
                Delivery::System
            },
        }),
        LiveEvent::QuestionAsked | LiveEvent::ApprovalRequested if settings.question => {
            Some(Notice {
                title: title.to_string(),
                body: match question {
                    Some(text) => format!("Arko asks “{}”", first_line(text)),
                    None => "Arko asks you something.".to_string(),
                },
                delivery: match (focused, shown) {
                    (true, true) => Delivery::History,
                    (true, false) => Delivery::InApp,
                    (false, _) => Delivery::System,
                },
            })
        }
        LiveEvent::WorkerEnded(end) if settings.workers => {
            // A worker that another worker started reporting is routine. Its
            // failure or stop isn't.
            if end.parent.is_some() && end.how == Ended::Reported {
                return None;
            }
            Some(Notice {
                title: title.to_string(),
                body: worker_words(end),
                delivery: if focused {
                    Delivery::History
                } else {
                    Delivery::System
                },
            })
        }
        _ => None,
    }
}

/// Formats the outcome in Arko's terminal wording. Examples include "r1
/// reported. Fixed the parser", "r2 (under r1) failed (the model gave no
/// reply)", and "r3 stopped (OpenAI request failed (invalid_api_key,
/// status 401): …)".
fn worker_words(end: &WorkerEnd) -> String {
    let name = match &end.parent {
        Some(parent) => format!("{} (under {parent})", end.id),
        None => end.id.clone(),
    };
    match (end.how, end.detail.as_deref().map(first_line)) {
        (Ended::Reported, Some(report)) => format!("{name} reported. {report}"),
        (Ended::Reported, None) => format!("{name} reported."),
        (Ended::Failed, Some(why)) => format!("{name} failed ({why})"),
        (Ended::Failed, None) => format!("{name} failed."),
        (Ended::Stopped, Some(why)) => format!("{name} stopped ({why})"),
        (Ended::Stopped, None) => format!("{name} stopped."),
    }
}

/// Shortens the first nonempty line of `text` for a notification.
fn first_line(text: &str) -> String {
    let line = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("");
    let mut short: String = line.chars().take(140).collect();
    if short.len() < line.len() {
        short.push('…');
    }
    short
}

/// Checks whether an event outside the user's view warrants a sidebar
/// dot. Turn endings, questions, and approval requests count. So do
/// reports from workers the main agent started and failures or stops from
/// any worker.
fn is_news(event: &LiveEvent) -> bool {
    match event {
        LiveEvent::TurnEnded | LiveEvent::QuestionAsked | LiveEvent::ApprovalRequested => true,
        LiveEvent::WorkerEnded(end) => end.parent.is_none() || end.how != Ended::Reported,
        _ => false,
    }
}

struct TurnNotice;

/// Subscribes to notifications about turns, questions, and workers in
/// `session` according to Settings › Notifications. Called once per
/// session the app opens.
pub fn watch(session: &Entity<LiveSession>, cx: &mut App) {
    cx.subscribe(session, |session, event: &LiveEvent, cx| {
        // The turn that kept the cache warm is no news.
        if *event == LiveEvent::TurnEnded && session.read(cx).turn_was_refresh() {
            return;
        }
        let window = window_for(&session, cx);
        let shown = shown_in_front(&session, cx);
        // Mark unseen events with a sidebar dot regardless of notification
        // settings.
        if is_news(event)
            && !shown
            && let Some(id) = session.read(cx).id().cloned()
        {
            crate::notifications::mark_news(&id, cx);
        }
        let (title, question) = {
            let live = session.read(cx);
            (
                live.title().to_string(),
                // Use the latest question or approval request.
                if *event == LiveEvent::ApprovalRequested {
                    live.approvals()
                        .last()
                        .map(|request| request.approval.title())
                } else {
                    live.open_questions()
                        .last()
                        .map(|question| crate::questions::text(question))
                },
            )
        };
        let Some(notice) = notice(
            event,
            &title,
            question.as_deref(),
            app_focused(cx),
            shown,
            &prefs::get(cx).notifications,
        ) else {
            return;
        };
        // Keep the notification even if it doesn't appear. Mark it read if
        // the user is looking at the session.
        let id = session.read(cx).id().cloned();
        crate::notifications::record(id.as_ref(), &notice.title, &notice.body, shown, cx);
        let (Some(window), true) = (window, notice.delivery != Delivery::History) else {
            return;
        };
        let key = session.read(cx).key();
        let link = SessionLink::of(&session, cx);
        let open = link.opens();
        window
            .update(cx, |_, window, cx| {
                let note = Notification::new()
                    .id1::<TurnNotice>(ElementId::Integer(key))
                    .on_click(move |_, window, cx| open(window, cx));
                if notice.delivery == Delivery::System {
                    // The OS shows the session's title, then what happened.
                    let note = note
                        .title(notice.title.clone())
                        .message(notice.body.clone());
                    window.push_notification(note.system(), cx);
                    window.request_attention();
                } else {
                    let body = notice.body.clone();
                    let note = note.content(move |_, _, cx| card(&link, &body, cx));
                    window.push_notification(note, cx);
                }
            })
            .ok();
        play_sound(cx);
    })
    .detach();
}

/// Shows `session` in `window` (a notification about it was clicked).
pub fn open_in(session: &Entity<LiveSession>, window: &mut Window, cx: &mut App) {
    let Some(workspace) = gpui_kit::base::Root::read(window, cx)
        .view()
        .clone()
        .downcast::<Workspace>()
        .ok()
    else {
        return;
    };
    if let Some(id) = session.read(cx).id().cloned() {
        workspace.update(cx, |workspace, cx| workspace.open_session(id, window, cx));
    }
}

#[cfg(test)]
mod tests {
    use super::{Delivery, Notice, first_line, is_news, notice};
    use crate::live::{Ended, LiveEvent, LiveSession, WorkerEnd};
    use crate::prefs::Notifications;
    use crate::tests::open;
    use arko::remote::{Activity, Reading};
    use gpui_kit::component::WindowExt as _;
    use gpui_kit::{AppContext as _, Entity, TestAppContext, VisualTestContext};
    use std::sync::Arc;
    use std::time::SystemTime;

    #[test]
    fn turns_that_end_notify_only_in_the_background() {
        let on = Notifications::default();
        let ended = |focused| notice(&LiveEvent::TurnEnded, "Fonts", None, focused, false, &on);
        assert_eq!(
            ended(true).map(|notice| notice.delivery),
            Some(Delivery::History),
            "the sidebar says it, the history keeps it"
        );
        assert_eq!(
            ended(false),
            Some(Notice {
                title: "Fonts".into(),
                body: "Arko finished its turn.".into(),
                delivery: Delivery::System,
            })
        );
        let off = Notifications {
            turn_ended: false,
            ..Notifications::default()
        };
        assert_eq!(
            notice(&LiveEvent::TurnEnded, "Fonts", None, false, false, &off),
            None
        );
    }

    #[test]
    fn questions_notify_where_the_user_doesnt_see_them() {
        let on = Notifications::default();
        let asked = |focused, shown| {
            notice(
                &LiveEvent::QuestionAsked,
                "Fonts",
                Some("Tabs or spaces?\nThe file mixes both."),
                focused,
                shown,
                &on,
            )
        };
        assert_eq!(
            asked(true, true).map(|notice| notice.delivery),
            Some(Delivery::History),
            "the question card shows it"
        );
        let in_app = asked(true, false).unwrap();
        assert_eq!(in_app.delivery, Delivery::InApp);
        assert_eq!(in_app.body, "Arko asks “Tabs or spaces?”");
        assert_eq!(asked(false, true).unwrap().delivery, Delivery::System);
        // A request for approval notifies as a question does.
        let requested = notice(
            &LiveEvent::ApprovalRequested,
            "Fonts",
            Some("Save the skill release-notes for every project?"),
            true,
            false,
            &on,
        )
        .unwrap();
        assert_eq!(requested.delivery, Delivery::InApp);
        assert_eq!(
            requested.body,
            "Arko asks “Save the skill release-notes for every project?”"
        );
        let off = Notifications {
            question: false,
            ..Notifications::default()
        };
        for event in [LiveEvent::QuestionAsked, LiveEvent::ApprovalRequested] {
            assert_eq!(notice(&event, "Fonts", None, false, false, &off), None);
        }
    }

    fn ended(id: &str, parent: Option<&str>, failed: bool, detail: Option<&str>) -> LiveEvent {
        ended_as(
            id,
            parent,
            if failed {
                Ended::Failed
            } else {
                Ended::Reported
            },
            detail,
        )
    }

    fn ended_as(id: &str, parent: Option<&str>, how: Ended, detail: Option<&str>) -> LiveEvent {
        LiveEvent::WorkerEnded(WorkerEnd {
            id: id.into(),
            parent: parent.map(str::to_string),
            how,
            detail: detail.map(str::to_string),
        })
    }

    /// A stopped worker with a reason marks the session and sends a
    /// notification no matter who started it. Match the terminal's
    /// wording and use the first line of the reason. Stops requested from
    /// Arko Studio don't produce an end event.
    #[test]
    fn a_worker_stopped_with_a_reason_notifies_in_the_terminals_words() {
        let on = Notifications::default();
        let words = |event: &LiveEvent| {
            notice(event, "Fonts", None, false, false, &on).map(|notice| notice.body)
        };
        let why = "OpenAI request failed (usage_limit_reached, status 429): The usage limit has been reached.\nIt resets at 14:00.";
        let stopped = ended_as("r1", None, Ended::Stopped, Some(why));
        assert_eq!(
            words(&stopped).as_deref(),
            Some(
                "r1 stopped (OpenAI request failed (usage_limit_reached, status 429): The usage limit has been reached.)"
            )
        );
        assert_eq!(
            notice(&stopped, "Fonts", None, false, false, &on).map(|notice| notice.delivery),
            Some(Delivery::System)
        );
        assert!(is_news(&stopped));
        // This includes child workers just as for failures.
        let under = ended_as("r2", Some("r1"), Ended::Stopped, Some("plans changed"));
        assert_eq!(
            words(&under).as_deref(),
            Some("r2 (under r1) stopped (plans changed)")
        );
        assert!(is_news(&under));
        assert!(!is_news(&ended("r3", Some("r1"), false, Some("Done."))));
        let off = Notifications {
            workers: false,
            ..Notifications::default()
        };
        assert_eq!(notice(&stopped, "Fonts", None, false, false, &off), None);
    }

    /// Notify on reports from direct workers and failures from any
    /// worker. Skip routine reports from child workers.
    #[test]
    fn workers_notify_when_the_main_agents_report_or_any_fail() {
        let on = Notifications::default();
        let words = |event: &LiveEvent, focused| {
            notice(event, "Fonts", None, focused, false, &on).map(|notice| notice.body)
        };
        let report = ended("r1", None, false, Some("Wrote the changelog."));
        assert_eq!(
            words(&report, false).as_deref(),
            Some("r1 reported. Wrote the changelog.")
        );
        assert_eq!(
            notice(&report, "Fonts", None, false, false, &on).map(|notice| notice.delivery),
            Some(Delivery::System)
        );
        // Keep the history entry without a popup while the app is in
        // front.
        assert_eq!(
            notice(&report, "Fonts", None, true, false, &on).map(|notice| notice.delivery),
            Some(Delivery::History)
        );
        assert_eq!(
            words(&ended("r1", None, false, None), false).as_deref(),
            Some("r1 reported.")
        );
        // A child worker's normal completion needs no notice. A failure
        // does.
        assert_eq!(
            words(&ended("r2", Some("r1"), false, Some("Counted 14.")), false),
            None
        );
        assert_eq!(
            words(
                &ended("r2", Some("r1"), true, Some("the model gave no reply")),
                false
            )
            .as_deref(),
            Some("r2 (under r1) failed (the model gave no reply)")
        );
        assert_eq!(
            words(&ended("r3", None, true, None), false).as_deref(),
            Some("r3 failed.")
        );
        // A report's first line only, cut when long.
        let long = format!("Found it.\n{}", "x".repeat(200));
        assert_eq!(
            words(&ended("r1", None, false, Some(&long)), false).as_deref(),
            Some("r1 reported. Found it.")
        );
        let off = Notifications {
            workers: false,
            ..Notifications::default()
        };
        assert_eq!(notice(&report, "Fonts", None, false, false, &off), None);
        assert_eq!(
            notice(
                &ended("r3", None, true, None),
                "Fonts",
                None,
                false,
                false,
                &off
            ),
            None
        );
    }

    fn start(cx: &mut TestAppContext) {
        let backend = Arc::new(crate::backend::FakeBackend::sample(
            "/arko",
            SystemTime::now(),
        ));
        cx.update(|cx| crate::init(crate::Startup::for_tests(backend), cx));
    }

    /// Brings `window` to the front and focuses the app.
    fn activate(window: gpui_kit::AnyWindowHandle, cx: &mut TestAppContext) {
        cx.update_window(window, |_, window, _| window.activate_window())
            .unwrap();
        cx.run_until_parked();
        assert_eq!(cx.update(|cx| cx.active_window()), Some(window));
    }

    fn turn(session: &Entity<LiveSession>, cx: &mut TestAppContext, question: Option<&str>) {
        static ASKED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(1);
        let id = format!(
            "q{}",
            ASKED.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        );
        for working in [true, false] {
            let activity = Activity {
                working,
                since: None,
                ..Activity::default()
            };
            let reading = Reading {
                questions: question
                    .filter(|_| working)
                    .map(|text| crate::questions::question(&id, text))
                    .into_iter()
                    .collect(),
                ..Reading::default()
            };
            session.update(cx, |session, cx| session.set_status(reading, activity, cx));
            cx.run_until_parked();
        }
    }

    /// Notify through the OS if a turn ends while the app is in the
    /// background. In the foreground the sidebar mark is enough.
    #[gpui_kit::test]
    fn a_turn_that_ends_in_the_background_posts_an_os_notification(cx: &mut TestAppContext) {
        start(cx);
        let (window, _) = open(cx, 1300.);
        activate(window, cx);
        let session = cx.new(|cx| LiveSession::for_tests("s1", cx));
        session.update(cx, |session, cx| {
            let reading = Reading {
                title: "Fonts".into(),
                ..Reading::default()
            };
            session.set_status(reading, Activity::default(), cx)
        });
        cx.update(|cx| super::watch(&session, cx));
        turn(&session, cx, None);
        assert!(cx.shown_system_notifications().is_empty());
        VisualTestContext::from_window(window, cx).deactivate_window();
        turn(&session, cx, None);
        let shown = cx.shown_system_notifications();
        assert_eq!(shown.len(), 1);
        // The OS shows the session's title, then what happened.
        assert_eq!(shown[0].title.as_ref(), "Fonts");
        assert_eq!(shown[0].body.as_ref(), "Arko finished its turn.");
    }

    /// A worker that goes on and ends posts an OS notification in the
    /// background. One the session already had ended, and a summary that says
    /// it again, don't.
    #[gpui_kit::test]
    fn a_worker_that_ends_in_the_background_posts_an_os_notification(cx: &mut TestAppContext) {
        use arko::remote::{WorkerState, WorkerSummary};

        start(cx);
        let (window, _) = open(cx, 1300.);
        activate(window, cx);
        let session = cx.new(|cx| LiveSession::for_tests("s1", cx));
        session.update(cx, |session, cx| {
            let reading = Reading {
                title: "Fonts".into(),
                ..Reading::default()
            };
            session.set_status(reading, Activity::default(), cx)
        });
        cx.update(|cx| super::watch(&session, cx));
        let worker = |id: &str, parent: Option<&str>, state, report: Option<&str>| {
            let mut worker = WorkerSummary::new(id);
            worker.state = state;
            worker.parent = parent.map(str::to_string);
            worker.report = report.map(str::to_string);
            // Arko shortens `last` in the summary but keeps the full error.
            worker.last = (state == WorkerState::Failed).then(|| "the model failed".to_string());
            worker.error = (state == WorkerState::Failed)
                .then(|| "the model failed after 3 tries\nThe last was a 429.".to_string());
            worker
        };
        let send = |cx: &mut TestAppContext, workers: Vec<WorkerSummary>, ended: &[&str]| {
            session.update(cx, |session, cx| session.set_workers(workers, ended, cx));
            cx.run_until_parked();
        };
        // One that ended before the session was shown is no news.
        send(
            cx,
            vec![worker("r0", None, WorkerState::Finished, Some("Old."))],
            &[],
        );
        VisualTestContext::from_window(window, cx).deactivate_window();
        send(
            cx,
            vec![
                worker("r1", None, WorkerState::Running, None),
                worker("r2", Some("r1"), WorkerState::Running, None),
            ],
            &[],
        );
        assert!(cx.shown_system_notifications().is_empty());
        // The worker's worker finishing is routine.
        send(
            cx,
            vec![
                worker("r1", None, WorkerState::Running, None),
                worker("r2", Some("r1"), WorkerState::Finished, Some("Counted 14.")),
            ],
            &["r2"],
        );
        assert!(cx.shown_system_notifications().is_empty());
        // The worker the main agent started reports.
        let done = vec![
            worker("r1", None, WorkerState::Finished, Some("Reviewed.\nMore.")),
            worker("r2", Some("r1"), WorkerState::Finished, Some("Counted 14.")),
        ];
        send(cx, done.clone(), &["r1"]);
        let shown = cx.shown_system_notifications();
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].title.as_ref(), "Fonts");
        assert_eq!(shown[0].body.as_ref(), "r1 reported. Reviewed.");
        // Told again, it says nothing more.
        send(cx, done, &[]);
        assert_eq!(cx.shown_system_notifications().len(), 1);
        // A failure of a worker's worker does.
        send(
            cx,
            vec![
                worker("r3", None, WorkerState::Running, None),
                worker("r4", Some("r3"), WorkerState::Running, None),
            ],
            &[],
        );
        send(
            cx,
            vec![worker("r4", Some("r3"), WorkerState::Failed, None)],
            &["r4"],
        );
        let shown = cx.shown_system_notifications();
        assert_eq!(shown.len(), 2);
        assert_eq!(
            shown[1].body.as_ref(),
            "r4 (under r3) failed (the model failed after 3 tries)"
        );
    }

    /// Clicking the OS notification of a session shows that session in the
    /// window that posted it.
    #[gpui_kit::test]
    fn clicking_the_os_notification_shows_its_session(cx: &mut TestAppContext) {
        let backend = Arc::new(crate::backend::FakeBackend::sample(
            "/arko",
            SystemTime::now(),
        ));
        cx.update(|cx| crate::init(crate::Startup::for_tests(backend.clone()), cx));
        let (window, workspace) = open(cx, 1300.);
        activate(window, cx);
        let entry = crate::backend::Backend::sessions(backend.as_ref()).unwrap()[0].clone();
        let session = cx.update(|cx| LiveSession::resume(&entry, cx));
        VisualTestContext::from_window(window, cx).deactivate_window();
        turn(&session, cx, None);
        let shown = cx.shown_system_notifications();
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].title.as_ref(), entry.title);
        assert_eq!(crate::tests::open_title(&workspace, cx), None);
        cx.simulate_system_notification_response(gpui_kit::SystemNotificationResponse {
            tag: shown[0].tag.clone(),
            action_id: None,
        });
        cx.run_until_parked();
        assert_eq!(
            crate::tests::open_title(&workspace, cx),
            Some(entry.title.clone())
        );
    }

    /// A question in a session the window in front doesn't show comes up as
    /// a card with the session's title as a link that shows the session.
    #[gpui_kit::test]
    fn a_card_names_its_session_in_a_link_that_shows_it(cx: &mut TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;

        let backend = Arc::new(crate::backend::FakeBackend::sample(
            "/arko",
            SystemTime::now(),
        ));
        cx.update(|cx| crate::init(crate::Startup::for_tests(backend.clone()), cx));
        let (window, workspace) = open(cx, 1300.);
        activate(window, cx);
        let entry = crate::backend::Backend::sessions(backend.as_ref()).unwrap()[1].clone();
        let session = cx.update(|cx| LiveSession::resume(&entry, cx));
        turn(&session, cx, Some("Tabs or spaces?"));
        let key = cx.read(|cx| session.read(cx).key());
        let label = cx
            .update_window(window, |_, window, cx| {
                window.render_frame(cx);
                window.find(("open-session", key)).label().map(String::from)
            })
            .unwrap();
        assert_eq!(label, Some(format!("Open session {}", entry.title)));
        assert_eq!(crate::tests::open_title(&workspace, cx), None);
        let cards = |cx: &mut TestAppContext| {
            cx.update_window(window, |_, window, cx| window.notifications(cx).len())
                .unwrap()
        };
        let before = cards(cx);
        crate::tests::act(cx, window, |window, cx| {
            window.click(("open-session", key), cx)
        });
        assert_eq!(
            crate::tests::open_title(&workspace, cx),
            Some(entry.title.clone())
        );
        // The card has done its work.
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
        assert_eq!(cards(cx), before - 1);
    }

    /// Show an in-app notification for a question outside the front
    /// window's session. When the app is in front, a turn ending out of
    /// view gets only a sidebar mark. Keep it unread in the history until
    /// the session opens. Visible events count as read immediately. Skip
    /// events disabled in Settings.
    #[gpui_kit::test]
    fn what_is_not_shown_is_still_kept_in_the_history(cx: &mut TestAppContext) {
        use crate::notifications::{entries, unread};

        start(cx);
        let (window, workspace) = open(cx, 1300.);
        activate(window, cx);
        let session = cx.new(|cx| LiveSession::for_tests("s1", cx));
        session.update(cx, |session, cx| {
            let reading = Reading {
                title: "Fonts".into(),
                ..Reading::default()
            };
            session.set_status(reading, Activity::default(), cx)
        });
        cx.update(|cx| super::watch(&session, cx));
        turn(&session, cx, None);
        assert!(cx.shown_system_notifications().is_empty());
        cx.read(|cx| {
            let kept = entries(cx);
            assert_eq!(kept.len(), 1);
            assert_eq!(kept[0].title, "Fonts");
            assert_eq!(kept[0].message, "Arko finished its turn.");
            assert_eq!(kept[0].session.as_deref(), Some("s1"));
            assert!(!kept[0].read);
            assert_eq!(unread(cx), 1);
        });
        // Showing the session reads what was said of it.
        cx.update_window(window, |_, window, cx| {
            workspace.update(cx, |workspace, cx| {
                workspace.show_session(session.clone(), window, cx)
            })
        })
        .unwrap();
        assert_eq!(cx.read(unread), 0);
        // In sight, it is read as it comes.
        turn(&session, cx, Some("Tabs or spaces?"));
        cx.read(|cx| {
            assert_eq!(entries(cx).len(), 3);
            assert_eq!(unread(cx), 0);
        });
        // Skip events disabled in Settings.
        cx.update(|cx| {
            crate::prefs::update(cx, |prefs| {
                prefs.notifications.turn_ended = false;
                prefs.notifications.question = false;
            })
        });
        turn(&session, cx, Some("Tabs or spaces?"));
        assert_eq!(cx.read(|cx| entries(cx).len()), 3);
    }

    /// Opening a session from its card's link reads what was said of it.
    #[gpui_kit::test]
    fn opening_the_session_reads_what_was_said_of_it(cx: &mut TestAppContext) {
        use crate::notifications::{entries, unread};
        use gpui_kit::test::TestWindowExt as _;

        let backend = Arc::new(crate::backend::FakeBackend::sample(
            "/arko",
            SystemTime::now(),
        ));
        cx.update(|cx| crate::init(crate::Startup::for_tests(backend.clone()), cx));
        let (window, _) = open(cx, 1300.);
        activate(window, cx);
        let entry = crate::backend::Backend::sessions(backend.as_ref()).unwrap()[0].clone();
        let session = cx.update(|cx| LiveSession::resume(&entry, cx));
        turn(&session, cx, Some("Tabs or spaces?"));
        cx.read(|cx| {
            assert_eq!(entries(cx)[0].message, "Arko asks “Tabs or spaces?”");
            assert_eq!(entries(cx)[0].session.as_deref(), Some(entry.id.as_str()));
            // The question, and the turn that ended with it.
            assert_eq!(unread(cx), 2);
        });
        let key = cx.read(|cx| session.read(cx).key());
        crate::tests::act(cx, window, |window, cx| {
            window.click(("open-session", key), cx)
        });
        assert_eq!(cx.read(unread), 0);
    }

    #[gpui_kit::test]
    fn a_question_elsewhere_comes_up_in_the_app(cx: &mut TestAppContext) {
        start(cx);
        let (window, _) = open(cx, 1300.);
        activate(window, cx);
        let session = cx.new(|cx| LiveSession::for_tests("s1", cx));
        cx.update(|cx| super::watch(&session, cx));
        let before = cx
            .update_window(window, |_, window, cx| window.notifications(cx).len())
            .unwrap();
        turn(&session, cx, Some("Tabs or spaces?"));
        let after = cx
            .update_window(window, |_, window, cx| window.notifications(cx).len())
            .unwrap();
        assert_eq!(after, before + 1);
        assert!(cx.shown_system_notifications().is_empty());
    }

    /// Show a reminder in the front window even when a window behind it
    /// displays the session.
    #[gpui_kit::test]
    fn a_reminder_comes_up_in_the_window_in_front(cx: &mut TestAppContext) {
        use crate::cache_reminders::ReminderClock;
        use arko::remote::CacheStatus;
        use std::time::Duration;

        const NOW: i64 = 1_800_000_000_000;
        start(cx);
        let (front, _) = open(cx, 1300.);
        let (behind, workspace) = open(cx, 1300.);
        cx.update(|cx| cx.set_global(ReminderClock(std::rc::Rc::new(|| NOW))));
        let session = cx.new(|cx| LiveSession::for_tests("s1", cx));
        cx.update_window(behind, |_, window, cx| {
            workspace.update(cx, |workspace, cx| {
                workspace.show_session(session.clone(), window, cx)
            })
        })
        .unwrap();
        // The last reminder is due with 50 seconds left on a five-minute
        // cache.
        let reading = Reading {
            cache: CacheStatus {
                lifetime: Some(Duration::from_secs(300)),
                refreshed_at: Some(NOW - 250_000),
                ..CacheStatus::default()
            },
            ..Reading::default()
        };
        session.update(cx, |session, cx| {
            session.set_touched_at(NOW);
            session.set_status(reading, Activity::default(), cx)
        });
        activate(front, cx);
        let count = |window, cx: &mut TestAppContext| {
            cx.update_window(window, |_, window, cx| window.notifications(cx).len())
                .unwrap()
        };
        let before = (count(front, cx), count(behind, cx));
        cx.update(|cx| crate::cache_reminders::watch(&session, cx));
        cx.run_until_parked();
        assert_eq!(
            (count(front, cx), count(behind, cx)),
            (before.0 + 1, before.1)
        );
        assert!(cx.shown_system_notifications().is_empty());
    }

    #[test]
    fn long_first_lines_are_shortened() {
        assert_eq!(
            first_line("\n  Count the pears.  \nThen"),
            "Count the pears."
        );
        let long = "a".repeat(300);
        assert_eq!(first_line(&long).chars().count(), 141);
    }
}
