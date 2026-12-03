//! A device that opened a link to the web page waits in a card above the
//! message box, whose Allow and Deny take a click once its line and its
//! buttons have been in sight together for half a second, also in short
//! windows where the card scrolls with the answer panel and the approval
//! tray, and let it in or turn it away.

use std::io::{Read as _, Write as _};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use arko::remote::{Activity, DeviceRequest, Feed, Pairing, Reading};
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    AnyWindowHandle, AppContext as _, Bounds, ElementId, InputEvent as _, MouseMoveEvent, Pixels,
    ScrollDelta, ScrollWheelEvent, TestAppContext, point, px, size,
};

use crate::Startup;
use crate::backend::FakeBackend;
use crate::live::LiveSession;
use crate::tests::{act, open};

/// Sends `request` to the page's server at `address`, and gives the answer.
fn http(address: std::net::SocketAddr, request: &str) -> String {
    let mut stream = std::net::TcpStream::connect(address).unwrap();
    stream.write_all(request.as_bytes()).unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).unwrap();
    answer
}

/// A browser that traded the link's code, and its cookie, which waits.
fn a_device_asks(address: std::net::SocketAddr, pairing: &Pairing) -> String {
    let body = format!(r#"{{"key": "{}"}}"#, pairing.code());
    let answer = http(
        address,
        &format!(
            "POST /api/session HTTP/1.1\r\nHost: {address}\r\nUser-Agent: Mozilla/5.0 (iPhone; CPU iPhone OS 19_1 like Mac OS X) Safari/604.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        ),
    );
    assert!(answer.starts_with("HTTP/1.1 202"), "{answer}");
    answer
        .lines()
        .find_map(|line| line.strip_prefix("set-cookie: "))
        .and_then(|cookie| cookie.split(';').next())
        .unwrap()
        .to_string()
}

/// What the page answers the cookie `cookie`: 202 while its device waits,
/// 204 once it's let in, 401 once it's turned away.
fn standing(address: std::net::SocketAddr, cookie: &str) -> String {
    let answer = http(
        address,
        &format!(
            "GET /api/session HTTP/1.1\r\nHost: {address}\r\nCookie: {cookie}\r\nConnection: close\r\n\r\n"
        ),
    );
    answer.split(' ').nth(1).unwrap_or_default().to_string()
}

#[gpui_kit::test]
fn a_waiting_device_is_let_in_from_its_card(cx: &mut TestAppContext) {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .unwrap();
    let pairing = Arc::new(Pairing::default());
    let temp = tempfile::tempdir().unwrap();
    let server = {
        let _entered = runtime.enter();
        let (actions, _received) = tokio::sync::mpsc::unbounded_channel();
        arko::remote::Server::start(
            "127.0.0.1:0".parse().unwrap(),
            pairing.clone(),
            arko::remote::Info::default(),
            arko::remote::Feed::new("main"),
            arko::images::Images::default(),
            actions,
            Arc::new(Still),
            arko::remote::Project {
                workspace: temp.path().join("work"),
                root: temp.path().join("arko"),
            },
        )
        .unwrap()
    };
    let address = server.addr();

    let backend = Arc::new(FakeBackend::sample("/arko", SystemTime::now()));
    cx.update(|cx| crate::init(Startup::for_tests(backend), cx));
    let (window, workspace) = open(cx, 1300.);
    act(cx, window, |window, _| window.activate_window());
    let session = cx.new(|cx| LiveSession::for_tests("s1", cx));
    session.update(cx, |session, _| session.set_pairing(pairing.clone()));
    act(cx, window, |window, cx| {
        workspace.update(cx, |workspace, cx| {
            workspace.show_session(session.clone(), window, cx)
        })
    });
    let shows = |cx: &mut TestAppContext, id: &str| {
        let id = gpui_kit::ElementId::from(gpui_kit::SharedString::from(id.to_string()));
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.try_find(id).is_some()
        })
        .unwrap()
    };
    let click = |cx: &mut TestAppContext, id: &'static str| {
        act(cx, window, |window, cx| window.click(id, cx));
    };
    let status = |cx: &mut TestAppContext| {
        let reading = Reading {
            devices: pairing.requests(),
            ..Reading::default()
        };
        session.update(cx, |session, cx| {
            session.set_status(reading, Default::default(), cx)
        });
        cx.run_until_parked();
    };
    assert!(!shows(cx, "device-card"));

    let phone = a_device_asks(address, &pairing);
    let laptop = a_device_asks(address, &pairing);
    status(cx);
    assert!(shows(cx, "device-card"));
    // At once, a click was meant for something else.
    click(cx, "device-allow");
    assert_eq!(pairing.requests().len(), 2);
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    click(cx, "device-allow");
    assert_eq!(standing(address, &phone), "204");
    status(cx);
    assert!(shows(cx, "device-card"), "the laptop waits");
    // It shows for its own half second, though it came with the phone.
    click(cx, "device-deny");
    assert_eq!(standing(address, &laptop), "202");
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    click(cx, "device-deny");
    assert_eq!(standing(address, &laptop), "401");
    status(cx);
    assert!(!shows(cx, "device-card"));
    assert!(pairing.requests().is_empty());
    drop(server);
    drop(runtime);
}

