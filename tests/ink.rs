//! Checks alignment in the worker view using rendered pixels at 1× and 2×. A
//! straight edge with equivalent coverage gives the edge position to a
//! fraction of a pixel. Text height runs from the top of a capital to the
//! baseline measured on a capital or digit.
//!
//! Ink should align within half a device pixel. At 1×, box edges fall on
//! whole pixels and the ink in each box can be half a pixel from the edge.
//! Two neighbouring edges can therefore differ by a full pixel.
#![cfg(target_os = "linux")]

use std::collections::HashMap;
use std::sync::Arc;
use std::time::SystemTime;

use arko_studio::backend::FakeBackend;
use arko_studio::prefs::{Motion, Prefs, ThemeMode};
use arko_studio::{Startup, assets::Assets, fonts, workspace};
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{Bounds, Pixels, px, size};
use gpui_screenshot::{Screenshot, ScreenshotApp};

const NOW: i64 = 1_760_000_000_000;

/// Usual alignment tolerance in device pixels.
const HALF: f32 = 0.5;

/// Tolerance for the side edges of two text runs or of text and an icon at
/// 1×. At 2× the limit is [`HALF`].
const TEXT_EDGES_AT_1X: f32 = 1.;

/// The elements whose places the checks start from.
const ELEMENTS: [&str; 6] = [
    "workers-back",
    "close-workers",
    "worker-title",
    "worker-facts",
    "worker-message",
    "worker-stop",
];

/// Returns a screenshot of running worker `r1` at `scale` and the bounds of
/// each element in [`ELEMENTS`]. The view shows `title`, the handover size
/// on a separate line, a completed read, and "Working…".
fn worker_view(scale: f32, title: &str) -> (Screenshot, HashMap<&'static str, Bounds<Pixels>>) {
    use arko::remote::{Delivery, Feed, Source, WorkerChange};
    use arko_agents::AgentEvent;
    use arko_studio::workers::HandoverSize;
    use arko_studio::workers_panel::PanelSource;

    let mut app = ScreenshotApp::with_assets(Assets).unwrap();
    let mut settings = Prefs::default();
    settings.appearance.theme_mode = ThemeMode::Light;
    settings.appearance.motion = Motion::Off;
    let backend = Arc::new(FakeBackend::sample("/arko", SystemTime::now()));
    let startup = Startup::for_tests(backend)
        .with_prefs(settings)
        .with_fonts(fonts::bundled());
    app.update(|cx| arko_studio::init(startup, cx));
    let feed = Feed::new("main");
    feed.user("Write the release notes.", Source::App, Delivery::Turn);
    feed.turn_started();
    feed.worker("r1", title, WorkerChange::Started);
    let step = |event: AgentEvent| {
        feed.event(
            &arko_workflows::WorkflowEvent {
                timestamp: chrono::Utc::now(),
                workflow_run_id: uuid::Uuid::nil(),
                agent_name: "worker".into(),
                agent_run_id: uuid::Uuid::nil(),
                event,
            },
            Some("r1"),
        )
    };
    let read = uuid::Uuid::new_v4();
    step(AgentEvent::ToolCallFormatted {
        tool_call_id: read,
        tool_name: "read_file".into(),
        parameters: [("path".to_string(), "CHANGELOG.md".into())].into(),
    });
    step(AgentEvent::ToolResult {
        tool_call_id: read,
        tool_name: "read_file".into(),
        output: "1 | # Changelog\n".into(),
        receipt: None,
    });
    let mut workers = feed.subscribe().0.workers;
    for worker in &mut workers {
        worker.started_at = Some(NOW - 3 * 60_000);
        worker.running_since = worker.started_at;
        worker.tool_calls = 1;
    }
    let opened = std::cell::RefCell::new(None);
    let window = app
        .open_window_with(size(px(1300.), px(500.)), scale, |options, cx| {
            workspace::open_window(options, cx).map(|(window, workspace)| {
                opened.replace(Some(workspace));
                window
            })
        })
        .unwrap();
    let workspace = opened.take().unwrap();
    app.update_window(window, |_, window, cx| {
        window.dispatch_action(Box::new(arko_studio::menus::ToggleWorkersPanel), cx)
    })
    .unwrap();
    app.run_until_parked();
    app.update_window(window, |_, window, cx| {
        let panel = workspace.read(cx).workers_panel().clone();
        panel.update(cx, |panel, cx| {
            panel.set_source(
                PanelSource {
                    workers,
                    feed: Some(feed.clone()),
                    ..PanelSource::default()
                },
                cx,
            );
            panel.set_clock(|| NOW, cx);
            let size = HandoverSize {
                at: 300_000,
                compacts: false,
            };
            panel.set_handover_sizes([("r1".to_string(), size)].into(), cx);
            panel.show_worker("r1".into(), window, cx);
        });
    })
    .unwrap();
    app.run_until_parked();
    let shot = app.capture(window).unwrap();
    let places = app
        .update_window(window, |_, window, _| {
            ELEMENTS
                .iter()
                .map(|id| (*id, window.find(*id).bounds()))
                .collect()
        })
        .unwrap();
    (shot, places)
}

