//! Interaction tests: the app's real windows, driven by clicks and keys on
//! GPUI's test platform, on the fake backend's sample sessions.

use std::sync::Arc;
use std::time::SystemTime;

use gpui_kit::component::{Theme, ThemeRegistry, WindowExt as _};
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Bounds, ElementId, Entity, InputEvent as _, Modifiers,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, NavigationDirection, Point,
    TestAppContext, Window, WindowBounds, WindowOptions, px, size,
};

use crate::appearance::PREVIEW_REST;
use crate::backend::{Backend as _, FakeBackend};
use crate::prefs::{self, ThemeMode};
use crate::sidebar::Row;
use crate::workspace::{self, Workspace};
use crate::{Startup, menus};

const SPLIT: &str = "20261016-091200-a1b2";
const FONTS: &str = "20261016-080000-a7b8";

fn start(cx: &mut TestAppContext) -> Arc<FakeBackend> {
    let backend = Arc::new(FakeBackend::sample("/arko", SystemTime::now()));
    cx.update(|cx| crate::init(Startup::for_tests(backend.clone()), cx));
    backend
}

pub(crate) fn open(cx: &mut TestAppContext, width: f32) -> (AnyWindowHandle, Entity<Workspace>) {
    let opened = cx.update(|cx| {
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds {
                origin: Point::default(),
                size: size(px(width), px(720.)),
            })),
            ..Default::default()
        };
        workspace::open_window(options, cx).unwrap()
    });
    // The sessions are listed on a background thread.
    cx.run_until_parked();
    opened
}

/// Runs `act` in the window after drawing a frame, then lets the work it
/// started finish.
pub(crate) fn act(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    act: impl FnOnce(&mut Window, &mut App),
) {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        act(window, cx);
    })
    .unwrap();
    cx.run_until_parked();
}

/// Half a click on the element `id`. The pointer moves there and presses
/// the left button (`down`), or lets it go. What shows between the two is
/// what a click shows while the button is held.
pub(crate) fn press_mouse(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    id: impl Into<ElementId>,
    down: bool,
) {
    let id = id.into();
    act(cx, window, |window, cx| {
        let position = window.find(id).bounds().center();
        let event = if down {
            window.dispatch_event(
                MouseMoveEvent {
                    position,
                    pressed_button: None,
                    modifiers: Modifiers::default(),
                }
                .to_platform_input(),
                cx,
            );
            MouseDownEvent {
                button: MouseButton::Left,
                position,
                modifiers: Modifiers::default(),
                click_count: 1,
                first_mouse: false,
            }
            .to_platform_input()
        } else {
            MouseUpEvent {
                button: MouseButton::Left,
                position,
                modifiers: Modifiers::default(),
                click_count: 1,
            }
            .to_platform_input()
        };
        window.dispatch_event(event, cx);
        window.render_frame(cx);
    });
}

pub(crate) fn open_title(workspace: &Entity<Workspace>, cx: &mut TestAppContext) -> Option<String> {
    cx.read(|cx| {
        workspace
            .read(cx)
            .session_view()
            .read(cx)
            .session(cx)
            .map(|session| session.title)
    })
}

pub(crate) fn row_of(workspace: &Entity<Workspace>, title: &str, cx: &mut TestAppContext) -> usize {
    cx.read(|cx| {
        workspace
            .read(cx)
            .sidebar()
            .read(cx)
            .rows()
            .iter()
            .position(|row| matches!(row, Row::Session { title: t, .. } if t == title))
            .unwrap_or_else(|| panic!("no row {title}"))
    })
}

fn folder_row(workspace: &Entity<Workspace>, folder: &str, cx: &mut TestAppContext) -> usize {
    cx.read(|cx| {
        workspace
            .read(cx)
            .sidebar()
            .read(cx)
            .rows()
            .iter()
            .position(|row| matches!(row, Row::Group { path: Some(path), .. } if path == std::path::Path::new(folder)))
            .expect("folder in the sidebar")
    })
}

#[gpui_kit::test]
fn a_folder_menu_starts_an_agent_session_in_that_folder(cx: &mut TestAppContext) {
    use crate::backend::Mode;

    start(cx);
    let (window, workspace) = open(cx, 1300.);
    // Leave a chat and Settings through the same new-session flow.
    let fonts = row_of(&workspace, "Variable fonts and the wght axis", cx);
    act(cx, window, |window, cx| window.click(("row", fonts), cx));
    act(cx, window, |window, cx| {
        window.dispatch_action(Box::new(menus::OpenSettings), cx)
    });
    let folder = "/home/ada/src/arko";
    let row = folder_row(&workspace, folder, cx);
    act(cx, window, |window, cx| {
        window.right_click(("row", row), cx)
    });
    act(cx, window, |window, cx| {
        let mut menu = window.within("popup-menu");
        assert_eq!(menu.find(0_usize).label(), Some("New session"));
        assert_eq!(menu.find(1_usize).label(), Some("Open folder"));
        menu.click(0_usize, cx);
    });
    assert_eq!(open_title(&workspace, cx), None);
    cx.read(|cx| {
        let view = workspace.read(cx).session_view().read(cx);
        assert_eq!(view.draft().mode, Mode::Agent);
        assert_eq!(
            view.draft_folder().as_deref(),
            Some(std::path::Path::new(folder))
        );
    });
    act(cx, window, |window, _| {
        assert!(window.try_find("close-settings").is_none());
    });
}

#[gpui_kit::test]
fn a_closed_folder_keeps_its_menu_and_the_menu_supports_keys(cx: &mut TestAppContext) {
    start(cx);
    let (window, workspace) = open(cx, 1300.);
    let folder = "/home/ada/src/gpui_kit";
    let row = folder_row(&workspace, folder, cx);
    act(cx, window, |window, cx| window.click(("row", row), cx));
    act(cx, window, |window, cx| {
        window.right_click(("row", row), cx)
    });
    assert!(cx.read(|cx| {
        prefs::get(cx)
            .sidebar
            .collapsed
            .contains(&folder.to_string())
    }));
    act(cx, window, |window, cx| window.press("down", cx));
    act(cx, window, |window, cx| window.press("enter", cx));
    cx.read(|cx| {
        assert_eq!(
            workspace
                .read(cx)
                .session_view()
                .read(cx)
                .draft_folder()
                .as_deref(),
            Some(std::path::Path::new(folder))
        );
    });
}

#[gpui_kit::test]
fn a_folder_shows_no_tooltip_over_its_open_menu(cx: &mut TestAppContext) {
    start(cx);
    let (window, workspace) = open(cx, 1300.);
    let row = folder_row(&workspace, "/home/ada/src/arko", cx);
    let tooltip = |cx: &mut TestAppContext| {
        gpui_kit::VisualTestContext::from_window(window, cx)
            .debug_bounds("tooltip")
            .is_some()
    };
    let menu_open = |cx: &mut TestAppContext| {
        cx.update_window(window, |_, window, _| {
            window.try_find("popup-menu").is_some()
        })
        .unwrap()
    };
    let rest = |cx: &mut TestAppContext| {
        for _ in 0..10 {
            cx.executor()
                .advance_clock(std::time::Duration::from_millis(100));
            cx.run_until_parked();
            cx.update_window(window, |_, window, cx| window.render_frame(cx))
                .unwrap();
        }
    };
    let rest_on_folder = |cx: &mut TestAppContext| {
        act(cx, window, |window, cx| window.hover(("row", row), cx));
        rest(cx);
    };
    let rest_away = |cx: &mut TestAppContext| {
        gpui_kit::VisualTestContext::from_window(window, cx).simulate_mouse_move(
            gpui_kit::point(px(20.), px(680.)),
            None,
            gpui_kit::Modifiers::default(),
        );
        rest(cx);
    };

    rest_on_folder(cx);
    assert!(tooltip(cx), "the folder shows its full path");
    act(cx, window, |window, cx| {
        window.right_click(("row", row), cx)
    });
    assert!(menu_open(cx));
    assert!(!tooltip(cx), "opening the menu hides the path");
    rest_away(cx);
    rest_on_folder(cx);
    assert!(menu_open(cx), "the menu stays open");
    assert!(!tooltip(cx), "the path stays hidden over the menu");

    act(cx, window, |window, cx| window.press("escape", cx));
    assert!(!menu_open(cx));
    rest_away(cx);
    rest_on_folder(cx);
    assert!(tooltip(cx), "closing the menu restores the path tooltip");
}

#[gpui_kit::test]
fn chats_have_no_folder_menu(cx: &mut TestAppContext) {
    start(cx);
    let (window, _) = open(cx, 1300.);
    act(cx, window, |window, cx| {
        window.right_click(("row", 0_usize), cx)
    });
    act(cx, window, |window, _| {
        assert!(window.try_find("popup-menu").is_none())
    });
}

#[gpui_kit::test]
fn clicking_a_session_opens_it(cx: &mut TestAppContext) {
    start(cx);
    let (window, workspace) = open(cx, 1300.);
    assert_eq!(open_title(&workspace, cx), None);
    let row = row_of(&workspace, "Split the engine out of main.rs", cx);
    act(cx, window, |window, cx| window.click(("row", row), cx));
    assert_eq!(
        open_title(&workspace, cx).as_deref(),
        Some("Split the engine out of main.rs")
    );
    let active = cx.read(|cx| {
        let sidebar = workspace.read(cx).sidebar().read(cx);
        sidebar
            .rows()
            .iter()
            .any(|row| matches!(row, Row::Session { id, .. } if id.as_str() == SPLIT))
    });
    assert!(active);
}

#[gpui_kit::test]
fn the_keyboard_moves_through_the_list_and_opens(cx: &mut TestAppContext) {
    start(cx);
    let (window, workspace) = open(cx, 1300.);
    // Mod+P focuses the filter; Down goes into the list, on its first session.
    act(cx, window, |window, cx| {
        window.dispatch_action(Box::new(menus::FocusSessionFilter), cx)
    });
    act(cx, window, |window, cx| window.press("down", cx));
    act(cx, window, |window, cx| window.press("enter", cx));
    assert_eq!(
        open_title(&workspace, cx).as_deref(),
        Some("Variable fonts and the wght axis")
    );
    // Opening moves the focus to the composer: back to the list, one down.
    act(cx, window, |window, cx| {
        window.dispatch_action(Box::new(menus::FocusSessionFilter), cx)
    });
    act(cx, window, |window, cx| window.press("down", cx));
    act(cx, window, |window, cx| window.press("down", cx));
    act(cx, window, |window, cx| window.press("enter", cx));
    assert_eq!(
        open_title(&workspace, cx).as_deref(),
        Some("Naming a desktop app")
    );
}

#[gpui_kit::test]
fn the_filter_narrows_the_list_and_enter_opens_the_first_match(cx: &mut TestAppContext) {
    start(cx);
    let (window, workspace) = open(cx, 1300.);
    act(cx, window, |window, cx| {
        window.dispatch_action(Box::new(menus::FocusSessionFilter), cx)
    });
    act(cx, window, |window, cx| window.input("golden", cx));
    let titles = cx.read(|cx| workspace.read(cx).sidebar().read(cx).rows().len());
    assert_eq!(titles, 2, "the group and its one session");
    act(cx, window, |window, cx| window.press("enter", cx));
    assert_eq!(
        open_title(&workspace, cx),
        None,
        "that session is held elsewhere"
    );
    act(cx, window, |window, cx| {
        assert_eq!(window.notifications(cx).len(), 1);
    });
    // Esc clears the filter.
    act(cx, window, |window, cx| {
        window.dispatch_action(Box::new(menus::FocusSessionFilter), cx)
    });
    act(cx, window, |window, cx| window.press("escape", cx));
    let rows = cx.read(|cx| workspace.read(cx).sidebar().read(cx).rows().len());
    assert_eq!(rows, 8);
}

#[gpui_kit::test]
fn left_goes_up_to_the_group_and_closes_it(cx: &mut TestAppContext) {
    start(cx);
    let (window, workspace) = open(cx, 1300.);
    act(cx, window, |window, cx| {
        window.dispatch_action(Box::new(menus::FocusSessionFilter), cx)
    });
    act(cx, window, |window, cx| window.press("down", cx));
    act(cx, window, |window, cx| window.press("left", cx));
    act(cx, window, |window, cx| window.press("left", cx));
    let collapsed = cx.read(|cx| prefs::get(cx).sidebar.collapsed.clone());
    assert_eq!(collapsed, [crate::sidebar::CHATS]);
    let rows = cx.read(|cx| workspace.read(cx).sidebar().read(cx).rows().to_vec());
    assert!(matches!(
        &rows[0],
        Row::Group {
            collapsed: true,
            ..
        }
    ));
    assert!(
        matches!(&rows[1], Row::Group { .. }),
        "the chats are hidden"
    );
    // Right opens it again.
    act(cx, window, |window, cx| window.press("right", cx));
    assert!(cx.read(|cx| prefs::get(cx).sidebar.collapsed.is_empty()));
}

#[gpui_kit::test]
fn f2_renames_a_session_in_place(cx: &mut TestAppContext) {
    let backend = start(cx);
    let (window, _) = open(cx, 1300.);
    act(cx, window, |window, cx| {
        window.dispatch_action(Box::new(menus::FocusSessionFilter), cx)
    });
    act(cx, window, |window, cx| window.press("down", cx));
    act(cx, window, |window, cx| window.press("f2", cx));
    // The name is selected, so typing replaces it.
    act(cx, window, |window, cx| window.input("Fonts", cx));
    act(cx, window, |window, cx| window.press("enter", cx));
    let sessions = backend.sessions().unwrap();
    let renamed = sessions
        .iter()
        .find(|entry| entry.id.as_str() == FONTS)
        .unwrap();
    assert_eq!(renamed.title, "Fonts");
}

#[gpui_kit::test]
fn escape_cancels_a_rename(cx: &mut TestAppContext) {
    let backend = start(cx);
    let (window, _) = open(cx, 1300.);
    act(cx, window, |window, cx| {
        window.dispatch_action(Box::new(menus::FocusSessionFilter), cx)
    });
    act(cx, window, |window, cx| window.press("down", cx));
    act(cx, window, |window, cx| window.press("f2", cx));
    act(cx, window, |window, cx| window.input("Nope", cx));
    act(cx, window, |window, cx| window.press("escape", cx));
    let sessions = backend.sessions().unwrap();
    let kept = sessions
        .iter()
        .find(|entry| entry.id.as_str() == FONTS)
        .unwrap();
    assert_eq!(kept.title, "Variable fonts and the wght axis");
}

#[gpui_kit::test]
fn delete_asks_first_and_then_removes_the_session(cx: &mut TestAppContext) {
    let backend = start(cx);
    let (window, workspace) = open(cx, 1300.);
    act(cx, window, |window, cx| {
        window.dispatch_action(Box::new(menus::FocusSessionFilter), cx)
    });
    act(cx, window, |window, cx| window.press("down", cx));
    act(cx, window, |window, cx| window.press("delete", cx));
    assert_eq!(
        backend.sessions().unwrap().len(),
        5,
        "nothing deleted before the answer"
    );
    act(cx, window, |window, cx| {
        assert!(window.has_active_dialog(cx));
        window.within("dialog").click("ok", cx);
    });
    let sessions = backend.sessions().unwrap();
    assert!(sessions.iter().all(|entry| entry.id.as_str() != FONTS));
    let rows = cx.read(|cx| workspace.read(cx).sidebar().read(cx).rows().len());
    assert_eq!(rows, 7);
}