struct Still;

impl arko::remote::Meter for Still {
    fn read(&self) -> Reading {
        Reading::default()
    }
}

/// With the status bar's Web page popover open, the device that waits shows
/// there, in the QR code's place, and the card above the message box gives
/// way, so it shows once.
#[gpui_kit::test]
fn the_web_page_popover_shows_the_device_in_the_cards_place(cx: &mut TestAppContext) {
    let backend = Arc::new(FakeBackend::sample("/arko", SystemTime::now()));
    cx.update(|cx| crate::init(Startup::for_tests(backend), cx));
    let (window, workspace) = open(cx, 1300.);
    act(cx, window, |window, _| window.activate_window());
    let session = cx.new(|cx| LiveSession::for_tests("s1", cx));
    act(cx, window, |window, cx| {
        workspace.update(cx, |workspace, cx| {
            workspace.show_session(session.clone(), window, cx)
        })
    });
    let addr = "192.168.1.20:8765".parse().unwrap();
    let reading = Reading {
        page: Some(arko::remote::Page {
            addr,
            links: arko::remote::links(addr, "code").0,
            note: None,
        }),
        devices: vec![arko::remote::DeviceRequest {
            id: 1,
            device: "Safari on iPhone".into(),
            from: "192.168.1.23".into(),
        }],
        ..Reading::default()
    };
    session.update(cx, |session, cx| {
        session.set_status(reading, Default::default(), cx)
    });
    let shows = |cx: &mut TestAppContext, id: gpui_kit::ElementId| {
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.try_find(id).is_some()
        })
        .unwrap()
    };
    let in_panel =
        gpui_kit::ElementId::NamedInteger("web-page-device".into(), session.entity_id().as_u64());
    assert!(shows(cx, "device-card".into()));
    assert!(!shows(cx, in_panel.clone()));
    act(cx, window, |window, cx| {
        let bar = workspace.read(cx).status_bar().clone();
        bar.update(cx, |bar, cx| bar.share_web_page(None, window, cx));
    });
    assert!(shows(cx, in_panel));
    assert!(!shows(cx, "device-card".into()));
}

/// The phone of the tests in short windows, request 71.
fn phone() -> DeviceRequest {
    DeviceRequest {
        id: 71,
        device: "Safari on iPhone".into(),
        from: "192.0.2.23".into(),
    }
}

/// How far the scroll the card is in reaches under the transcript above it
/// and the composer below it, for its shadows (the session view's
/// `SHADOW_ROOM`).
const ROOM: Pixels = px(12.);

/// Where `id` is drawn, if it is.
fn bounds(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    id: ElementId,
) -> Option<Bounds<Pixels>> {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.try_find(id).map(|found| found.bounds())
    })
    .unwrap()
}

/// Clicks Allow on `allow`, if it can be seen, and says whether it took
/// the click, letting in `session`'s device.
fn allows(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    session: &gpui_kit::Entity<LiveSession>,
    allow: ElementId,
) -> bool {
    let seen = cx
        .update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window
                .try_find(allow.clone())
                .is_some_and(|found| found.visible())
        })
        .unwrap();
    if !seen {
        return false;
    }
    act(cx, window, |window, cx| window.click(allow, cx));
    cx.read(|cx| session.read(cx).devices().is_empty())
}

