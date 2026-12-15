//! Compares estimated row heights with the list's measurements and checks
//! how the list accounts for off-screen rows that change.

use arko::images::ImageRef;
use arko::remote::{Delivery, Feed, Kind, Level, Source, WorkerChange};
use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, TestAppContext, px};

use super::height::BlockFacts;
use super::model::{Rail, RowKey};
use super::tests::{call, event, item_ids, load_all, open, result, say, settle, start, think};
use super::{AgentFilter, TranscriptView};
use crate::prefs;

#[gpui_kit::test]
fn height_estimates_wait_for_background_font_measurements(cx: &mut TestAppContext) {
    start(cx);
    let feed = Feed::new("main");
    feed.user("A message", Source::App, Delivery::Turn);
    let (window, view) = open(cx, &feed, AgentFilter::Main, 500.);
    let rows = cx.read(|cx| view.read(cx).rows.clone());
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |view, cx| {
            view.metrics = None;
            view.measure_heights(window, cx);
            assert!(view.metrics.is_none());
            assert!(view.measuring.is_some());
            // A second frame shares the pending measurement.
            view.measure_heights(window, cx);
            assert!(view.metrics.is_none());
            assert_eq!(view.rows, rows);
        });
    })
    .unwrap();
    settle(cx, window);
    cx.read(|cx| {
        let view = view.read(cx);
        assert!(view.metrics.is_some());
        assert!(view.measuring.is_none());
    });
}

#[gpui_kit::test]
fn a_font_change_replaces_pending_height_measurements(cx: &mut TestAppContext) {
    start(cx);
    let feed = Feed::new("main");
    let (window, view) = open(cx, &feed, AgentFilter::Main, 500.);
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |view, cx| {
            view.metrics = None;
            view.measure_heights(window, cx);
            let before = view.measuring.as_ref().unwrap().0.clone();
            window.set_rem_size(px(20.));
            view.measure_heights(window, cx);
            assert_ne!(view.measuring.as_ref().unwrap().0, before);
        });
    })
    .unwrap();
    settle(cx, window);
    cx.update_window(window, |_, window, cx| {
        let view = view.read(cx);
        assert!(
            view.metrics
                .as_ref()
                .unwrap()
                .matches(&super::height::Key::current(window, cx))
        );
        assert!(view.measuring.is_none());
    })
    .unwrap();
}

/// An image the feed only names. Its tile has the same size either way.
fn image(id: u64) -> ImageRef {
    ImageRef {
        id,
        mime: "image/png".into(),
        label: format!("screenshot-{id}.png"),
        bytes: 1000,
    }
}

/// A code run of the main agent's whose code and calls are `words` long.
fn code_run(feed: &Feed, words: &str) {
    use arko_agents::{AgentEvent, NestedCallOutcome};
    use std::collections::HashMap;
    let id = uuid::Uuid::new_v4();
    let map = |value: serde_json::Value| -> HashMap<String, serde_json::Value> {
        value.as_object().unwrap().clone().into_iter().collect()
    };
    // Long words force a line break sooner than the character count
    // suggests.
    let long = "word".repeat(8);
    let comments: String = (0..12)
        .map(|_| format!("// {long} {long} {long}\n"))
        .collect();
    let code = format!(
        "// {words}\n{comments}const text = await tools.read_file({{ path: \"src/a.rs\" }});\nawait tools.read_file({{ path: \"src/{}.rs\" }});\nreturn text.length;",
        "missing".repeat(6)
    );
    let send = |agent_event| feed.event(&event("main", agent_event), None);
    send(AgentEvent::ToolCallFormatted {
        tool_call_id: id,
        tool_name: arko::code_mode::RUN_CODE.into(),
        parameters: map(serde_json::json!({ "code": code, "purpose": "measure a file" })),
    });
    let missing = format!("src/{}.rs", "missing".repeat(6));
    for (path, outcome, output) in [
        (
            "src/a.rs",
            NestedCallOutcome::Finished,
            "1 | fn a() {}\n".to_string(),
        ),
        (missing.as_str(), NestedCallOutcome::Failed, words.repeat(2)),
    ] {
        let call = uuid::Uuid::new_v4();
        send(AgentEvent::NestedToolCallStarted {
            outer_tool_call_id: id,
            tool_call_id: call,
            tool_name: "read_file".into(),
            parameters_bytes: path.len(),
            parameters: map(serde_json::json!({ "path": path })),
        });
        send(AgentEvent::NestedToolCallFinished {
            outer_tool_call_id: id,
            tool_call_id: call,
            tool_name: "read_file".into(),
            outcome,
            output_bytes: output.len(),
            output,
        });
    }
    send(AgentEvent::ToolResult {
        tool_call_id: id,
        tool_name: arko::code_mode::RUN_CODE.into(),
        output: "12".into(),
        receipt: None,
    });
}

