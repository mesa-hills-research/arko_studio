//! A device that opened a link to the web page waits in a card above the
//! message box, whose Allow and Deny take a click once it has shown for half
//! a second, and let it in or turn it away.

use std::io::{Read as _, Write as _};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use arko::remote::{Pairing, Reading};
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AppContext as _, TestAppContext};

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
