//! The rows of the table of inputs against the reader's states (DESIGN.md
//! section 9) in Studio's window, at pixel ratios 1, 1.25, 1.5 and 2, with
//! moves in device pixels. Following leaves blank below a shorter end and
//! moves no line down, a scroll up that moves a line reads, a scroll down
//! that leaves the end in sight follows, End, Esc, the marker and sending
//! follow again, a press holds the view, a fold keeps the clicked line on its
//! device pixel row, what opens and closes puts every line back, another
//! view keeps the reader's block, and the marker counts the lines below the
//! bottom edge the reader hasn't seen.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;

use gpui_kit::base::TextSelection;
use gpui_kit::{TouchEvent, TouchId, TouchPhase};

use super::*;
use crate::transcript::list::{Cap, Fold, Marker};

const SIZE: (f32, f32) = (900., 640.);

thread_local! {
    /// Whether each frame drawn is checked as the reader at random checks
    /// it, and what the reader did up to it.
    static CHECKED: Cell<bool> = const { Cell::new(false) };
    static FRAME: RefCell<String> = const { RefCell::new(String::new()) };
}

/// Each tracked line of the last frame, by its id, with its device row.
fn rows(run: &Run) -> HashMap<String, i32> {
    let last = run.last.as_ref().expect("a frame was drawn");
    ids(&last.lines)
        .into_iter()
        .map(|(id, ix)| (id, last.lines[ix].row))
        .collect()
}

/// The lines both frames show that moved, from where to where.
fn moved(before: &HashMap<String, i32>, after: &HashMap<String, i32>) -> Vec<(String, i32, i32)> {
    before
        .iter()
        .filter_map(|(id, from)| {
            let to = *after.get(id)?;
            (to != *from).then(|| (id.clone(), *from, to))
        })
        .collect()
}

impl Run<'_> {
    /// Draws the frames a change makes until they stop changing.
    fn calm(&mut self) {
        for _ in 0..4 {
            self.draw();
            let shot = self.shot();
            let same = self
                .last
                .as_ref()
                .is_some_and(|last| last.lines == shot.lines);
            self.last = Some(shot);
            if CHECKED.with(Cell::get) {
                self.check_frame();
            }
            if same {
                break;
            }
        }
    }

    /// Checks the frame just drawn as the reader at random does: a follower
    /// that nothing holds or caps has the end on the bottom edge, or all of
    /// the transcript on the screen, with no marker, and a cap stands only
    /// on a fold that's open, with the end off the screen.
    fn check_frame(&mut self) {
        let at = FRAME.with(|frame| frame.borrow().clone());
        if self.held() {
            return;
        }
        match self.cap() {
            Some(cap) => {
                assert!(self.following(), "{at}: a reader is capped");
                assert!(
                    self.cap_open(),
                    "{at}: {cap:?} stands on a fold that closed"
                );
                assert!(!self.end_shows(), "{at}: {cap:?} with the end in sight");
            }
            None if self.following() => {
                let (shows, blank) = (self.end_shows(), self.blank());
                let last = self.last.clone().unwrap();
                assert!(
                    shows && (blank <= 1 || last.start),
                    "{at}: a follower left behind, blank {blank}\n{}",
                    last.render(&last)
                );
                assert_eq!(self.marker(), None, "{at}");
            }
            None => {}
        }
    }

    fn following(&mut self) -> bool {
        let transcript = self.transcript().expect("the transcript shows");
        self.cx.update(|cx| transcript.read(cx).is_following(cx))
    }

    fn marker(&mut self) -> Option<Marker> {
        let transcript = self.transcript().expect("the transcript shows");
        self.cx.update(|cx| transcript.read(cx).new_below())
    }

    fn blank(&self) -> i32 {
        self.last.as_ref().map_or(0, |last| last.blank)
    }

    /// A reply of `n` paragraphs at the end, streamed whole.
    fn reply_of(&mut self, n: usize) {
        for _ in 0..n {
            let text = format!("{}\n\n", self.some(12, 10));
            say(&self.feed, "main", &text);
        }
        self.calm();
    }

    /// The wheel by `dy` device pixels, up when positive.
    fn wheel_device(&mut self, dy: f32) {
        let scale = self.scale;
        self.wheel(dy / scale);
        self.calm();
    }

    /// The left button down (`true`) or up at `at`, the `clicks`th press of
    /// a click.
    fn press(&mut self, at: Point<Pixels>, down: bool, clicks: usize) {
        self.cx
            .update_window(self.window, |_, window, cx| {
                let event = if down {
                    MouseDownEvent {
                        button: MouseButton::Left,
                        position: at,
                        modifiers: Modifiers::default(),
                        click_count: clicks,
                        first_mouse: false,
                    }
                    .to_platform_input()
                } else {
                    MouseUpEvent {
                        button: MouseButton::Left,
                        position: at,
                        modifiers: Modifiers::default(),
                        click_count: clicks,
                    }
                    .to_platform_input()
                };
                window.dispatch_event(event, cx);
            })
            .unwrap();
    }

    /// The left button down (`true`) or up at `at` with Shift held.
    fn shift_press(&mut self, at: Point<Pixels>, down: bool) {
        let modifiers = Modifiers {
            shift: true,
            ..Modifiers::default()
        };
        self.cx
            .update_window(self.window, |_, window, cx| {
                let event = if down {
                    MouseDownEvent {
                        button: MouseButton::Left,
                        position: at,
                        modifiers,
                        click_count: 1,
                        first_mouse: false,
                    }
                    .to_platform_input()
                } else {
                    MouseUpEvent {
                        button: MouseButton::Left,
                        position: at,
                        modifiers,
                        click_count: 1,
                    }
                    .to_platform_input()
                };
                window.dispatch_event(event, cx);
            })
            .unwrap();
    }

    /// A finger at `at`, in the phase `phase`.
    fn touch(&mut self, at: Point<Pixels>, phase: TouchPhase) {
        self.cx
            .update_window(self.window, |_, window, cx| {
                window.dispatch_event(
                    TouchEvent {
                        id: TouchId(1),
                        phase,
                        position: at,
                        ..TouchEvent::default()
                    }
                    .to_platform_input(),
                    cx,
                );
            })
            .unwrap();
    }

    fn drag_to(&mut self, at: Point<Pixels>) {
        self.cx
            .update_window(self.window, |_, window, cx| {
                window.dispatch_event(
                    MouseMoveEvent {
                        position: at,
                        pressed_button: Some(MouseButton::Left),
                        modifiers: Modifiers::default(),
                    }
                    .to_platform_input(),
                    cx,
                );
            })
            .unwrap();
    }

    /// A point on the transcript's text, in logical pixels.
    fn on_text(&self) -> Point<Pixels> {
        let last = self.last.as_ref().expect("a frame was drawn");
        let line = &last.lines[last.lines.len() / 2];
        point(
            px((line.x + 20) as f32 / self.scale),
            px((line.row - 4) as f32 / self.scale),
        )
    }

    /// Blank below the end in sight of a reader, who read with the end a
    /// device pixel below the bottom edge as "Working…" showed there, and
    /// the end then got shorter as it went.
    fn blank_while_reading(&mut self) {
        self.working_shows();
        self.wheel_device(1.);
        assert!(!self.following(), "a device pixel up reads");
        self.working_goes();
        if self.blank() == 0 {
            panic!(
                "the end got shorter with no blank below it\n{}",
                self.last
                    .as_ref()
                    .unwrap()
                    .render(self.last.as_ref().unwrap())
            );
        }
    }

    /// A command at the end with `lines` lines of output, its item and the
    /// id of its line's toggle.
    fn command(&mut self, lines: usize) -> (u64, ElementId) {
        let command = format!("cargo test {}", self.words(1));
        let id = call(&self.feed, "main", "shell", &[("command", command.into())]);
        let output: Vec<String> = (0..lines)
            .map(|_| format!("{} ok", self.words(2)))
            .collect();
        result(
            &self.feed,
            "main",
            id,
            "shell",
            &format!("exit code 0, 1.0 s\n{}", output.join("\n")),
        );
        self.calm();
        let item = super::super::tests::item_ids(&self.feed)
            .into_iter()
            .rev()
            .find(|(_, kind)| *kind == arko::remote::Kind::Call)
            .map(|(id, _)| id)
            .expect("the call shows");
        (item, ElementId::from(("call-toggle", item)))
    }

    /// Clicks the toggle `id` and draws what it makes.
    fn toggle_it(&mut self, id: &ElementId) {
        let at = self.toggle_at(id).expect("the toggle shows");
        self.click(at);
        self.calm();
    }

    fn end_shows(&mut self) -> bool {
        let transcript = self.transcript().expect("the transcript shows");
        self.cx.update(|cx| transcript.read(cx).list.end_shows())
    }

    fn cap(&mut self) -> Option<Cap> {
        let transcript = self.transcript().expect("the transcript shows");
        self.cx.update(|cx| transcript.read(cx).list.cap())
    }

    /// The row at the top of the screen, and how far into it the top edge
    /// is.
    fn top(&mut self) -> (RowKey, Pixels) {
        let transcript = self.transcript().expect("the transcript shows");
        self.cx.update(|cx| {
            let view = transcript.read(cx);
            let top = view.list.top();
            (view.rows[top.item_ix].key, top.offset_in_item)
        })
    }

    /// A short line of the reply, after which the agent pauses and
    /// "Working…" shows below it.
    fn working_shows(&mut self) {
        let text = format!("\n\n{}", self.words(2));
        say(&self.feed, "main", &text);
        self.calm();
        self.wait(2_500);
        self.calm();
    }

    /// The end gets shorter as "Working…" goes, when the reply's line goes
    /// on with a word.
    fn working_goes(&mut self) {
        let more = format!(" {}", self.words(1));
        say(&self.feed, "main", &more);
        self.calm();
    }
}