#[gpui_kit::test]
fn a_session_open_elsewhere_isnt_opened_and_says_why(cx: &mut TestAppContext) {
    start(cx);
    let (window, workspace) = open(cx, 1300.);
    let row = row_of(&workspace, "Golden screenshots on Linux", cx);
    act(cx, window, |window, cx| window.click(("row", row), cx));
    assert_eq!(open_title(&workspace, cx), None);
    act(cx, window, |window, cx| {
        assert_eq!(window.notifications(cx).len(), 1)
    });
}

#[gpui_kit::test]
fn the_sidebar_snaps_closed_and_the_menu_says_so(cx: &mut TestAppContext) {
    start(cx);
    let (window, workspace) = open(cx, 1300.);
    assert!(cx.read(|cx| workspace.read(cx).is_sidebar_docked(cx)));
    act(cx, window, |window, cx| {
        window.dispatch_action(Box::new(menus::ToggleSidebar), cx)
    });
    assert!(!cx.read(|cx| workspace.read(cx).is_sidebar_docked(cx)));
    assert!(!cx.read(|cx| prefs::get(cx).sidebar.open));
    act(cx, window, |window, cx| {
        assert!(window.try_find("sidebar-pane").is_none());
        window.press("secondary-\\", cx);
    });
    assert!(cx.read(|cx| workspace.read(cx).is_sidebar_docked(cx)));
}

#[gpui_kit::test]
fn a_narrow_window_shows_the_sidebar_as_a_sheet_that_closes_on_a_choice(cx: &mut TestAppContext) {
    start(cx);
    let (window, workspace) = open(cx, 600.);
    assert_eq!(
        cx.read(|cx| workspace.read(cx).width_class()),
        crate::layout::WidthClass::Narrow
    );
    assert!(!cx.read(|cx| workspace.read(cx).is_sidebar_docked(cx)));
    act(cx, window, |window, cx| {
        assert!(window.try_find("sidebar-pane").is_none());
        window.dispatch_action(Box::new(menus::ToggleSidebar), cx);
    });
    act(cx, window, |window, cx| {
        assert!(window.has_active_sheet(cx))
    });
    let row = row_of(&workspace, "Split the engine out of main.rs", cx);
    act(cx, window, |window, cx| {
        window.within("sheet").click(("row", row), cx)
    });
    assert_eq!(
        open_title(&workspace, cx).as_deref(),
        Some("Split the engine out of main.rs")
    );
    act(cx, window, |window, cx| {
        assert!(!window.has_active_sheet(cx))
    });
}

/// The pane read as a sheet in a narrow window docks as the window grows.
#[gpui_kit::test]
fn the_sheet_read_in_a_narrow_window_docks_as_it_grows(cx: &mut TestAppContext) {
    start(cx);
    let (window, workspace) = open(cx, 600.);
    act(cx, window, |window, cx| {
        window.dispatch_action(Box::new(menus::ToggleNotifications), cx)
    });
    act(cx, window, |window, cx| {
        assert!(window.has_active_sheet(cx))
    });
    cx.simulate_window_resize(window, size(px(1300.), px(720.)));
    act(cx, window, |_, _| {});
    assert_eq!(
        cx.read(|cx| workspace.read(cx).width_class()),
        crate::layout::WidthClass::Wide
    );
    act(cx, window, |window, cx| {
        assert!(!window.has_active_sheet(cx))
    });
    assert!(cx.read(|cx| workspace.read(cx).is_notifications_open()));
    assert!(!cx.read(|cx| workspace.read(cx).is_workers_open()));
}

/// A session of the workspace in a window `width` wide, and the number of
/// notifications the window shows.
fn session_in_workspace(
    cx: &mut TestAppContext,
    width: f32,
) -> (
    AnyWindowHandle,
    Entity<Workspace>,
    Entity<crate::live::LiveSession>,
) {
    use crate::live::LiveSession;

    start(cx);
    let (window, workspace) = open(cx, width);
    let session = cx.new(|cx| LiveSession::for_tests("s1", cx));
    act(cx, window, |window, cx| {
        workspace.update(cx, |workspace, cx| {
            workspace.show_session(session.clone(), window, cx)
        })
    });
    (window, workspace, session)
}

fn notifications(cx: &mut TestAppContext, window: AnyWindowHandle) -> usize {
    cx.update_window(window, |_, window, cx| window.notifications(cx).len())
        .unwrap()
}

/// Types `text` in the composer and sends it.
fn send_text(cx: &mut TestAppContext, window: AnyWindowHandle, text: &str) {
    act(cx, window, |window, cx| window.input(text, cx));
    act(cx, window, |window, cx| window.press("enter", cx));
}

/// The messages the session has queued, as typed.
fn queued_messages(
    session: &Entity<crate::live::LiveSession>,
    cx: &mut TestAppContext,
) -> Vec<String> {
    cx.read(|cx| {
        session
            .read(cx)
            .queued()
            .iter()
            .filter_map(|input| match input {
                arko::Input::Message(message) => Some(message.text.clone()),
                _ => None,
            })
            .collect()
    })
}

/// Where the workers panel is a sheet, a worker's Message closes the sheet,
/// which covers the composer. A message the user then sends shows only in
/// that worker's transcript, which is out of sight, so a notification says
/// it went. Messages to the main agent show in the transcript, with no
/// notification.
fn a_message_to_a_worker_from_a_sheet_says_it_went(cx: &mut TestAppContext, width: f32) {
    use crate::workers_panel::WorkersPanelEvent;

    let (window, workspace, session) = session_in_workspace(cx, width);
    assert!(!cx.read(|cx| workspace.read(cx).width_class().docks_panel()));
    act(cx, window, |window, cx| {
        window.dispatch_action(Box::new(menus::ToggleWorkersPanel), cx)
    });
    act(cx, window, |window, cx| {
        assert!(window.has_active_sheet(cx))
    });
    // r1's Message, as the panel's button gives it.
    let panel = cx.read(|cx| workspace.read(cx).workers_panel().clone());
    act(cx, window, |_, cx| {
        panel.update(cx, |_, cx| cx.emit(WorkersPanelEvent::Message("r1".into())))
    });
    act(cx, window, |window, cx| {
        assert!(!window.has_active_sheet(cx))
    });
    send_text(cx, window, "Use tabs.");
    assert_eq!(queued_messages(&session, cx), ["/message r1 Use tabs."]);
    // Once it went.
    assert_eq!(notifications(cx, window), 0);
    accept_sends(&session, window, cx);
    assert_eq!(notifications(cx, window), 1);
    // Back to the main agent: its messages need no word.
    act(cx, window, |window, cx| window.press("escape", cx));
    let view = cx.read(|cx| workspace.read(cx).session_view().clone());
    assert_eq!(cx.read(|cx| view.read(cx).target().cloned()), None);
    send_text(cx, window, "And the tests.");
    assert_eq!(
        accept_sends(&session, window, cx),
        [("And the tests.".to_string(), false)]
    );
    assert_eq!(notifications(cx, window), 1);
}

#[gpui_kit::test]
fn a_message_to_a_worker_from_a_sheet_says_it_went_in_a_medium_window(cx: &mut TestAppContext) {
    a_message_to_a_worker_from_a_sheet_says_it_went(cx, 900.);
}

#[gpui_kit::test]
fn a_message_to_a_worker_from_a_sheet_says_it_went_in_a_narrow_window(cx: &mut TestAppContext) {
    a_message_to_a_worker_from_a_sheet_says_it_went(cx, 600.);
}

/// Where the workers panel docks, a message to a worker says it went unless
/// the panel shows that worker's transcript. It says so while the panel is
/// closed, and while the panel shows another worker.
#[gpui_kit::test]
fn a_message_to_a_worker_says_it_went_unless_its_transcript_shows(cx: &mut TestAppContext) {
    use crate::workers_panel::{PanelSource, WorkersPanelEvent};
    use arko::remote::{Feed, WorkerChange};

    let (window, workspace, session) = session_in_workspace(cx, 1300.);
    assert!(cx.read(|cx| workspace.read(cx).width_class().docks_panel()));
    let panel = cx.read(|cx| workspace.read(cx).workers_panel().clone());
    let message = |cx: &mut TestAppContext, worker: &str| {
        let worker = worker.to_string();
        act(cx, window, |_, cx| {
            panel.update(cx, |_, cx| {
                cx.emit(WorkersPanelEvent::Message(worker.into()))
            })
        });
    };

    let mut went = Vec::new();
    // The panel is closed.
    assert!(!cx.read(|cx| workspace.read(cx).is_workers_open()));
    message(cx, "r1");
    send_text(cx, window, "Use tabs.");
    went.extend(accept_sends(&session, window, cx));
    assert_eq!(notifications(cx, window), 1);

    // It shows r2's transcript, not r1's.
    let feed = Feed::new("main");
    feed.turn_started();
    feed.worker("r1", "Fix the parser", WorkerChange::Started);
    feed.worker("r2", "Write the changelog", WorkerChange::Started);
    // The session knows them too, so its updates keep them in the panel.
    session.update(cx, |session, cx| {
        session.set_workers(feed.subscribe().0.workers, &[], cx)
    });
    act(cx, window, |window, cx| {
        window.dispatch_action(Box::new(menus::ToggleWorkersPanel), cx)
    });
    assert!(cx.read(|cx| workspace.read(cx).is_workers_open()));
    // The panel shows `worker` from the feed above. (The session's own
    // source has no feed, and its key is the one the panel keeps its
    // transcripts for.)
    let show = |cx: &mut TestAppContext, worker: &str| {
        let key = (
            session.entity_id(),
            cx.read(|cx| session.read(cx).opening()),
        );
        let (feed, shown) = (feed.clone(), worker.to_string());
        act(cx, window, |window, cx| {
            panel.update(cx, |panel, cx| {
                panel.set_source(
                    PanelSource {
                        workers: feed.subscribe().0.workers,
                        feed: Some(feed),
                        key: Some(key),
                        ..PanelSource::default()
                    },
                    cx,
                );
                panel.show_worker(shown.into(), window, cx);
            })
        });
        assert_eq!(
            cx.read(|cx| panel.read(cx).open_worker().cloned()),
            Some(worker.to_string().into())
        );
    };
    show(cx, "r2");
    message(cx, "r1");
    send_text(cx, window, "And the tests.");
    went.extend(accept_sends(&session, window, cx));
    assert_eq!(notifications(cx, window), 2);

    // It shows r1's, so the message is in sight and needs no word.
    show(cx, "r1");
    message(cx, "r1");
    send_text(cx, window, "Thanks.");
    went.extend(accept_sends(&session, window, cx));
    assert_eq!(
        went.iter()
            .map(|(text, _)| text.as_str())
            .collect::<Vec<_>>(),
        [
            "/message r1 Use tabs.",
            "/message r1 And the tests.",
            "/message r1 Thanks."
        ]
    );
    assert_eq!(notifications(cx, window), 2);
}

/// A workspace `width` wide whose session runs r1, r2 and r3, with the
/// workers panel open on the list and r1's and r2's transcripts opened
/// from their cards in the main transcript, then All workers.
fn workers_seen(
    cx: &mut TestAppContext,
    width: f32,
) -> (
    AnyWindowHandle,
    Entity<Workspace>,
    Entity<crate::workers_panel::WorkersPanel>,
) {
    use crate::workers_panel::PanelSource;
    use arko::remote::{Feed, WorkerChange};

    let (window, workspace, session) = session_in_workspace(cx, width);
    let feed = Feed::new("main");
    feed.turn_started();
    for id in ["r1", "r2", "r3"] {
        feed.worker(id, "Fix the parser", WorkerChange::Started);
    }
    act(cx, window, |window, cx| {
        window.dispatch_action(Box::new(menus::ToggleWorkersPanel), cx)
    });
    // The panel shows the feed's workers, for the session's key. (The
    // session's own source has no feed.)
    let panel = cx.read(|cx| workspace.read(cx).workers_panel().clone());
    let key = (
        session.entity_id(),
        cx.read(|cx| session.read(cx).opening()),
    );
    act(cx, window, |_, cx| {
        panel.update(cx, |panel, cx| {
            let source = PanelSource {
                workers: feed.subscribe().0.workers,
                feed: Some(feed.clone()),
                key: Some(key),
                ..PanelSource::default()
            };
            panel.set_source(source, cx)
        })
    });
    for id in ["r1", "r2"] {
        act(cx, window, |window, cx| {
            panel.update(cx, |panel, cx| panel.show_worker(id.into(), window, cx))
        });
    }
    act(cx, window, |window, cx| window.click("workers-back", cx));
    assert_eq!(shown_worker(&panel, cx), None, "All workers shows the list");
    (window, workspace, panel)
}

fn shown_worker(
    panel: &Entity<crate::workers_panel::WorkersPanel>,
    cx: &mut TestAppContext,
) -> Option<String> {
    cx.read(|cx| panel.read(cx).open_worker().map(ToString::to_string))
}

/// A press of a mouse's back button (forward unless `back`) over the
/// element `id`.
fn press_side_button(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    id: &'static str,
    back: bool,
) {
    let button = MouseButton::Navigate(if back {
        NavigationDirection::Back
    } else {
        NavigationDirection::Forward
    });
    act(cx, window, |window, cx| {
        let position = window.find(id).bounds().center();
        let modifiers = Modifiers::default();
        let events = [
            MouseMoveEvent {
                position,
                pressed_button: None,
                modifiers,
            }
            .to_platform_input(),
            MouseDownEvent {
                button,
                position,
                modifiers,
                click_count: 1,
                first_mouse: false,
            }
            .to_platform_input(),
            MouseUpEvent {
                button,
                position,
                modifiers,
                click_count: 1,
            }
            .to_platform_input(),
        ];
        for event in events {
            window.dispatch_event(event, cx);
        }
    });
}

