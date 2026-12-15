//! Tests `run_code` in the transcript. Full and Quiet keep the code beside
//! its result and show what the script's calls did below the code. Find also
//! searches the code.

use std::collections::HashMap;

use arko::remote::{CallLine, CallStatus, Calls, Delivery, Feed, Source};
use arko_agents::{AgentEvent, NestedCallOutcome};
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, AppContext as _, ElementId, Entity, TestAppContext};
use serde_json::{Value, json};
use uuid::Uuid;

use super::code_run::{self, QuietLine};
use super::find::Place;
use super::tests::{event, open, settle, start};
use super::{AgentFilter, TranscriptView};
use crate::prefs::{self, TranscriptView as View};

fn parameters(value: Value) -> HashMap<String, Value> {
    value.as_object().unwrap().clone().into_iter().collect()
}

/// A call of the code, and how it ended (none while it runs).
type Nested = (
    &'static str,
    Value,
    Option<(NestedCallOutcome, &'static str)>,
);

/// Adds a run of `code` for `purpose` by the main agent to `feed`. Includes
/// nested calls and the result if available.
fn run(feed: &Feed, purpose: &str, code: &str, calls: &[Nested], result: Option<&str>) {
    let send = |event_: AgentEvent| feed.event(&event("main", event_), None);
    let id = Uuid::new_v4();
    send(AgentEvent::ToolCallFormatted {
        tool_call_id: id,
        tool_name: arko::code_mode::RUN_CODE.into(),
        parameters: parameters(json!({ "code": code, "purpose": purpose })),
    });
    for (tool, args, ended) in calls {
        let call = Uuid::new_v4();
        send(AgentEvent::NestedToolCallStarted {
            outer_tool_call_id: id,
            tool_call_id: call,
            tool_name: (*tool).into(),
            parameters_bytes: args.to_string().len(),
            parameters: parameters(args.clone()),
        });
        if let Some((outcome, output)) = ended {
            send(AgentEvent::NestedToolCallFinished {
                outer_tool_call_id: id,
                tool_call_id: call,
                tool_name: (*tool).into(),
                outcome: *outcome,
                output: output.to_string(),
                output_bytes: output.len(),
            });
        }
    }
    if let Some(result) = result {
        send(AgentEvent::ToolResult {
            tool_call_id: id,
            tool_name: arko::code_mode::RUN_CODE.into(),
            output: result.into(),
            receipt: None,
        });
    }
}

const CODE: &str = "const listed = await tools.list_files({ directory: \"src\" });\nconst text = await tools.read_file({ path: \"src/a.rs\" });\nreturn (text.match(/TODO/g) ?? []).length;";

/// A turn with a run that read a file and listed a folder, then returned.
fn feed() -> Feed {
    let feed = Feed::new("main");
    feed.user("Count the TODO comments.", Source::App, Delivery::Turn);
    feed.turn_started();
    let ok = |text| Some((NestedCallOutcome::Finished, text));
    run(
        &feed,
        "count TODO comments",
        CODE,
        &[
            (
                "list_files",
                json!({ "directory": "src" }),
                ok("src/\n  a.rs"),
            ),
            (
                "read_file",
                json!({ "path": "src/a.rs" }),
                ok("1 | // TODO\n"),
            ),
        ],
        Some("1"),
    );
    feed
}

fn shows(window: AnyWindowHandle, cx: &mut TestAppContext, id: (&'static str, u64)) -> bool {
    let id = ElementId::from(id);
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.try_find(id).is_some()
    })
    .unwrap()
}

/// The ID of the run's call.
fn run_call(view: &Entity<TranscriptView>, cx: &mut TestAppContext) -> u64 {
    cx.read(|cx| {
        view.read(cx)
            .model
            .entries()
            .iter()
            .find(|entry| entry.item.tool.as_deref() == Some(arko::code_mode::RUN_CODE))
            .map(|entry| entry.item.id)
            .unwrap()
    })
}