/// Runs `test` at every pixel ratio.
fn each_scale(test: impl Fn(f32)) {
    for scale in SCALES {
        test(scale);
    }
}

/// Following, the end stays on the bottom edge: when "Working…" goes and
/// the end gets shorter, every line comes down by the space it lost, and no
/// blank shows below the end while rows are hidden above. Reading with the
/// end in sight, the lines stay and blank opens below the end, and a scroll
/// down follows and brings the end down to the bottom edge, every line with
/// it.
#[test]
fn a_followers_end_stays_on_the_bottom_edge_as_it_gets_shorter() {
    each_scale(|scale| {
        let mut meter = Meter::default();
        let mut run = Run::with_history(0, (SIZE, scale), 4, &mut meter);
        run.feed
            .user("Please w9001 w9002", Source::App, Delivery::Turn);
        run.feed.turn_started();
        run.reply_of(3);
        // "Working…" shows, then goes as the text goes on.
        run.working_shows();
        let before = rows(&run);
        run.working_goes();
        assert!(run.following(), "at {scale}");
        assert_eq!(run.blank(), 0, "at {scale}");
        assert!(run.end_shows(), "at {scale}");
        let down = moved(&before, &rows(&run));
        assert!(
            !down.is_empty() && down.iter().all(|(_, from, to)| to > from),
            "at {scale}: {down:?}"
        );
        assert_eq!(run.marker(), None, "at {scale}");
        // Reading with the end in sight, blank opens below it.
        run.blank_while_reading();
        let read = rows(&run);
        // A scroll down follows, and the end comes down to the bottom edge.
        run.wheel_device(-30.);
        assert!(run.following(), "at {scale}");
        assert_eq!(run.blank(), 0, "at {scale}");
        let down = moved(&read, &rows(&run));
        assert!(
            !down.is_empty() && down.iter().all(|(_, from, to)| to > from),
            "at {scale}: {down:?}"
        );
    });
}

/// Rule 5 and row 1: a scroll up of a device pixel reads, output then goes
/// below the lines, and the marker counts the lines that came below the
/// bottom edge, rounded up (rule 8, PX9). Rows 4 and 6: End and the marker
/// follow again with the end on the bottom edge.
#[test]
fn a_scroll_up_reads_and_the_marker_counts_only_lines_below() {
    each_scale(|scale| {
        let mut meter = Meter::default();
        let mut run = Run::with_history(1, (SIZE, scale), 6, &mut meter);
        run.feed.user("Please w9101", Source::App, Delivery::Turn);
        run.feed.turn_started();
        run.reply_of(2);
        assert!(run.following());
        run.wheel_device(1.);
        assert!(!run.following(), "a device pixel up reads, at {scale}");
        let read = rows(&run);
        run.reply_of(2);
        assert!(moved(&read, &rows(&run)).is_empty(), "at {scale}");
        let Some(Marker::New(lines)) = run.marker() else {
            panic!("at {scale}: no count, {:?}", run.marker());
        };
        assert!(lines >= 2, "at {scale}: {lines}");
        // The same count in the next frame, once the rows are measured.
        run.calm();
        assert_eq!(run.marker(), Some(Marker::New(lines)), "at {scale}");
        // End follows at the end, with the blank closed.
        let transcript = run.transcript().unwrap();
        run.cx
            .update(|cx| transcript.update(cx, |view, cx| view.scroll_to_end(cx)));
        run.calm();
        assert!(run.following(), "at {scale}");
        assert_eq!(run.blank(), 0, "at {scale}");
        assert_eq!(run.marker(), None, "at {scale}");
    });
}

/// A fold a reader closes with the end in sight leaves no blank below the
/// end while rows are hidden above. Every line comes down by the blank it
/// would leave, and the reader reads on.
#[test]
fn a_fold_a_reader_closes_leaves_no_blank_below_the_end() {
    each_scale(|scale| {
        let mut meter = Meter::default();
        let mut run = Run::with_history(0, (SIZE, scale), 4, &mut meter);
        run.feed.user("Please w9211", Source::App, Delivery::Turn);
        run.feed.turn_started();
        run.reply_of(2);
        let (_, toggle) = run.command(8);
        run.toggle_it(&toggle);
        run.wheel_device(1.);
        assert!(!run.following(), "at {scale}");
        let before = rows(&run);
        run.toggle_it(&toggle);
        assert!(!run.following(), "at {scale}");
        assert_eq!(run.blank(), 0, "at {scale}");
        assert!(run.end_shows(), "at {scale}");
        // (The session's words. "Working…" at the end comes up by the
        // device pixel the reader scrolled.)
        let down: Vec<_> = moved(&before, &rows(&run))
            .into_iter()
            .filter(|(id, _, _)| id.starts_with("w:"))
            .collect();
        assert!(
            !down.is_empty() && down.iter().all(|(_, from, to)| to > from),
            "at {scale}: {down:?}"
        );
    });
}

/// Row 4 and 5: Esc follows, and brings the end down to the bottom edge
/// from where blank showed below it.
#[test]
fn esc_follows_from_where_the_end_shows() {
    each_scale(|scale| {
        let mut meter = Meter::default();
        let mut run = Run::with_history(0, (SIZE, scale), 4, &mut meter);
        run.feed.user("Please w9201", Source::App, Delivery::Turn);
        run.feed.turn_started();
        run.reply_of(2);
        run.blank_while_reading();
        let transcript = run.transcript().unwrap();
        run.cx
            .update(|cx| transcript.update(cx, |view, cx| view.follow_here(cx)));
        run.calm();
        assert!(run.following(), "at {scale}");
        assert_eq!(run.blank(), 0, "at {scale}");
        assert!(run.end_shows(), "at {scale}");
    });
}