/// A window `width` by `height` at `zoom` with the composer expanded, whose
/// session has a long transcript, open questions in the answer panel, the
/// phone waiting and five approvals, all stacked above the composer, as
/// in a short window they scroll together. The card's line and buttons
/// take a click only once they have been whole in sight together, clear of
/// the transcript and the composer, for half a second: never while the
/// scroll keeps them out of sight, however long, and always once scrolled
/// into it, where the card fits by showing less of itself.
fn a_card_in_a_short_window(cx: &mut TestAppContext, width: f32, height: f32, zoom: f32) {
    let backend = Arc::new(FakeBackend::sample("/arko", SystemTime::now()));
    cx.update(|cx| crate::init(Startup::for_tests(backend), cx));
    let (window, workspace) = open(cx, 1300.);
    act(cx, window, |window, _| window.activate_window());
    let session = cx.new(|cx| LiveSession::for_tests("s1", cx));
    act(cx, window, |window, cx| {
        workspace.update(cx, |workspace, cx| {
            workspace.show_session(session.clone(), window, cx)
        })
    });
    cx.update(|cx| crate::live::LiveSessions::add_for_tests(session.clone(), cx));
    let feed = Feed::new("main");
    for n in 0..30 {
        feed.user(
            &format!("Check part {n}."),
            arko::remote::Source::App,
            arko::remote::Delivery::Turn,
        );
    }
    session.update(cx, |session, cx| session.follow_feed(feed, cx));
    cx.simulate_window_resize(window, size(px(width), px(height)));
    cx.update(|cx| {
        crate::prefs::update(cx, |prefs| {
            prefs.appearance.zoom = zoom;
            prefs.input.composer_expanded = true;
        })
    });
    cx.run_until_parked();
    let question = crate::questions::asked(serde_json::json!({
        "id": "q1", "question": "Tabs or spaces?", "choices": ["Tabs", "Spaces"],
        "state": "open", "item": 7, "number": 1
    }));
    let reading = Reading {
        questions: vec![question],
        devices: vec![phone()],
        approvals: (0..5)
            .map(|n| crate::approvals_tests::profile(&format!("a{n}"), "example"))
            .collect(),
        ..Reading::default()
    };
    session.update(cx, |session, cx| {
        session.set_status(reading, Activity::default(), cx)
    });
    cx.run_until_parked();
    if bounds(cx, window, "answer-panel".into()).is_none() {
        act(cx, window, |window, cx| window.press("alt-q", cx));
    }
    let case = format!("{width}×{height} at {zoom}×");
    // What of the scroll can be seen: clear of the transcript above it and
    // of the composer below it, unless the composer scrolls with it.
    let sight = |cx: &mut TestAppContext| {
        let view = bounds(cx, window, "composer-above".into()).unwrap();
        let composer = bounds(cx, window, "composer".into()).unwrap();
        let shared = cx
            .update_window(window, |_, window, _| {
                window
                    .find("composer")
                    .path()
                    .contains(&"composer-above".into())
            })
            .unwrap();
        let top = view.top() + ROOM;
        let bottom = if shared {
            view.bottom() - ROOM
        } else {
            (view.bottom() - ROOM).min(composer.top())
        };
        (view, top, bottom)
    };
    let whole = |cx: &mut TestAppContext, part: &'static str| {
        let (_, top, bottom) = sight(cx);
        let part = bounds(cx, window, part.into()).unwrap();
        part.top() >= top - px(1.) && part.bottom() <= bottom + px(1.)
    };
    let round = |cx: &mut TestAppContext, ms: u64| {
        cx.executor().advance_clock(Duration::from_millis(ms));
        cx.run_until_parked();
    };
    // However long it waits where the scroll put it, Allow takes a click
    // only if the line and the buttons are in sight together.
    round(cx, 510);
    round(cx, 510);
    let in_sight = whole(cx, "device-line") && whole(cx, "device-deny");
    let took = allows(cx, window, &session, "device-allow".into());
    assert_eq!(took, in_sight, "{case}: before scrolling");
    if took {
        return;
    }
    // Scrolled so the buttons are in sight, the line is too.
    let (view, top, bottom) = sight(cx);
    let buttons = bounds(cx, window, "device-deny".into()).unwrap();
    let line = bounds(cx, window, "device-line".into()).unwrap();
    let by = if buttons.bottom() > bottom {
        bottom - buttons.bottom() - px(2.)
    } else if line.top() < top {
        top - line.top() + px(2.)
    } else {
        px(0.)
    };
    if by != px(0.) {
        let position = point(view.left() + px(14.), top + px(4.));
        act(cx, window, |window, cx| {
            window.dispatch_event(
                MouseMoveEvent {
                    position,
                    ..Default::default()
                }
                .to_platform_input(),
                cx,
            );
            window.dispatch_event(
                ScrollWheelEvent {
                    position,
                    delta: ScrollDelta::Pixels(point(px(0.), by)),
                    ..Default::default()
                }
                .to_platform_input(),
                cx,
            );
        });
    }
    assert!(
        whole(cx, "device-line") && whole(cx, "device-deny") && whole(cx, "device-allow"),
        "{case}: the line {:?} and the buttons {:?} fit {:?}",
        bounds(cx, window, "device-line".into()),
        bounds(cx, window, "device-allow".into()),
        sight(cx),
    );
    assert!(
        !allows(cx, window, &session, "device-allow".into()),
        "{case}: just in sight"
    );
    round(cx, 510);
    assert!(
        allows(cx, window, &session, "device-allow".into()),
        "{case}: in sight for half a second"
    );
}