/// The run's code stays once its result comes, and its row opens to both,
/// with what the calls of its code did between them.
#[gpui_kit::test]
fn a_code_run_keeps_its_code_beside_its_result(cx: &mut TestAppContext) {
    start(cx);
    cx.update(|cx| prefs::update(cx, |prefs| prefs.view = View::Full));
    let feed = feed();
    let (window, view) = open(cx, &feed, AgentFilter::Main, 900.);
    let id = run_call(&view, cx);
    let (code, result) = cx.read(|cx| {
        let entry = view.read(cx).model.entry(id).unwrap().clone();
        (
            code_run::code(&entry),
            entry.result.map(|result| result.text),
        )
    });
    assert_eq!(code.as_deref(), Some(CODE));
    assert_eq!(result.as_deref(), Some("1"));
    assert!(!shows(window, cx, ("run-code", id)));
    view.update(cx, |view, cx| view.set_expanded(id, true, cx));
    settle(cx, window);
    assert!(shows(window, cx, ("run-code", id)));
    assert!(shows(window, cx, ("run-calls", id)));
    assert!(shows(window, cx, ("code-copy", id)));
}

/// Checks that an expanded run in Quiet shows the code and a single line
/// summarising its calls.
#[gpui_kit::test]
fn a_quiet_code_run_opens_to_its_code_and_what_its_calls_did(cx: &mut TestAppContext) {
    start(cx);
    cx.update(|cx| prefs::update(cx, |prefs| prefs.view = View::Quiet));
    let feed = feed();
    let (window, view) = open(cx, &feed, AgentFilter::Main, 900.);
    let id = run_call(&view, cx);
    view.update(cx, |view, cx| view.set_row_open(id, true, cx));
    settle(cx, window);
    assert!(shows(window, cx, ("run-code", id)));
    assert!(shows(window, cx, ("run-calls", id)));
}

/// Find reaches a run's code, and its row opens to show the match.
#[gpui_kit::test]
fn find_reaches_a_code_runs_code(cx: &mut TestAppContext) {
    start(cx);
    cx.update(|cx| prefs::update(cx, |prefs| prefs.view = View::Full));
    let feed = feed();
    let (window, view) = open(cx, &feed, AgentFilter::Main, 900.);
    let id = run_call(&view, cx);
    let status = view.update(cx, |view, cx| view.find("list_files", cx));
    settle(cx, window);
    assert_eq!(status.total, 1);
    assert_eq!(
        cx.read(|cx| view.read(cx).match_ranges(id, Place::Code))
            .len(),
        1
    );
    assert!(shows(window, cx, ("run-code", id)));
}

fn line(text: &str, status: CallStatus, failed: &str) -> CallLine {
    CallLine {
        text: text.into(),
        path: None,
        status,
        outcome: String::new(),
        failed: failed.into(),
    }
}