/// Back (Cmd+[, Ctrl+[ elsewhere, or a mouse's back button) steps through
/// the workers panel's views in the order they showed, and Forward
/// (Cmd+], or the forward button) returns. Showing another view drops what
/// Forward had. The keys work wherever the keyboard is, except in a text
/// field, which keeps them for its indent, and only while the panel shows.
#[gpui_kit::test]
fn back_and_forward_step_through_the_workers_seen(cx: &mut TestAppContext) {
    let (window, workspace, panel) = workers_seen(cx, 1300.);
    assert!(cx.read(|cx| workspace.read(cx).width_class().docks_panel()));
    let press = |cx: &mut TestAppContext, key: &str| {
        act(cx, window, |window, cx| window.press(key, cx));
        shown_worker(&panel, cx)
    };
    let back: Vec<_> = (0..4).map(|_| press(cx, "secondary-[")).collect();
    let (r1, r2) = (Some("r1".to_string()), Some("r2".to_string()));
    assert_eq!(back, [r2.clone(), r1.clone(), None, None]);
    assert_eq!(press(cx, "secondary-]"), r1);
    assert_eq!(press(cx, "secondary-]"), r2);
    // The mouse's buttons, over the panel and over the main transcript.
    press_side_button(cx, window, "workers-panel", true);
    assert_eq!(shown_worker(&panel, cx), r1);
    press_side_button(cx, window, "main", false);
    assert_eq!(shown_worker(&panel, cx), r2);
    press_side_button(cx, window, "main", true);
    assert_eq!(shown_worker(&panel, cx), r1, "one step a press");

    // Another worker after Back: Forward has nothing more.
    act(cx, window, |window, cx| {
        panel.update(cx, |panel, cx| panel.show_worker("r3".into(), window, cx))
    });
    assert_eq!(press(cx, "secondary-]").as_deref(), Some("r3"));

    // From the main transcript too.
    act(cx, window, |window, cx| {
        window.dispatch_action(Box::new(crate::transcript::FocusTranscript), cx)
    });
    assert_eq!(press(cx, "secondary-["), r1);

    // In the composer, Vim's keymap takes Ctrl+[ for Esc (the key of Back
    // on Linux and Windows).
    let view = cx.read(|cx| workspace.read(cx).session_view().clone());
    let keymap = |cx: &mut TestAppContext, keymap| {
        cx.update(|cx| prefs::update(cx, |prefs| prefs.input.keymap = keymap))
    };
    keymap(cx, prefs::Keymap::Vim);
    act(cx, window, |window, cx| {
        view.update(cx, |view, cx| view.focus_composer(window, cx));
        window.press("i", cx)
    });
    assert_eq!(press(cx, "ctrl-["), r1);

    // The usual keymap gives the composer no indent, so the keys go on to
    // Back, and its text stays as it was.
    keymap(cx, prefs::Keymap::Standard);
    act(cx, window, |window, cx| {
        view.update(cx, |view, cx| view.focus_composer(window, cx));
        window.input("  Use tabs", cx)
    });
    assert_eq!(press(cx, "secondary-["), None);
    assert_eq!(composer_text(&view, cx), "  Use tabs");
    assert!(composer_focused(&view, window, cx));

    // With the panel closed, they leave it as it was.
    act(cx, window, |window, cx| {
        window.dispatch_action(Box::new(menus::ToggleWorkersPanel), cx)
    });
    act(cx, window, |window, cx| {
        window.dispatch_action(Box::new(crate::transcript::FocusTranscript), cx)
    });
    assert_eq!(press(cx, "secondary-]"), None);
}

/// In a window too narrow to dock it, the panel is a sheet over the
/// window's panes, and Back and Forward work in it as they do docked.
#[gpui_kit::test]
fn back_and_forward_work_in_the_workers_sheet(cx: &mut TestAppContext) {
    let (window, workspace, panel) = workers_seen(cx, 600.);
    assert!(!cx.read(|cx| workspace.read(cx).width_class().docks_panel()));
    act(cx, window, |window, cx| window.press("secondary-[", cx));
    assert_eq!(shown_worker(&panel, cx).as_deref(), Some("r2"));
    press_side_button(cx, window, "workers-panel", true);
    assert_eq!(shown_worker(&panel, cx).as_deref(), Some("r1"));
    act(cx, window, |window, cx| window.press("secondary-]", cx));
    assert_eq!(shown_worker(&panel, cx).as_deref(), Some("r2"));
    act(cx, window, |window, cx| {
        assert!(window.has_active_sheet(cx), "the sheet stays open")
    });
}

/// A line that reads as a command goes as typed, to the main agent and
/// from a worker's view, so Arko runs it, or refuses it when it isn't one.
/// Refused, it comes back to the composer and a notification says why. A
/// space before the slash sends it as a message.
#[gpui_kit::test]
fn a_mistyped_command_comes_back_to_the_composer(cx: &mut TestAppContext) {
    let (window, workspace, session) = session_in_workspace(cx, 1300.);
    let view = cx.read(|cx| workspace.read(cx).session_view().clone());
    let composer =
        |cx: &mut TestAppContext| cx.read(|cx| view.read(cx).composer().read(cx).text(cx));
    let clear = |cx: &mut TestAppContext| {
        act(cx, window, |window, cx| {
            let composer = view.read(cx).composer().clone();
            composer.update(cx, |composer, cx| composer.set_text("", window, cx));
        })
    };
    for (target, sent) in [
        (None, [" /quiet", "/cost"]),
        (Some("r1"), ["/message r1 /quiet", "/cost"]),
    ] {
        act(cx, window, |window, cx| {
            view.update(cx, |view, cx| {
                view.set_target(target.map(Into::into), window, cx)
            })
        });
        let shown = notifications(cx, window);
        send_text(cx, window, "/quiet");
        assert_eq!(composer(cx), "", "{target:?}");
        assert_eq!(queued_messages(&session, cx), ["/quiet"], "{target:?}");
        session.update(cx, |session, _| {
            session.answer_sends(|_| {
                arko::Verdict::refused(
                    arko::RefusalKind::UnknownCommand,
                    "/quiet isn't a command. Start with a space to send it as a message.",
                )
            })
        });
        act(cx, window, |_, _| {});
        assert_eq!(composer(cx), "/quiet", "{target:?}");
        assert_eq!(
            cx.read(|cx| view.read(cx).target().cloned()).as_deref(),
            target
        );
        assert_eq!(notifications(cx, window), shown + 1, "{target:?}");
        clear(cx);
        send_text(cx, window, " /quiet");
        assert_eq!(composer(cx), "", "{target:?}");
        send_text(cx, window, "/cost");
        assert_eq!(queued_messages(&session, cx), sent, "{target:?}");
        accept_sends(&session, window, cx);
    }
}

/// A session in a workspace whose worker r1 finished two hours ago with a
/// large conversation, its prompt cache long expired.
fn session_with_uncached_worker(
    cx: &mut TestAppContext,
) -> (
    AnyWindowHandle,
    Entity<crate::session_view::SessionView>,
    Entity<crate::live::LiveSession>,
) {
    let (window, workspace, session) = session_in_workspace(cx, 1300.);
    let view = cx.read(|cx| workspace.read(cx).session_view().clone());
    session.update(cx, |session, cx| {
        let r1 = crate::workers::ended_with_cache("r1", 2 * 3_600_000, 340_000);
        session.set_workers(vec![r1], &[], cx)
    });
    (window, view, session)
}

fn composer_text(view: &Entity<crate::session_view::SessionView>, cx: &TestAppContext) -> String {
    cx.read(|cx| view.read(cx).composer().read(cx).text(cx))
}

/// Clicks the dialog's `button`, and lets it close and give the keyboard
/// back.
fn answer_dialog(cx: &mut TestAppContext, window: AnyWindowHandle, button: &'static str) {
    act(cx, window, |window, cx| {
        window.within("dialog").click(button, cx)
    });
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(1));
    cx.run_until_parked();
}

fn shows_dialog(cx: &mut TestAppContext, window: AnyWindowHandle) -> bool {
    cx.update_window(window, |_, window, cx| window.has_active_dialog(cx))
        .unwrap()
}

/// Arko refuses what the session was sent, which continues r1 without its
/// cache, until the user agrees. Gives back what was sent, each with
/// whether the user agreed.
fn refuse_uncached(
    session: &Entity<crate::live::LiveSession>,
    window: AnyWindowHandle,
    cx: &mut TestAppContext,
) -> Vec<(String, bool)> {
    let sent = session.update(cx, |session, _| {
        session.answer_sends(|_| {
            let mut verdict = arko::Verdict::refused(
                arko::RefusalKind::Uncached {
                    worker: "r1".into(),
                },
                "r1's cache expired 2 hours ago. Continuing re-reads about 340k tokens without it (≈ $1.36 at API prices).",
            );
            if let arko::Verdict::Refused(refusal) = &mut verdict {
                refusal.confirm = Some(arko::Confirm::ContinueUncached);
            }
            verdict
        })
    });
    act(cx, window, |_, _| {});
    continues(sent)
}

/// What the session was sent, which Arko accepts. Gives back what was
/// sent, each with whether the user agreed to continue a worker uncached.
fn accept_sends(
    session: &Entity<crate::live::LiveSession>,
    window: AnyWindowHandle,
    cx: &mut TestAppContext,
) -> Vec<(String, bool)> {
    let sent = session.update(cx, |session, _| {
        session.answer_sends(|_| arko::Verdict::accepted(arko::remote::Delivery::Command, None))
    });
    act(cx, window, |_, _| {});
    continues(sent)
}

fn continues(sent: Vec<arko::Input>) -> Vec<(String, bool)> {
    sent.into_iter()
        .filter_map(|input| match input {
            arko::Input::Message(message) => Some((message.text, message.continue_uncached)),
            _ => None,
        })
        .collect()
}

/// A message that continues a finished worker goes at once. When Arko
/// refuses it, because the worker's prompt cache expired, it comes back to
/// the composer and a dialog asks with Arko's words. Cancel keeps it there.
/// Continue sends it marked as agreed, so Arko continues the worker, and
/// the composer empties as after any message. That holds for a `/message`
/// typed to Arko and for a message written to the worker.
#[gpui_kit::test]
fn continuing_a_worker_arko_refuses_asks_first(cx: &mut TestAppContext) {
    let (window, view, session) = session_with_uncached_worker(cx);
    for (target, typed, line) in [
        (None, "/message R1 Go on.", "/message R1 Go on."),
        (Some("r1"), "Go on.", "/message r1 Go on."),
    ] {
        let went = |agreed| vec![(line.to_string(), agreed)];
        act(cx, window, |window, cx| {
            view.update(cx, |view, cx| {
                view.set_target(target.map(Into::into), window, cx)
            })
        });
        send_text(cx, window, typed);
        assert_eq!(composer_text(&view, cx), "", "{target:?}");
        assert_eq!(refuse_uncached(&session, window, cx), went(false));
        assert!(shows_dialog(cx, window), "{target:?}");
        assert_eq!(composer_text(&view, cx), typed);
        assert_eq!(
            cx.read(|cx| view.read(cx).target().cloned()).as_deref(),
            target
        );

        answer_dialog(cx, window, "cancel");
        assert!(!shows_dialog(cx, window), "{target:?}");
        assert_eq!(composer_text(&view, cx), typed);
        assert!(accept_sends(&session, window, cx).is_empty());

        act(cx, window, |window, cx| window.press("enter", cx));
        assert_eq!(refuse_uncached(&session, window, cx), went(false));
        assert!(shows_dialog(cx, window), "{target:?}");
        answer_dialog(cx, window, "ok");
        assert!(!shows_dialog(cx, window), "{target:?}");
        assert_eq!(composer_text(&view, cx), "", "{target:?}");
        assert_eq!(accept_sends(&session, window, cx), went(true));
    }
    // Not asked over what was typed since, which the words come after.
    send_text(cx, window, "Go on.");
    act(cx, window, |window, cx| window.input("Wait.", cx));
    refuse_uncached(&session, window, cx);
    assert!(!shows_dialog(cx, window));
    assert_eq!(composer_text(&view, cx), "Wait.\n\nGo on.");
}

/// The question is about the message the composer held when it was asked.
/// A different message in the composer by the time of Continue goes
/// nowhere, and sending it is asked about in turn.
#[gpui_kit::test]
fn an_edit_drops_the_question_about_continuing_a_worker(cx: &mut TestAppContext) {
    let (window, view, session) = session_with_uncached_worker(cx);
    send_text(cx, window, "/message r1 Go on.");
    refuse_uncached(&session, window, cx);
    assert!(shows_dialog(cx, window));
    act(cx, window, |window, cx| {
        let composer = view.read(cx).composer().clone();
        composer.update(cx, |composer, cx| {
            composer.set_text("/message r1 Start over.", window, cx)
        });
    });
    answer_dialog(cx, window, "ok");
    assert!(!shows_dialog(cx, window));
    assert!(accept_sends(&session, window, cx).is_empty());
    assert_eq!(composer_text(&view, cx), "/message r1 Start over.");

    act(cx, window, |window, cx| window.press("enter", cx));
    refuse_uncached(&session, window, cx);
    answer_dialog(cx, window, "ok");
    assert_eq!(
        accept_sends(&session, window, cx),
        [("/message r1 Start over.".to_string(), true)]
    );
}

/// The question is about the session it was asked in. Once the window shows
/// another session, Continue sends nothing to either.
#[gpui_kit::test]
fn switching_sessions_drops_the_question_about_continuing_a_worker(cx: &mut TestAppContext) {
    let (window, view, session) = session_with_uncached_worker(cx);
    send_text(cx, window, "/message r1 Go on.");
    refuse_uncached(&session, window, cx);
    assert!(shows_dialog(cx, window));
    let other = cx.new(|cx| crate::live::LiveSession::for_tests("s2", cx));
    act(cx, window, |window, cx| {
        view.update(cx, |view, cx| {
            view.set_session(Some(other.clone()), window, cx)
        })
    });
    answer_dialog(cx, window, "ok");
    assert!(accept_sends(&session, window, cx).is_empty());
    assert!(accept_sends(&other, window, cx).is_empty());
}

/// The question is about the worker it was asked for. Once the composer
/// writes to Arko instead, Continue sends nothing.
#[gpui_kit::test]
fn a_target_change_drops_the_question_about_continuing_a_worker(cx: &mut TestAppContext) {
    let (window, view, session) = session_with_uncached_worker(cx);
    act(cx, window, |window, cx| {
        view.update(cx, |view, cx| {
            view.set_target(Some("r1".into()), window, cx)
        })
    });
    send_text(cx, window, "Go on.");
    refuse_uncached(&session, window, cx);
    assert!(shows_dialog(cx, window));
    act(cx, window, |window, cx| {
        view.update(cx, |view, cx| view.set_target(None, window, cx))
    });
    answer_dialog(cx, window, "ok");
    assert!(accept_sends(&session, window, cx).is_empty());
    assert_eq!(composer_text(&view, cx), "Go on.");
}

fn composer_focused(
    view: &Entity<crate::session_view::SessionView>,
    window: AnyWindowHandle,
    cx: &mut TestAppContext,
) -> bool {
    use gpui_kit::Focusable as _;
    let textarea = cx.read(|cx| view.read(cx).composer().read(cx).textarea().clone());
    cx.update_window(window, |_, window, cx| {
        textarea.read(cx).focus_handle(cx).is_focused(window)
    })
    .unwrap()
}

/// The question works from the keyboard. Esc cancels and keeps the
/// message, Enter continues, and the keyboard goes back to the composer
/// either way.
#[gpui_kit::test]
fn the_question_about_continuing_a_worker_works_from_the_keyboard(cx: &mut TestAppContext) {
    let (window, view, session) = session_with_uncached_worker(cx);
    let close = |cx: &mut TestAppContext, key: &str| {
        let key = key.to_string();
        act(cx, window, |window, cx| window.press(&key, cx));
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
    };
    send_text(cx, window, "/message r1 Go on.");
    refuse_uncached(&session, window, cx);
    assert!(shows_dialog(cx, window));
    close(cx, "escape");
    assert!(!shows_dialog(cx, window));
    assert_eq!(composer_text(&view, cx), "/message r1 Go on.");
    assert!(composer_focused(&view, window, cx), "after Esc");

    act(cx, window, |window, cx| window.press("enter", cx));
    refuse_uncached(&session, window, cx);
    assert!(shows_dialog(cx, window));
    close(cx, "enter");
    assert!(!shows_dialog(cx, window));
    assert_eq!(
        accept_sends(&session, window, cx),
        [("/message r1 Go on.".to_string(), true)]
    );
    assert_eq!(composer_text(&view, cx), "");
    assert!(composer_focused(&view, window, cx), "after Enter");
}