/// How a press in the transcript goes.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Pressed {
    Click,
    /// A drag this far to the right, in logical pixels.
    Drag(f32),
    Double,
    Triple,
    /// A click, then a Shift-click this far to the right.
    Shift(f32),
    /// A finger held down until the long press selects a word.
    Long,
}

/// Rows 10 and 13: a press holds the view, output goes below the held
/// lines, and a plain click by a follower goes to the end at its release.
/// Row 14: a press that makes a selection reads, so the selection stays
/// where it is as output comes. That is a drag, even one of a few pixels
/// over one glyph, a double or triple click, a Shift-click and a long
/// press.
#[test]
fn a_press_holds_the_view_and_a_plain_click_catches_up() {
    each_scale(|scale| {
        for pressed in [
            Pressed::Click,
            Pressed::Drag(40.),
            Pressed::Drag(5.),
            Pressed::Double,
            Pressed::Triple,
            Pressed::Shift(50.),
            Pressed::Long,
        ] {
            let mut meter = Meter::default();
            let mut run = Run::with_history(0, (SIZE, scale), 6, &mut meter);
            run.feed.user("Please w9301", Source::App, Delivery::Turn);
            run.feed.turn_started();
            run.reply_of(1);
            let at = run.on_text();
            let clicks = match pressed {
                Pressed::Double => 2,
                Pressed::Triple => 3,
                _ => 1,
            };
            for click in 1..clicks {
                run.press(at, true, click);
                run.press(at, false, click);
            }
            let to = match pressed {
                Pressed::Drag(by) | Pressed::Shift(by) => point(at.x + px(by), at.y),
                _ => at,
            };
            match pressed {
                Pressed::Shift(_) => {
                    run.press(at, true, 1);
                    run.press(at, false, 1);
                    run.shift_press(to, true);
                }
                // (The kit takes a touch held this long for a long press,
                // which holds the view from there.)
                Pressed::Long => {
                    run.touch(at, TouchPhase::Started);
                    run.wait(800);
                }
                _ => run.press(at, true, clicks),
            }
            run.calm();
            let held = rows(&run);
            run.reply_of(3);
            assert!(
                moved(&held, &rows(&run)).is_empty(),
                "held, at {scale}, {pressed:?}"
            );
            if let Pressed::Drag(_) = pressed {
                run.drag_to(to);
            }
            match pressed {
                Pressed::Shift(_) => run.shift_press(to, false),
                Pressed::Long => run.touch(at, TouchPhase::Ended),
                _ => run.press(to, false, clicks),
            }
            run.calm();
            let selected = run
                .cx
                .update_window(run.window, |_, window, cx| {
                    TextSelection::selected_text(window, cx)
                })
                .unwrap();
            if pressed != Pressed::Click && pressed != Pressed::Drag(5.) {
                assert!(!selected.is_empty(), "at {scale}, {pressed:?}");
            }
            let selects = !selected.is_empty();
            assert_eq!(
                run.following(),
                !selects,
                "at {scale}, {pressed:?}, {selected:?}"
            );
            if selects {
                assert!(
                    moved(&held, &rows(&run)).is_empty(),
                    "the selection stays, at {scale}, {pressed:?}"
                );
                run.reply_of(2);
                assert!(
                    moved(&held, &rows(&run)).is_empty(),
                    "the selection stays as output comes, at {scale}, {pressed:?}"
                );
            } else {
                assert_eq!(run.blank(), 0, "the click caught up, at {scale}");
                assert_eq!(run.marker(), None, "at {scale}");
                run.reply_of(2);
                assert!(run.end_shows(), "at {scale}");
            }
        }
    });
}

/// A touch the platform cancels before it's a tap, a pan or a long press
/// never says it ended, so it never holds the view, and the follower goes
/// on following.
#[test]
fn a_touch_cancelled_before_its_gesture_holds_nothing() {
    let mut meter = Meter::default();
    let mut run = Run::with_history(0, (SIZE, 1.), 6, &mut meter);
    run.feed.user("Please w9321", Source::App, Delivery::Turn);
    run.feed.turn_started();
    run.reply_of(1);
    let at = run.on_text();
    run.touch(at, TouchPhase::Started);
    run.touch(at, TouchPhase::Cancelled);
    for _ in 0..3 {
        run.reply_of(2);
        run.wait(1_000);
        assert!(run.following());
        assert!(run.end_shows());
        assert_eq!(run.marker(), None);
    }
}

/// A drag that selects the same word again, elsewhere, after End followed
/// with the first selection left standing, reads too.
#[test]
fn a_drag_that_selects_the_same_word_again_reads() {
    let mut meter = Meter::default();
    let mut run = Run::with_history(0, (SIZE, 1.), 4, &mut meter);
    run.feed.user("Please w9311", Source::App, Delivery::Turn);
    run.feed.turn_started();
    say(&run.feed, "main", "twice\n\ntwice\n\n");
    run.reply_of(1);
    let words: Vec<Point<Pixels>> = run
        .last
        .as_ref()
        .unwrap()
        .lines
        .iter()
        .filter(|line| line.text.trim() == "twice")
        .map(|line| point(px(line.x as f32 + 1.), px(line.row as f32 - 4.)))
        .collect();
    assert_eq!(words.len(), 2, "{:?}", run.last.as_ref().unwrap().lines);
    let select = |run: &mut Run, at: Point<Pixels>| {
        let to = point(at.x + px(80.), at.y);
        run.press(at, true, 1);
        run.drag_to(to);
        run.press(to, false, 1);
        run.calm();
        run.cx
            .update_window(run.window, |_, window, cx| {
                TextSelection::selected_text(window, cx)
            })
            .unwrap()
    };
    let first = select(&mut run, words[0]);
    assert!(!run.following());
    let transcript = run.transcript().unwrap();
    run.cx
        .update(|cx| transcript.update(cx, |view, cx| view.scroll_to_end(cx)));
    run.calm();
    assert!(run.following());
    let second = select(&mut run, words[1]);
    assert_eq!(first, second);
    assert!(!run.following(), "{second:?}");
}

/// Opening a row while following pushes the lines up to keep the end in
/// view. Where its content would push its line above the top, the line
/// stops at the top and the fold caps the view there, with "↓ end" below,
/// while output comes below it. Closing the fold goes to the end, with what
/// came meanwhile.
#[test]
fn a_followers_fold_keeps_the_end_in_view_and_caps_at_its_line() {
    each_scale(|scale| {
        let mut meter = Meter::default();
        let mut run = Run::with_history(0, (SIZE, scale), 4, &mut meter);
        run.feed.user("Please w9701", Source::App, Delivery::Turn);
        run.feed.turn_started();
        run.reply_of(2);
        let (_, short) = run.command(6);
        let before = rows(&run);
        run.toggle_it(&short);
        assert!(run.following(), "at {scale}");
        assert!(run.end_shows(), "at {scale}: the end left the screen");
        assert_eq!(run.marker(), None, "at {scale}");
        assert_eq!(run.cap(), None, "at {scale}");
        let up = moved(&before, &rows(&run));
        assert!(
            !up.is_empty() && up.iter().all(|(_, from, to)| to < from),
            "at {scale}: {up:?}"
        );
        // Taller than the screen, it caps the view at its line.
        let (tall, toggle) = run.command(60);
        run.toggle_it(&toggle);
        assert!(run.following(), "at {scale}");
        assert_eq!(run.top(), (RowKey::Call(tall), px(0.)), "at {scale}");
        assert_eq!(run.cap(), Some(Cap::Fold(Fold::Entry(tall))), "at {scale}");
        assert_eq!(run.marker(), Some(Marker::End), "at {scale}");
        // Output goes below, and the marker counts it.
        let capped = rows(&run);
        run.reply_of(1);
        assert!(moved(&capped, &rows(&run)).is_empty(), "at {scale}");
        assert!(
            matches!(run.marker(), Some(Marker::New(lines)) if lines > 0),
            "at {scale}: {:?}",
            run.marker()
        );
        // Closing it goes to the end.
        run.toggle_it(&toggle);
        assert!(run.following(), "at {scale}");
        assert!(run.end_shows(), "at {scale}");
        assert_eq!(run.blank(), 0, "at {scale}");
        assert_eq!(run.marker(), None, "at {scale}");
        assert_eq!(run.cap(), None, "at {scale}");
    });
}