/// Builds a transcript with every row type and varying lengths of prose and
/// code.
pub(super) fn every_kind(feed: &Feed) {
    let words = "The list measures a row when it draws it, and estimates the rest from its text. ";
    feed.conversation("New conversation");
    feed.user("Short question", Source::App, Delivery::Turn);
    feed.turn_started();
    feed.reply("Done.");
    feed.turn_ended("3 s · $0.01", None);
    feed.user(&words.repeat(6), Source::App, Delivery::Turn);
    feed.turn_started();
    think(feed, &words.repeat(4));
    feed.worker("r1", "Write the fuzz target", WorkerChange::Started);
    feed.worker(
        "r1",
        "Write the fuzz target",
        WorkerChange::Finished { report: "Done." },
    );
    let id = call(feed, "main", "read_file", &[("path", "src/a.rs".into())]);
    result(feed, "main", id, "read_file", "1 | fn a() {}\n");
    let id = call(feed, "main", "shell", &[("command", "cargo test".into())]);
    let output: String = (1..=60).map(|n| format!("test t{n} ... ok\n")).collect();
    result(feed, "main", id, "shell", &format!("exit code 0\n{output}"));
    let id = call(feed, "main", "shell", &[("command", "ls".into())]);
    result(feed, "main", id, "shell", "exit code 0\na\nb\nc\n");
    let id = call(
        feed,
        "main",
        "edit_file",
        &[
            ("path", "src/a.rs".into()),
            ("old_string", "fn a() {}\n".into()),
            ("new_string", "fn a() {\n    b();\n}\n".into()),
        ],
    );
    result(
        feed,
        "main",
        id,
        "edit_file",
        "Edited src/a.rs at lines 1-3",
    );
    // Examples include a command chain in its strip, a long command, a
    // write, and a long message. The search line wraps and the failed call
    // opens to show the error.
    let id = call(
        feed,
        "main",
        "shell",
        &[("command", "cd src\ncargo test -p a && cargo clippy".into())],
    );
    result(feed, "main", id, "shell", "exit code 0, 1.0 s\nok");
    let long = format!("cargo run -p a -- {}", "--flag value ".repeat(20));
    let id = call(feed, "main", "shell", &[("command", long.into())]);
    result(feed, "main", id, "shell", "exit code 0, 2.0 s\ndone");
    let id = call(
        feed,
        "main",
        "write_file",
        &[
            ("path", "src/b.rs".into()),
            ("content", "fn b() {}\n\nfn c() {}\n".into()),
        ],
    );
    result(feed, "main", id, "write_file", "Wrote 3 lines to src/b.rs");
    let id = call(
        feed,
        "main",
        "message_agent",
        &[("to", "r1".into()), ("message", words.repeat(2).into())],
    );
    result(feed, "main", id, "message_agent", "Sent to r1.");
    // Show all reveals the rest of the truncated first paragraph.
    let message = format!("{}\n\nA second paragraph.", words.repeat(8));
    let id = call(
        feed,
        "main",
        "message_agent",
        &[("to", "r1".into()), ("message", message.into())],
    );
    result(feed, "main", id, "message_agent", "Sent to r1.");
    let id = call(
        feed,
        "main",
        "index_search",
        &[("query", words.trim().into()), ("index", "a".into())],
    );
    result(
        feed,
        "main",
        id,
        "index_search",
        "1 result from a (code, hybrid):\nsrc/a.rs:1-1 · fn a\n",
    );
    let id = call(feed, "main", "read_file", &[("path", "src/c.rs".into())]);
    feed.event(
        &event(
            "main",
            arko_agents::AgentEvent::ErrorEncountered {
                error_message: format!("Tool 'read_file' execution failed: {}", words.repeat(2)),
                requires_approval_to_retry: false,
                tool_call_id: Some(id),
                error_kind: None,
            },
        ),
        None,
    );
    // The script wraps a line and makes two calls. One succeeds and the
    // other fails. The run also has a result.
    code_run(feed, words);
    // Continuation lines keep their indentation in command output and align
    // with file text after line numbers. One word is too long for a row.
    let id = call(feed, "main", "shell", &[("command", "cargo build".into())]);
    let output = format!(
        "exit code 0\nwarning: unused\n    {}\n        {}\n",
        words.repeat(2),
        "x".repeat(150)
    );
    result(feed, "main", id, "shell", &output);
    let id = call(feed, "main", "read_file", &[("path", "src/d.rs".into())]);
    let file: String = (1..=12)
        .map(|n| {
            format!(
                "{n} |     let value_{n} = compute({});\n",
                "argument, ".repeat(n)
            )
        })
        .collect();
    result(feed, "main", id, "read_file", &file);
    // A thought that stays closed, on its line.
    think(feed, "A short thought.");
    feed.notice(Level::Warn, "rate limited, retrying in 2 s (attempt 1)");
    feed.notice(Level::Info, &words.repeat(3));
    let mut reply = String::new();
    for n in [1, 3, 6, 12] {
        reply.push_str(&words.repeat(n));
        reply.push_str("\n\n");
    }
    reply.push_str("# A heading\n\n## A smaller heading\n\n### Smaller still\n\n");
    reply.push_str("- one\n- two, which is longer than one line when the column is narrow enough to wrap it\n  - nested\n- three\n\n");
    reply.push_str("1. first\n2. second\n\n");
    for lines in [3, 30, 60] {
        let code: String = (1..=lines).map(|n| format!("let x{n} = {n};\n")).collect();
        reply.push_str(&format!("```rust\n{code}```\n\n"));
    }
    // Long lines scroll sideways rather than wrap.
    reply.push_str(&format!("```\n{}\nshort\n```\n\n", "x".repeat(300)));
    reply.push_str("> A quote of a few words.\n\n");
    reply.push_str("| a | b |\n|---|---|\n| 1 | 2 |\n| 3 | 4 |\n\n");
    reply.push_str("---\n\nThe end.");
    feed.reply(&reply);
    feed.turn_ended("12 s · $0.034", None);
    // A table is the final block both here and in each row's own text view.
    feed.reply("| a | b |\n|---|---|\n| 1 | 2 |");
    feed.turn_ended("1 s · $0.001", None);
    feed.user_with(
        "Line one\nLine two\nLine three",
        Source::App,
        Delivery::Turn,
        vec![image(1), image(2), image(3)],
    );
    feed.output("output line 1\noutput line 2");
    crate::questions::ask(
        feed,
        &[
            ("q1", &words.repeat(2)),
            ("q2", "Tabs or spaces?"),
            ("q3", "Push now?"),
        ],
        false,
    );
    // Settled questions appear in the record. The long answer wraps in the
    // bubble below the card.
    feed.set_question_state(
        "q1",
        arko::questions::QuestionState::Answered {
            answer: words.repeat(2),
        },
    );
    feed.set_question_state(
        "q2",
        arko::questions::QuestionState::Answered {
            answer: "Spaces".into(),
        },
    );
    feed.set_question_state("q3", arko::questions::QuestionState::Dismissed);
    // A single question has an unnumbered answer.
    crate::questions::ask(feed, &[("q4", "Rename the module?")], false);
    feed.set_question_state(
        "q4",
        arko::questions::QuestionState::Answered {
            answer: "Yes".into(),
        },
    );
    feed.user("A note", Source::App, Delivery::Note);
}