/// Two windows show one session and send the same words. Arko refuses the
/// second window's, so the words come back once, to the session and to both
/// its windows, and only the second window says why.
#[gpui_kit::test]
fn a_refused_send_comes_back_once_to_each_window_of_its_session(cx: &mut TestAppContext) {
    let (one, workspace, session) = session_in_workspace(cx, 1300.);
    let (two, other) = open(cx, 1300.);
    act(cx, two, |window, cx| {
        other.update(cx, |other, cx| {
            other.show_session(session.clone(), window, cx)
        })
    });
    let views = [&workspace, &other]
        .map(|workspace| cx.read(|cx| workspace.read(cx).session_view().clone()));
    send_text(cx, one, "Go on.");
    send_text(cx, two, "Go on.");
    let mut nth = 0;
    session.update(cx, |session, _| {
        session.answer_sends(|_| {
            nth += 1;
            match nth {
                1 => arko::Verdict::accepted(arko::remote::Delivery::Turn, None),
                _ => arko::Verdict::refused(arko::RefusalKind::Undelivered, "It didn't go."),
            }
        })
    });
    cx.run_until_parked();
    assert_eq!(composer_text(&views[0], cx), "Go on.");
    assert_eq!(composer_text(&views[1], cx), "Go on.");
    assert_eq!(kept_draft(cx, "s1").as_deref(), Some("Go on."));
    assert_eq!(notifications(cx, one), 0);
    assert_eq!(notifications(cx, two), 1);
}

/// A send the engine closed on as the session opened again (it switched
/// between Chat and Agent) never went. It comes back to the composer, and
/// nothing more is said.
#[gpui_kit::test]
fn a_send_closed_on_as_the_session_opened_again_comes_back(cx: &mut TestAppContext) {
    let (window, workspace, session) = session_in_workspace(cx, 1300.);
    let view = cx.read(|cx| workspace.read(cx).session_view().clone());
    send_text(cx, window, "Go on.");
    let replies = session.update(cx, |session, _| session.read_sends());
    session.update(cx, |session, _| session.reopen_for_tests());
    for (_, reply) in replies {
        let _ = reply.send(arko::Verdict::closed());
    }
    act(cx, window, |_, _| {});
    assert_eq!(composer_text(&view, cx), "Go on.");
    assert_eq!(notifications(cx, window), 0);
}

/// A send Arko refuses after the window moved to another session goes back
/// to its session's kept draft, and the window names the session it was for.
#[gpui_kit::test]
fn a_send_refused_after_the_window_moved_on_goes_back_to_its_draft(cx: &mut TestAppContext) {
    let (window, workspace, session) = session_in_workspace(cx, 1300.);
    let view = cx.read(|cx| workspace.read(cx).session_view().clone());
    send_text(cx, window, "Go on.");
    let other = cx.new(|cx| crate::live::LiveSession::for_tests("s2", cx));
    act(cx, window, |window, cx| {
        workspace.update(cx, |workspace, cx| {
            workspace.show_session(other.clone(), window, cx)
        })
    });
    session.update(cx, |session, _| {
        session.answer_sends(|_| {
            arko::Verdict::refused(arko::RefusalKind::Undelivered, "It didn't go.")
        })
    });
    act(cx, window, |_, _| {});
    assert_eq!(
        cx.read(|cx| crate::drafts::get("s1", cx))
            .map(|draft| draft.text)
            .as_deref(),
        Some("Go on.")
    );
    assert_eq!(composer_text(&view, cx), "", "the other session's own");
    assert_eq!(notifications(cx, window), 1);
}

/// A send whose verdict never came, after the window moved to another
/// session, may not have gone. It goes back to its session's kept draft.
#[gpui_kit::test]
fn a_send_without_a_verdict_after_the_window_moved_on_goes_back(cx: &mut TestAppContext) {
    let (window, workspace, session) = session_in_workspace(cx, 1300.);
    send_text(cx, window, "Go on.");
    let other = cx.new(|cx| crate::live::LiveSession::for_tests("s2", cx));
    act(cx, window, |window, cx| {
        workspace.update(cx, |workspace, cx| {
            workspace.show_session(other.clone(), window, cx)
        })
    });
    drop(session.update(cx, |session, _| session.read_sends()));
    act(cx, window, |_, _| {});
    assert_eq!(
        cx.read(|cx| crate::drafts::get("s1", cx))
            .map(|draft| draft.text)
            .as_deref(),
        Some("Go on.")
    );
    assert_eq!(notifications(cx, window), 1);
}

/// A refused send whose composer took more words meanwhile comes back
/// after them, rather than not at all.
#[gpui_kit::test]
fn a_refused_send_joins_what_was_typed_since(cx: &mut TestAppContext) {
    let (window, workspace, session) = session_in_workspace(cx, 1300.);
    let view = cx.read(|cx| workspace.read(cx).session_view().clone());
    send_text(cx, window, "Go on.");
    act(cx, window, |window, cx| window.input("And more.", cx));
    session.update(cx, |session, _| {
        session.answer_sends(|_| {
            arko::Verdict::refused(arko::RefusalKind::Undelivered, "It didn't go.")
        })
    });
    act(cx, window, |_, _| {});
    assert_eq!(composer_text(&view, cx), "And more.\n\nGo on.");
    assert_eq!(notifications(cx, window), 1, "why it didn't go");
}

/// Words that come back while a message of their session is being edited
/// join the draft the edit put aside, so ending the edit brings them back.
#[gpui_kit::test]
fn words_back_during_an_edit_come_back_after_it(cx: &mut TestAppContext) {
    let (window, workspace, session) = session_in_workspace(cx, 1300.);
    let view = cx.read(|cx| workspace.read(cx).session_view().clone());
    send_text(cx, window, "Go on.");
    act(cx, window, |window, cx| {
        view.update(cx, |view, cx| {
            view.edit_for_tests("An earlier message.", window, cx)
        })
    });
    let replies = session.update(cx, |session, _| session.read_sends());
    session.update(cx, |session, _| session.reopen_for_tests());
    for (_, reply) in replies {
        let _ = reply.send(arko::Verdict::closed());
    }
    act(cx, window, |_, _| {});
    assert_eq!(
        composer_text(&view, cx),
        "An earlier message.",
        "still editing"
    );
    act(cx, window, |window, cx| {
        view.update(cx, |view, cx| view.end_edit(window, cx))
    });
    assert_eq!(composer_text(&view, cx), "Go on.");
}

/// A send refused after its window moved on comes back in another window
/// that shows its session, whose own draft would otherwise be kept over it.
#[gpui_kit::test]
fn a_send_refused_after_its_window_moved_on_comes_back_where_its_session_shows(
    cx: &mut TestAppContext,
) {
    let (one, workspace, session) = session_in_workspace(cx, 1300.);
    let (two, other) = open(cx, 1300.);
    act(cx, two, |window, cx| {
        other.update(cx, |other, cx| {
            other.show_session(session.clone(), window, cx)
        })
    });
    send_text(cx, one, "Go on.");
    let elsewhere = cx.new(|cx| crate::live::LiveSession::for_tests("s2", cx));
    act(cx, one, |window, cx| {
        workspace.update(cx, |workspace, cx| {
            workspace.show_session(elsewhere.clone(), window, cx)
        })
    });
    session.update(cx, |session, _| {
        session.answer_sends(|_| {
            arko::Verdict::refused(arko::RefusalKind::Undelivered, "It didn't go.")
        })
    });
    act(cx, two, |_, _| {});
    let view = cx.read(|cx| other.read(cx).session_view().clone());
    assert_eq!(composer_text(&view, cx), "Go on.");
}

/// A send refused after the window that sent it closed gives its words back
/// to the session's kept draft, though no window of it is left to take them.
#[gpui_kit::test]
fn a_send_refused_after_its_window_closed_goes_back_to_its_draft(cx: &mut TestAppContext) {
    let (one, workspace, session) = session_in_workspace(cx, 1300.);
    let (_two, _other) = open(cx, 1300.);
    send_text(cx, one, "Go on.");
    cx.update_window(one, |_, window, _| window.remove_window())
        .unwrap();
    drop(workspace);
    cx.run_until_parked();
    session.update(cx, |session, _| {
        session.answer_sends(|_| {
            arko::Verdict::refused(arko::RefusalKind::Undelivered, "It didn't go.")
        })
    });
    cx.run_until_parked();
    assert_eq!(
        cx.read(|cx| crate::drafts::get("s1", cx))
            .map(|draft| draft.text)
            .as_deref(),
        Some("Go on.")
    );
}

/// Words given back to a session outlive the other windows that show it. A
/// window that hasn't seen them, with nothing new of its own, keeps no
/// older draft over them.
#[gpui_kit::test]
fn words_given_back_outlive_the_other_windows_showing_their_session(cx: &mut TestAppContext) {
    let (one, origin, session) = session_in_workspace(cx, 1300.);
    let (two, second) = open(cx, 1300.);
    let (three, third) = open(cx, 1300.);
    for (window, workspace) in [(two, &second), (three, &third)] {
        act(cx, window, |window, cx| {
            workspace.update(cx, |workspace, cx| {
                workspace.show_session(session.clone(), window, cx)
            })
        });
    }
    send_text(cx, one, "Go on.");
    let elsewhere = cx.new(|cx| crate::live::LiveSession::for_tests("s2", cx));
    act(cx, one, |window, cx| {
        origin.update(cx, |workspace, cx| {
            workspace.show_session(elsewhere.clone(), window, cx)
        })
    });
    session.update(cx, |session, _| {
        session.answer_sends(|_| {
            arko::Verdict::refused(arko::RefusalKind::Undelivered, "It didn't go.")
        })
    });
    cx.run_until_parked();
    // Each of the two leaves the session, the one that has the words first.
    let view = cx.read(|cx| second.read(cx).session_view().clone());
    let windows = if composer_text(&view, cx) == "Go on." {
        [(two, &second), (three, &third)]
    } else {
        [(three, &third), (two, &second)]
    };
    for (window, workspace) in windows {
        act(cx, window, |window, cx| {
            workspace.update(cx, |workspace, cx| {
                workspace.show_session(elsewhere.clone(), window, cx)
            })
        });
    }
    assert_eq!(
        cx.read(|cx| crate::drafts::get("s1", cx))
            .map(|draft| draft.text)
            .as_deref(),
        Some("Go on.")
    );
}

/// The text of the session `key`'s kept draft.
fn kept_draft(cx: &mut TestAppContext, key: &str) -> Option<String> {
    cx.read(|cx| crate::drafts::get(key, cx))
        .map(|draft| draft.text)
}

/// Long enough for typing to rest and the draft to be kept.
fn rest(cx: &mut TestAppContext) {
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(1));
    cx.run_until_parked();
}

fn refuse_sends(session: &Entity<crate::live::LiveSession>, cx: &mut TestAppContext) {
    session.update(cx, |session, _| {
        session.answer_sends(|_| {
            arko::Verdict::refused(arko::RefusalKind::Undelivered, "It didn't go.")
        })
    });
    cx.run_until_parked();
}

fn show_in(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    workspace: &Entity<Workspace>,
    session: &Entity<crate::live::LiveSession>,
) {
    act(cx, window, |window, cx| {
        workspace.update(cx, |workspace, cx| {
            workspace.show_session(session.clone(), window, cx)
        })
    });
}

/// A send from a window that never had the other window's draft leaves it
/// kept, when the window moves on and when the other one does.
#[gpui_kit::test]
fn a_send_from_another_window_keeps_the_draft_it_never_had(cx: &mut TestAppContext) {
    let (one, first, session) = session_in_workspace(cx, 1300.);
    let (two, second) = open(cx, 1300.);
    show_in(cx, two, &second, &session);
    act(cx, two, |window, cx| window.input("Count the pears", cx));
    rest(cx);
    send_text(cx, one, "Go on.");
    let elsewhere = cx.new(|cx| crate::live::LiveSession::for_tests("s2", cx));
    show_in(cx, one, &first, &elsewhere);
    show_in(cx, two, &second, &elsewhere);
    assert_eq!(kept_draft(cx, "s1").as_deref(), Some("Count the pears"));
}

/// A refusal that comes back to the window that sent it goes to its other
/// window too, after what that one holds, and both are kept as the windows
/// move on.
#[gpui_kit::test]
fn a_refusal_where_it_was_sent_keeps_the_other_windows_words(cx: &mut TestAppContext) {
    let (one, first, session) = session_in_workspace(cx, 1300.);
    let (two, second) = open(cx, 1300.);
    show_in(cx, two, &second, &session);
    let views =
        [&first, &second].map(|workspace| cx.read(|cx| workspace.read(cx).session_view().clone()));
    send_text(cx, one, "Go on.");
    act(cx, two, |window, cx| window.input("Count the pears", cx));
    rest(cx);
    refuse_sends(&session, cx);
    assert_eq!(composer_text(&views[0], cx), "Go on.");
    assert_eq!(composer_text(&views[1], cx), "Count the pears\n\nGo on.");
    let elsewhere = cx.new(|cx| crate::live::LiveSession::for_tests("s2", cx));
    show_in(cx, one, &first, &elsewhere);
    show_in(cx, two, &second, &elsewhere);
    assert_eq!(
        kept_draft(cx, "s1").as_deref(),
        Some("Count the pears\n\nGo on.")
    );
}

/// The window that sent holds only the words that came back, and the other
/// window holds them after its own. Whichever moves on last, both are kept.
#[gpui_kit::test]
fn the_window_that_sent_moving_on_last_keeps_the_other_windows_words(cx: &mut TestAppContext) {
    let (one, first, session) = session_in_workspace(cx, 1300.);
    let (two, second) = open(cx, 1300.);
    show_in(cx, two, &second, &session);
    send_text(cx, one, "Go on.");
    act(cx, two, |window, cx| window.input("Count the pears", cx));
    rest(cx);
    refuse_sends(&session, cx);
    let elsewhere = cx.new(|cx| crate::live::LiveSession::for_tests("s2", cx));
    show_in(cx, two, &second, &elsewhere);
    show_in(cx, one, &first, &elsewhere);
    assert_eq!(
        kept_draft(cx, "s1").as_deref(),
        Some("Count the pears\n\nGo on.")
    );
}