#[gpui_kit::test]
fn a_card_in_a_400_by_300_window(cx: &mut TestAppContext) {
    a_card_in_a_short_window(cx, 400., 300., 1.);
}

#[gpui_kit::test]
fn a_card_in_a_400_by_300_window_at_twice_the_size(cx: &mut TestAppContext) {
    a_card_in_a_short_window(cx, 400., 300., 2.);
}

#[gpui_kit::test]
fn a_card_in_a_900_by_460_window(cx: &mut TestAppContext) {
    a_card_in_a_short_window(cx, 900., 460., 1.);
}

#[gpui_kit::test]
fn a_card_in_a_900_by_460_window_at_twice_the_size(cx: &mut TestAppContext) {
    a_card_in_a_short_window(cx, 900., 460., 2.);
}

/// A tall window shows all of the card, and Allow takes a click half a
/// second after it came into sight.
#[gpui_kit::test]
fn a_card_in_a_tall_window_shows_all_of_itself(cx: &mut TestAppContext) {
    let backend = Arc::new(FakeBackend::sample("/arko", SystemTime::now()));
    cx.update(|cx| crate::init(Startup::for_tests(backend), cx));
    let (window, workspace) = open(cx, 1300.);
    act(cx, window, |window, _| window.activate_window());
    let session = cx.new(|cx| LiveSession::for_tests("s1", cx));
    act(cx, window, |window, cx| {
        workspace.update(cx, |workspace, cx| {
            workspace.show_session(session.clone(), window, cx)
        })
    });
    let reading = Reading {
        devices: vec![phone()],
        ..Reading::default()
    };
    session.update(cx, |session, cx| {
        session.set_status(reading, Activity::default(), cx)
    });
    cx.run_until_parked();
    assert!(
        bounds(cx, window, "device-allows".into()).is_some(),
        "the full card, with what allowing means"
    );
    assert!(!allows(cx, window, &session, "device-allow".into()));
    cx.executor().advance_clock(Duration::from_millis(510));
    cx.run_until_parked();
    assert!(allows(cx, window, &session, "device-allow".into()));
}

/// Settings › Web page shows the card of a shared session's device, whose
/// Allow takes a click once it has been in sight there for half a second.
#[gpui_kit::test]
fn settings_shows_the_card_and_it_takes_a_click_once_read(cx: &mut TestAppContext) {
    let backend = Arc::new(FakeBackend::sample("/arko", SystemTime::now()));
    cx.update(|cx| crate::init(Startup::for_tests(backend), cx));
    let (window, workspace) = open(cx, 1300.);
    act(cx, window, |window, _| window.activate_window());
    // Tall enough for the Web page page's last group, the pages shared.
    cx.simulate_window_resize(window, size(px(1300.), px(1600.)));
    let session = cx.new(|cx| LiveSession::for_tests("s1", cx));
    cx.update(|cx| crate::live::LiveSessions::add_for_tests(session.clone(), cx));
    let addr = "192.168.1.20:8765".parse().unwrap();
    let reading = Reading {
        page: Some(arko::remote::Page {
            addr,
            links: arko::remote::links(addr, "code").0,
            note: None,
        }),
        devices: vec![phone()],
        ..Reading::default()
    };
    session.update(cx, |session, cx| {
        session.set_status(reading, Activity::default(), cx)
    });
    act(cx, window, |window, cx| {
        window.dispatch_action(Box::new(crate::menus::OpenSettings), cx)
    });
    cx.update(|cx| {
        let settings = workspace.read(cx).settings().unwrap().clone();
        settings.update(cx, |settings, cx| {
            settings.show_page(crate::settings_page::WEB_PAGE_PAGE, cx)
        });
    });
    cx.run_until_parked();
    let allow =
        ElementId::NamedInteger("web-page-device-allow".into(), session.entity_id().as_u64());
    assert!(!allows(cx, window, &session, allow.clone()));
    cx.executor().advance_clock(Duration::from_millis(510));
    cx.run_until_parked();
    assert!(
        allows(cx, window, &session, allow),
        "it can be answered in Settings"
    );
}
