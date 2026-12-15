//! Tests hanging indents for long lines in call output, file contents, and
//! scripts displayed in the window.

use arko::remote::{Delivery, Feed, Kind, Source};
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AppContext as _, Point, TestAppContext, px};

use super::AgentFilter;
use super::find::Place;
use super::tests::{call, item_ids, open, result, settle, start};

/// The ids of the calls in `feed`.
fn calls(feed: &Feed) -> Vec<u64> {
    item_ids(feed)
        .into_iter()
        .filter(|(_, kind)| *kind == Kind::Call)
        .map(|(id, _)| id)
        .collect()
}

/// Checks a long line of command output indented by four spaces.
/// Continuation rows align with the indent and the card height matches the
/// rows. Copying the entire output preserves the line as the command wrote
/// it.
#[gpui_kit::test]
fn a_long_output_line_hangs_at_its_indent_and_copies_whole(cx: &mut TestAppContext) {
    start(cx);
    let feed = Feed::new("main");
    feed.user("Build it", Source::App, Delivery::Turn);
    feed.turn_started();
    let words = "the parser keeps the block open while text streams in ".repeat(4);
    let line = format!("    {}", words.trim_end());
    let output = format!("exit code 0\nwarning: unused\n{line}");
    let id = call(&feed, "main", "shell", &[("command", "cargo build".into())]);
    result(&feed, "main", id, "shell", &output);
    feed.turn_ended("1 s", None);
    let (window, view) = open(cx, &feed, AgentFilter::Main, 600.);
    let id = calls(&feed)[0];
    view.update(cx, |view, cx| view.set_expanded(id, true, cx));
    settle(cx, window);
    let (shown, plan, line_height) = cx.read(|cx| {
        let view = view.read(cx);
        let plans = view.plans.borrow();
        let planned = plans.get(&(id, Place::Output)).expect("drawn with a plan");
        (
            planned.source.to_string(),
            planned.plan.clone(),
            view.metrics.as_ref().unwrap().line_mono,
        )
    });
    assert!(shown.ends_with(&line), "{shown:?}");
    let drawn = plan.drawn.to_string();
    let rows: Vec<&str> = drawn.lines().collect();
    assert!(rows.len() > 3, "{rows:?}");
    // The output's first lines, then the long one's rows, each after the
    // first under its four spaces.
    for row in &rows[3..] {
        assert!(
            row.starts_with("    ") && !row.starts_with("     "),
            "{row:?}"
        );
    }
    assert_eq!(plan.rows, rows.len());
    // The text is as tall as its rows.
    let text = cx
        .update_window(window, |_, window, _| {
            window.find(("call-output", id)).bounds()
        })
        .unwrap();
    let rows_height = plan.rows as f32 * line_height;
    assert!(
        (f32::from(text.size.height) - rows_height).abs() <= 1.,
        "{text:?} {rows_height}"
    );
    // From before its first character to past its last.
    cx.update_window(window, |_, window, cx| {
        let from = text.origin + Point::new(px(1.), px(2.));
        let to = text.origin + Point::new(text.size.width - px(1.), text.size.height - px(2.));
        window.drag(from, to, cx);
        window.press("secondary-c", cx);
    })
    .unwrap();
    let copied = cx
        .read_from_clipboard()
        .and_then(|item| item.text())
        .unwrap_or_default();
    assert_eq!(copied.trim_end(), shown.trim_end());
}

/// A file's long lines go on past their numbers, under their code.
#[gpui_kit::test]
fn a_files_long_lines_hang_under_their_code(cx: &mut TestAppContext) {
    start(cx);
    let feed = Feed::new("main");
    feed.user("Read it", Source::App, Delivery::Turn);
    feed.turn_started();
    let id = call(&feed, "main", "read_file", &[("path", "src/a.rs".into())]);
    let long = "argument, ".repeat(16);
    result(
        &feed,
        "main",
        id,
        "read_file",
        &format!("1 | fn a() {{\n2 |     call({long});\n3 | }}\n"),
    );
    feed.turn_ended("1 s", None);
    let (window, view) = open(cx, &feed, AgentFilter::Main, 600.);
    let id = calls(&feed)[0];
    view.update(cx, |view, cx| view.set_expanded(id, true, cx));
    settle(cx, window);
    let drawn = cx.read(|cx| {
        let view = view.read(cx);
        let plans = view.plans.borrow();
        plans[&(id, Place::Output)].plan.drawn.to_string()
    });
    let rows: Vec<&str> = drawn.lines().collect();
    assert!(rows.len() > 3, "{rows:?}");
    // The line number and two spaces ("2  ") plus four spaces of indentation
    // take seven columns.
    assert!(rows[1].starts_with("2      call("), "{rows:?}");
    for row in &rows[2..rows.len() - 1] {
        assert!(row.starts_with("       a"), "{row:?}");
    }
    assert_eq!(*rows.last().unwrap(), "3  }");
}

/// An emoji of several characters stays whole where a row breaks before
/// it in the app's fonts.
#[cfg(target_os = "linux")]
#[test]
fn a_row_breaks_between_clusters_in_the_apps_fonts() {
    use gpui_kit::component::ActiveTheme as _;
    let mut cx = super::height_tests::real::app();
    cx.update(|cx| {
        let theme = cx.theme();
        let (family, features) = (
            theme.mono_font_family.clone(),
            theme.mono_font_features.clone(),
        );
        let mut widths = super::wrap::Widths::new(family, features, theme.mono_font_size, cx);
        let coder = "\u{1F469}\u{200D}\u{1F4BB}";
        let text = format!("{}{coder}XYZ", "0".repeat(30));
        let width = 30. * widths.of('0') + widths.of('\u{1F469}') + 0.05;
        let plan = super::wrap::Plan::new(&text, width, 0, &mut |c| widths.of_cluster(c));
        assert!(plan.drawn.contains(coder), "{:?}", plan.drawn);
        assert_eq!(plan.rows, 2, "{:?}", plan.drawn);
    });
}