/// Opens the calls of `feed` that show their output.
fn open_calls(feed: &Feed, view: &Entity<TranscriptView>, cx: &mut gpui_kit::App) {
    let calls: Vec<u64> = item_ids(feed)
        .into_iter()
        .filter(|(_, kind)| *kind == Kind::Call)
        .map(|(id, _)| id)
        .collect();
    let thinking = item_ids(feed)
        .into_iter()
        .find(|(_, kind)| *kind == Kind::Thinking)
        .map(|(id, _)| id);
    view.update(cx, |view, cx| {
        for call in &calls[1..] {
            view.set_expanded(*call, true, cx);
        }
        if let Some(thinking) = thinking {
            view.set_expanded(thinking, true, cx);
        }
    });
}

/// Returns the key, measured height, estimate, and error tolerance for row
/// `ix`. Estimates may differ by a pixel or by a line for wrapped prose.
fn height(view: &TranscriptView, ix: usize, cx: &gpui_kit::App) -> (RowKey, f32, f32, f32) {
    let state = view.list.handle();
    let measured = state
        .bounds_for_item(ix)
        .map_or(f32::NAN, |bounds| f32::from(bounds.size.height));
    let width = f32::from(state.viewport_bounds().size.width);
    let row = view.rows[ix];
    let metrics = view.metrics.clone().unwrap();
    let prose = match row.key {
        RowKey::User(_) | RowKey::Notice(_) | RowKey::Question(_) => true,
        RowKey::Block { id, block, .. } => view
            .ui
            .get(&id)
            .and_then(|ui| ui.doc.as_ref()?.blocks.get(block))
            .is_some_and(|block| !matches!(block.facts, BlockFacts::Code(_))),
        // An expanded call shows the full text below a truncated line and
        // wraps it there. A long command wraps in its strip.
        RowKey::Call(id) => {
            let room = super::row::room(width, row.rail != Rail::No, metrics.rem);
            view.ui.get(&id).and_then(|ui| ui.expanded) == Some(true)
                && view.model.entry(id).is_some_and(|entry| {
                    let item = &entry.item;
                    match super::row::shown_given(item) {
                        Some(super::row::Given::Detail(command))
                            if super::row::strip_says_it(item) =>
                        {
                            command.chars().count() as f32 * metrics.mono.advance() > room
                        }
                        _ => view.call_cut(item, room, &metrics),
                    }
                })
        }
        RowKey::Group(first) => {
            let room = super::row::room(width, false, metrics.rem);
            view.group_open(first)
                && view.quiet.get(&first).is_some_and(|row| {
                    !row.merged
                        && view.row_cut(row, room, &metrics)
                        && view
                            .model
                            .entry(first)
                            .is_some_and(|entry| !super::row::strip_says_it(&entry.item))
                })
        }
        _ => false,
    };
    let off = if prose { metrics.line + 1. } else { 1. };
    // As a row not drawn yet is estimated, without the plans of its texts.
    view.plans.borrow_mut().clear();
    (
        row.key,
        measured,
        view.row_height(row, width, &metrics, cx),
        off,
    )
}