/// An ink box in logical pixels.
#[derive(Clone, Copy, Debug)]
struct Ink {
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
}

impl Ink {
    fn center_x(&self) -> f32 {
        (self.left + self.right) / 2.
    }

    fn center_y(&self) -> f32 {
        (self.top + self.bottom) / 2.
    }
}

/// Estimates the leading edge of the ink to a fraction of a pixel. Subtracts
/// the coverage of fainter rows or columns from the position of the first
/// solid one.
fn leading_edge(profile: &[f32]) -> Option<f32> {
    const SOLID: f32 = 0.75;
    const FAINT: f32 = 0.04;
    let first = profile.iter().position(|&p| p > FAINT)?;
    let solid = first + profile[first..].iter().position(|&p| p >= SOLID)?;
    Some(solid as f32 - profile[first..solid].iter().sum::<f32>())
}

fn trailing_edge(profile: &[f32]) -> Option<f32> {
    let reversed: Vec<f32> = profile.iter().rev().copied().collect();
    Some(profile.len() as f32 - leading_edge(&reversed)?)
}

/// Measures ink in `(left, top, right, bottom)` in logical pixels at
/// `scale`. Uses the most common colour in the region as the background.
fn ink(shot: &Screenshot, scale: f32, (left, top, right, bottom): (f32, f32, f32, f32)) -> Ink {
    let device = |v: f32| (v * scale).round() as u32;
    let (x0, y0, x1, y1) = (device(left), device(top), device(right), device(bottom));
    let pixel = |x: u32, y: u32| shot.image.get_pixel(x, y).0;
    let mut counts: HashMap<[u8; 4], usize> = HashMap::new();
    for y in y0..y1 {
        for x in x0..x1 {
            *counts.entry(pixel(x, y)).or_default() += 1;
        }
    }
    let background = counts.into_iter().max_by_key(|(_, n)| *n).unwrap().0;
    let distance = |x: u32, y: u32| {
        let p = pixel(x, y);
        (0..3)
            .map(|c| (p[c] as f32 - background[c] as f32).abs())
            .fold(0., f32::max)
    };
    let most = (y0..y1)
        .flat_map(|y| (x0..x1).map(move |x| (x, y)))
        .map(|(x, y)| distance(x, y))
        .fold(0., f32::max);
    assert!(most > 0., "no ink in {left},{top},{right},{bottom}");
    let mut columns: Vec<f32> = (x0..x1)
        .map(|x| (y0..y1).map(|y| distance(x, y)).fold(0., f32::max) / most)
        .collect();
    // Scan outwards from the darkest column until a gap exceeds 6 logical
    // pixels. This excludes stray ink from adjacent elements.
    let darkest = (0..columns.len())
        .max_by(|&a, &b| columns[a].total_cmp(&columns[b]))
        .unwrap();
    let apart = (6. * scale) as usize;
    let mut keep = vec![false; columns.len()];
    for step in [1isize, -1] {
        let (mut at, mut empty) = (darkest as isize, 0);
        while (0..columns.len() as isize).contains(&at) && empty <= apart {
            if columns[at as usize] > 0.04 {
                empty = 0;
            } else {
                empty += 1;
            }
            keep[at as usize] = true;
            at += step;
        }
    }
    for (column, kept) in columns.iter_mut().zip(&keep) {
        if !kept {
            *column = 0.;
        }
    }
    let rows: Vec<f32> = (y0..y1)
        .map(|y| {
            (x0..x1)
                .filter(|x| keep[(x - x0) as usize])
                .map(|x| distance(x, y))
                .fold(0., f32::max)
                / most
        })
        .collect();
    let at = |origin: u32, edge: Option<f32>| (origin as f32 + edge.unwrap()) / scale;
    Ink {
        left: at(x0, leading_edge(&columns)),
        top: at(y0, leading_edge(&rows)),
        right: at(x0, trailing_edge(&columns)),
        bottom: at(y0, trailing_edge(&rows)),
    }
}

