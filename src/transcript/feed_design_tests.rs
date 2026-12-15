//! Tests how the transcript displays work from a session feed. Thoughts
//! start with their first line and Quiet groups calls into rows. The tests
//! cover the shared marker column and spacing around expanded rows.

use arko::remote::{Delivery, Feed, Kind, Source};
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AppContext as _, TestAppContext};

use super::model::{Gap, Rail, RowKey};
use super::tests::{call, item_ids, keys, open, result, settle, start, think};

use super::{AgentFilter, TranscriptView};
use crate::prefs::{self, TranscriptView as View};

/// The IDs of `feed`'s items of `kind`, in order.
fn ids_of(feed: &Feed, kind: Kind) -> Vec<u64> {
    item_ids(feed)
        .into_iter()
        .filter(|(_, found)| *found == kind)
        .map(|(id, _)| id)
        .collect()
}

fn set_view(cx: &mut TestAppContext, view: View) {
    cx.update(|cx| prefs::update(cx, |prefs| prefs.view = view));
}

fn row_of(
    view: &gpui_kit::Entity<TranscriptView>,
    cx: &mut TestAppContext,
    key: RowKey,
) -> super::model::Row {
    cx.read(|cx| {
        *view
            .read(cx)
            .rows
            .iter()
            .find(|row| row.key == key)
            .unwrap_or_else(|| panic!("no row {key:?}"))
    })
}

/// Checks that a thought shows its first line without a label. A thought
/// that fits has nothing to open. Longer thoughts expand into text separated
/// from adjacent rows and collapse back to a single line.
#[gpui_kit::test]
fn a_thought_is_its_first_line_and_opens_when_it_says_more(cx: &mut TestAppContext) {
    start(cx);
    let feed = Feed::new("main");
    feed.user("Look", Source::App, Delivery::Turn);
    feed.turn_started();
    think(&feed, "Short.");
    let read = call(&feed, "main", "read_file", &[("path", "src/a.rs".into())]);
    result(&feed, "main", read, "read_file", "1 | fn a() {}\n");
    think(&feed, "First, the parser.\n\nThen its tests.");
    feed.reply("Done.");
    feed.turn_ended("1 s", None);
    let (window, view) = open(cx, &feed, AgentFilter::Main, 600.);
    let thoughts = ids_of(&feed, Kind::Thinking);
    let (short, long) = (thoughts[0], thoughts[1]);
    cx.read(|cx| {
        let view = view.read(cx);
        assert!(!view.thought_opens(short, false));
        assert!(view.thought_opens(long, false));
    });
    let line = |cx: &mut TestAppContext, id: u64| {
        cx.update_window(window, |_, window, _| {
            window
                .try_find(("thinking-toggle", id))
                .and_then(|toggle| toggle.label().map(str::to_string))
        })
        .unwrap()
    };
    assert_eq!(line(cx, long).as_deref(), Some("First, the parser. …"));
    // A click on the short one does nothing.
    cx.update_window(window, |_, window, cx| {
        window.click(("thinking-row", short), cx)
    })
    .unwrap();
    settle(cx, window);
    assert!(keys(&view, cx).contains(&RowKey::Thinking(short)));
    // A click on the long one opens it, with a closed line's gap above it
    // and its own gap below it.
    cx.update_window(window, |_, window, cx| {
        window.click(("thinking-toggle", long), cx)
    })
    .unwrap();
    settle(cx, window);
    let rows = keys(&view, cx);
    assert!(!rows.contains(&RowKey::Thinking(long)), "{rows:?}");
    let first = RowKey::Block {
        id: long,
        generation: 0,
        block: 0,
        source: false,
    };
    let second = RowKey::Block {
        id: long,
        generation: 0,
        block: 1,
        source: false,
    };
    assert_eq!(row_of(&view, cx, first).gap, Gap::Stack);
    assert_eq!(row_of(&view, cx, second).gap, Gap::Small);
    let after = rows.iter().position(|key| *key == second).unwrap() + 1;
    let next = cx.read(|cx| view.read(cx).rows[after]);
    assert_eq!(next.gap, Gap::Apart, "{next:?}");
}