/// Every frame of a follower that nothing holds or caps follows: a fold
/// opened with the keyboard, one closed in the frame output comes, and a
/// cap that ends as the reader scrolls down to the end leave the end on the
/// bottom edge as output comes.
#[test]
fn a_follower_nothing_holds_or_caps_follows_every_frame() {
    each_scale(|scale| {
        let mut meter = Meter::default();
        let mut run = Run::with_history(0, (SIZE, scale), 4, &mut meter);
        run.feed.user("Please w9711", Source::App, Delivery::Turn);
        run.feed.turn_started();
        run.reply_of(2);
        let (item, _) = run.command(8);
        run.with_transcript(|view, cx| view.toggle(item, cx));
        run.calm();
        for _ in 0..2 {
            assert!(run.end_shows(), "at {scale}");
            assert_eq!(run.marker(), None, "at {scale}");
            run.reply_of(1);
        }
        // Closed as a reply comes, in one frame.
        run.with_transcript(|view, cx| view.toggle(item, cx));
        let text = format!("{}\n\n{}", run.some(20, 10), run.some(20, 10));
        say(&run.feed, "main", &text);
        run.calm();
        assert!(run.end_shows(), "at {scale}");
        assert_eq!(run.marker(), None, "at {scale}");
        // A cap the reader scrolls down from ends at the end.
        let (_, tall) = run.command(60);
        run.toggle_it(&tall);
        assert!(run.cap().is_some(), "at {scale}");
        for _ in 0..20 {
            if run.end_shows() {
                break;
            }
            run.wheel_device(-300.);
        }
        assert!(run.end_shows(), "at {scale}");
        assert_eq!(run.cap(), None, "at {scale}");
        run.reply_of(2);
        assert!(run.following(), "at {scale}");
        assert!(run.end_shows(), "at {scale}");
        assert_eq!(run.marker(), None, "at {scale}");
    });
}

/// A cap holds through another view where its fold doesn't show, on the
/// block the follower left, while the fold stays open. Back in its own view
/// the fold caps the view at its line again.
#[test]
fn a_cap_holds_through_other_views() {
    each_scale(|scale| {
        let mut meter = Meter::default();
        let mut run = Run::with_history(0, (SIZE, scale), 4, &mut meter);
        run.feed.user("Please w9721", Source::App, Delivery::Turn);
        run.feed.turn_started();
        run.reply_of(1);
        let (tall, toggle) = run.command(60);
        run.toggle_it(&toggle);
        assert_eq!(run.cap(), Some(Cap::Fold(Fold::Entry(tall))), "at {scale}");
        // (More than a screen, so the end shows in no view.)
        run.reply_of(20);
        run.cx
            .update(|cx| prefs::update(cx, |prefs| prefs.view = View::Messages));
        run.calm();
        assert!(
            matches!(run.cap(), Some(Cap::Block { by: Fold::Entry(by), .. }) if by == tall),
            "at {scale}: {:?}",
            run.cap()
        );
        assert!(run.following(), "at {scale}");
        let before = rows(&run);
        run.reply_of(2);
        assert!(moved(&before, &rows(&run)).is_empty(), "at {scale}");
        assert!(run.marker().is_some(), "at {scale}");
        run.cx
            .update(|cx| prefs::update(cx, |prefs| prefs.view = View::Full));
        run.calm();
        assert_eq!(run.cap(), Some(Cap::Fold(Fold::Entry(tall))), "at {scale}");
        assert_eq!(run.top(), (RowKey::Call(tall), px(0.)), "at {scale}");
        run.toggle_it(&toggle);
        assert!(run.end_shows(), "at {scale}");
        assert_eq!(run.marker(), None, "at {scale}");
    });
}

/// A cap holds through a view where the end shows, where the follower
/// follows, and back in the fold's view it caps there again, until the
/// reader moves.
#[test]
fn a_cap_holds_through_a_view_where_the_end_shows() {
    each_scale(|scale| {
        let mut meter = Meter::default();
        let mut run = Run::with_history(0, (SIZE, scale), 4, &mut meter);
        run.feed.user("Please w9731", Source::App, Delivery::Turn);
        run.feed.turn_started();
        run.reply_of(1);
        let (tall, toggle) = run.command(60);
        run.toggle_it(&toggle);
        assert_eq!(run.cap(), Some(Cap::Fold(Fold::Entry(tall))), "at {scale}");
        run.cx
            .update(|cx| prefs::update(cx, |prefs| prefs.view = View::Messages));
        run.calm();
        assert!(run.end_shows(), "at {scale}");
        assert_eq!(run.cap(), None, "at {scale}");
        run.cx
            .update(|cx| prefs::update(cx, |prefs| prefs.view = View::Full));
        run.calm();
        assert_eq!(run.cap(), Some(Cap::Fold(Fold::Entry(tall))), "at {scale}");
        assert_eq!(run.top(), (RowKey::Call(tall), px(0.)), "at {scale}");
        // End moves, and the views follow at their ends from there.
        let transcript = run.transcript().unwrap();
        run.cx
            .update(|cx| transcript.update(cx, |view, cx| view.scroll_to_end(cx)));
        run.calm();
        for view in [View::Messages, View::Full] {
            run.cx
                .update(|cx| prefs::update(cx, |prefs| prefs.view = view));
            run.calm();
        }
        assert_eq!(run.cap(), None, "at {scale}");
        assert!(run.end_shows(), "at {scale}");
    });
}

/// A thought a follower opened in Full caps the view, and the cap holds in
/// Quiet, where thoughts keep their own state and this one shows closed.
#[test]
fn a_thoughts_cap_holds_in_a_view_of_the_other_kind() {
    each_scale(|scale| {
        let mut meter = Meter::default();
        let mut run = Run::with_history(0, (SIZE, scale), 4, &mut meter);
        run.feed.user("Please w9741", Source::App, Delivery::Turn);
        run.feed.turn_started();
        let text: Vec<String> = (0..30).map(|_| run.some(12, 8)).collect();
        think(&run.feed, &text.join("\n\n"));
        let text = format!("{}\n\n", run.some(4, 4));
        say(&run.feed, "main", &text);
        run.calm();
        let thought = super::super::tests::item_ids(&run.feed)
            .into_iter()
            .find(|(_, kind)| *kind == arko::remote::Kind::Thinking)
            .map(|(id, _)| id)
            .expect("the thought shows");
        run.toggle_it(&ElementId::from(("thinking-toggle", thought)));
        assert_eq!(
            run.cap(),
            Some(Cap::Fold(Fold::Entry(thought))),
            "at {scale}"
        );
        run.reply_of(25);
        run.cx
            .update(|cx| prefs::update(cx, |prefs| prefs.view = View::Quiet));
        run.calm();
        assert!(
            matches!(run.cap(), Some(Cap::Block { by: Fold::Entry(by), .. }) if by == thought),
            "at {scale}: {:?}",
            run.cap()
        );
        assert!(!run.end_shows(), "at {scale}");
        run.cx
            .update(|cx| prefs::update(cx, |prefs| prefs.view = View::Full));
        run.calm();
        assert_eq!(
            run.cap(),
            Some(Cap::Fold(Fold::Entry(thought))),
            "at {scale}"
        );
    });
}