/// Returns the left and right edges of runs of ink in logical pixels. A
/// blank gap of at least `gap` logical pixels separates runs.
fn runs(
    shot: &Screenshot,
    scale: f32,
    (left, top, right, bottom): (f32, f32, f32, f32),
    gap: f32,
) -> Vec<(f32, f32)> {
    let device = |v: f32| (v * scale).round() as u32;
    let (x0, y0, x1, y1) = (device(left), device(top), device(right), device(bottom));
    let background = shot.image.get_pixel(x0, y0).0;
    let inked = |x: u32| {
        (y0..y1).any(|y| {
            let p = shot.image.get_pixel(x, y).0;
            (0..3).any(|c| (p[c] as i32 - background[c] as i32).abs() > 24)
        })
    };
    let mut out = Vec::new();
    let mut run: Option<(u32, u32)> = None;
    for x in x0..x1 {
        if !inked(x) {
            continue;
        }
        run = match run {
            Some((start, last)) if ((x - last) as f32) / scale < gap => Some((start, x)),
            Some((start, last)) => {
                out.push((start as f32 / scale, (last + 1) as f32 / scale));
                Some((x, x))
            }
            None => Some((x, x)),
        };
    }
    out.extend(run.map(|(start, last)| (start as f32 / scale, (last + 1) as f32 / scale)));
    out
}

/// Returns the first row of each border in column `x` between `top` and
/// `bottom`.
fn borders(shot: &Screenshot, scale: f32, x: f32, top: f32, bottom: f32) -> Vec<f32> {
    let x = (x * scale).round() as u32;
    let rows: Vec<[u8; 4]> = ((top * scale) as u32..(bottom * scale) as u32)
        .map(|y| shot.image.get_pixel(x, y).0)
        .collect();
    let background = rows[1];
    let drawn: Vec<bool> = rows
        .iter()
        .map(|p| (0..3).any(|c| (p[c] as i32 - background[c] as i32).abs() > 20))
        .collect();
    (0..drawn.len())
        .filter(|&i| drawn[i] && (i == 0 || !drawn[i - 1]))
        .map(|i| top + i as f32 / scale)
        .collect()
}