/// Three windows show one session, two of them with words of their own. The
/// third sends, moves on, and is refused. Each of the other two keeps its own
/// words, with the ones that came back after them, once.
#[gpui_kit::test]
fn words_given_back_join_each_windows_own_words_once(cx: &mut TestAppContext) {
    let (one, first, session) = session_in_workspace(cx, 1300.);
    let (two, second) = open(cx, 1300.);
    let (three, third) = open(cx, 1300.);
    show_in(cx, two, &second, &session);
    show_in(cx, three, &third, &session);
    let views =
        [&second, &third].map(|workspace| cx.read(|cx| workspace.read(cx).session_view().clone()));
    act(cx, two, |window, cx| window.input("apples", cx));
    rest(cx);
    act(cx, three, |window, cx| window.input("pears", cx));
    rest(cx);
    act(cx, two, |window, cx| window.input(" and plums", cx));
    send_text(cx, one, "Go on.");
    let elsewhere = cx.new(|cx| crate::live::LiveSession::for_tests("s2", cx));
    show_in(cx, one, &first, &elsewhere);
    refuse_sends(&session, cx);
    assert_eq!(composer_text(&views[0], cx), "apples and plums\n\nGo on.");
    assert_eq!(composer_text(&views[1], cx), "pears\n\nGo on.");
    show_in(cx, two, &second, &elsewhere);
    show_in(cx, three, &third, &elsewhere);
    assert!(kept_draft(cx, "s1").is_some_and(|kept| kept.ends_with("\n\nGo on.")));
}

/// Typing in one window leaves another window's unsent words out of its
/// composer, so Enter sends only what it shows. The other window's words are
/// still kept when it moves on.
#[gpui_kit::test]
fn typing_in_one_window_leaves_the_other_windows_words_out(cx: &mut TestAppContext) {
    let (one, first, session) = session_in_workspace(cx, 1300.);
    let (two, second) = open(cx, 1300.);
    show_in(cx, two, &second, &session);
    let views =
        [&first, &second].map(|workspace| cx.read(|cx| workspace.read(cx).session_view().clone()));
    act(cx, two, |window, cx| window.input("Count the pears", cx));
    rest(cx);
    act(cx, one, |window, cx| window.input("Hello", cx));
    rest(cx);
    assert_eq!(composer_text(&views[0], cx), "Hello");
    act(cx, one, |window, cx| window.press("enter", cx));
    assert_eq!(queued_messages(&session, cx), ["Hello"]);
    assert_eq!(composer_text(&views[1], cx), "Count the pears");
    let elsewhere = cx.new(|cx| crate::live::LiveSession::for_tests("s2", cx));
    show_in(cx, two, &second, &elsewhere);
    assert_eq!(kept_draft(cx, "s1").as_deref(), Some("Count the pears"));
}

/// A composer the user empties stays empty, and the newer words another
/// window kept meanwhile stay kept.
#[gpui_kit::test]
fn an_emptied_composer_stays_empty_beside_another_windows_words(cx: &mut TestAppContext) {
    let (one, first, session) = session_in_workspace(cx, 1300.);
    let (two, second) = open(cx, 1300.);
    show_in(cx, two, &second, &session);
    let view = cx.read(|cx| first.read(cx).session_view().clone());
    act(cx, one, |window, cx| window.input("hello", cx));
    rest(cx);
    act(cx, two, |window, cx| window.input("world", cx));
    rest(cx);
    act(cx, one, |window, cx| window.press("secondary-a", cx));
    act(cx, one, |window, cx| window.press("backspace", cx));
    rest(cx);
    assert_eq!(composer_text(&view, cx), "");
    assert_eq!(kept_draft(cx, "s1").as_deref(), Some("world"));
}

/// A window that still shows words another window has sent doesn't keep
/// them again when it moves on.
#[gpui_kit::test]
fn a_window_showing_words_sent_elsewhere_doesnt_keep_them(cx: &mut TestAppContext) {
    let (one, _, session) = session_in_workspace(cx, 1300.);
    let (two, second) = open(cx, 1300.);
    act(cx, one, |window, cx| window.input("Go on.", cx));
    rest(cx);
    show_in(cx, two, &second, &session);
    act(cx, one, |window, cx| window.press("enter", cx));
    let elsewhere = cx.new(|cx| crate::live::LiveSession::for_tests("s2", cx));
    show_in(cx, two, &second, &elsewhere);
    assert_eq!(kept_draft(cx, "s1"), None);
}

/// Words that come back to a window that already holds them aren't added
/// again.
#[gpui_kit::test]
fn words_given_back_come_once_to_a_window_that_holds_them(cx: &mut TestAppContext) {
    let (one, first, session) = session_in_workspace(cx, 1300.);
    let (two, second) = open(cx, 1300.);
    act(cx, one, |window, cx| window.input("Go on.", cx));
    rest(cx);
    show_in(cx, two, &second, &session);
    act(cx, one, |window, cx| window.press("enter", cx));
    let elsewhere = cx.new(|cx| crate::live::LiveSession::for_tests("s2", cx));
    show_in(cx, one, &first, &elsewhere);
    refuse_sends(&session, cx);
    let view = cx.read(|cx| second.read(cx).session_view().clone());
    assert_eq!(composer_text(&view, cx), "Go on.");
    assert_eq!(kept_draft(cx, "s1").as_deref(), Some("Go on."));
}

fn accept_all(session: &Entity<crate::live::LiveSession>, cx: &mut TestAppContext) {
    session.update(cx, |session, _| {
        session.answer_sends(|_| arko::Verdict::accepted(arko::remote::Delivery::Turn, None))
    });
    cx.run_until_parked();
}

/// Words given back while the next message was being typed, sent with it,
/// don't come back as a draft.
#[gpui_kit::test]
fn words_sent_with_the_next_message_dont_stay_as_a_draft(cx: &mut TestAppContext) {
    let (one, first, session) = session_in_workspace(cx, 1300.);
    let view = cx.read(|cx| first.read(cx).session_view().clone());
    send_text(cx, one, "Go on.");
    act(cx, one, |window, cx| window.input("Next message", cx));
    refuse_sends(&session, cx);
    act(cx, one, |window, cx| window.press("enter", cx));
    accept_all(&session, cx);
    rest(cx);
    let elsewhere = cx.new(|cx| crate::live::LiveSession::for_tests("s2", cx));
    show_in(cx, one, &first, &elsewhere);
    show_in(cx, one, &first, &session);
    assert_eq!(composer_text(&view, cx), "");
}

/// Words given back to a box that already holds them, because the user typed
/// them again over a kept draft, are sent once and leave no draft behind.
#[gpui_kit::test]
fn words_given_back_to_a_box_that_holds_them_leave_no_draft_once_sent(cx: &mut TestAppContext) {
    let (one, first, session) = session_in_workspace(cx, 1300.);
    let view = cx.read(|cx| first.read(cx).session_view().clone());
    send_text(cx, one, "Go on.");
    act(cx, one, |window, cx| window.input("Old draft", cx));
    rest(cx);
    act(cx, one, |window, cx| {
        window.press("secondary-a", cx);
        window.input("Go on.", cx);
    });
    refuse_sends(&session, cx);
    assert_eq!(composer_text(&view, cx), "Go on.");
    act(cx, one, |window, cx| window.press("enter", cx));
    accept_all(&session, cx);
    let elsewhere = cx.new(|cx| crate::live::LiveSession::for_tests("s2", cx));
    show_in(cx, one, &first, &elsewhere);
    show_in(cx, one, &first, &session);
    assert_eq!(
        composer_text(&view, cx),
        "",
        "the replaced and the sent words stayed as a draft"
    );
}

/// The same, where some of what was typed had been kept before the words
/// came back.
#[gpui_kit::test]
fn words_resent_with_more_typed_dont_stay_as_a_draft(cx: &mut TestAppContext) {
    let (one, first, session) = session_in_workspace(cx, 1300.);
    let view = cx.read(|cx| first.read(cx).session_view().clone());
    send_text(cx, one, "Go on.");
    act(cx, one, |window, cx| window.input("abc", cx));
    rest(cx);
    act(cx, one, |window, cx| window.input("d", cx));
    refuse_sends(&session, cx);
    act(cx, one, |window, cx| window.press("enter", cx));
    accept_all(&session, cx);
    let elsewhere = cx.new(|cx| crate::live::LiveSession::for_tests("s2", cx));
    show_in(cx, one, &first, &elsewhere);
    show_in(cx, one, &first, &session);
    assert_eq!(composer_text(&view, cx), "");
}

/// Words deleted in one window don't come back from another window that
/// still shows them.
#[gpui_kit::test]
fn words_deleted_in_one_window_dont_come_back_from_another(cx: &mut TestAppContext) {
    let (one, _, session) = session_in_workspace(cx, 1300.);
    let (two, second) = open(cx, 1300.);
    act(cx, one, |window, cx| window.input("hello", cx));
    rest(cx);
    show_in(cx, two, &second, &session);
    act(cx, one, |window, cx| window.press("secondary-a", cx));
    act(cx, one, |window, cx| window.press("backspace", cx));
    rest(cx);
    let elsewhere = cx.new(|cx| crate::live::LiveSession::for_tests("s2", cx));
    show_in(cx, two, &second, &elsewhere);
    assert_eq!(kept_draft(cx, "s1"), None);
}

/// A window that changed nothing, moving on, leaves the words another window
/// changed since in place of its older ones.
#[gpui_kit::test]
fn a_window_with_nothing_new_leaves_another_windows_edit(cx: &mut TestAppContext) {
    let (one, _, session) = session_in_workspace(cx, 1300.);
    let (two, second) = open(cx, 1300.);
    act(cx, one, |window, cx| window.input("Go on.", cx));
    rest(cx);
    show_in(cx, two, &second, &session);
    act(cx, one, |window, cx| window.press("secondary-a", cx));
    act(cx, one, |window, cx| window.input("Stop.", cx));
    rest(cx);
    let elsewhere = cx.new(|cx| crate::live::LiveSession::for_tests("s2", cx));
    show_in(cx, two, &second, &elsewhere);
    assert_eq!(kept_draft(cx, "s1").as_deref(), Some("Stop."));
}

/// A login file chosen for a question another window answered meanwhile
/// answers nothing, and the engine's next question waits for its own answer.
#[gpui_kit::test]
fn a_login_chosen_for_an_answered_question_leaves_the_next_one_waiting(cx: &mut TestAppContext) {
    use crate::live::{Credentials, McpRequest, PromptAnswer, PromptKind};

    let (one, _, session) = session_in_workspace(cx, 1300.);
    let (two, second) = open(cx, 1300.);
    act(cx, two, |window, cx| {
        second.update(cx, |workspace, cx| {
            workspace.show_session(session.clone(), window, cx)
        })
    });
    let login = PromptKind::Credentials(Credentials {
        need: arko::Need::ChatGptLogin {
            model: "gpt-5.5".into(),
            problem: "No login".into(),
        },
        key: None,
    });
    let mut first = session.update(cx, |session, cx| session.ask(login, cx));
    act(cx, one, |window, cx| window.click("credentials-login", cx));
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|_| Some(vec!["/home/ada/.codex/auth.json".into()]));
    // The file is chosen, and before the first window uses it, the second
    // answers the question.
    cx.update_window(two, |_, window, cx| {
        window.render_frame(cx);
        window.click("credentials-again", cx);
    })
    .unwrap();
    assert_eq!(first.try_recv(), Ok(PromptAnswer::Again));
    let mcp = PromptKind::Mcp(McpRequest {
        file: "/home/ada/proj/.mcp.json".into(),
        servers: vec![("tools".into(), "tools serve".into())],
        skipped: Vec::new(),
    });
    let mut next = session.update(cx, |session, cx| session.ask(mcp, cx));
    cx.run_until_parked();
    assert!(next.try_recv().is_err(), "the earlier login answered it");
    act(cx, two, |window, cx| assert!(window.has_active_dialog(cx)));
}

/// A question the engine asks after the user closed the session as it
/// opened is answered for them, without a dialog, so it doesn't open.
#[gpui_kit::test]
fn a_question_after_a_close_is_answered_cancel(cx: &mut TestAppContext) {
    use crate::live::{Credentials, KeyEntry, PromptAnswer, PromptKind};

    let (window, _, session) = session_in_workspace(cx, 1300.);
    session.update(cx, |session, cx| {
        let agreed = session.running_work();
        session.close(agreed, cx)
    });
    let need = PromptKind::Credentials(Credentials {
        need: arko::Need::AnthropicKey {
            model: "claude-opus-5-5".into(),
        },
        key: Some(KeyEntry::Dialog),
    });
    let mut answer = session.update(cx, |session, cx| session.ask(need, cx));
    act(cx, window, |window, cx| {
        assert!(!window.has_active_dialog(cx))
    });
    assert_eq!(answer.try_recv(), Ok(PromptAnswer::Cancel));
}

/// A delete waiting on a session that doesn't close in time gives up and
/// says so, rather than wait forever or delete it later.
#[gpui_kit::test]
fn a_delete_waiting_on_a_close_that_never_ends_gives_up(cx: &mut TestAppContext) {
    let (window, _, session) = session_in_workspace(cx, 1300.);
    let ran = std::rc::Rc::new(std::cell::Cell::new(false));
    act(cx, window, |window, cx| {
        let ran = ran.clone();
        crate::quit::close_then(
            vec![session.clone()],
            "It wasn’t deleted.",
            window,
            cx,
            move |_, _| ran.set(true),
        );
    });
    cx.executor().advance_clock(crate::quit::QUIT_WAIT);
    cx.run_until_parked();
    assert!(!ran.get());
    assert_eq!(notifications(cx, window), 1);
}

/// A cache refresh's message answered before the session opened again, or
/// after, makes no turn of the next engine count as the refresh's.
#[gpui_kit::test]
fn a_refresh_answered_around_a_reopen_leaves_the_next_turns_as_news(cx: &mut TestAppContext) {
    start(cx);
    let session = cx.new(|cx| crate::live::LiveSession::for_tests("s1", cx));
    let turn = |cx: &mut TestAppContext| {
        for working in [true, false] {
            session.update(cx, |session, cx| {
                let reading = (**session.reading()).clone();
                let activity = arko::remote::Activity {
                    working,
                    ..Default::default()
                };
                session.set_status(reading, activity, cx)
            });
        }
        cx.read(|cx| session.read(cx).turn_was_refresh())
    };
    session.update(cx, |session, _| {
        session.answer_refresh_with(Ok(arko::Refreshed::Message))
    });
    // Answered, then the session opens again.
    session.update(cx, |session, cx| session.refresh_cache(cx).detach());
    cx.run_until_parked();
    session.update(cx, |session, _| session.reopen_for_tests());
    assert!(!turn(cx), "answered before");
    // Asked, then the session opens again before the answer comes.
    session.update(cx, |session, cx| {
        session.refresh_cache(cx).detach();
        session.reopen_for_tests();
    });
    cx.run_until_parked();
    assert!(!turn(cx), "answered after");
}

/// The question about continuing a worker is about the attempt to open the
/// session that refused the message. Once the session opened again,
/// Continue sends nothing, and the message stays in the composer.
#[gpui_kit::test]
fn opening_again_drops_the_question_about_continuing_a_worker(cx: &mut TestAppContext) {
    let (window, view, session) = session_with_uncached_worker(cx);
    send_text(cx, window, "/message r1 Go on.");
    refuse_uncached(&session, window, cx);
    assert!(shows_dialog(cx, window));
    session.update(cx, |session, _| session.reopen_for_tests());
    answer_dialog(cx, window, "ok");
    assert!(accept_sends(&session, window, cx).is_empty());
    assert_eq!(composer_text(&view, cx), "/message r1 Go on.");
}