/// Returns the key, measured height, estimate, and error tolerance for each
/// row.
fn heights(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    view: &Entity<TranscriptView>,
) -> Vec<(RowKey, f32, f32, f32)> {
    let count = cx.read(|cx| view.read(cx).rows.len());
    (0..count)
        .map(|ix| {
            view.update(cx, |view, cx| {
                view.list.read_at(ix, px(0.));
                cx.notify();
            });
            settle(cx, window);
            cx.read(|cx| height(view.read(cx), ix, cx))
        })
        .collect()
}

fn assert_close(heights: &[(RowKey, f32, f32, f32)], width: f32) {
    let table: String = heights
        .iter()
        .map(|(key, measured, estimate, _)| format!("{measured:>8.2} {estimate:>8.2} {key:?}\n"))
        .collect();
    for (key, measured, estimate, off) in heights {
        assert!(
            (estimate - measured).abs() <= *off,
            "{key:?} at {width} px: {estimate} estimated, {measured} measured\n{table}"
        );
    }
}

/// Lays out transcripts with the app's Linux text system and bundled fonts
/// so character widths vary as they do on screen.
#[cfg(target_os = "linux")]
pub(super) mod real {
    use std::sync::Arc;
    use std::time::SystemTime;

    use arko::remote::Feed;
    use gpui_kit::{
        AnyWindowHandle, AppContext as _, Bounds, Entity, HeadlessAppContext, WindowBounds,
        WindowOptions, point, px, size,
    };