/// Finds bands of ink between `left` and `right` from `top` to `bottom`. At
/// least one blank logical pixel separates bands.
fn bands(
    shot: &Screenshot,
    scale: f32,
    (left, top, right, bottom): (f32, f32, f32, f32),
) -> Vec<(f32, f32)> {
    let device = |v: f32| (v * scale).round() as u32;
    let (x0, y0, x1, y1) = (device(left), device(top), device(right), device(bottom));
    let background = shot.image.get_pixel(x0, y0).0;
    let inked = |y: u32| {
        (x0..x1).any(|x| {
            let p = shot.image.get_pixel(x, y).0;
            (0..3).any(|c| (p[c] as i32 - background[c] as i32).abs() > 24)
        })
    };
    let mut out: Vec<(f32, f32)> = Vec::new();
    for y in y0..y1 {
        if !inked(y) {
            continue;
        }
        let (top, bottom) = (y as f32 / scale, (y + 1) as f32 / scale);
        match out.last_mut() {
            Some(band) if top - band.1 < 1. => band.1 = bottom,
            _ => out.push((top, bottom)),
        }
    }
    out
}

/// Asserts `value` is within `tolerance` device pixels of `expected`.
fn near(what: &str, scale: f32, value: f32, expected: f32, tolerance: f32) {
    let off = (value - expected) * scale;
    assert!(
        off.abs() <= tolerance,
        "at {scale}×: {what} is {value:.2}, {off:+.2} device px from {expected:.2}"
    );
}

/// How far the side edges of two inks, one of them a text's, may be apart
/// at `scale`.
fn text_edges(scale: f32) -> f32 {
    if scale < 2. { TEXT_EDGES_AT_1X } else { HALF }
}

/// Checks that the title sits halfway between the worker ID and the close
/// button's X. The centres of the chevron, ID, title, and X should align by
/// their ink.
#[test]
fn the_title_centres_between_the_id_and_the_x() {
    for title in [
        "Write the release notes",
        "Write the release notes for 0.25, with every change since 0.24.1 and its reason",
    ] {
        for scale in [1., 2.] {
            let (shot, at) = worker_view(scale, title);
            let back = at["workers-back"];
            let close = at["close-workers"];
            let title_box = at["worker-title"];
            let band = (f32::from(back.top()), f32::from(back.bottom()));
            let back = ink(
                &shot,
                scale,
                (back.left().into(), band.0, back.right().into(), band.1),
            );
            let x = ink(
                &shot,
                scale,
                (close.left().into(), band.0, close.right().into(), band.1),
            );
            let id = ink(
                &shot,
                scale,
                (back.right + 2., band.0, f32::from(title_box.left()), band.1),
            );
            let one = ink(&shot, scale, (id.right - 7., band.0, id.right + 1., band.1));
            let text = ink(
                &shot,
                scale,
                (
                    title_box.left().into(),
                    band.0,
                    title_box.right().into(),
                    band.1,
                ),
            );
            // The title's first letter, a capital.
            let cap = ink(
                &shot,
                scale,
                (text.left - 0.5, band.0, text.left + 12., band.1),
            );
            let midway = (id.right + x.left) / 2.;
            near("the title's centre", scale, text.center_x(), midway, HALF);
            for (what, part) in [("the chevron", back), ("the ID's 1", one), ("the X", x)] {
                near(what, scale, part.center_y(), cap.center_y(), HALF);
            }
            near(
                "the chevron's gap to the ID",
                scale,
                id.left - back.right,
                8.,
                text_edges(scale),
            );
        }
    }
}