/// Why Arko refused a command the status bar sent shows in the window
/// while it shows that session, and not over another.
#[gpui_kit::test]
fn a_refused_command_says_why_only_over_its_session(cx: &mut TestAppContext) {
    let (window, workspace, session) = session_in_workspace(cx, 1300.);
    let view = cx.read(|cx| workspace.read(cx).session_view().clone());
    let run = |cx: &mut TestAppContext| {
        act(cx, window, |window, cx| {
            crate::status_bar::run(&session, "/handover", window, cx)
        })
    };
    let refuse = |cx: &mut TestAppContext| {
        session.update(cx, |session, _| {
            session.answer_sends(|_| {
                arko::Verdict::refused(arko::RefusalKind::Undelivered, "It didn't go.")
            })
        });
        act(cx, window, |_, _| {});
    };
    run(cx);
    refuse(cx);
    assert_eq!(notifications(cx, window), 1);
    run(cx);
    let other = cx.new(|cx| crate::live::LiveSession::for_tests("s2", cx));
    act(cx, window, |window, cx| {
        view.update(cx, |view, cx| {
            view.set_session(Some(other.clone()), window, cx)
        })
    });
    refuse(cx);
    assert_eq!(notifications(cx, window), 1);
}

/// What was sent to a session whose attempt to open failed never went. It
/// goes back to the session's kept draft, in the order sent, after what
/// the composer held, though the window left the session as it failed.
#[gpui_kit::test]
fn what_a_session_that_failed_to_open_was_sent_goes_back_to_its_draft(cx: &mut TestAppContext) {
    let (window, workspace, session) = session_in_workspace(cx, 1300.);
    send_text(cx, window, "Fix the parser.");
    send_text(cx, window, "And the tests.");
    act(cx, window, |window, cx| window.input("Then the docs.", cx));
    session.update(cx, |session, cx| session.fail_for_tests(cx));
    act(cx, window, |_, _| {});
    assert!(cx.read(|cx| workspace.read(cx).live_session().is_none()));
    assert_eq!(
        cx.read(|cx| crate::drafts::get("s1", cx))
            .map(|draft| draft.text)
            .as_deref(),
        Some("Then the docs.\n\nFix the parser.\n\nAnd the tests.")
    );
}

/// An image sent alone to a session that was resuming, whose open failed,
/// comes back with that session's draft, so it's in the composer once the
/// session shows again.
#[gpui_kit::test]
fn an_image_sent_to_a_session_that_failed_to_open_comes_back_with_it(cx: &mut TestAppContext) {
    let (window, workspace, session) = session_in_workspace(cx, 1300.);
    let view = cx.read(|cx| workspace.read(cx).session_view().clone());
    let composer = cx.read(|cx| view.read(cx).composer().clone());
    act(cx, window, |_, cx| {
        composer.update(cx, |composer, cx| {
            composer.attach_image(
                crate::composer::Attached::new(
                    gpui_kit::ImageFormat::Png,
                    crate::testing::PNG.to_vec(),
                    Some("shot.png".into()),
                ),
                cx,
            )
        })
    });
    act(cx, window, |window, cx| window.press("enter", cx));
    assert_eq!(cx.read(|cx| session.read(cx).queued().len()), 1);
    assert_eq!(cx.read(|cx| composer.read(cx).images().len()), 0);
    session.update(cx, |session, cx| session.fail_for_tests(cx));
    act(cx, window, |_, _| {});
    assert!(cx.read(|cx| workspace.read(cx).live_session().is_none()));
    // Shown again, as it opens again.
    let again = cx.new(|cx| crate::live::LiveSession::for_tests("s1", cx));
    act(cx, window, |window, cx| {
        workspace.update(cx, |workspace, cx| {
            workspace.show_session(again.clone(), window, cx)
        })
    });
    assert_eq!(composer_text(&view, cx), "");
    assert_eq!(cx.read(|cx| composer.read(cx).images().len()), 1);
}

/// A new session's first message, with its image, comes back to the new
/// session's composer when the session fails to open.
#[gpui_kit::test]
fn a_new_sessions_first_message_comes_back_when_it_fails_to_open(cx: &mut TestAppContext) {
    let (window, workspace, _) = session_in_workspace(cx, 1300.);
    let session = cx.new(|cx| crate::live::LiveSession::new_for_tests(cx));
    act(cx, window, |window, cx| {
        workspace.update(cx, |workspace, cx| {
            workspace.show_session(session.clone(), window, cx)
        })
    });
    let view = cx.read(|cx| workspace.read(cx).session_view().clone());
    let composer = cx.read(|cx| view.read(cx).composer().clone());
    act(cx, window, |_, cx| {
        composer.update(cx, |composer, cx| {
            composer.attach_image(
                crate::composer::Attached::new(
                    gpui_kit::ImageFormat::Png,
                    crate::testing::PNG.to_vec(),
                    Some("shot.png".into()),
                ),
                cx,
            )
        })
    });
    send_text(cx, window, "What is this?");
    assert_eq!(composer_text(&view, cx), "");
    session.update(cx, |session, cx| session.fail_for_tests(cx));
    act(cx, window, |_, _| {});
    assert!(cx.read(|cx| workspace.read(cx).live_session().is_none()));
    assert_eq!(composer_text(&view, cx), "What is this?");
    assert_eq!(cx.read(|cx| composer.read(cx).images().len()), 1);
}

/// The confirmation names the worker and reads as a sentence.
#[test]
fn the_confirmation_of_a_message_to_a_worker_reads_as_a_sentence() {
    let text = workspace::sent_to("r1");
    assert_eq!(text, "Sent to r1.");
    assert!(!text.contains([':', ';']), "{text}");
}

#[gpui_kit::test]
fn dragging_the_sidebars_edge_resizes_it_and_remembers(cx: &mut TestAppContext) {
    start(cx);
    let (window, workspace) = open(cx, 1300.);
    act(cx, window, |window, cx| {
        let handle = window.find("sidebar-resize").bounds();
        let from = handle.center();
        window.drag(from, Point::new(px(320.), from.y), cx);
    });
    let width = cx.read(|cx| prefs::get(cx).sidebar.width);
    assert!((width - 20.).abs() < 0.2, "{width} rem");
    // Held to its range.
    act(cx, window, |window, cx| {
        let from = window.find("sidebar-resize").bounds().center();
        window.drag(from, Point::new(px(40.), from.y), cx);
    });
    assert_eq!(
        cx.read(|cx| prefs::get(cx).sidebar.width),
        prefs::MIN_SIDEBAR_WIDTH
    );
    assert!(cx.read(|cx| workspace.read(cx).is_sidebar_docked(cx)));
}

#[gpui_kit::test]
fn settings_open_in_the_window_and_escape_goes_back(cx: &mut TestAppContext) {
    start(cx);
    let (window, workspace) = open(cx, 1300.);
    act(cx, window, |window, cx| window.press("secondary-,", cx));
    assert!(cx.read(|cx| workspace.read(cx).settings().is_some()));
    act(cx, window, |window, cx| {
        assert!(window.try_find("settings-page").is_some());
        assert!(window.try_find("session-view").is_none());
        window.press("escape", cx);
    });
    assert!(cx.read(|cx| workspace.read(cx).settings().is_none()));
}

#[gpui_kit::test]
fn the_theme_follows_the_mode_and_keeps_the_zoom(cx: &mut TestAppContext) {
    start(cx);
    let (window, _) = open(cx, 1300.);
    let name = |cx: &mut TestAppContext| cx.read(|cx| Theme::global(cx).theme_name().to_string());
    cx.update(|cx| prefs::update(cx, |prefs| prefs.appearance.theme_mode = ThemeMode::Dark));
    assert_eq!(name(cx), prefs::DEFAULT_DARK_THEME);
    act(cx, window, |window, cx| window.press("secondary-=", cx));
    act(cx, window, |window, cx| window.press("secondary-=", cx));
    assert_eq!(cx.read(|cx| prefs::get(cx).appearance.zoom), 1.25);
    assert_eq!(cx.read(|cx| Theme::global(cx).font_size), px(20.));
    cx.update(|cx| prefs::update(cx, |prefs| prefs.appearance.theme_mode = ThemeMode::Light));
    assert_eq!(name(cx), prefs::DEFAULT_LIGHT_THEME);
    assert_eq!(
        cx.read(|cx| Theme::global(cx).font_size),
        px(20.),
        "kept across themes"
    );
    act(cx, window, |window, cx| window.press("secondary-0", cx));
    assert_eq!(cx.read(|cx| Theme::global(cx).font_size), px(16.));
}

#[gpui_kit::test]
fn turning_code_ligatures_off_reaches_the_code_font_and_outlasts_a_theme_change(
    cx: &mut TestAppContext,
) {
    start(cx);
    let _ = open(cx, 1300.);
    // The theme's copy, which the app's own code text reads, and the one
    // GPUI Kit's text views read.
    let features = |cx: &mut TestAppContext| {
        cx.read(|cx| {
            (
                Theme::global(cx).mono_font_features.clone(),
                gpui_kit::base::Theme::global(cx)
                    .tokens
                    .typography
                    .mono_features
                    .clone(),
            )
        })
    };
    let font_defaults = (
        gpui_kit::FontFeatures::default(),
        gpui_kit::FontFeatures::default(),
    );
    assert_eq!(features(cx), font_defaults, "on by default");

    cx.update(|cx| prefs::update(cx, |prefs| prefs.appearance.code_ligatures = false));
    let off = crate::fonts::no_ligatures();
    assert_eq!(features(cx), (off.clone(), off.clone()));
    cx.update(|cx| prefs::update(cx, |prefs| prefs.appearance.theme_mode = ThemeMode::Dark));
    assert_eq!(features(cx), (off.clone(), off), "kept across themes");

    cx.update(|cx| prefs::update(cx, |prefs| prefs.appearance.code_ligatures = true));
    assert_eq!(features(cx), font_defaults);
}

#[gpui_kit::test]
fn system_mode_follows_the_systems_appearance(cx: &mut TestAppContext) {
    start(cx);
    let _ = open(cx, 1300.);
    let name = |cx: &mut TestAppContext| cx.read(|cx| Theme::global(cx).theme_name().to_string());
    cx.update(|cx| crate::appearance::set_system_appearance(gpui_kit::WindowAppearance::Dark, cx));
    assert_eq!(name(cx), prefs::DEFAULT_DARK_THEME);
    cx.update(|cx| crate::appearance::set_system_appearance(gpui_kit::WindowAppearance::Light, cx));
    assert_eq!(name(cx), prefs::DEFAULT_LIGHT_THEME);
}

#[gpui_kit::test]
fn the_theme_lists_hold_the_bundled_themes_by_mode(cx: &mut TestAppContext) {
    start(cx);
    let light = cx.read(|cx| crate::appearance::theme_names(false, cx));
    let dark = cx.read(|cx| crate::appearance::theme_names(true, cx));
    assert!(light.iter().any(|name| name == prefs::DEFAULT_LIGHT_THEME));
    assert!(dark.iter().any(|name| name == prefs::DEFAULT_DARK_THEME));
    assert!(!light.iter().any(|name| name == prefs::DEFAULT_DARK_THEME));
    // GPUI Kit's own pair stays out of them.
    assert_eq!(
        light.len() + dark.len(),
        crate::appearance::parse_bundled().len()
    );
}

#[gpui_kit::test]
fn a_theme_that_changes_while_in_use_shows_at_once(cx: &mut TestAppContext) {
    start(cx);
    cx.update(|cx| prefs::update(cx, |prefs| prefs.appearance.theme_mode = ThemeMode::Light));
    // As when the user edits their copy of the theme in the themes folder.
    cx.update(|cx| {
        let theme = crate::appearance::find(prefs::DEFAULT_LIGHT_THEME, cx).unwrap();
        let mut edited = (*theme).clone();
        edited.radius = Some(13);
        ThemeRegistry::global_mut(cx).add_bundled_themes([edited]);
    });
    cx.run_until_parked();
    assert_eq!(cx.read(|cx| Theme::global(cx).radius), px(13.));
}

#[gpui_kit::test]
fn the_theme_list_asks_once_then_previews_after_a_rest(cx: &mut TestAppContext) {
    start(cx);
    let (window, workspace) = open(cx, 1300.);
    cx.update(|cx| prefs::update(cx, |prefs| prefs.appearance.theme_mode = ThemeMode::Dark));
    act(cx, window, |window, cx| window.press("secondary-,", cx));
    let picker = cx.read(|cx| {
        workspace
            .read(cx)
            .settings()
            .unwrap()
            .read(cx)
            .dark_theme()
            .clone()
    });
    let name = |cx: &mut TestAppContext| cx.read(|cx| Theme::global(cx).theme_name().to_string());

    // The first time, the notice comes before any preview.
    act(cx, window, |window, cx| {
        window.click("dark-theme-button", cx)
    });
    act(cx, window, |window, cx| {
        assert!(window.try_find("flash-notice").is_some());
        window.click("preview-themes", cx);
    });
    assert!(cx.read(|cx| prefs::get(cx).appearance.flash_notice));

    // Moving rests, then shows the theme moved to.
    act(cx, window, |window, cx| window.press("down", cx));
    assert_eq!(name(cx), prefs::DEFAULT_DARK_THEME, "not before the rest");
    cx.executor().advance_clock(PREVIEW_REST);
    cx.run_until_parked();
    let previewed = name(cx);
    assert_ne!(previewed, prefs::DEFAULT_DARK_THEME);

    // Esc goes back to the chosen theme at once.
    act(cx, window, |window, cx| window.press("escape", cx));
    assert!(!cx.read(|cx| picker.read(cx).is_open()));
    assert_eq!(name(cx), prefs::DEFAULT_DARK_THEME);
    assert_eq!(
        cx.read(|cx| prefs::get(cx).appearance.dark_theme.clone()),
        prefs::DEFAULT_DARK_THEME
    );

    // Enter keeps the one the list rests on.
    act(cx, window, |window, cx| {
        window.click("dark-theme-button", cx)
    });
    act(cx, window, |window, cx| window.press("down", cx));
    act(cx, window, |window, cx| window.press("enter", cx));
    assert_eq!(
        cx.read(|cx| prefs::get(cx).appearance.dark_theme.clone()),
        previewed
    );
    assert_eq!(name(cx), previewed);
}

#[gpui_kit::test]
fn with_previews_off_moving_shows_nothing(cx: &mut TestAppContext) {
    start(cx);
    let (window, _) = open(cx, 1300.);
    cx.update(|cx| {
        prefs::update(cx, |prefs| {
            prefs.appearance.theme_mode = ThemeMode::Dark;
            prefs.appearance.flash_notice = true;
            prefs.appearance.theme_previews = false;
        })
    });
    act(cx, window, |window, cx| window.press("secondary-,", cx));
    act(cx, window, |window, cx| {
        window.click("dark-theme-button", cx)
    });
    act(cx, window, |window, cx| window.press("down", cx));
    cx.executor().advance_clock(PREVIEW_REST * 4);
    cx.run_until_parked();
    assert_eq!(
        cx.read(|cx| Theme::global(cx).theme_name().to_string()),
        prefs::DEFAULT_DARK_THEME
    );
}