/// Checks that Quiet summarizes successful calls at the first success and
/// lists each failure or refusal on a separate line in call order. Arko's
/// terminal and web page use the same order.
#[test]
fn quiet_says_what_the_calls_did_in_the_order_they_came() {
    let said = |calls: &Calls| -> Vec<String> {
        code_run::quiet_lines(calls)
            .into_iter()
            .map(|line| match line {
                QuietLine::Summary(summary) => format!("summary {summary}"),
                QuietLine::Failed(failed) => format!("failed {failed}"),
            })
            .collect()
    };
    // A refused call before the first that went well comes first.
    let refused_first = Calls {
        count: 2,
        summary: "Ran 1 command".into(),
        lines: vec![
            line(
                "$ rm -rf target",
                CallStatus::Failed,
                "Couldn’t run rm -rf target · refused",
            ),
            line("$ rm -rf web/dist", CallStatus::Ok, ""),
        ],
        ..Calls::default()
    };
    assert_eq!(
        said(&refused_first),
        [
            "failed Couldn’t run rm -rf target · refused",
            "summary Ran 1 command"
        ]
    );
    // A failed call after those that went well comes after.
    let failed_last = Calls {
        count: 3,
        summary: "Read 1 file and wrote 1 file".into(),
        lines: vec![
            line("read a.rs", CallStatus::Ok, ""),
            line("write a.rs", CallStatus::Ok, ""),
            line(
                "read b.rs",
                CallStatus::Failed,
                "Couldn’t read b.rs · No such file",
            ),
        ],
        ..Calls::default()
    };
    assert_eq!(
        said(&failed_last),
        [
            "summary Read 1 file and wrote 1 file",
            "failed Couldn’t read b.rs · No such file"
        ]
    );
    // With none that went well yet, the summary waits at the end, and an
    // empty one shows nothing.
    let running = Calls {
        count: 1,
        lines: vec![line("$ cargo test", CallStatus::Running, "")],
        ..Calls::default()
    };
    assert!(said(&running).is_empty());
    assert!(!code_run::calls_show(&running, false));
    assert!(code_run::calls_show(&running, true));
}

/// Checks that the call count and current call fit in the space after the
/// Quiet summary. The current call disappears first when space runs out.
#[gpui_kit::test]
fn a_running_code_runs_row_says_how_it_runs_where_there_is_room(cx: &mut TestAppContext) {
    use gpui_kit::{Bounds, Point, WindowBounds, WindowOptions, px, size};
    start(cx);
    cx.update(|cx| prefs::update(cx, |prefs| prefs.view = View::Quiet));
    let feed = Feed::new("main");
    feed.user("Run the tests.", Source::App, Delivery::Turn);
    feed.turn_started();
    run(
        &feed,
        "test",
        "for (const name of [\"a\", \"b\"]) {\n  await tools.shell({ command: `cargo test -p ${name}` });\n}",
        &[
            (
                "shell",
                json!({ "command": "cargo test -p a" }),
                Some((NestedCallOutcome::Finished, "exit code 0, 1.0 s\n")),
            ),
            ("shell", json!({ "command": "cargo test -p b" }), None),
        ],
        None,
    );
    let live = |width: f32, cx: &mut TestAppContext| {
        let feed = feed.clone();
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds {
                origin: Point::default(),
                size: size(px(width), px(400.)),
            })),
            ..Default::default()
        };
        let (window, view) = cx
            .update(|cx| {
                gpui_kit::open_window(options, cx, |window, cx| {
                    cx.new(|cx| TranscriptView::new(&feed, AgentFilter::Main, window, cx))
                })
            })
            .unwrap();
        settle(cx, window);
        let id = run_call(&view, cx);
        cx.read(|cx| {
            let view = view.read(cx);
            view.live_shown(&view.quiet[&id])
        })
    };
    assert_eq!(live(1300., cx), ["2 tool calls", "running cargo test -p b"]);
    assert_eq!(live(560., cx), ["2 tool calls"]);
    assert!(live(380., cx).is_empty());
}