/// Checks that a streaming thought is the only live line. A spinner appears
/// beside it instead of "Working…". When streaming ends, the spinner
/// disappears and the line stays.
#[gpui_kit::test]
fn the_thought_that_streams_is_the_live_line(cx: &mut TestAppContext) {
    start(cx);
    cx.update(|cx| {
        prefs::update(cx, |prefs| prefs.appearance.motion = prefs::Motion::On);
        cx.set_reduce_motion(false);
    });
    let feed = Feed::new("main");
    feed.user("Look", Source::App, Delivery::Turn);
    feed.turn_started();
    let (window, view) = open(cx, &feed, AgentFilter::Main, 600.);
    let working = |cx: &mut TestAppContext| {
        keys(&view, cx)
            .iter()
            .any(|key| matches!(key, RowKey::Working(_)))
    };
    assert!(working(cx));
    think(&feed, "Where to start");
    settle(cx, window);
    let thought = ids_of(&feed, Kind::Thinking)[0];
    assert!(!working(cx));
    let live = |cx: &mut TestAppContext| {
        cx.update_window(window, |_, window, _| {
            window.try_find(("live", thought)).is_some()
        })
        .unwrap()
    };
    assert!(live(cx));
    let read = call(&feed, "main", "read_file", &[("path", "src/a.rs".into())]);
    result(&feed, "main", read, "read_file", "1 | fn a() {}\n");
    settle(cx, window);
    assert!(!live(cx));
    assert!(keys(&view, cx).contains(&RowKey::Thinking(thought)));
}

/// In Quiet, the reads and edits of one file are one row whose words name
/// each kind, and a call that runs has no marker until it has something
/// to show.
#[gpui_kit::test]
fn quiet_rows_name_each_kind_and_open_once_they_hold_something(cx: &mut TestAppContext) {
    start(cx);
    set_view(cx, View::Quiet);
    let feed = Feed::new("main");
    feed.user("Fix it", Source::App, Delivery::Turn);
    feed.turn_started();
    let read = call(&feed, "main", "read_file", &[("path", "src/app.rs".into())]);
    result(&feed, "main", read, "read_file", "1 | fn app() {}\n");
    let edit = call(
        &feed,
        "main",
        "edit_file",
        &[
            ("path", "src/app.rs".into()),
            ("old_string", "fn app() {}".into()),
            ("new_string", "fn app() -> u8 { 1 }".into()),
        ],
    );
    result(
        &feed,
        "main",
        edit,
        "edit_file",
        "Edited src/app.rs at line 1",
    );
    let build = call(&feed, "main", "shell", &[("command", "cargo build".into())]);
    let (window, view) = open(cx, &feed, AgentFilter::Main, 600.);
    let calls = ids_of(&feed, Kind::Call);
    let label = |cx: &mut TestAppContext, key| cx.read(|cx| view.read(cx).row_label(key));
    assert_eq!(
        label(cx, RowKey::Group(calls[0])).as_ref(),
        "Read app.rs and made 1 edit"
    );
    let opens = |cx: &mut TestAppContext| cx.read(|cx| view.read(cx).group_opens(calls[2]));
    assert!(!opens(cx), "a command that runs has nothing to show yet");
    result(
        &feed,
        "main",
        build,
        "shell",
        "exit code 0, 1.0 s\nFinished",
    );
    settle(cx, window);
    assert!(opens(cx));
}

/// Checks that a Quiet summary stays on one line at every width. If
/// truncated, it opens to show the original call.
#[gpui_kit::test]
fn a_quiet_row_that_cuts_its_words_opens_to_them(cx: &mut TestAppContext) {
    start(cx);
    set_view(cx, View::Quiet);
    let feed = Feed::new("main");
    feed.user("Wait", Source::App, Delivery::Turn);
    feed.turn_started();
    let command = format!("echo {}", "done ".repeat(7));
    call(
        &feed,
        "main",
        "shell",
        &[("command", command.trim().into())],
    );
    let (window, view) = open(cx, &feed, AgentFilter::Main, 400.);
    let first = ids_of(&feed, Kind::Call)[0];
    let opens = |cx: &mut TestAppContext| cx.read(|cx| view.read(cx).group_opens(first));
    // At 800 px wide the words fit.
    assert!(!opens(cx));
    cx.simulate_window_resize(
        window,
        gpui_kit::size(gpui_kit::px(360.), gpui_kit::px(400.)),
    );
    settle(cx, window);
    assert!(opens(cx));
    let height = |cx: &mut TestAppContext| {
        cx.update_window(window, |_, window, _| {
            window
                .find(super::row::element_id(RowKey::Group(first)))
                .bounds()
                .size
                .height
        })
        .unwrap()
    };
    let closed = height(cx);
    view.update(cx, |view, cx| view.toggle_group(first, cx));
    settle(cx, window);
    assert!(height(cx) > closed);
}