#[gpui_kit::test]
fn new_session_leaves_the_open_one(cx: &mut TestAppContext) {
    start(cx);
    let (window, workspace) = open(cx, 1300.);
    let row = row_of(&workspace, "Split the engine out of main.rs", cx);
    act(cx, window, |window, cx| window.click(("row", row), cx));
    assert!(open_title(&workspace, cx).is_some());
    act(cx, window, |window, cx| window.press("secondary-n", cx));
    assert_eq!(open_title(&workspace, cx), None);
}

#[gpui_kit::test]
fn the_status_bar_keeps_its_height_with_nothing_to_show(cx: &mut TestAppContext) {
    start(cx);
    let (window, _) = open(cx, 1300.);
    act(cx, window, |window, _| {
        assert_eq!(window.find("status-bar").bounds().size.height, px(28.));
    });
}

#[gpui_kit::test]
fn new_session_lines_up_with_the_rows_below(cx: &mut TestAppContext) {
    start(cx);
    let (window, workspace) = open(cx, 1300.);
    let row = row_of(&workspace, "Split the engine out of main.rs", cx);
    act(cx, window, |window, cx| {
        let button = window.find("new-session").bounds();
        let group = window.find(("row", 0usize)).bounds();
        assert_eq!(button.left(), group.left());
        assert_eq!(button.size.width, group.size.width);
        window.click(("row", row), cx);
    });
    assert!(open_title(&workspace, cx).is_some());
    act(cx, window, |window, cx| window.click("new-session", cx));
    assert_eq!(open_title(&workspace, cx), None);
}

#[gpui_kit::test]
fn the_layout_buttons_sit_together_and_the_workers_one_comes_with_workers(cx: &mut TestAppContext) {
    start(cx);
    let (window, workspace) = open(cx, 1300.);
    act(cx, window, |window, cx| {
        assert!(
            window.try_find("toggle-workers").is_none(),
            "a new session has no workers"
        );
        window.click("toggle-sidebar", cx);
    });
    assert!(!cx.read(|cx| prefs::get(cx).sidebar.open));
    act(cx, window, |window, cx| window.click("toggle-sidebar", cx));
    assert!(cx.read(|cx| prefs::get(cx).sidebar.open));

    let row = row_of(&workspace, "Fix the handover size for workers", cx);
    act(cx, window, |window, cx| window.click(("row", row), cx));
    act(cx, window, |window, cx| {
        // At the right end, after the session's title.
        let sidebar = window.find("toggle-sidebar").bounds();
        let workers = window.find("toggle-workers").bounds();
        let title = window.find("session-title").bounds();
        assert!(sidebar.left() >= title.right() && workers.left() > sidebar.left());
        window.click("toggle-workers", cx);
    });
    assert!(cx.read(|cx| workspace.read(cx).is_workers_open()));
}

#[gpui_kit::test]
fn a_new_session_picks_chat_or_agent_in_its_empty_transcript(cx: &mut TestAppContext) {
    start(cx);
    let (window, workspace) = open(cx, 1300.);
    let view = cx.read(|cx| workspace.read(cx).session_view().clone());
    let line = |cx: &mut TestAppContext| cx.read(|cx| view.read(cx).draft_line());
    act(cx, window, |window, _| {
        assert!(window.try_find("empty-mode-switch").is_some());
        assert!(window.try_find("empty-mode-about").is_some());
        assert_eq!(window.find("empty-mode-agent").selected(), Some(true));
        assert_eq!(window.find("empty-mode-chat").selected(), Some(false));
    });
    act(cx, window, |window, cx| window.click("empty-mode-chat", cx));
    assert_eq!(line(cx).as_deref(), Some("New chat"));
    // ←/→ switch while the switch has focus.
    act(cx, window, |window, cx| {
        assert_eq!(window.find("empty-mode-chat").selected(), Some(true));
        assert_eq!(window.find("empty-mode-agent").selected(), Some(false));
        window.press("right", cx);
    });
    assert_eq!(line(cx).as_deref(), Some("New agent session in ~/src/arko"));
    act(cx, window, |window, cx| window.press("left", cx));
    assert_eq!(line(cx).as_deref(), Some("New chat"));
    // An open session has it in the chip's popover only.
    let row = row_of(&workspace, "Split the engine out of main.rs", cx);
    act(cx, window, |window, cx| window.click(("row", row), cx));
    act(cx, window, |window, _| {
        assert!(window.try_find("empty-mode-switch").is_none())
    });
}

/// Chat | Agent's segments sit the same inset from the switch's outer edge on
/// every side, the inset their corners are taken in by.
#[gpui_kit::test]
fn the_mode_switch_holds_its_segments_one_inset_inside_its_edge(cx: &mut TestAppContext) {
    start(cx);
    let (window, _) = open(cx, 1300.);
    act(cx, window, |window, _| {
        let track = window.find("empty-mode-switch").bounds();
        let chat = window.find("empty-mode-chat").bounds();
        let agent = window.find("empty-mode-agent").bounds();
        let inset = crate::segmented::SEGMENT_INSET;
        assert_eq!(chat.left() - track.left(), inset);
        assert_eq!(chat.top() - track.top(), inset);
        assert_eq!(track.bottom() - chat.bottom(), inset);
        assert_eq!(track.right() - agent.right(), inset);
    });
}

#[gpui_kit::test]
fn a_new_session_says_where_it_will_run_and_the_chip_switches_it(cx: &mut TestAppContext) {
    start(cx);
    let (window, workspace) = open(cx, 1300.);
    let view = cx.read(|cx| workspace.read(cx).session_view().clone());
    let line = |cx: &mut TestAppContext| cx.read(|cx| view.read(cx).draft_line());
    let chip = |cx: &mut TestAppContext| cx.read(|cx| view.read(cx).chip_label(cx));
    // The most recent agent session's folder, and the last session's model.
    assert_eq!(line(cx).as_deref(), Some("New agent session in ~/src/arko"));
    assert_eq!(chip(cx), "Agent · Opus 5.5");

    act(cx, window, |window, cx| window.click("mode-model", cx));
    act(cx, window, |window, cx| window.click("mode-chat", cx));
    assert_eq!(line(cx).as_deref(), Some("New chat"));
    assert_eq!(chip(cx), "Chat · Opus 5.5");
    act(cx, window, |window, cx| window.click("mode-agent", cx));
    act(cx, window, |window, cx| window.press("escape", cx));

    // Change… lists the recent folders.
    act(cx, window, |window, cx| window.click("change-folder", cx));
    act(cx, window, |window, cx| {
        window.within("popup-menu").click(1usize, cx)
    });
    assert_eq!(
        line(cx).as_deref(),
        Some("New agent session in ~/src/gpui_kit")
    );

    // An open session shows its transcript instead.
    let row = row_of(&workspace, "Split the engine out of main.rs", cx);
    act(cx, window, |window, cx| window.click(("row", row), cx));
    assert_eq!(line(cx), None);
}

/// A long draft folder stays in the session pane, with room for Change.
#[gpui_kit::test]
fn a_long_draft_folder_stays_inside_its_pane(cx: &mut TestAppContext) {
    start(cx);
    for width in [400., 700., 1100.] {
        let (window, workspace) = open(cx, width);
        let view = cx.read(|cx| workspace.read(cx).session_view().clone());
        view.update(cx, |view, cx| {
            view.set_draft_folder(
                "/home/ada/Desktop/design-systems/prototypes/studio-app/send-lag/probe/work".into(),
                cx,
            );
        });
        act(cx, window, |window, _| {
            let pane = window.find("transcript").bounds();
            let line = window.find("draft-line").bounds();
            let folder = window.find("draft-folder").bounds();
            let change = window.find("change-folder").bounds();
            assert!(line.left() >= pane.left(), "{width}: {line:?} in {pane:?}");
            assert!(
                line.right() <= pane.right(),
                "{width}: {line:?} in {pane:?}"
            );
            assert!(folder.left() >= line.left() && folder.right() <= change.left());
            assert!(folder.size.width > px(0.));
            assert!(change.left() >= pane.left() && change.right() <= pane.right());
            assert!(change.size.width >= px(40.));
        });
    }
}

/// Opens the command palette, types `query` and takes the first match.
fn run_from_palette(cx: &mut TestAppContext, window: AnyWindowHandle, query: &str) {
    act(cx, window, |window, cx| window.press("secondary-k", cx));
    act(cx, window, |window, cx| {
        assert!(window.try_find("command-palette").is_some());
        window.input(query, cx);
    });
    act(cx, window, |window, cx| window.press("enter", cx));
    act(cx, window, |window, _| {
        assert!(window.try_find("command-palette").is_none(), "closed");
    });
}

#[gpui_kit::test]
fn the_command_palette_runs_commands_in_the_window(cx: &mut TestAppContext) {
    start(cx);
    let (window, workspace) = open(cx, 1300.);
    run_from_palette(cx, window, "toggle sidebar");
    assert!(!cx.read(|cx| prefs::get(cx).sidebar.open));
    // Mod+Shift+P opens it too.
    act(cx, window, |window, cx| {
        window.press("secondary-shift-p", cx)
    });
    act(cx, window, |window, cx| {
        assert!(window.try_find("command-palette").is_some());
        window.press("escape", cx);
    });
    act(cx, window, |window, _| {
        assert!(window.try_find("command-palette").is_none())
    });
    run_from_palette(cx, window, "expand the message box");
    assert!(cx.read(|cx| prefs::get(cx).input.composer_expanded));
    assert!(cx.read(|cx| workspace.read(cx).settings().is_none()));
}

/// The View menu's Show Markdown source, as the menus have it now: whether
/// it is checked, and whether it is disabled.
fn markdown_source_item(cx: &mut TestAppContext) -> (bool, bool) {
    use gpui_kit::OwnedMenuItem;
    use gpui_kit::component::GlobalState;

    cx.read(|cx| {
        let view = GlobalState::global(cx)
            .app_menus()
            .iter()
            .find(|menu| menu.name == "View")
            .expect("a View menu");
        view.items
            .iter()
            .find_map(|item| match item {
                OwnedMenuItem::Action {
                    name,
                    checked,
                    disabled,
                    ..
                } if name == "Show Markdown source" => Some((*checked, *disabled)),
                _ => None,
            })
            .expect("Show Markdown source in the View menu")
    })
}

/// View › Show Markdown source and the command palette's entry for it turn
/// the session's source view on and off. The menu item is checked while it
/// is on, and disabled while Settings has Markdown off, as there is nothing
/// to show then.
#[gpui_kit::test]
fn show_markdown_source_is_in_the_view_menu_and_the_command_palette(cx: &mut TestAppContext) {
    start(cx);
    let (window, _workspace) = open(cx, 1300.);
    let on = |cx: &mut TestAppContext| cx.read(crate::transcript::show_source);
    assert!(!on(cx));
    assert_eq!(markdown_source_item(cx), (false, false));

    run_from_palette(cx, window, "show markdown source");
    assert!(on(cx));
    assert_eq!(markdown_source_item(cx), (true, false));
    // The menu item dispatches the same command.
    act(cx, window, |window, cx| {
        window.dispatch_action(Box::new(menus::ToggleMarkdownSource), cx)
    });
    assert!(!on(cx));
    assert_eq!(markdown_source_item(cx), (false, false));
    act(cx, window, |window, cx| {
        window.dispatch_action(Box::new(menus::ToggleMarkdownSource), cx)
    });
    assert_eq!(markdown_source_item(cx), (true, false));

    cx.update(|cx| prefs::update(cx, |prefs| prefs.appearance.render_markdown = false));
    assert_eq!(markdown_source_item(cx), (true, true));
    cx.update(|cx| prefs::update(cx, |prefs| prefs.appearance.render_markdown = true));
    assert_eq!(markdown_source_item(cx), (true, false));
}

#[gpui_kit::test]
fn the_command_palette_opens_settings_pages_and_sessions(cx: &mut TestAppContext) {
    start(cx);
    let (window, workspace) = open(cx, 1300.);
    run_from_palette(cx, window, "settings › notifications");
    let page = cx.read(|cx| {
        workspace
            .read(cx)
            .settings()
            .map(|settings| settings.read(cx).page())
    });
    assert_eq!(page, Some(crate::settings_page::NOTIFICATIONS_PAGE));
    // Worker profiles is a page of its own, between Models & accounts and
    // Sessions.
    run_from_palette(cx, window, "settings › worker profiles");
    let page = cx.read(|cx| {
        workspace
            .read(cx)
            .settings()
            .map(|settings| settings.read(cx).page())
    });
    assert_eq!(page, Some(crate::settings_page::PROFILES_PAGE));
    run_from_palette(cx, window, "naming a desktop");
    assert_eq!(
        open_title(&workspace, cx).as_deref(),
        Some("Naming a desktop app")
    );
    assert!(cx.read(|cx| workspace.read(cx).settings().is_none()));
}

#[gpui_kit::test]
fn every_bound_key_is_on_the_shortcuts_sheet(cx: &mut TestAppContext) {
    start(cx);
    let sheet = crate::shortcuts::shortcuts();
    let keymap = cx.read(|cx| cx.key_bindings());
    let keymap = keymap.borrow();
    let ours = ["app::", "session_list::", "settings_page::"];
    let mut checked = 0;
    for binding in keymap.bindings() {
        let action = binding.action().name();
        if !ours.iter().any(|namespace| action.starts_with(namespace)) {
            continue;
        }
        let stroke = gpui_kit::AsKeystroke::as_keystroke(&binding.keystrokes()[0]).clone();
        // The sheet lists a chord with Shift on a symbol key as it reads
        // (Ctrl+Shift+\). The keymap has it as the platforms send it too.
        assert!(
            sheet.iter().any(|row| row.action == action
                && row.keys.iter().any(|key| {
                    key == &stroke
                        || crate::commands::delivered_form(&key.unparse())
                            .and_then(|form| gpui_kit::Keystroke::parse(&form).ok())
                            .as_ref()
                            == Some(&stroke)
                })),
            "{action} on {stroke:?} isn't on the sheet"
        );
        checked += 1;
    }
    assert!(checked > 30, "only {checked} bindings");
}

#[gpui_kit::test]
fn the_shortcuts_sheet_opens_on_mod_slash_and_searches(cx: &mut TestAppContext) {
    start(cx);
    let (window, _) = open(cx, 1300.);
    let sheet = crate::shortcuts::shortcuts();
    let row = |name: &str| sheet.iter().position(|row| row.name == name).unwrap();
    let (zoom_in, stop) = (row("Zoom in"), row("Stop"));
    act(cx, window, |window, cx| window.press("secondary-/", cx));
    act(cx, window, |window, cx| {
        assert!(window.try_find("shortcuts").is_some());
        assert!(window.try_find(("shortcut", zoom_in)).is_some());
        assert!(window.try_find(("shortcut", stop)).is_some());
        window.input("zoom", cx);
    });
    act(cx, window, |window, _| {
        assert!(window.try_find(("shortcut", zoom_in)).is_some());
        assert!(window.try_find(("shortcut", stop)).is_none());
    });
}