/// A file's lines take their colours in their language at their places
/// past their numbers, and a line that isn't the file's (a note) takes none.
#[gpui_kit::test]
fn a_files_lines_are_highlighted_past_their_numbers(cx: &mut TestAppContext) {
    start(cx);
    assert_eq!(code_run::language_of("RS"), Some("rust"));
    // As the kit names its languages, a file name too.
    for (name, language) in [
        ("Makefile", "make"),
        ("jsonl", "json"),
        ("patch", "diff"),
        ("ksh", "bash"),
        ("xhtml", "html"),
    ] {
        assert_eq!(code_run::language_of(name), Some(language), "{name}");
    }
    assert_eq!(code_run::language_of("unknown"), None);
    let shown = " 9  fn a() {}\n10  let x = 1;\n[Lines 9-10 of 10.]";
    let styles = cx.read(|cx| {
        use gpui_kit::component::ActiveTheme as _;
        code_run::lines_styles(shown, 2, "rust", &cx.theme().highlight_theme)
    });
    assert!(!styles.is_empty());
    let note = shown.find('[').unwrap();
    for (range, _) in &styles {
        let text = &shown[range.clone()];
        assert!(!text.contains('\n'), "{text:?}");
        assert!(range.start >= 4, "past the first number: {range:?}");
        assert!(range.end <= note, "not the note: {range:?}");
        assert!(
            !(13..17).contains(&range.start),
            "not the second number: {range:?}"
        );
    }
    // The keywords are coloured where they stand.
    let fn_at = shown.find("fn").unwrap();
    let let_at = shown.find("let").unwrap();
    assert!(styles.iter().any(|(range, _)| range.start == fn_at));
    assert!(styles.iter().any(|(range, _)| range.start == let_at));
}

/// Colours follow the theme itself, so a theme edited and loaded again
/// under its name colours the code anew.
#[test]
fn code_takes_the_colours_of_the_theme_it_is_drawn_in() {
    use gpui_kit::component::highlighter::HighlightTheme;
    use std::sync::Arc;
    let code: Arc<str> = "const a = 1; // one".into();
    let light = HighlightTheme::default_light();
    let edited = Arc::new(HighlightTheme {
        name: light.name.clone(),
        ..(*HighlightTheme::default_dark()).clone()
    });
    let before = code_run::styles(&code, &light);
    assert!(!before.is_empty());
    assert_ne!(code_run::styles(&code, &edited), before);
    assert_eq!(code_run::styles(&code, &light), before);
}

/// Checks that a Full line keeps its status mark. The outcome disappears
/// before the path loses any folders. The path drops one folder at a time
/// and keeps the file name.
#[test]
fn a_calls_line_keeps_its_mark_and_its_files_name() {
    let path = "src/generated/languages/queries/keep_this.rs";
    let text = format!("read {path}");
    let line = CallLine {
        text: text.clone(),
        path: Some((5, text.len())),
        status: CallStatus::Ok,
        outcome: "2 lines".into(),
        failed: String::new(),
    };
    let shown = |room| code_run::fit(&line, room).text;
    assert_eq!(shown(80), format!("{text} · ✓ 2 lines"));
    // The folders give way before the outcome's words do.
    let full = format!("{text} · ✓ 2 lines").chars().count();
    assert_eq!(
        shown(full - 1),
        "read …/generated/languages/queries/keep_this.rs · ✓ 2 lines"
    );
    assert_eq!(shown(31), "read …/keep_this.rs · ✓ 2 lines");
    assert_eq!(shown(23), "read …/keep_this.rs · ✓");
    // Each part shows where it was in the line.
    let fitted = code_run::fit(&line, 23);
    let name = text.find("keep_this").unwrap();
    let name_shown = "read …/".len().."read …/keep_this".len();
    assert_eq!(
        fitted.shown(name..name + "keep_this".len()),
        vec![name_shown]
    );
    assert!(fitted.shown(5..9).is_empty(), "the folders it left out");
    // Checks that a line without a file keeps the status mark and truncates
    // text at a word boundary.
    let command = CallLine {
        text: "$ cargo test --workspace --all-features".into(),
        path: None,
        status: CallStatus::Ok,
        outcome: "12 passed".into(),
        failed: String::new(),
    };
    assert_eq!(
        code_run::fit(&command, 30).text,
        "$ cargo test… · ✓ 12 passed"
    );
    // Its outcome's words give way once the words would keep too few.
    assert_eq!(code_run::fit(&command, 20).text, "$ cargo test… · ✓");
    // A call that runs keeps its "…", and a failed one stays whole to wrap.
    let running = CallLine {
        status: CallStatus::Running,
        outcome: String::new(),
        ..line.clone()
    };
    assert_eq!(code_run::fit(&running, 21).text, "read …/keep_this.rs …");
    let failed = CallLine {
        status: CallStatus::Failed,
        outcome: "No such file".into(),
        ..line
    };
    assert_eq!(
        code_run::fit(&failed, 20).text,
        format!("{text} · ✗ No such file")
    );
}