/// Checks for 12 px of padding around the ink in the facts strip and 8 px
/// between lines. Message and Stop align with the facts and have 8 px
/// between their labels. Stop sits below the X.
#[test]
fn the_facts_strip_spaces_its_text_by_ink() {
    for scale in [1., 2.] {
        let (shot, at) = worker_view(scale, "Write the release notes");
        let facts = at["worker-facts"];
        let left = f32::from(facts.left());
        let lines = borders(
            &shot,
            scale,
            left - 8.,
            at["close-workers"].top().into(),
            200.,
        );
        let (above, below) = (lines[0], lines[1]);
        // Below the header's 1 px border.
        let top = above + 1.;
        let r = ink(&shot, scale, (left, top, left + 7.5, top + 24.));
        let message = at["worker-message"];
        let stop = at["worker-stop"];
        let band = |b: Bounds<Pixels>| {
            (
                f32::from(b.left()),
                f32::from(b.top()),
                f32::from(b.right()),
                f32::from(b.bottom()),
            )
        };
        let message = ink(&shot, scale, band(message));
        let stop = ink(&shot, scale, band(stop));
        let m = ink(
            &shot,
            scale,
            (
                message.left - 0.5,
                message.top - 1.,
                message.left + 10.5,
                r.bottom + 1.,
            ),
        );
        let s = ink(
            &shot,
            scale,
            (
                stop.left - 0.5,
                stop.top - 1.,
                stop.left + 6.5,
                r.bottom + 1.,
            ),
        );
        let close = at["close-workers"];
        let x = ink(&shot, scale, band(close));
        // The handover line's first word, "hands", has no descender.
        let hands = ink(&shot, scale, (left, r.bottom + 3., left + 34., below));
        let cap = r.bottom - r.top;
        near("the facts' capitals", scale, r.top - top, 12., HALF);
        near("the facts' ink from the panel", scale, r.left, left, HALF);
        near(
            "Message's capitals",
            scale,
            m.center_y(),
            r.center_y(),
            HALF,
        );
        near("Stop's capitals", scale, s.center_y(), r.center_y(), HALF);
        near(
            "the gap between the labels",
            scale,
            stop.left - message.right,
            8.,
            text_edges(scale),
        );
        near("Stop's end", scale, stop.right, x.right, text_edges(scale));
        near(
            "the second line's capitals",
            scale,
            hands.bottom - cap - r.bottom,
            8.,
            HALF,
        );
        near(
            "the second line's baseline",
            scale,
            below - hands.bottom,
            12.,
            HALF,
        );
    }
}

/// Checks that the marker, ✓, and spinner are centred on capital letters.
/// The call text and "Working…" start 1 rem from the start of the line as
/// measured from the ink. Marks after the call text sit 8 px apart.
#[test]
fn a_line_of_work_centres_its_marks_on_its_words() {
    for scale in [1., 2.] {
        let (shot, at) = worker_view(scale, "Write the release notes");
        let facts = at["worker-facts"];
        let left = f32::from(facts.left()) - 12.;
        let lines = borders(
            &shot,
            scale,
            left + 4.,
            at["close-workers"].top().into(),
            300.,
        );
        let top = lines[1] + 1.;
        // The call's line and the Working line, the first two bands of ink.
        let found = bands(&shot, scale, (left + 2., top, 1298., top + 80.));
        let call = (found[0].0 - 2., found[0].1 + 2.);
        let parts = runs(&shot, scale, (left + 2., call.0, 1298., call.1), 4.);
        let parts_ink: Vec<Ink> = parts
            .iter()
            .map(|(a, b)| ink(&shot, scale, (a - 0.5, call.0, b + 0.5, call.1)))
            .collect();
        let marker = parts_ink[0];
        let words = parts_ink[1];
        let caps = ink(
            &shot,
            scale,
            (parts[2].0 - 0.5, call.0, parts[2].0 + 6.5, call.1),
        );
        let dot = parts
            .iter()
            .skip(2)
            .position(|(a, b)| b - a <= 3.5)
            .unwrap()
            + 2;
        let check = parts_ink[dot + 1];
        near(
            "the marker",
            scale,
            marker.center_y(),
            caps.center_y(),
            HALF,
        );
        near("the ✓", scale, check.center_y(), caps.center_y(), HALF);
        let working = (found[1].0 - 2., found[1].1 + 2.);
        let parts = runs(&shot, scale, (left + 2., working.0, 1200., working.1), 4.);
        let spinner = ink(
            &shot,
            scale,
            (parts[0].0 - 0.5, working.0, parts[0].1 + 0.5, working.1),
        );
        let w = ink(
            &shot,
            scale,
            (parts[1].0 - 0.5, working.0, parts[1].0 + 13., working.1),
        );
        near("the spinner", scale, spinner.center_y(), w.center_y(), HALF);
        near(
            "the markers' column",
            scale,
            marker.center_x(),
            spinner.center_x(),
            HALF,
        );
        // The markers' column is 10 px wide, and the words' column 16 px in.
        near(
            "the words' column",
            scale,
            words.left,
            marker.center_x() + 11.,
            text_edges(scale),
        );
        near(
            "Working's column",
            scale,
            w.left,
            words.left,
            text_edges(scale),
        );
        let dot_ink = parts_ink[dot];
        near(
            "the dot's gap",
            scale,
            dot_ink.left - parts_ink[dot - 1].right,
            8.,
            text_edges(scale),
        );
        near(
            "the ✓'s gap",
            scale,
            check.left - dot_ink.right,
            8.,
            text_edges(scale),
        );
    }
}