/// Smooth typing reaches every text field as it changes, the ones GPUI Kit
/// builds for itself (the Settings search, number inputs, a Select's
/// filter) included, which follow the kit's default for the app.
#[gpui_kit::test]
fn every_text_field_follows_smooth_typing(cx: &mut TestAppContext) {
    use gpui_kit::component::input::{InputState, app_smooth_caret};

    start(cx);
    let (window, _) = open(cx, 1300.);
    let field = cx
        .update_window(window, |_, window, cx| {
            cx.new(|cx| InputState::new(window, cx))
        })
        .unwrap();
    let glides = |cx: &mut TestAppContext| {
        cx.read(|cx| (app_smooth_caret(cx), field.read(cx).has_smooth_caret()))
    };
    assert_eq!(glides(cx), (Some(true), true));
    cx.update(|cx| prefs::update(cx, |prefs| prefs.input.smooth_typing = false));
    assert_eq!(glides(cx), (Some(false), false));
    cx.update(|cx| prefs::update(cx, |prefs| prefs.input.smooth_typing = true));
    assert_eq!(glides(cx), (Some(true), true));
}

#[gpui_kit::test]
fn the_composer_follows_smooth_typing_and_keybindings(cx: &mut TestAppContext) {
    start(cx);
    let (_, workspace) = open(cx, 1300.);
    let composer = cx.read(|cx| {
        workspace
            .read(cx)
            .session_view()
            .read(cx)
            .composer()
            .read(cx)
            .textarea()
            .clone()
    });
    assert!(cx.read(|cx| composer.read(cx).has_smooth_caret()));
    cx.update(|cx| {
        prefs::update(cx, |prefs| {
            prefs.input.smooth_typing = false;
            prefs.input.keymap = prefs::Keymap::Emacs;
        })
    });
    assert!(!cx.read(|cx| composer.read(cx).has_smooth_caret()));
    assert_eq!(
        cx.read(|cx| composer.read(cx).current_keymap()),
        gpui_kit::component::input::Keymap::Emacs
    );
}

#[gpui_kit::test]
fn reset_preferences_asks_first_and_keeps_the_windows_place(cx: &mut TestAppContext) {
    start(cx);
    let (window, workspace) = open(cx, 1300.);
    cx.update(|cx| {
        prefs::update(cx, |prefs| {
            prefs.appearance.zoom = 1.5;
            prefs.input.keymap = prefs::Keymap::Vim;
            prefs.window = Some(prefs::WindowPlacement {
                x: 10.,
                y: 20.,
                width: 1300.,
                height: 720.,
                maximized: false,
            });
        })
    });
    act(cx, window, |window, cx| window.press("secondary-,", cx));
    cx.update(|cx| {
        let settings = workspace.read(cx).settings().unwrap().clone();
        settings.update(cx, |settings, cx| {
            settings.show_page(crate::settings_page::ADVANCED_PAGE, cx)
        });
    });
    act(cx, window, |window, cx| {
        // Advanced's first buttons show. Reset sits lower, under the fold of
        // the test's window, so its action goes in as its button sends it.
        assert!(window.try_find("open-data").is_some());
        window.dispatch_action(Box::new(crate::settings_page::ResetPreferences), cx);
    });
    assert_eq!(
        cx.read(|cx| prefs::get(cx).appearance.zoom),
        1.5,
        "asks first"
    );
    act(cx, window, |window, cx| {
        window.within("dialog").click("ok", cx)
    });
    cx.read(|cx| {
        let prefs = prefs::get(cx);
        assert_eq!(prefs.appearance.zoom, 1.0);
        assert_eq!(prefs.input.keymap, prefs::Keymap::Standard);
        assert_eq!(prefs.window.as_ref().map(|window| window.x), Some(10.));
    });
}

#[gpui_kit::test]
fn about_shows_the_version_license_and_what_the_app_includes(cx: &mut TestAppContext) {
    start(cx);
    let (window, _) = open(cx, 1300.);
    act(cx, window, |window, cx| {
        window.dispatch_action(Box::new(menus::About), cx)
    });
    act(cx, window, |window, _| {
        assert!(window.try_find("about").is_some());
        // The tests run without the built-in fonts.
        assert!(window.try_find("credit-fonts").is_none());
        assert!(window.try_find("credit-themes").is_some());
        assert!(window.try_find("credit-icons").is_some());
        assert!(window.try_find("source-link").is_some());
    });
}

#[gpui_kit::test]
fn a_theme_in_the_themes_folder_replaces_the_bundled_one(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().unwrap();
    std::fs::write(
        folder.path().join("mine.json"),
        r#"{ "name": "Mine", "themes": [
            { "name": "MACOS CLASSIC LIGHT", "mode": "light", "radius": 13 },
            { "name": "Mine Dark", "mode": "dark" }
        ] }"#,
    )
    .unwrap();
    let backend = Arc::new(FakeBackend::sample("/arko", SystemTime::now()));
    let mut settings = prefs::Prefs::default();
    settings.appearance.theme_mode = ThemeMode::Light;
    let startup = Startup::for_tests(backend)
        .with_prefs(settings)
        .with_themes_folder(folder.path().to_path_buf());
    cx.update(|cx| crate::init(startup, cx));
    // The folder is read on a background thread.
    cx.run_until_parked();
    assert_eq!(cx.read(|cx| Theme::global(cx).radius), px(13.));
    let dark = cx.read(|cx| crate::appearance::theme_names(true, cx));
    assert!(dark.iter().any(|name| name == "Mine Dark"));
    let light = cx.read(|cx| crate::appearance::theme_names(false, cx));
    let same = light
        .iter()
        .filter(|name| name.eq_ignore_ascii_case(prefs::DEFAULT_LIGHT_THEME))
        .count();
    assert_eq!(same, 1, "replaced, not listed twice");
}

#[gpui_kit::test]
fn the_font_pickers_offer_only_what_the_settings_keep(cx: &mut TestAppContext) {
    start(cx);
    let (window, _) = open(cx, 1300.);
    act(cx, window, |window, cx| window.press("secondary-,", cx));
    act(cx, window, |window, _| {
        assert!(window.try_find("settings-page").is_some());
        // A family and a size: no weight, line height or features.
        assert!(window.try_find("font-picker-weight").is_none());
    });
}

/// Draws the window's frame, as the display asks for it.
fn draw(cx: &mut TestAppContext, window: AnyWindowHandle) {
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| window.draw(cx).clear(cx))
        .unwrap();
}

/// A frame drawn for another view of the window (the status bar's clock, the
/// sidebar's spinner) takes the session view from the frame before.
#[gpui_kit::test]
fn a_frame_for_another_view_leaves_the_session_view_as_it_was(cx: &mut TestAppContext) {
    start(cx);
    let (window, workspace) = open(cx, 1300.);
    let (status, view) = cx.read(|cx| {
        (
            workspace.read(cx).status_bar().clone(),
            workspace.read(cx).session_view().clone(),
        )
    });
    for _ in 0..3 {
        draw(cx, window);
    }
    let drawn = cx.read(|cx| view.read(cx).render_count());
    for _ in 0..5 {
        cx.update(|cx| status.update(cx, |_, cx| cx.notify()));
        draw(cx, window);
    }
    assert_eq!(cx.read(|cx| view.read(cx).render_count()), drawn);
}

/// What the session view shows from the preferences, the send key in the
/// Send button's tooltip among it, is drawn again when a preference changes.
#[gpui_kit::test]
fn the_session_view_draws_again_for_a_changed_preference(cx: &mut TestAppContext) {
    start(cx);
    let (window, workspace) = open(cx, 1300.);
    let view = cx.read(|cx| workspace.read(cx).session_view().clone());
    for _ in 0..3 {
        draw(cx, window);
    }
    let drawn = cx.read(|cx| view.read(cx).render_count());
    cx.update(|cx| prefs::update(cx, |prefs| prefs.input.send_key = prefs::SendKey::ModEnter));
    draw(cx, window);
    assert!(cx.read(|cx| view.read(cx).render_count()) > drawn);
}

/// The session view of the workspace, and how many times it has been drawn.
fn session_view_of(
    cx: &mut TestAppContext,
    workspace: &Entity<Workspace>,
) -> Entity<crate::session_view::SessionView> {
    cx.read(|cx| workspace.read(cx).session_view().clone())
}

fn times_drawn(cx: &mut TestAppContext, view: &Entity<crate::session_view::SessionView>) -> usize {
    cx.read(|cx| view.read(cx).render_count())
}

/// A new theme reaches the kept session view.
#[gpui_kit::test]
fn the_session_view_draws_again_for_a_changed_theme(cx: &mut TestAppContext) {
    start(cx);
    let (window, workspace) = open(cx, 1300.);
    let view = session_view_of(cx, &workspace);
    for _ in 0..3 {
        draw(cx, window);
    }
    let drawn = times_drawn(cx, &view);
    cx.update(|cx| prefs::update(cx, |prefs| prefs.appearance.theme_mode = ThemeMode::Dark));
    draw(cx, window);
    assert!(times_drawn(cx, &view) > drawn);
}

/// The kept session view fits a window that changed size.
#[gpui_kit::test]
fn the_session_view_draws_again_when_the_window_is_resized(cx: &mut TestAppContext) {
    start(cx);
    let (window, workspace) = open(cx, 1300.);
    let view = session_view_of(cx, &workspace);
    for _ in 0..3 {
        draw(cx, window);
    }
    let drawn = times_drawn(cx, &view);
    cx.simulate_window_resize(window, size(px(900.), px(600.)));
    draw(cx, window);
    assert!(times_drawn(cx, &view) > drawn);
}

/// What is typed in the composer reaches the kept session view, which turns
/// the Send button on.
#[gpui_kit::test]
fn the_session_view_draws_again_for_what_is_typed(cx: &mut TestAppContext) {
    start(cx);
    let (window, workspace) = open(cx, 1300.);
    let view = session_view_of(cx, &workspace);
    for _ in 0..3 {
        draw(cx, window);
    }
    let drawn = times_drawn(cx, &view);
    act(cx, window, |window, cx| {
        window.input("Count the pears.", cx)
    });
    draw(cx, window);
    assert!(times_drawn(cx, &view) > drawn);
    let text = cx.read(|cx| view.read(cx).composer().read(cx).text(cx));
    assert_eq!(text, "Count the pears.");
}

/// Leaving the Worker profiles page brings the session view back with its
/// composer and the draft that was in it.
#[gpui_kit::test]
fn the_session_view_comes_back_from_the_worker_profiles_page(cx: &mut TestAppContext) {
    start(cx);
    let (window, workspace) = open(cx, 1300.);
    let view = session_view_of(cx, &workspace);
    act(cx, window, |window, cx| window.input("Half a thought", cx));
    act(cx, window, |window, cx| window.press("secondary-,", cx));
    let settings = cx.read(|cx| workspace.read(cx).settings().unwrap().clone());
    cx.update(|cx| {
        settings.update(cx, |settings, cx| {
            settings.show_page(crate::settings_page::PROFILES_PAGE, cx)
        })
    });
    let drawn = times_drawn(cx, &view);
    act(cx, window, |window, _| {
        assert!(window.try_find("settings-page").is_some());
        assert!(window.try_find("session-view").is_none());
    });
    act(cx, window, |window, cx| window.press("escape", cx));
    act(cx, window, |window, _| {
        assert!(window.try_find("settings-page").is_none());
        assert!(window.try_find("session-view").is_some());
        assert!(window.try_find("composer").is_some());
    });
    assert!(times_drawn(cx, &view) > drawn);
    let text = cx.read(|cx| view.read(cx).composer().read(cx).text(cx));
    assert_eq!(text, "Half a thought");
}

/// A new session offers the models of the folder chosen now, also when the
/// user went to another folder and back before that folder's models came.
#[gpui_kit::test]
fn a_folder_left_before_its_models_came_leaves_the_chosen_folders_models(cx: &mut TestAppContext) {
    use crate::backend::{Mode, ModelChoices};
    let defaulting_to = |model: &str| ModelChoices {
        groups: Vec::new(),
        default: Some(model.into()),
        note: None,
    };
    let backend = FakeBackend::sample("/arko", SystemTime::now())
        .with_models_for("/home/ada/a", defaulting_to("a-model"))
        .with_models_for("/home/ada/b", defaulting_to("b-model"));
    cx.update(|cx| crate::init(Startup::for_tests(Arc::new(backend)), cx));
    let (_window, workspace) = open(cx, 1300.);
    let view = session_view_of(cx, &workspace);
    view.update(cx, |view, cx| {
        view.set_draft_mode(Mode::Agent, cx);
        view.set_draft_folder("/home/ada/a".into(), cx);
    });
    cx.run_until_parked();
    let model = cx.read(|cx| view.read(cx).draft_model(cx));
    assert_eq!(model.as_deref(), Some("a-model"));
    // Another folder, then the first again, before the other's models came.
    view.update(cx, |view, cx| {
        view.set_draft_folder("/home/ada/b".into(), cx);
        view.set_draft_folder("/home/ada/a".into(), cx);
    });
    cx.run_until_parked();
    let model = cx.read(|cx| view.read(cx).draft_model(cx));
    assert_eq!(model.as_deref(), Some("a-model"));
}

/// An open session's model list follows its status. When the status
/// changes and comes back before the other status's models came, those
/// never replace the list it had, so that list isn't made again.
#[gpui_kit::test]
fn a_status_left_before_its_models_came_keeps_the_list_it_had(cx: &mut TestAppContext) {
    let backend = start(cx);
    let (window, workspace) = open(cx, 1300.);
    let row = row_of(&workspace, "Split the engine out of main.rs", cx);
    act(cx, window, |window, cx| window.click(("row", row), cx));
    let session = cx.read(|cx| {
        workspace
            .read(cx)
            .session_view()
            .read(cx)
            .live_session()
            .unwrap()
            .clone()
    });
    let status = |main: &str| arko::remote::Reading {
        models: arko::remote::Models {
            main: main.into(),
            workers: main.into(),
            reachable: vec!["anthropic".into()],
            has_workers: true,
            ..arko::remote::Models::default()
        },
        ..arko::remote::Reading::default()
    };
    session.update(cx, |session, cx| {
        session.set_status(status("claude-opus-5-5"), Default::default(), cx)
    });
    act(cx, window, |window, cx| window.click("mode-model", cx));
    assert_eq!(backend.session_menus(), 1);
    // The status changes and comes back, each drawn, before the list for
    // the other status is made.
    cx.update_window(window, |_, window, cx| {
        session.update(cx, |session, cx| {
            session.set_status(status("claude-sonnet-5-5"), Default::default(), cx)
        });
        window.refresh();
        window.render_frame(cx);
        session.update(cx, |session, cx| {
            session.set_status(status("claude-opus-5-5"), Default::default(), cx)
        });
        window.refresh();
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();
    act(cx, window, |window, _| window.refresh());
    assert_eq!(
        backend.session_menus_for("claude-opus-5-5"),
        1,
        "the list it had stays"
    );
}