/// Checks that opening a row among closed rows adds space below it. The line
/// and every line above it stay in place unless the reader is following.
/// Then the lines move up together to keep the end visible.
#[gpui_kit::test]
fn an_opened_row_keeps_its_line_in_place(cx: &mut TestAppContext) {
    start(cx);
    set_view(cx, View::Quiet);
    let feed = Feed::new("main");
    for turn in 0..8 {
        feed.user(&format!("Turn {turn}"), Source::App, Delivery::Turn);
        feed.turn_started();
        let read = call(&feed, "main", "read_file", &[("path", "src/a.rs".into())]);
        result(&feed, "main", read, "read_file", "1 | fn a() {}\n");
        let command = call(&feed, "main", "shell", &[("command", "ls".into())]);
        result(&feed, "main", command, "shell", "exit code 0\na.rs\n");
        feed.reply("Done.");
        feed.turn_ended("1 s", None);
    }
    let (window, view) = open(cx, &feed, AgentFilter::Main, 400.);
    let calls = ids_of(&feed, Kind::Call);
    let ls = calls[calls.len() - 1];
    let above = cx.read(|cx| {
        let rows = &view.read(cx).rows;
        let ix = rows.iter().position(|row| row.key == RowKey::Group(ls));
        rows[ix.unwrap() - 1].key
    });
    let top = |cx: &mut TestAppContext, key: RowKey| {
        cx.update_window(window, |_, window, _| {
            f32::from(window.find(super::row::element_id(key)).bounds().origin.y)
        })
        .unwrap()
    };
    for following in [true, false] {
        if !following {
            view.update(cx, |view, cx| {
                view.toggle_group(ls, cx);
                view.list.scroll_by(gpui_kit::px(-1.));
            });
            settle(cx, window);
            assert!(!cx.read(|cx| view.read(cx).is_following(cx)));
        }
        let before = (top(cx, RowKey::Group(ls)), top(cx, above));
        let row = row_of(&view, cx, RowKey::Group(ls));
        assert_eq!((row.gap, row.rail), (Gap::Stack, Rail::No));
        view.update(cx, |view, cx| view.toggle_group(ls, cx));
        settle(cx, window);
        assert_eq!(row_of(&view, cx, RowKey::Group(ls)).gap, Gap::Stack);
        let after = (top(cx, RowKey::Group(ls)), top(cx, above));
        if following {
            assert_eq!(after.0 - after.1, before.0 - before.1);
            assert!(after.0 < before.0, "{before:?} {after:?}");
        } else {
            assert_eq!(after, before);
        }
    }
}