/// Returns a screenshot of the main transcript at `scale` and the bounds of
/// the worker badge and rows. The worker has finished a read, the main
/// agent's read is running, and a thought is streaming. Motion is off so the
/// spinners are static icons.
fn main_transcript(scale: f32) -> (Screenshot, HashMap<&'static str, Bounds<Pixels>>) {
    use arko::remote::{Delivery, Feed, Kind, Source, WorkerChange};
    use arko_agents::AgentEvent;
    use arko_studio::transcript::{AgentFilter, TranscriptView};
    use gpui_kit::AppContext as _;

    let mut app = ScreenshotApp::with_assets(Assets).unwrap();
    let mut settings = Prefs::default();
    settings.appearance.theme_mode = ThemeMode::Light;
    settings.appearance.motion = Motion::Off;
    let backend = Arc::new(FakeBackend::sample("/arko", SystemTime::now()));
    let startup = Startup::for_tests(backend)
        .with_prefs(settings)
        .with_fonts(fonts::bundled());
    app.update(|cx| arko_studio::init(startup, cx));
    let feed = Feed::new("main");
    let event = |agent: &str, event: AgentEvent| {
        feed.event(
            &arko_workflows::WorkflowEvent {
                timestamp: chrono::Utc::now(),
                workflow_run_id: uuid::Uuid::nil(),
                agent_name: agent.into(),
                agent_run_id: uuid::Uuid::nil(),
                event,
            },
            (agent != "main").then_some(agent),
        )
    };
    let read = |path: &str| AgentEvent::ToolCallFormatted {
        tool_call_id: uuid::Uuid::new_v4(),
        tool_name: "read_file".into(),
        parameters: [("path".to_string(), path.into())].into(),
    };
    feed.user("Write the release notes.", Source::App, Delivery::Turn);
    feed.turn_started();
    feed.worker("r1", "Write the release notes", WorkerChange::Started);
    let worker_read = read("CHANGELOG.md");
    let AgentEvent::ToolCallFormatted { tool_call_id, .. } = &worker_read else {
        unreachable!()
    };
    let worker_read_id = *tool_call_id;
    event("r1", worker_read);
    event(
        "r1",
        AgentEvent::ToolResult {
            tool_call_id: worker_read_id,
            tool_name: "read_file".into(),
            output: "1 | # Changelog\n".into(),
            receipt: None,
        },
    );
    event("main", read("README.md"));
    event(
        "main",
        AgentEvent::ReasoningChunk("Checking the notes".into()),
    );
    let items = feed.subscribe().0.items;
    let calls: Vec<u64> = items
        .iter()
        .filter(|item| item.kind == Kind::Call)
        .map(|item| item.id)
        .collect();
    let thought = items
        .iter()
        .find(|item| item.kind == Kind::Thinking)
        .unwrap()
        .id;
    let now = chrono::Utc::now().timestamp_millis() + 12_000;
    let window = app
        .open_window_with(size(px(700.), px(320.)), scale, |options, cx| {
            gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| {
                    let mut view = TranscriptView::new(&feed, AgentFilter::Main, window, cx);
                    view.set_clock(move || now, cx);
                    view
                })
            })
            .map(|(window, _)| window)
        })
        .unwrap();
    let shot = app.capture(window).unwrap();
    let places = app
        .update_window(window, |_, window, _| {
            [
                ("badge", window.find(("call-who", calls[0])).bounds()),
                ("worker read", window.find(("call-row", calls[0])).bounds()),
                ("main read", window.find(("call-row", calls[1])).bounds()),
                ("thought", window.find(("thinking-row", thought)).bounds()),
            ]
            .into_iter()
            .collect()
        })
        .unwrap();
    (shot, places)
}

