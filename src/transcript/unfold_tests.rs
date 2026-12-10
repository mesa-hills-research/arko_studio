//! A call's long text unfolds in place, up to 2,500 lines, and its last
//! line folds it again. A longer one opens in a window.

use arko::remote::{Delivery, Feed, Kind, Source};
use gpui_kit::component::WindowExt as _;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, TestAppContext};

use super::find::Place;
use super::model::RowKey;
use super::tests::{call, item_ids, open, result, settle, start};
use super::{AgentFilter, TranscriptView};

/// A command whose output has `lines` lines, open in a window 600 px tall.
fn opened(cx: &mut TestAppContext, lines: usize) -> (AnyWindowHandle, Entity<TranscriptView>, u64) {
    start(cx);
    let feed = Feed::new("main");
    feed.user("Build it", Source::App, Delivery::Turn);
    feed.turn_started();
    let id = call(&feed, "main", "shell", &[("command", "cargo build".into())]);
    // (The first line, its exit code, goes on the call's line.)
    let output: String = std::iter::once("exit code 0\n".to_string())
        .chain((1..=lines).map(|n| format!("line {n}\n")))
        .collect();
    result(&feed, "main", id, "shell", &output);
    feed.turn_ended("1 s", None);
    let (window, view) = open(cx, &feed, AgentFilter::Main, 600.);
    let id = item_ids(&feed)
        .into_iter()
        .find(|(_, kind)| *kind == Kind::Call)
        .unwrap()
        .0;
    view.update(cx, |view, cx| view.set_expanded(id, true, cx));
    settle(cx, window);
    (window, view, id)
}

/// Scrolls the call's door into view, as a reader who reads there.
fn to_door(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    view: &Entity<TranscriptView>,
    id: u64,
) {
    view.update(cx, |view, cx| {
        let ix = view
            .rows
            .iter()
            .position(|row| row.key == RowKey::Call(id))
            .unwrap();
        let height = view.list.height(ix).unwrap();
        view.list.read_at(ix, height - gpui_kit::px(300.));
        cx.notify();
    });
    settle(cx, window);
}

/// Clicks the door under the call's output.
fn click_door(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    view: &Entity<TranscriptView>,
    id: u64,
) {
    to_door(cx, window, view, id);
    cx.update_window(window, |_, window, cx| window.click(("all-output", id), cx))
        .unwrap();
    settle(cx, window);
}

/// The lines the call's output shows.
fn shown_lines(cx: &mut TestAppContext, view: &Entity<TranscriptView>, id: u64) -> usize {
    cx.read(|cx| {
        let view = view.read(cx);
        let plans = view.plans.borrow();
        plans[&(id, Place::Output)].source.lines().count()
    })
}

/// The call's row's top, and its height measured and estimated (as a row
/// not drawn yet is, without its texts' plans).
fn row(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    view: &Entity<TranscriptView>,
    id: u64,
) -> (f32, f32, f32) {
    let top = cx
        .update_window(window, |_, window, _| {
            f32::from(
                window
                    .find(super::row::element_id(RowKey::Call(id)))
                    .bounds()
                    .origin
                    .y,
            )
        })
        .unwrap();
    cx.read(|cx| {
        let view = view.read(cx);
        let ix = view
            .rows
            .iter()
            .position(|row| row.key == RowKey::Call(id))
            .unwrap();
        let state = view.list.handle();
        let measured = f32::from(state.bounds_for_item(ix).unwrap().size.height);
        let width = f32::from(state.viewport_bounds().size.width);
        view.plans.borrow_mut().clear();
        let metrics = view.metrics.clone().unwrap();
        (
            top,
            measured,
            view.row_height(view.rows[ix], width, &metrics, cx),
        )
    })
}

/// The door under 100 lines unfolds the rest in place, the row's top
/// staying where it is, and the line at its end folds it to its first 40
/// again. The row is estimated at the height it draws either way.
#[gpui_kit::test]
fn a_long_output_unfolds_in_place_and_its_last_line_folds_it(cx: &mut TestAppContext) {
    let (window, view, id) = opened(cx, 100);
    assert_eq!(shown_lines(cx, &view, id), 40);
    to_door(cx, window, &view, id);
    let (top, measured, estimated) = row(cx, window, &view, id);
    assert!((measured - estimated).abs() <= 1., "{measured} {estimated}");
    cx.update_window(window, |_, window, cx| window.click(("all-output", id), cx))
        .unwrap();
    settle(cx, window);
    assert!(cx.read(|cx| view.read(cx).unfolded(id, Place::Output)));
    assert_eq!(shown_lines(cx, &view, id), 100);
    let (unfolded_top, unfolded, estimated) = row(cx, window, &view, id);
    assert_eq!(unfolded_top, top);
    assert!(unfolded > measured + 50. * 16., "{unfolded} {measured}");
    assert!((unfolded - estimated).abs() <= 1., "{unfolded} {estimated}");
    // The line at its end.
    click_door(cx, window, &view, id);
    assert!(!cx.read(|cx| view.read(cx).unfolded(id, Place::Output)));
    assert_eq!(shown_lines(cx, &view, id), 40);
}

/// 2,500 lines unfold in place.
#[gpui_kit::test]
fn an_output_of_2500_lines_unfolds_in_place(cx: &mut TestAppContext) {
    let (window, view, id) = opened(cx, 2_500);
    click_door(cx, window, &view, id);
    assert!(cx.read(|cx| view.read(cx).unfolded(id, Place::Output)));
    assert_eq!(shown_lines(cx, &view, id), 2_500);
    let has_dialog = cx
        .update_window(window, |_, window, cx| window.has_active_dialog(cx))
        .unwrap();
    assert!(!has_dialog);
}

/// 2,501 lines open in a window.
#[gpui_kit::test]
fn an_output_over_2500_lines_opens_in_a_window(cx: &mut TestAppContext) {
    let (window, view, id) = opened(cx, 2_501);
    click_door(cx, window, &view, id);
    assert!(!cx.read(|cx| view.read(cx).unfolded(id, Place::Output)));
    assert_eq!(shown_lines(cx, &view, id), 40);
    let has_dialog = cx
        .update_window(window, |_, window, cx| window.has_active_dialog(cx))
        .unwrap();
    assert!(has_dialog);
}
