//! Tests expanding call text in place up to 2,500 lines and collapsing it
//! from the last line. Longer text opens in a separate window.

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
    opened_in(cx, lines, 600.)
}

/// A command whose output has `lines` lines, open in a window `height` px
/// tall.
fn opened_in(
    cx: &mut TestAppContext,
    lines: usize,
    height: f32,
) -> (AnyWindowHandle, Entity<TranscriptView>, u64) {
    opened_ending(cx, lines, height, true, false)
}

/// A command whose output has `lines` lines, open in a window `height` px
/// tall, and the turn's end below it where `ended` says, after a reply
/// longer than the screen where `more` says.
fn opened_ending(
    cx: &mut TestAppContext,
    lines: usize,
    height: f32,
    ended: bool,
    more: bool,
) -> (AnyWindowHandle, Entity<TranscriptView>, u64) {
    start(cx);
    let feed = Feed::new("main");
    feed.user("Build it", Source::App, Delivery::Turn);
    feed.turn_started();
    let id = call(&feed, "main", "shell", &[("command", "cargo build".into())]);
    // The call line includes the exit code from the first line of output.
    let output: String = std::iter::once("exit code 0\n".to_string())
        .chain((1..=lines).map(|n| format!("line {n}\n")))
        .collect();
    result(&feed, "main", id, "shell", &output);
    if more {
        feed.reply(&"More below.\n\n".repeat(40));
    }
    if ended {
        feed.turn_ended("1 s", None);
    }
    let (window, view) = open(cx, &feed, AgentFilter::Main, height);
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

/// Returns the top of the call row, its measured height, and its estimated
/// height. As for undrawn rows, the estimate uses no text layout plans.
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

/// The door's top in the window.
fn door_top(cx: &mut TestAppContext, window: AnyWindowHandle, id: u64) -> f32 {
    cx.update_window(window, |_, window, _| {
        f32::from(window.find(("all-output", id)).bounds().origin.y)
    })
    .unwrap()
}

/// Checks that expanding a 100-line output reveals the remaining lines above
/// the control. The control stays in place and collapses the text back to
/// its first 40 lines without moving. The estimated height matches the drawn
/// height in both states.
#[gpui_kit::test]
fn a_long_output_unfolds_in_place_and_its_last_line_folds_it(cx: &mut TestAppContext) {
    let (window, view, id) = opened(cx, 100);
    assert_eq!(shown_lines(cx, &view, id), 40);
    to_door(cx, window, &view, id);
    let (_, measured, estimated) = row(cx, window, &view, id);
    assert!((measured - estimated).abs() <= 1., "{measured} {estimated}");
    let door = door_top(cx, window, id);
    cx.update_window(window, |_, window, cx| window.click(("all-output", id), cx))
        .unwrap();
    settle(cx, window);
    assert!(cx.read(|cx| view.read(cx).unfolded(id, Place::Output)));
    assert_eq!(shown_lines(cx, &view, id), 100);
    assert_eq!(door_top(cx, window, id), door);
    let (_, unfolded, estimated) = row(cx, window, &view, id);
    assert!(unfolded > measured + 50. * 16., "{unfolded} {measured}");
    assert!((unfolded - estimated).abs() <= 1., "{unfolded} {estimated}");
    // The line at its end, in its place.
    cx.update_window(window, |_, window, cx| window.click(("all-output", id), cx))
        .unwrap();
    settle(cx, window);
    assert!(!cx.read(|cx| view.read(cx).unfolded(id, Place::Output)));
    assert_eq!(shown_lines(cx, &view, id), 40);
    assert_eq!(door_top(cx, window, id), door);
}

/// Checks that the expand control stays in place while following. Additional
/// lines appear above it and the end stays at the bottom edge without a cap.
#[gpui_kit::test]
fn a_followers_door_keeps_its_place_and_the_end(cx: &mut TestAppContext) {
    let (window, view, id) = opened_in(cx, 60, 1000.);
    assert!(cx.read(|cx| view.read(cx).list.followed()));
    let door = door_top(cx, window, id);
    cx.update_window(window, |_, window, cx| window.click(("all-output", id), cx))
        .unwrap();
    settle(cx, window);
    assert_eq!(shown_lines(cx, &view, id), 60);
    assert_eq!(door_top(cx, window, id), door);
    cx.read(|cx| {
        let view = view.read(cx);
        assert!(view.list.followed() && view.list.end_shows());
        assert_eq!(view.list.cap(), None);
        assert_eq!(view.new_below(), None);
    });
}

/// The door of a call whose row runs past the bottom edge keeps its place
/// too, by the height its row is estimated to grow by.
#[gpui_kit::test]
fn a_door_at_the_end_keeps_its_place(cx: &mut TestAppContext) {
    let (window, view, id) = opened_ending(cx, 100, 600., false, false);
    // (The row's end, and the row under it, just below the bottom edge.)
    view.update(cx, |view, cx| {
        let ix = view
            .rows
            .iter()
            .position(|row| row.key == RowKey::Call(id))
            .unwrap();
        let height = view.list.height(ix).unwrap();
        let screen = view.list.viewport_height();
        view.list.read_at(ix, height - screen + gpui_kit::px(1.));
        cx.notify();
    });
    settle(cx, window);
    let door = door_top(cx, window, id);
    for unfolded in [true, false] {
        cx.update_window(window, |_, window, cx| window.click(("all-output", id), cx))
            .unwrap();
        settle(cx, window);
        assert_eq!(
            cx.read(|cx| view.read(cx).unfolded(id, Place::Output)),
            unfolded
        );
        let now = door_top(cx, window, id);
        assert!((now - door).abs() <= 1., "{now} {door}");
    }
}

/// A door whose top is above the screen, clicked where it shows, keeps its
/// place too.
#[gpui_kit::test]
fn a_door_cut_at_the_top_keeps_its_place(cx: &mut TestAppContext) {
    let (window, view, id) = opened_ending(cx, 100, 600., true, true);
    to_door(cx, window, &view, id);
    let door = cx
        .update_window(window, |_, window, _| {
            window.find(("all-output", id)).bounds()
        })
        .unwrap();
    let viewport = cx.read(|cx| view.read(cx).list.viewport_bounds());
    view.update(cx, |view, cx| {
        view.list
            .scroll_by(door.top() - viewport.top() + gpui_kit::px(4.));
        cx.notify();
    });
    settle(cx, window);
    let door = cx
        .update_window(window, |_, window, _| {
            window.find(("all-output", id)).bounds()
        })
        .unwrap();
    assert!(door.top() < viewport.top() && door.bottom() > viewport.top());
    cx.update_window(window, |_, window, cx| {
        let at = gpui_kit::point(gpui_kit::px(10.), door.size.height - gpui_kit::px(2.));
        window.click_at(("all-output", id), at, cx)
    })
    .unwrap();
    settle(cx, window);
    assert!(cx.read(|cx| view.read(cx).unfolded(id, Place::Output)));
    assert_eq!(door_top(cx, window, id), f32::from(door.top()));
}

/// Checks that a long script initially appears plain when expanded.
/// Highlighting runs off the window thread and the colours appear without
/// shifting the layout. The preview lines get their colours as they draw.
#[gpui_kit::test]
fn long_code_unfolds_plain_and_takes_its_colours_after(cx: &mut TestAppContext) {
    use arko_agents::AgentEvent;
    start(cx);
    let feed = Feed::new("main");
    feed.user("Run it", Source::App, Delivery::Turn);
    feed.turn_started();
    let code: String = (1..=400)
        .map(|n| format!("const value_{n} = {n}; // the {n}th\n"))
        .collect();
    assert!(code.len() > 8 * 1024);
    let id = uuid::Uuid::new_v4();
    let parameters = serde_json::json!({ "code": code, "purpose": "count" });
    let send = |event| feed.event(&super::tests::event("main", event), None);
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
        output: "400".into(),
        receipt: None,
    });
    feed.turn_ended("1 s", None);
    let (window, view) = open(cx, &feed, AgentFilter::Main, 600.);
    let id = item_ids(&feed)
        .into_iter()
        .find(|(_, kind)| *kind == Kind::Call)
        .unwrap()
        .0;
    view.update(cx, |view, cx| view.set_expanded(id, true, cx));
    settle(cx, window);
    let coloured = |cx: &mut TestAppContext| {
        cx.read(|cx| {
            view.read(cx)
                .coloured
                .borrow()
                .get(&(id, Place::Code))
                .map(|coloured| coloured.styles().is_some_and(|styles| !styles.is_empty()))
        })
    };
    // (Its first lines' colours came as they drew.)
    assert_eq!(coloured(cx), None);
    view.update(cx, |view, cx| view.unfold(id, Place::Code, true, cx));
    cx.update_window(window, |_, window, cx| window.render_frame(cx))
        .unwrap();
    assert_eq!(coloured(cx), Some(false));
    let height = |cx: &mut TestAppContext| {
        cx.read(|cx| {
            let view = view.read(cx);
            let ix = view
                .rows
                .iter()
                .position(|row| row.key == RowKey::Call(id))
                .unwrap();
            view.list.height(ix)
        })
    };
    let plain = height(cx);
    settle(cx, window);
    assert_eq!(coloured(cx), Some(true));
    assert_eq!(height(cx), plain);
}