/// Checks for 4 px of padding on each side of the worker ID's ink. The badge
/// and the spinners for a running call and a streaming thought should each
/// be centred on their line's capital letters.
#[test]
fn a_badge_and_the_spinners_centre_on_their_lines() {
    for scale in [1., 2.] {
        let (shot, at) = main_transcript(scale);
        let edges = |b: Bounds<Pixels>| {
            (
                f32::from(b.left()),
                f32::from(b.top()),
                f32::from(b.right()),
                f32::from(b.bottom()),
            )
        };
        let (left, top, right, bottom) = edges(at["badge"]);
        // Exclude the rounded corners so they won't count as ink.
        let id = ink(
            &shot,
            scale,
            (left + 1.5, top + 1.5, right - 1.5, bottom - 1.5),
        );
        near("the badge's padding above", scale, id.top - top, 4., HALF);
        near(
            "the badge's padding below",
            scale,
            bottom - id.bottom,
            4.,
            HALF,
        );
        near(
            "the badge's padding left",
            scale,
            id.left - left,
            4.,
            text_edges(scale),
        );
        near(
            "the badge's padding right",
            scale,
            right - id.right,
            4.,
            text_edges(scale),
        );
        // Use the first glyph of the second word to measure capital letters.
        let caps = |row: Bounds<Pixels>, from: f32| {
            let (_, top, right, bottom) = edges(row);
            let parts = runs(&shot, scale, (from, top, right, bottom), 4.);
            ink(
                &shot,
                scale,
                (parts[1].0 - 0.5, top, parts[1].0 + 6.5, bottom),
            )
        };
        let worker_caps = caps(at["worker read"], right + 1.);
        near(
            "the badge",
            scale,
            (top + bottom) / 2.,
            worker_caps.center_y(),
            HALF,
        );
        let main_read = edges(at["main read"]);
        let parts = runs(
            &shot,
            scale,
            (main_read.0 + 12., main_read.1, main_read.2, main_read.3),
            4.,
        );
        let main_caps = ink(
            &shot,
            scale,
            (parts[1].0 - 0.5, main_read.1, parts[1].0 + 6.5, main_read.3),
        );
        let last = parts[parts.len() - 1];
        let running = ink(
            &shot,
            scale,
            (last.0 - 0.5, main_read.1, last.1 + 0.5, main_read.3),
        );
        near(
            "the running read's spinner",
            scale,
            running.center_y(),
            main_caps.center_y(),
            HALF,
        );
        let thought = edges(at["thought"]);
        let parts = runs(
            &shot,
            scale,
            (thought.0, thought.1, thought.2, thought.3),
            4.,
        );
        let spinner = ink(
            &shot,
            scale,
            (parts[0].0 - 0.5, thought.1, parts[0].1 + 0.5, thought.3),
        );
        let thought_caps = ink(
            &shot,
            scale,
            (parts[1].0 - 0.5, thought.1, parts[1].0 + 9., thought.3),
        );
        near(
            "the thought's spinner",
            scale,
            spinner.center_y(),
            thought_caps.center_y(),
            HALF,
        );
    }
}