/// A cap holds only while its fold folds at this width. A call that opens
/// only because its line cuts its words opens no more where the line has
/// room for them, and the follower catches up with the end.
#[test]
fn a_cap_ends_where_its_call_line_fits() {
    let mut meter = Meter::default();
    let mut run = Run::with_history(0, ((420., 640.), 1.), 4, &mut meter);
    run.feed.user("Please w9751", Source::App, Delivery::Turn);
    run.feed.turn_started();
    run.reply_of(2);
    let command = format!("cargo test {} -- --nocapture", run.words(4));
    let id = call(&run.feed, "main", "shell", &[("command", command.into())]);
    result(&run.feed, "main", id, "shell", "exit code 0, 1.0 s");
    run.calm();
    let item = super::super::tests::item_ids(&run.feed)
        .into_iter()
        .rev()
        .find(|(_, kind)| *kind == arko::remote::Kind::Call)
        .map(|(id, _)| id)
        .unwrap();
    let transcript = run.transcript().unwrap();
    let opens = |run: &mut Run| {
        run.cx
            .update(|cx| transcript.read(cx).call_opens(item, false))
    };
    assert!(opens(&mut run), "the line cuts the command");
    run.with_transcript(|view, cx| view.set_expanded(item, true, cx));
    run.calm();
    // (As though it were taller than the screen.)
    run.cx.update(|cx| {
        transcript
            .read(cx)
            .list
            .set_cap(Some(Cap::Fold(Fold::Entry(item))))
    });
    // (More than a screen at either text size.)
    run.reply_of(30);
    assert_eq!(run.cap(), Some(Cap::Fold(Fold::Entry(item))));
    assert!(!run.end_shows());
    // A smaller text size gives the line room for the command.
    run.cx
        .update(|cx| prefs::update(cx, |prefs| prefs.appearance.zoom = 0.75));
    run.calm();
    assert!(!opens(&mut run), "the line holds the command");
    assert_eq!(run.cap(), None);
    assert!(run.end_shows());
    assert_eq!(run.marker(), None);
}

/// The same for a Quiet row of one call that opens only because its line
/// cuts its words.
#[test]
fn a_cap_ends_where_its_quiet_row_fits() {
    let mut meter = Meter::default();
    let mut run = Run::with_history(1, ((420., 640.), 1.), 4, &mut meter);
    run.feed.user("Please w9771", Source::App, Delivery::Turn);
    run.feed.turn_started();
    run.reply_of(2);
    let command = format!("cargo test {} -- --nocapture", run.words(4));
    let id = call(&run.feed, "main", "shell", &[("command", command.into())]);
    result(&run.feed, "main", id, "shell", "exit code 0, 1.0 s");
    run.calm();
    let item = super::super::tests::item_ids(&run.feed)
        .into_iter()
        .rev()
        .find(|(_, kind)| *kind == arko::remote::Kind::Call)
        .map(|(id, _)| id)
        .unwrap();
    let transcript = run.transcript().unwrap();
    let opens = |run: &mut Run| run.cx.update(|cx| transcript.read(cx).group_opens(item));
    assert!(opens(&mut run), "the row cuts the command");
    run.with_transcript(|view, cx| view.set_row_open(item, true, cx));
    run.calm();
    run.cx.update(|cx| {
        transcript
            .read(cx)
            .list
            .set_cap(Some(Cap::Fold(Fold::Group(item))))
    });
    run.reply_of(30);
    assert_eq!(run.cap(), Some(Cap::Fold(Fold::Group(item))));
    run.cx
        .update(|cx| prefs::update(cx, |prefs| prefs.appearance.zoom = 0.75));
    run.calm();
    assert!(!opens(&mut run), "the row holds the command");
    assert_eq!(run.cap(), None);
    assert!(run.end_shows());
}

/// A worker's view in the workers panel, docked or a sheet over the session,
/// and back: a follower comes back to the end with what the main agent
/// wrote meanwhile, and one a fold capped comes back to its cap.
#[test]
fn a_follower_comes_back_from_a_workers_view() {
    for (width, capped) in [(1400., false), (1400., true), (800., false), (800., true)] {
        let mut meter = Meter::default();
        let mut run = Run::with_history(0, ((width, 640.), 1.), 4, &mut meter);
        run.feed.user("Please w9761", Source::App, Delivery::Turn);
        run.feed.turn_started();
        run.feed
            .worker("r1", "Fix the parser", arko::remote::WorkerChange::Started);
        say(&run.feed, "r1", "Reading the parser.");
        run.reply_of(2);
        let tall = capped.then(|| {
            let (tall, toggle) = run.command(60);
            run.toggle_it(&toggle);
            assert_eq!(run.cap(), Some(Cap::Fold(Fold::Entry(tall))));
            tall
        });
        let card = super::super::tests::item_ids(&run.feed)
            .into_iter()
            .find(|(_, kind)| *kind == arko::remote::Kind::WorkerLine)
            .map(|(id, _)| id)
            .unwrap();
        let workspace = run.workspace.clone();
        run.cx
            .update_window(run.window, |_, window, cx| {
                let view = workspace.read(cx).session_view().clone();
                view.update(cx, |_, cx| {
                    cx.emit(crate::session_view::SessionViewEvent::OpenWorker(
                        "r1".into(),
                    ))
                });
                let _ = window;
            })
            .unwrap();
        let _ = card;
        run.calm();
        let open = run.cx.update(|cx| {
            workspace
                .read(cx)
                .workers_panel()
                .read(cx)
                .open_worker()
                .cloned()
        });
        assert_eq!(open.as_deref(), Some("r1"), "at {width}");
        assert!(
            run.cx.update(|cx| workspace.read(cx).is_workers_open()),
            "at {width}: the panel shows"
        );
        // The main agent writes on, and the worker too.
        run.reply_of(3);
        say(&run.feed, "r1", "Found it.");
        run.calm();
        run.close_workers();
        assert!(
            !run.cx.update(|cx| workspace.read(cx).is_workers_open()),
            "at {width}: the panel closed"
        );
        match tall {
            Some(tall) => {
                assert_eq!(run.cap(), Some(Cap::Fold(Fold::Entry(tall))), "at {width}");
                assert_eq!(run.top(), (RowKey::Call(tall), px(0.)), "at {width}");
            }
            None => {
                assert!(run.following(), "at {width}");
                assert!(run.end_shows(), "at {width}");
                assert_eq!(run.marker(), None, "at {width}");
            }
        }
    }
}

/// The × in the workers panel's header closes it, docked and as a sheet over
/// the session.
#[test]
fn the_workers_panels_close_button_closes_it() {
    for width in [1400., 800.] {
        let mut meter = Meter::default();
        let mut run = Run::with_history(0, ((width, 640.), 1.), 2, &mut meter);
        run.feed
            .worker("r1", "Fix the parser", arko::remote::WorkerChange::Started);
        run.calm();
        let workspace = run.workspace.clone();
        run.cx
            .update_window(run.window, |_, _, cx| {
                let view = workspace.read(cx).session_view().clone();
                view.update(cx, |_, cx| {
                    cx.emit(crate::session_view::SessionViewEvent::OpenWorker(
                        "r1".into(),
                    ))
                });
            })
            .unwrap();
        run.calm();
        let open = |run: &mut Run| run.cx.update(|cx| workspace.read(cx).is_workers_open());
        assert!(open(&mut run), "at {width}");
        run.wait(300);
        run.cx
            .update_window(run.window, |_, window, cx| {
                window.click("close-workers", cx)
            })
            .unwrap();
        run.wait(300);
        run.calm();
        assert!(!open(&mut run), "at {width}");
    }
}