/// The colours of long texts go with their unfolding, and few are kept of
/// those still unfolded, those drawn last.
#[gpui_kit::test]
fn few_long_texts_keep_their_colours(cx: &mut TestAppContext) {
    use arko_agents::AgentEvent;
    start(cx);
    let feed = Feed::new("main");
    feed.user("Run them", Source::App, Delivery::Turn);
    feed.turn_started();
    for run in 0..6 {
        let code: String = (1..=400)
            .map(|n| format!("const run_{run}_value_{n} = {n};\n"))
            .collect();
        let id = uuid::Uuid::new_v4();
        let parameters = serde_json::json!({ "code": code, "purpose": "count" });
        let send = |event| feed.event(&super::tests::event("main", event), None);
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
            output: "400".into(),
            receipt: None,
        });
    }
    feed.turn_ended("1 s", None);
    let (window, view) = open(cx, &feed, AgentFilter::Main, 600.);
    let calls: Vec<u64> = item_ids(&feed)
        .into_iter()
        .filter(|(_, kind)| *kind == Kind::Call)
        .map(|(id, _)| id)
        .collect();
    let kept = |cx: &mut TestAppContext| cx.read(|cx| view.read(cx).coloured.borrow().len());
    for open in [true, false] {
        for &id in &calls {
            view.update(cx, |view, cx| {
                view.set_expanded(id, true, cx);
                view.unfold(id, Place::Code, open, cx);
                let ix = view
                    .rows
                    .iter()
                    .position(|row| row.key == RowKey::Call(id))
                    .unwrap();
                view.list.read_at(ix, gpui_kit::px(0.));
                cx.notify();
            });
            settle(cx, window);
            assert!(kept(cx) <= 4, "{} kept", kept(cx));
        }
    }
    assert_eq!(kept(cx), 0);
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