    use crate::backend::FakeBackend;
    use crate::prefs::{Motion, Prefs};
    use crate::transcript::{AgentFilter, TranscriptView};

    pub fn app() -> HeadlessAppContext {
        let text_system = Arc::new(gpui_wgpu::CosmicTextSystem::new_without_system_fonts(
            "Work Sans",
        ));
        let mut cx =
            HeadlessAppContext::with_asset_source(text_system, Arc::new(crate::assets::Assets));
        let mut prefs = Prefs::default();
        prefs.appearance.motion = Motion::Off;
        let backend = Arc::new(FakeBackend::sample("/arko", SystemTime::now()));
        let startup = crate::Startup::for_tests(backend)
            .with_prefs(prefs)
            .with_fonts(crate::fonts::bundled());
        cx.update(|cx| crate::init(startup, cx));
        cx
    }

    pub fn frame(cx: &mut HeadlessAppContext, window: AnyWindowHandle) {
        cx.update_window(window, |_, window, cx| window.draw(cx).clear(cx))
            .unwrap();
    }

    pub fn settle(cx: &mut HeadlessAppContext, window: AnyWindowHandle) {
        for _ in 0..4 {
            cx.run_until_parked();
            frame(cx, window);
        }
        cx.run_until_parked();
    }

    /// Displays the transcript for `feed` in a window of size `width` by
    /// `height` with all entries ready. The list uses height estimates for
    /// undrawn rows if `estimates` is enabled.
    pub fn open(
        cx: &mut HeadlessAppContext,
        feed: &Feed,
        (width, height): (f32, f32),
        estimates: bool,
    ) -> (AnyWindowHandle, Entity<TranscriptView>) {
        let feed = feed.clone();
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds {
                origin: point(px(0.), px(0.)),
                size: size(px(width), px(height)),
            })),
            focus: false,
            show: false,
            ..Default::default()
        };
        let (window, view) = cx
            .update(|cx| {
                gpui_kit::open_window(options, cx, |window, cx| {
                    cx.new(|cx| {
                        let mut view = TranscriptView::new(&feed, AgentFilter::Main, window, cx);
                        view.estimates = estimates;
                        view
                    })
                })
            })
            .unwrap();
        for _ in 0..40 {
            settle(cx, window);
            if cx.update(|cx| view.read(cx).loaded_from.is_none()) {
                break;
            }
        }
        (window, view)
    }
}