/// The × at the centre of the workers sheet's header, over the transcript's
/// scrollbar, closes the sheet and leaves the follower following.
#[test]
#[ignore = "needs GPUI Kit 0.8.4, whose scrollbar leaves a press on an element above it alone"]
fn closing_the_workers_sheet_with_its_x_keeps_following() {
    let mut meter = Meter::default();
    let mut run = Run::with_history(0, ((800., 640.), 1.), 4, &mut meter);
    run.feed.user("Please w9781", Source::App, Delivery::Turn);
    run.feed.turn_started();
    run.feed
        .worker("r1", "Fix the parser", arko::remote::WorkerChange::Started);
    run.reply_of(4);
    let workspace = run.workspace.clone();
    run.cx
        .update_window(run.window, |_, _, cx| {
            let view = workspace.read(cx).session_view().clone();
            view.update(cx, |_, cx| {
                cx.emit(crate::session_view::SessionViewEvent::OpenWorker(
                    "r1".into(),
                ))
            });
        })
        .unwrap();
    run.calm();
    assert!(run.cx.update(|cx| workspace.read(cx).is_workers_open()));
    run.reply_of(3);
    run.wait(300);
    run.cx
        .update_window(run.window, |_, window, cx| {
            window.click("close-workers", cx)
        })
        .unwrap();
    run.wait(300);
    run.calm();
    assert!(!run.cx.update(|cx| workspace.read(cx).is_workers_open()));
    assert!(run.following());
    assert!(run.end_shows());
    assert_eq!(run.marker(), None);
}

/// Row 7: sending a message goes to the end, for a reader too.
#[test]
fn sending_a_message_goes_to_the_end() {
    each_scale(|scale| {
        let mut meter = Meter::default();
        let mut run = Run::with_history(0, (SIZE, scale), 8, &mut meter);
        run.wheel_device(400.);
        assert!(!run.following(), "at {scale}");
        let window = run.window;
        let workspace = run.workspace.clone();
        run.cx
            .update_window(window, |_, window, cx| {
                let view = workspace.read(cx).session_view().clone();
                view.update(cx, |view, cx| {
                    view.send(
                        crate::composer::Outgoing {
                            text: "And w9401".into(),
                            images: Vec::new(),
                        },
                        window,
                        cx,
                    )
                });
            })
            .unwrap();
        run.calm();
        assert!(run.following(), "at {scale}");
        assert_eq!(run.marker(), None, "at {scale}");
    });
}

/// Row 12 and PX10: a fold the reader opens or closes keeps its clicked line
/// and every line above it on their device pixel rows, reading with blank
/// below the end in sight and reading further up. Following, a fold opened
/// pushes them up instead, as far as it takes to keep the end in view, or to
/// its line at the top.
#[test]
fn a_fold_keeps_its_clicked_line_on_its_row() {
    each_scale(|scale| {
        for state in 0..3 {
            let mut meter = Meter::default();
            let mut run = Run::with_history(0, (SIZE, scale), 4, &mut meter);
            run.feed.user("Please w9501", Source::App, Delivery::Turn);
            run.feed.turn_started();
            for _ in 0..3 {
                run.call();
            }
            run.reply_of(1);
            match state {
                0 => run.blank_while_reading(),
                1 => {}
                _ => run.wheel_device(30.),
            }
            let folds = run.folds();
            let Some((key, id, at)) = folds
                .into_iter()
                .find_map(|(key, id)| run.toggle_at(&id).map(|at| (key, id, at)))
            else {
                panic!("at {scale}: no fold on the screen");
            };
            let _ = &id;
            let y = (f32::from(at.y) * scale).round() as i32;
            let before = rows(&run);
            let clicked = before
                .iter()
                .min_by_key(|(_, row)| (**row - y).abs())
                .map(|(id, row)| (id.clone(), *row))
                .unwrap();
            let height = run.row_height(key);
            run.click(at);
            run.calm();
            let after = rows(&run);
            let opened = run.row_height(key) > height;
            assert_eq!(run.following(), state == 1, "at {scale}, state {state}");
            if opened && state == 1 {
                assert!(
                    run.end_shows() || run.top().0 == key,
                    "at {scale}, state {state}: the end left the screen"
                );
                // (What it opened goes into the blank below the end first.)
                for (id, from, to) in moved(&before, &after) {
                    assert!(
                        from > clicked.1 || to < from,
                        "at {scale}, state {state}: {id} {from} → {to}"
                    );
                }
                continue;
            }
            assert_eq!(
                after.get(&clicked.0),
                Some(&clicked.1),
                "at {scale}, state {state}: the clicked line moved"
            );
            for (id, from, to) in moved(&before, &after) {
                assert!(
                    from > clicked.1,
                    "at {scale}, state {state}: {id} {from} → {to}"
                );
            }
        }
    });
}

/// Rows 16 and 17, rule 7: the composer grows by three lines and shrinks
/// again, and the approval tray opens and closes, following and reading with
/// blank below the end, and every line comes back to its row.
#[test]
fn what_opens_and_closes_puts_every_line_back() {
    each_scale(|scale| {
        for (kind, blank) in [(2, false), (2, true), (0, false), (0, true)] {
            let mut meter = Meter::default();
            let mut run = Run::with_history(0, (SIZE, scale), 6, &mut meter);
            run.feed.user("Please w9601", Source::App, Delivery::Turn);
            run.feed.turn_started();
            run.reply_of(2);
            if blank {
                run.blank_while_reading();
            }
            let before = rows(&run);
            run.change(kind, true);
            run.calm();
            run.change(kind, false);
            run.calm();
            assert_eq!(rows(&run), before, "at {scale}, {kind}, blank {blank}");
            assert_eq!(run.following(), !blank, "at {scale}");
        }
    });
}

/// Row 19 and rule 9: another view and back while reading keeps the block
/// the reader left on the top row, and following, the new view follows at
/// its end.
#[test]
fn another_view_keeps_the_readers_block_and_a_follower_follows() {
    each_scale(|scale| {
        let mut meter = Meter::default();
        let mut run = Run::with_history(0, (SIZE, scale), 10, &mut meter);
        run.wheel_device(600.);
        let before = rows(&run);
        for view in [View::Quiet, View::Messages, View::Full] {
            run.cx
                .update(|cx| prefs::update(cx, |prefs| prefs.view = view));
            run.calm();
        }
        assert_eq!(rows(&run), before, "at {scale}");
        assert!(!run.following(), "at {scale}");
        let transcript = run.transcript().unwrap();
        run.cx
            .update(|cx| transcript.update(cx, |view, cx| view.scroll_to_end(cx)));
        run.calm();
        run.cx
            .update(|cx| prefs::update(cx, |prefs| prefs.view = View::Messages));
        run.calm();
        assert!(run.following(), "at {scale}");
        assert_eq!(run.blank(), 0, "at {scale}");
    });
}

/// Rule 6: a follower's scroll down in the frame that output grows the end
/// keeps the end on the bottom edge, and the view follows on.
#[test]
fn a_followers_scroll_down_as_output_comes_keeps_following() {
    each_scale(|scale| {
        let mut meter = Meter::default();
        let mut run = Run::with_history(0, (SIZE, scale), 4, &mut meter);
        run.feed.user("Please w9901", Source::App, Delivery::Turn);
        run.feed.turn_started();
        run.reply_of(2);
        assert!(run.following(), "at {scale}");
        for _ in 0..3 {
            let command = format!("cargo test {}", run.words(1));
            call(&run.feed, "main", "shell", &[("command", command.into())]);
        }
        // (A device pixel down, less than the calls grow the end by, as Page
        // Down gives it. The wheel at the end goes past the list.)
        let transcript = run.transcript().unwrap();
        run.cx
            .update(|cx| transcript.read(cx).list.scroll_by(px(1. / scale)));
        run.calm();
        let followed = run.cx.update(|cx| transcript.read(cx).list.followed());
        assert!(run.following(), "at {scale}");
        assert!(followed, "at {scale}");
        assert_eq!(run.blank(), 0, "at {scale}");
        assert_eq!(run.marker(), None, "at {scale}");
    });
}