/// Find reaches what the calls of a run did, as Full lists them, and as
/// Quiet says them.
#[gpui_kit::test]
fn find_reaches_what_a_runs_calls_did(cx: &mut TestAppContext) {
    start(cx);
    cx.update(|cx| prefs::update(cx, |prefs| prefs.view = View::Full));
    let feed = Feed::new("main");
    feed.user("Count them.", Source::App, Delivery::Turn);
    feed.turn_started();
    run(
        &feed,
        "count TODO comments",
        "return 1;",
        &[
            (
                "read_file",
                json!({ "path": "src/a.rs" }),
                Some((NestedCallOutcome::Finished, "1 | a\n")),
            ),
            (
                "read_file",
                json!({ "path": "src/nested_only.rs" }),
                Some((NestedCallOutcome::Failed, "No such file")),
            ),
        ],
        Some("1"),
    );
    let (window, view) = open(cx, &feed, AgentFilter::Main, 900.);
    let id = run_call(&view, cx);
    let status = view.update(cx, |view, cx| view.find("nested_only", cx));
    settle(cx, window);
    assert_eq!(status.total, 1);
    assert_eq!(
        cx.read(|cx| view.read(cx).match_ranges(id, Place::Calls))
            .len(),
        1
    );
    assert!(shows(window, cx, ("run-calls", id)));
    // Quiet says it in the failed call's line.
    cx.update(|cx| prefs::update(cx, |prefs| prefs.view = View::Quiet));
    settle(cx, window);
    let status = view.update(cx, |view, cx| view.find("nested_only", cx));
    settle(cx, window);
    assert_eq!(status.total, 1);
    let status = view.update(cx, |view, cx| view.find("Read 1 file", cx));
    settle(cx, window);
    assert_eq!(status.total, 1);
}

/// Where Find landed in a call's line that its fit leaves out (a folder),
/// the line shows whole, wrapped, so the match shows.
#[test]
fn a_line_find_landed_in_shows_the_match() {
    let path = format!("needle_folder/{}leaf.rs", "middle/".repeat(13));
    let text = format!("read {path}");
    let line = CallLine {
        text: text.clone(),
        path: Some((5, text.len())),
        status: CallStatus::Ok,
        outcome: "1 line".into(),
        failed: String::new(),
    };
    let (fitted, wraps) = code_run::shown_line(&line, 40, None);
    assert!(!wraps);
    assert!(!fitted.text.contains("needle"), "{}", fitted.text);
    let needle = text.find("needle").unwrap();
    let (fitted, wraps) = code_run::shown_line(&line, 40, Some(needle..needle + 6));
    assert!(wraps);
    assert_eq!(fitted.text, format!("{text} · ✓ 1 line"));
    // So does one the fit shows only part of, a folder and the name.
    let path = "src/generated/languages/queries/keep_this.rs";
    let text = format!("read {path}");
    let line = CallLine {
        text: text.clone(),
        path: Some((5, text.len())),
        status: CallStatus::Ok,
        outcome: "2 lines".into(),
        failed: String::new(),
    };
    let at = text.find("queries/").unwrap();
    let (fitted, wraps) = code_run::shown_line(&line, 31, Some(at..text.len()));
    assert!(wraps);
    assert!(
        fitted.text.contains("queries/keep_this.rs"),
        "{}",
        fitted.text
    );
    // A match the fit shows whole leaves it as it is.
    let name = text.find("keep_this").unwrap();
    let (_, wraps) = code_run::shown_line(&line, 31, Some(name..name + 9));
    assert!(!wraps);
}