/// Checks that an expanded single-call row shows the original call before
/// the details if the line was truncated. A monitor shows the full command
/// before its settings. A command strip already shows the complete command.
#[gpui_kit::test]
fn a_cut_row_opens_to_the_call_as_written(cx: &mut TestAppContext) {
    use arko::remote::{JobKind, JobStart, MAIN_AGENT};

    start(cx);
    let feed = Feed::new("main");
    feed.user("Watch it", Source::App, Delivery::Turn);
    feed.turn_started();
    let command = "npm run dev -- --port 3000 --host 0.0.0.0 --watch src";
    let job = uuid::Uuid::new_v4();
    let monitor = call(
        &feed,
        "main",
        "monitor_start",
        &[("command", command.into()), ("pattern", "error".into())],
    );
    feed.job_started(
        JobStart::new(job, MAIN_AGENT, JobKind::Monitor, command)
            .made_by(monitor)
            .monitoring("lines that match error", i64::MAX),
    );
    result(
        &feed,
        "main",
        monitor,
        "monitor_start",
        &format!("Monitor {job} started. It watches `{command}`."),
    );
    let long = format!("cargo run -p a -- {}", "--flag value ".repeat(20));
    let shell = call(&feed, "main", "shell", &[("command", long.trim().into())]);
    result(&feed, "main", shell, "shell", "exit code 0, 1.0 s\ndone");
    let (window, view) = open(cx, &feed, AgentFilter::Main, 600.);
    cx.simulate_window_resize(
        window,
        gpui_kit::size(gpui_kit::px(360.), gpui_kit::px(600.)),
    );
    settle(cx, window);
    let calls = ids_of(&feed, Kind::Call);
    let whole = |cx: &mut TestAppContext, id: u64| {
        cx.update_window(window, |_, window, _| {
            window.try_find(("whole", id)).is_some()
        })
        .unwrap()
    };
    for shown in [View::Full, View::Quiet] {
        set_view(cx, shown);
        settle(cx, window);
        view.update(cx, |view, cx| {
            for id in &calls {
                match shown {
                    View::Quiet => view.set_row_open(*id, true, cx),
                    _ => view.set_expanded(*id, true, cx),
                }
            }
        });
        settle(cx, window);
        assert!(whole(cx, calls[0]), "{shown:?}");
        assert!(!whole(cx, calls[1]), "{shown:?}");
    }
}

/// Checks that the outcome stays intact as the words shrink to about 8
/// characters. Only then does the outcome shrink.
#[gpui_kit::test]
fn the_words_give_way_before_the_outcome(cx: &mut TestAppContext) {
    start(cx);
    let feed = Feed::new("main");
    feed.user("Find it", Source::App, Delivery::Turn);
    feed.turn_started();
    let query = "where the stream module reads the long path to the file it streams";
    let search = call(&feed, "main", "index_search", &[("query", query.into())]);
    // (Its outcome is the first line of its result, up to 60 characters.)
    result(
        &feed,
        "main",
        search,
        "index_search",
        "9 results from arko_studio, arko_framework and mesquite (code, hybrid):\n\
         src/stream.rs:1-40 · fn stream",
    );
    let (window, _view) = open(cx, &feed, AgentFilter::Main, 400.);
    cx.simulate_window_resize(
        window,
        gpui_kit::size(gpui_kit::px(480.), gpui_kit::px(400.)),
    );
    settle(cx, window);
    let id = ids_of(&feed, Kind::Call)[0];
    let (outcome, row) = cx
        .update_window(window, |_, window, _| {
            let width = |bounds: gpui_kit::Bounds<gpui_kit::Pixels>| f32::from(bounds.size.width);
            (
                width(window.find(("outcome", id)).bounds()),
                width(window.find(("call-row", id)).bounds()),
            )
        })
        .unwrap();
    assert!(outcome > row * 0.6, "{outcome} of {row}");
}

/// Checks that Full keeps a separate expansion state. A thought the reader
/// opened on its own line in Quiet stays open there after a visit to Full.
#[gpui_kit::test]
fn full_keeps_its_thoughts_open_state_apart(cx: &mut TestAppContext) {
    start(cx);
    set_view(cx, View::Quiet);
    let feed = Feed::new("main");
    feed.user("Look", Source::App, Delivery::Turn);
    feed.turn_started();
    think(&feed, "First, the parser.\n\nThen its tests.");
    feed.reply("Done.");
    feed.turn_ended("1 s", None);
    let (window, view) = open(cx, &feed, AgentFilter::Main, 600.);
    let thought = ids_of(&feed, Kind::Thinking)[0];
    let open = |cx: &mut TestAppContext| !keys(&view, cx).contains(&RowKey::Thinking(thought));
    view.update(cx, |view, cx| view.set_expanded(thought, true, cx));
    settle(cx, window);
    assert!(open(cx));
    set_view(cx, View::Full);
    settle(cx, window);
    assert!(!open(cx));
    set_view(cx, View::Messages);
    settle(cx, window);
    set_view(cx, View::Quiet);
    settle(cx, window);
    assert!(open(cx));
}