/// Row 18: another text size wraps the rows again with a follower's end on
/// the bottom edge.
#[test]
fn another_text_size_brings_a_followers_end_to_the_bottom_edge() {
    each_scale(|scale| {
        let mut meter = Meter::default();
        let mut run = Run::with_history(0, (SIZE, scale), 6, &mut meter);
        run.feed.user("Please w9801", Source::App, Delivery::Turn);
        run.feed.turn_started();
        run.reply_of(2);
        run.cx
            .update(|cx| prefs::update(cx, |prefs| prefs.appearance.zoom = 0.75));
        run.calm();
        assert!(run.following(), "at {scale}");
        // (Within the device pixel the paddings above and below the rows
        // round to at this text size.)
        assert!(run.blank() <= 1, "at {scale}: {} blank", run.blank());
    });
}

/// Rule 9: the block another view keeps is the one on the top row as the
/// reader left it. One an earlier switch kept ends with the reader's scroll,
/// also a scroll drawn in the one frame before the next switch.
#[test]
fn another_view_keeps_the_block_on_the_top_row_now() {
    each_scale(|scale| {
        let mut meter = Meter::default();
        let mut run = Run::with_history(0, (SIZE, scale), 10, &mut meter);
        run.wheel_device(600.);
        assert!(!run.following(), "at {scale}");
        let trip = |run: &mut Run| {
            for view in [View::Quiet, View::Full] {
                run.cx
                    .update(|cx| prefs::update(cx, |prefs| prefs.view = view));
                run.calm();
            }
        };
        trip(&mut run);
        run.wheel(50. / scale);
        run.draw();
        run.last = Some(run.shot());
        let before = rows(&run);
        trip(&mut run);
        assert_eq!(rows(&run), before, "at {scale}");
    });
}

/// Draws the marker over a full last line, with output below the screen
/// ("↓ 6 new lines") and with none ("↓ end"), at pixel ratios 1 and 2, into
/// `MARKER_SHOTS` (by default `marker-shots`), for its rendering.
#[test]
#[ignore = "draws the marker's renderings"]
fn draw_the_marker() {
    use std::sync::Arc;
    use std::time::SystemTime;

    let dir = std::path::PathBuf::from(
        std::env::var("MARKER_SHOTS").unwrap_or_else(|_| "marker-shots".into()),
    );
    std::fs::create_dir_all(&dir).unwrap();
    for (scale, dark) in [(1., false), (2., false), (2., true)] {
        let mut app = gpui_screenshot::ScreenshotApp::with_assets(crate::assets::Assets).unwrap();
        let mut settings = prefs::Prefs::default();
        settings.appearance.motion = prefs::Motion::Off;
        if dark {
            settings.appearance.theme_mode = prefs::ThemeMode::Dark;
        }
        let backend = Arc::new(crate::backend::FakeBackend::sample(
            "/arko",
            SystemTime::now(),
        ));
        let startup = crate::Startup::for_tests(backend)
            .with_prefs(settings)
            .with_fonts(crate::fonts::bundled());
        app.update(|cx| crate::init(startup, cx));
        let mut opened = None;
        let window = app
            .open_window_with(size(px(900.), px(600.)), scale, |options, cx| {
                crate::workspace::open_window(options, cx).map(|(window, workspace)| {
                    opened = Some(workspace);
                    window
                })
            })
            .unwrap();
        let workspace = opened.unwrap();
        let feed = Feed::new("main");
        let session = app.update(|cx| cx.new(|cx| LiveSession::for_tests("s1", cx)));
        app.update(|cx| crate::live::LiveSessions::add_for_tests(session.clone(), cx));
        app.update(|cx| session.update(cx, |session, cx| session.follow_feed(feed.clone(), cx)));
        app.update_window(window, |_, window, cx| {
            workspace.update(cx, |workspace, cx| {
                workspace.show_session(session.clone(), window, cx)
            })
        })
        .unwrap();
        for turn in 0..4 {
            feed.user(
                &format!("Why does the list jump when a fold closes at the end? ({turn})"),
                Source::App,
                Delivery::Turn,
            );
            feed.turn_started();
            feed.reply(
                "The list pinned its last row to the bottom edge in every layout, so a shorter \
                 end moved every line down. Now the lines stay, and the blank below the end waits \
                 for what comes.\n\nA scroll up that moves a line reads, and a scroll down that \
                 reaches the end follows again.",
            );
            feed.turn_ended("12 s · $0.03", None);
        }
        feed.user("And the marker?", Source::App, Delivery::Turn);
        feed.turn_started();
        for _ in 0..8 {
            real::settle(&mut app, window);
        }
        // The reader scrolls up a little, and the reply streams below.
        let position = point(px(600.), px(300.));
        app.update_window(window, |_, window, cx| {
            window.dispatch_event(
                ScrollWheelEvent {
                    position,
                    delta: ScrollDelta::Pixels(point(px(0.), px(90.))),
                    ..Default::default()
                }
                .to_platform_input(),
                cx,
            );
        })
        .unwrap();
        real::settle(&mut app, window);
        let name = |what: &str| {
            let look = if dark { "dark" } else { "light" };
            dir.join(format!("marker-{what}-{look}-{scale}x.png"))
        };
        let shot = app.capture(window).unwrap();
        shot.image.save(name("end")).unwrap();
        say(
            &feed,
            "main",
            "The marker counts the lines that came below the bottom edge since the last frame \
             that followed, and only those the reader hasn't seen.\n\nIt says end when nothing \
             came, and a click on it goes to the end.",
        );
        for _ in 0..4 {
            real::settle(&mut app, window);
        }
        let shot = app.capture(window).unwrap();
        shot.image.save(name("new-lines")).unwrap();
    }
}

/// What a reader at random does next.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Act {
    /// The agent's reply goes on, a paragraph.
    Reply,
    /// A command with so many lines of output comes.
    Command(usize),
    /// "Working…" shows, then goes as the reply goes on.
    Pause,
    /// The wheel, up by so many device pixels when positive.
    Wheel(f32),
    End,
    Esc,
    Click,
    /// A drag over the text, which selects it.
    Drag,
    DoubleClick,
    /// A fold on the screen opens or closes, the nth from the bottom.
    Toggle(usize),
    /// A door on the screen unfolds or folds its text.
    Door,
    /// Another view, and back.
    Views,
    /// A worker's view in the workers panel, and back.
    Worker,
    /// Another text size, and back.
    Zoom,
}