#[cfg(target_os = "linux")]
#[test]
fn rows_are_estimated_at_the_height_they_measure_in_the_apps_fonts() {
    let mut cx = real::app();
    let feed = Feed::new("main");
    every_kind(&feed);
    for width in [800., 500., 600., 1200.] {
        let (window, view) = real::open(&mut cx, &feed, (width, 600.), true);
        cx.update(|cx| open_calls(&feed, &view, cx));
        real::settle(&mut cx, window);
        let count = cx.update(|cx| view.read(cx).rows.len());
        let heights: Vec<_> = (0..count)
            .map(|ix| {
                cx.update(|cx| {
                    view.update(cx, |view, cx| {
                        view.list.scroll_to(ix, px(0.));
                        cx.notify();
                    })
                });
                real::settle(&mut cx, window);
                cx.update(|cx| height(view.read(cx), ix, cx))
            })
            .collect();
        assert_close(&heights, width);
    }
}

/// Checks that the estimated row count for a script with wide characters
/// matches the layout in Full and Quiet. The app's fonts use a fallback font
/// for those widths.
#[cfg(target_os = "linux")]
#[test]
fn wide_characters_are_estimated_at_the_width_they_draw_in_the_apps_fonts() {
    use arko_agents::AgentEvent;
    let mut cx = real::app();
    let feed = Feed::new("main");
    feed.user("Run it", Source::App, Delivery::Turn);
    feed.turn_started();
    let wide = "漢".repeat(32);
    let code: String = (0..40)
        .map(|_| format!("// {wide} {wide} {wide}\n"))
        .collect();
    let id = uuid::Uuid::new_v4();
    let parameters = serde_json::json!({ "code": code, "purpose": "measure" });
    let send = |agent_event| feed.event(&event("main", agent_event), None);
    send(AgentEvent::ToolCallFormatted {
        tool_call_id: id,
        tool_name: arko::code_mode::RUN_CODE.into(),
        parameters: parameters
            .as_object()
            .unwrap()
            .clone()
            .into_iter()
            .collect(),
    });
    send(AgentEvent::ToolResult {
        tool_call_id: id,
        tool_name: arko::code_mode::RUN_CODE.into(),
        output: "12".into(),
        receipt: None,
    });
    feed.turn_ended("1 s", None);
    for view_kind in [prefs::TranscriptView::Full, prefs::TranscriptView::Quiet] {
        cx.update(|cx| prefs::update(cx, |prefs| prefs.view = view_kind));
        let (window, view) = real::open(&mut cx, &feed, (600., 600.), true);
        cx.update(|cx| {
            view.update(cx, |view, cx| {
                let first = view.rows.iter().find_map(|row| match row.key {
                    RowKey::Call(id) => Some((id, false)),
                    RowKey::Group(id) => Some((id, true)),
                    _ => None,
                });
                match first {
                    Some((id, false)) => view.set_expanded(id, true, cx),
                    Some((id, true)) => view.set_row_open(id, true, cx),
                    None => panic!("no call's row"),
                }
            })
        });
        real::settle(&mut cx, window);
        let count = cx.update(|cx| view.read(cx).rows.len());
        let heights: Vec<_> = (0..count)
            .map(|ix| {
                cx.update(|cx| {
                    view.update(cx, |view, cx| {
                        view.list.read_at(ix, px(0.));
                        cx.notify();
                    })
                });
                real::settle(&mut cx, window);
                cx.update(|cx| height(view.read(cx), ix, cx))
            })
            .collect();
        assert!(
            heights.iter().any(|(_, measured, _, _)| *measured > 1000.),
            "{heights:?}"
        );
        assert_close(&heights, 600.);
    }
}