/// Checks that a 200-line output laid out in 64-line chunks copies as one
/// text. Covers copying the entire output and a selection across a chunk
/// boundary.
#[gpui_kit::test]
fn an_unfolded_output_copies_across_its_parts(cx: &mut TestAppContext) {
    let (window, view, id) = opened_in(cx, 200, 6000.);
    view.update(cx, |view, cx| view.unfold(id, Place::Output, true, cx));
    settle(cx, window);
    let source = cx.read(|cx| {
        let view = view.read(cx);
        let plans = view.plans.borrow();
        plans[&(id, Place::Output)].source.to_string()
    });
    assert_eq!(source.lines().count(), 200);
    let text = cx
        .update_window(window, |_, window, _| {
            window.find(("call-output", id)).bounds()
        })
        .unwrap();
    let line = text.size.height / 200.;
    let copy = |cx: &mut TestAppContext, from: f32, to: f32| {
        cx.update_window(window, |_, window, cx| {
            let at = |row: f32| text.origin + gpui_kit::point(gpui_kit::px(1.), line * row);
            window.drag(at(from), at(to), cx);
            window.press("secondary-c", cx);
        })
        .unwrap();
        cx.read_from_clipboard()
            .and_then(|item| item.text())
            .unwrap_or_default()
    };
    // From the start of line 61 to the start of line 71, across the end of
    // the first part.
    let copied = copy(cx, 60.5, 70.5);
    assert_eq!(
        copied,
        "line 61\nline 62\nline 63\nline 64\nline 65\nline 66\nline 67\nline 68\nline 69\nline 70\n"
    );
    // All of it, from its start to past its end.
    let copied = cx
        .update_window(window, |_, window, cx| {
            let from = text.origin + gpui_kit::point(gpui_kit::px(1.), gpui_kit::px(2.));
            let to = text.origin
                + gpui_kit::point(
                    text.size.width - gpui_kit::px(1.),
                    text.size.height - gpui_kit::px(2.),
                );
            window.drag(from, to, cx);
            window.press("secondary-c", cx);
        })
        .map(|_| {
            cx.read_from_clipboard()
                .and_then(|item| item.text())
                .unwrap_or_default()
        })
        .unwrap();
    assert_eq!(copied.trim_end(), source.trim_end());
}