impl Run<'_> {
    /// A step of the reader at random, from `pick`, a number below 100.
    fn act(&mut self, pick: u64, by: u64) -> Act {
        match pick {
            0..=19 => Act::Reply,
            20..=27 => Act::Command(1 + by as usize % 70),
            28..=32 => Act::Pause,
            33..=44 => Act::Wheel(by as f32 % 400. - 150.),
            45..=48 => Act::End,
            49..=51 => Act::Esc,
            52..=57 => Act::Click,
            58..=61 => Act::Drag,
            62..=64 => Act::DoubleClick,
            65..=79 => Act::Toggle(by as usize % 4),
            80..=86 => Act::Door,
            87..=91 => Act::Views,
            92..=95 => Act::Worker,
            _ => Act::Zoom,
        }
    }

    /// Plays `act`, and returns whether there was what it acts on.
    fn play(&mut self, act: Act) -> bool {
        match act {
            Act::Reply => self.reply_of(1),
            Act::Command(lines) => {
                self.command(lines);
            }
            Act::Pause => {
                self.working_shows();
                self.working_goes();
            }
            Act::Wheel(dy) => self.wheel_device(dy),
            Act::End | Act::Esc => {
                let transcript = self.transcript().unwrap();
                self.cx.update(|cx| {
                    transcript.update(cx, |view, cx| match act {
                        Act::End => view.scroll_to_end(cx),
                        _ => view.follow_here(cx),
                    })
                });
                self.calm();
            }
            Act::Click | Act::Drag | Act::DoubleClick => {
                if self.last.as_ref().is_none_or(|last| last.lines.is_empty()) {
                    return false;
                }
                let at = self.on_text();
                if act == Act::DoubleClick {
                    self.press(at, true, 1);
                    self.press(at, false, 1);
                }
                let clicks = if act == Act::DoubleClick { 2 } else { 1 };
                self.press(at, true, clicks);
                let to = match act {
                    Act::Drag => point(at.x + px(60.), at.y),
                    _ => at,
                };
                if act == Act::Drag {
                    self.drag_to(to);
                }
                self.press(to, false, clicks);
                self.wait(600);
                self.calm();
            }
            Act::Toggle(nth) => {
                let folds = self.folds();
                let found: Vec<_> = folds
                    .into_iter()
                    .filter_map(|(_, id)| self.toggle_at(&id).map(|at| (id, at)))
                    .collect();
                let Some((_, at)) = found.get(nth % found.len().max(1)).cloned() else {
                    return false;
                };
                self.click(at);
                self.calm();
            }
            Act::Door => {
                // (The newest call with a door, opened where it's closed, as
                // the keyboard opens it.)
                let calls: Vec<u64> = super::super::tests::item_ids(&self.feed)
                    .into_iter()
                    .filter(|(_, kind)| *kind == arko::remote::Kind::Call)
                    .map(|(id, _)| id)
                    .collect();
                let transcript = self.transcript().unwrap();
                let door = calls.into_iter().rev().find(|&id| {
                    self.cx.update(|cx| {
                        let view = transcript.read(cx);
                        view.model.entry(id).is_some_and(|entry| {
                            super::super::row::shown_output(entry, true)
                                .is_some_and(|text| super::super::row::preview(&text).1)
                        })
                    })
                });
                let Some(id) = door else {
                    return false;
                };
                self.with_transcript(|view, cx| view.set_expanded(id, true, cx));
                self.calm();
                let door = ElementId::from(("all-output", id));
                if self.toggle_at(&door).is_none() {
                    // (The reader scrolls to it.)
                    self.with_transcript(|view, cx| {
                        if let Some(ix) =
                            view.rows.iter().position(|row| row.key == RowKey::Call(id))
                            && let Some(height) = view.list.height(ix)
                        {
                            view.list.read_at(ix, (height - px(200.)).max(px(0.)));
                            cx.notify();
                        }
                    });
                    self.calm();
                }
                let Some(at) = self.toggle_at(&door) else {
                    return false;
                };
                self.click(at);
                self.calm();
            }
            Act::Views => {
                for view in [View::Messages, View::Quiet, View::Full] {
                    self.cx
                        .update(|cx| prefs::update(cx, |prefs| prefs.view = view));
                    self.calm();
                }
            }
            Act::Worker => {
                let workspace = self.workspace.clone();
                // (Where the panel is a sheet, the worker's view test plays
                // it.)
                if !self
                    .cx
                    .update(|cx| workspace.read(cx).width_class().docks_panel())
                {
                    return false;
                }
                self.cx
                    .update_window(self.window, |_, _, cx| {
                        let view = workspace.read(cx).session_view().clone();
                        view.update(cx, |_, cx| {
                            cx.emit(crate::session_view::SessionViewEvent::OpenWorker(
                                "r1".into(),
                            ))
                        });
                    })
                    .unwrap();
                self.calm();
                let open = |run: &mut Self| {
                    let workspace = run.workspace.clone();
                    run.cx.update(|cx| workspace.read(cx).is_workers_open())
                };
                assert!(open(self), "the workers panel shows");
                say(&self.feed, "r1", "Still reading.");
                self.reply_of(1);
                self.close_workers();
                assert!(!open(self), "the workers panel closed");
            }
            Act::Zoom => {
                for zoom in [0.75, 1.] {
                    self.cx
                        .update(|cx| prefs::update(cx, |prefs| prefs.appearance.zoom = zoom));
                    self.calm();
                }
            }
        }
        true
    }

    /// Closes the workers panel: docked with the × in its header, and a sheet
    /// over the session with Escape.
    fn close_workers(&mut self) {
        let workspace = self.workspace.clone();
        let docked = self
            .cx
            .update(|cx| workspace.read(cx).width_class().docks_panel());
        self.wait(300);
        if docked {
            self.cx
                .update_window(self.window, |_, window, cx| {
                    window.click("close-workers", cx)
                })
                .unwrap();
        } else {
            // (Escape, once back to the list and once to close the sheet.)
            for _ in 0..2 {
                self.cx
                    .update_window(self.window, |_, window, cx| window.press("escape", cx))
                    .unwrap();
                self.calm();
            }
        }
        self.wait(300);
        self.calm();
    }

    /// Whether the fold that caps the view is open in its own view.
    fn cap_open(&mut self) -> bool {
        let transcript = self.transcript().unwrap();
        self.cx.update(|cx| {
            let view = transcript.read(cx);
            view.list
                .cap()
                .is_some_and(|cap| view.fold_open(cap.fold()))
        })
    }

    fn held(&mut self) -> bool {
        let transcript = self.transcript().unwrap();
        self.cx.update(|cx| transcript.read(cx).list.held())
    }
}

/// A reader at random scrolls, clicks, selects, opens and folds rows,
/// unfolds doors, goes to other views and a worker's and back, and changes
/// the text size, while the agent writes on. Every frame is checked: a follower that
/// nothing holds or caps has the end on the bottom edge, or all of the
/// transcript on the screen, with no marker, and a cap stands only on a
/// fold that's open, with the end off the screen. After each step no press
/// holds the view, and a reader's lines didn't move as output came.
/// `READER_SEEDS` plays that many readers.
#[test]
fn a_reader_at_random_ends_where_the_rules_say() {
    let seeds: u64 = std::env::var("READER_SEEDS")
        .ok()
        .and_then(|seeds| seeds.parse().ok())
        .unwrap_or(6);
    let mut played = std::collections::BTreeMap::<String, (usize, usize)>::new();
    CHECKED.with(|checked| checked.set(true));
    for seed in 0..seeds {
        let scale = SCALES[seed as usize % SCALES.len()];
        let size = [(900., 640.), (700., 480.), (1300., 900.)][seed as usize % 3];
        let mut meter = Meter::default();
        let mut run = Run::with_history(seed as usize % 3, (size, scale), 3, &mut meter);
        run.rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        run.feed.user("Please w9901", Source::App, Delivery::Turn);
        run.feed.turn_started();
        run.feed
            .worker("r1", "Fix the parser", arko::remote::WorkerChange::Started);
        run.reply_of(2);
        let mut log = Vec::new();
        for step in 0..40 {
            let (pick, by) = (run.rng.below(100), run.rng.below(10_000));
            let act = run.act(pick, by);
            log.push(act);
            let at = format!("seed {seed}, step {step}, at {scale} {size:?}: {log:?}");
            FRAME.with(|frame| *frame.borrow_mut() = at.clone());
            let output = matches!(act, Act::Reply | Act::Command(_));
            let before = rows(&run);
            let reading = !run.following();
            let done = run.play(act);
            let name = format!("{act:?}").split('(').next().unwrap().to_string();
            let count = played.entry(name).or_default();
            count.0 += 1;
            count.1 += usize::from(done);
            assert!(!run.held(), "{at}: a press holds the view after it");
            run.check_frame();
            if reading && output && !run.following() {
                let moved = moved(&before, &rows(&run));
                assert!(moved.is_empty(), "{at}: a reader's lines moved {moved:?}");
            }
        }
    }
    CHECKED.with(|checked| checked.set(false));
    eprintln!("the readers at random tried and did {played:?}");
}