#[gpui_kit::test]
fn rows_are_estimated_at_the_height_they_measure(cx: &mut TestAppContext) {
    start(cx);
    let feed = Feed::new("main");
    every_kind(&feed);
    let (window, view) = open(cx, &feed, AgentFilter::Main, 600.);
    load_all(cx, window, &view);
    cx.update(|cx| open_calls(&feed, &view, cx));
    settle(cx, window);
    let keys = super::tests::keys(&view, cx);
    for kind in [
        "Separator",
        "User",
        "Thinking",
        "Call",
        "Worker",
        "Notice",
        "Output",
        "Block",
        "Actions",
        "Turn",
    ] {
        assert!(
            keys.iter().any(|key| format!("{key:?}").starts_with(kind)),
            "no {kind} row in {keys:?}"
        );
    }
    assert_close(&heights(cx, window, &view), 800.);
    // The long reply as its source, and then with Markdown off.
    let reply = item_ids(&feed)
        .into_iter()
        .filter(|(_, kind)| *kind == Kind::Reply)
        .nth(1)
        .unwrap()
        .0;
    view.update(cx, |view, cx| view.toggle_source(reply, cx));
    settle(cx, window);
    assert_close(&heights(cx, window, &view), 800.);
    view.update(cx, |view, cx| view.toggle_source(reply, cx));
    cx.update(|cx| prefs::update(cx, |prefs| prefs.appearance.render_markdown = false));
    settle(cx, window);
    assert_close(&heights(cx, window, &view), 800.);
    // Checks closed and open Quiet rows and turn counts in Messages. A Quiet
    // group with multiple calls shows the calls on its rail when open.
    cx.update(|cx| {
        prefs::update(cx, |prefs| {
            prefs.appearance.render_markdown = true;
            prefs.view = prefs::TranscriptView::Quiet;
        })
    });
    settle(cx, window);
    let keys = super::tests::keys(&view, cx);
    assert!(keys.iter().any(|key| matches!(key, RowKey::Group(_))));
    assert_close(&heights(cx, window, &view), 800.);
    view.update(cx, |view, cx| {
        for key in keys {
            if let RowKey::Group(first) = key {
                view.set_row_open(first, true, cx);
            }
        }
    });
    settle(cx, window);
    let rails = cx.read(|cx| {
        let view = view.read(cx);
        view.rows.iter().filter(|row| row.rail != Rail::No).count()
    });
    assert!(rails >= 2, "{rails} rows on rails");
    assert_close(&heights(cx, window, &view), 800.);
    cx.update(|cx| prefs::update(cx, |prefs| prefs.view = prefs::TranscriptView::Messages));
    settle(cx, window);
    let keys = super::tests::keys(&view, cx);
    let Some(&RowKey::Count(first)) = keys.iter().find(|key| matches!(key, RowKey::Count(_)))
    else {
        panic!("no count in {keys:?}");
    };
    assert_close(&heights(cx, window, &view), 800.);
    view.update(cx, |view, cx| view.set_count_open(first, true, cx));
    settle(cx, window);
    assert_close(&heights(cx, window, &view), 800.);
}

/// Reply actions have their own gap after every kind of final block,
/// including source text, and the height estimate includes that gap.
#[gpui_kit::test]
fn reply_actions_keep_the_same_gap_after_every_block(cx: &mut TestAppContext) {
    use gpui_kit::AppContext as _;
    use gpui_kit::test::TestWindowExt as _;

    start(cx);
    for ending in [
        "A paragraph.",
        "```rust\nfn main() {}\n```",
        "| Name | Value |\n|---|---|\n| one | two |",
        "- First\n- Last",
        "> A quote.",
        "## A heading",
        "---",
        "![A local image](data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jRZkAAAAASUVORK5CYII=)",
        // Studio has no math extension, so this is a paragraph.
        "$$\nx^2 + y^2 = z^2\n$$",
    ] {
        let feed = Feed::new("main");
        feed.user("Show the result.", Source::App, Delivery::Turn);
        feed.reply(ending);
        let reply = item_ids(&feed)
            .into_iter()
            .find(|(_, kind)| *kind == Kind::Reply)
            .unwrap()
            .0;
        let (window, view) = open(cx, &feed, AgentFilter::Main, 600.);
        let check = |cx: &mut TestAppContext| {
            let rows = super::tests::keys(&view, cx);
            let actions = rows
                .iter()
                .position(|row| *row == RowKey::Actions(reply))
                .unwrap();
            cx.update_window(window, |_, window, _| {
                let block = window
                    .find(super::row::element_id(rows[actions - 1]))
                    .bounds();
                let copy = window.find(("copy-reply", reply)).bounds();
                let gap = copy.top() - block.bottom();
                assert_eq!(gap, window.rem_size() * 0.5, "{ending}");
            })
            .unwrap();
            let (_, measured, estimated, _) = cx.read(|cx| height(view.read(cx), actions, cx));
            assert!(
                (estimated - measured).abs() < 1.,
                "{ending}: {estimated} vs {measured}"
            );
        };
        check(cx);
        view.update(cx, |view, cx| view.toggle_source(reply, cx));
        settle(cx, window);
        check(cx);
    }
}

/// The scroll range the scrollbar has now, what the list counts for its
/// rows past the screen.
fn range(cx: &mut TestAppContext, view: &Entity<TranscriptView>) -> f32 {
    cx.read(|cx| f32::from(view.read(cx).list.handle().max_offset_for_scrollbar().y))
}

#[gpui_kit::test]
fn a_reply_streaming_below_the_reader_counts_as_it_grows(cx: &mut TestAppContext) {
    start(cx);
    let feed = Feed::new("main");
    for turn in 0..20 {
        feed.user(&format!("Question {turn}"), Source::App, Delivery::Turn);
        feed.turn_started();
        feed.reply(&format!("Answer {turn}."));
        feed.turn_ended("3 s · $0.01", None);
    }
    feed.user("Explain it all", Source::App, Delivery::Turn);
    feed.turn_started();
    let (window, view) = open(cx, &feed, AgentFilter::Main, 600.);
    load_all(cx, window, &view);
    // The reader reads the start while one long paragraph streams in below.
    view.update(cx, |view, cx| {
        view.list.scroll_to(0, px(0.));
        cx.notify();
    });
    settle(cx, window);
    let before = range(cx, &view);
    let sentence = "The list measures a row when it draws it, and estimates the rest. ";
    for _ in 0..60 {
        say(&feed, "main", sentence);
        settle(cx, window);
    }
    // The scrollbar counts the paragraph as it is now, not as it began.
    let streamed = range(cx, &view);
    view.update(cx, |view, cx| view.scroll_to_end(cx));
    settle(cx, window);
    let drawn = range(cx, &view);
    // (Counted at its first height, the paragraph would add a line.)
    assert!(drawn - before > 1000., "{before} then {drawn}");
    assert!(
        (streamed - drawn).abs() <= (drawn - before) * 0.1,
        "{before} before, {streamed} counted while it streamed, {drawn} once drawn"
    );
}

#[gpui_kit::test]
fn a_zoom_counts_the_rows_not_drawn_at_their_new_size(cx: &mut TestAppContext) {
    start(cx);
    let feed = Feed::new("main");
    every_kind(&feed);
    every_kind(&feed);
    let (window, view) = open(cx, &feed, AgentFilter::Main, 600.);
    load_all(cx, window, &view);
    view.update(cx, |view, cx| {
        view.list.scroll_to(0, px(0.));
        cx.notify();
    });
    settle(cx, window);
    let before = range(cx, &view);
    cx.update(|cx| prefs::update(cx, |prefs| prefs.appearance.zoom = 1.25));
    settle(cx, window);
    let zoomed = range(cx, &view);
    // Every row drawn at the new size.
    let count = cx.read(|cx| view.read(cx).rows.len());
    for ix in (0..count).step_by(3) {
        view.update(cx, |view, cx| {
            view.list.scroll_to(ix, px(0.));
            cx.notify();
        });
        settle(cx, window);
    }
    // Returning to the end closes the blank space left below the last rows
    // when they were at the top. The scroll range includes that space.
    view.update(cx, |view, cx| view.scroll_to_end(cx));
    settle(cx, window);
    let drawn = range(cx, &view);
    assert!(zoomed > before * 1.15, "{before} then {zoomed}");
    assert!(
        (zoomed - drawn).abs() <= drawn * 0.01,
        "{zoomed} at the zoom, {drawn} once drawn"
    );
}
