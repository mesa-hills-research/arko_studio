//! The transcript's list of rows, virtualized and laid out by the moves of
//! each frame (GPUI's queued moves), with a scrollbar and the marker of what
//! is new below. The transcript owns the reader's choice to follow the end or
//! read, and the hold of a press. The list owns where the lines are and
//! reports what each move did, from which [`Following`] sets the choice.
//!
//! The lines never move down by themselves. When the end gets shorter,
//! blank space opens below it and stays until what comes fills it. A scroll
//! up that moves the lines reads, a scroll down that leaves the end in sight
//! follows, and End, Esc, the marker and sending follow again. Every frame
//! of a follower follows, unless a press holds the view or a fold the
//! follower opened caps it ([`Cap`]).

use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::base::motion::{Transition, transition};
use gpui_kit::component::scroll::{ScrollableElement as _, ScrollableMask};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, IconName,
    button::{Button, ButtonVariants as _},
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::model::RowKey;

/// Rows laid out past the screen's edges, for smooth scrolling.
const OVERDRAW: Pixels = px(400.);
/// The space, in rem, above the first row and below the last.
pub(super) const PADDING: f32 = 0.5;
const JUMP_BUTTON_TRANSITION: Duration = Duration::from_millis(200);

/// What the transcript keeps of following, the reader's choice, the hold
/// and the cap.
#[derive(Debug)]
pub(super) struct Following {
    /// The reader's choice to follow the end (or read where they are).
    follow: bool,
    /// The left button is down in the transcript.
    hold: Option<Hold>,
    /// What holds a follower's view above the end, if anything does.
    cap: Option<Cap>,
    /// The folds a follower opened, whose moves wait for the next frame
    /// ([`RowList::keep_opened`]).
    opening: Vec<Opening>,
    /// Whether the last frame followed.
    followed: bool,
    /// The reader scrolled, or asked for the end or the start, since the
    /// transcript last asked.
    reader_moved: bool,
}

/// A fold a reader opens in a row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Fold {
    /// A call's details or a thought's text, by its entry.
    Entry(u64),
    /// A Quiet row, by its first call.
    Group(u64),
    /// A turn's count (Messages), by its first call.
    Count(u64),
    /// The lines of a code block past its first ones, by its entry and its
    /// block.
    Code(u64, usize),
}

/// What holds a follower's view above the end, so its frames stay rather
/// than follow. A fold the follower opened would have pushed its line above
/// the top, so the line stays at the top. The cap lasts while the fold is
/// open, until the end shows again, and through other views.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Cap {
    /// The fold the follower opened.
    Fold(Fold),
    /// The row the follower's block was put on in another view, where the
    /// fold that capped it (`by`) doesn't show, while the fold is open in its
    /// own view.
    Block { key: RowKey, by: Fold },
}

impl Cap {
    /// The fold that capped the view.
    pub fn fold(self) -> Fold {
        match self {
            Cap::Fold(fold) | Cap::Block { by: fold, .. } => fold,
        }
    }
}

/// A fold a follower opened, and the moves that find whether it caps the
/// view: its row kept, the end brought to the bottom edge where it went
/// below, and the row brought back to the top edge where it went above
/// (and its control `line` into it, where it's inside it).
#[derive(Debug, Clone, Copy)]
struct Opening {
    ix: usize,
    fold: Fold,
    line: bool,
}

impl Opening {
    /// How many moves it queued.
    fn len(&self) -> usize {
        if self.line { 4 } else { 3 }
    }

    /// Whether `moves` start with its moves.
    fn starts(&self, moves: &[MoveEffect]) -> bool {
        let what: Vec<ListMove> = moves.iter().take(self.len()).map(|e| e.what).collect();
        match what.as_slice() {
            [
                ListMove::KeepTop { ix, .. },
                ListMove::Thumb { to: None },
                ListMove::Reveal(revealed),
                rest @ ..,
            ] if *ix == self.ix && *revealed == self.ix => match rest {
                [] => !self.line,
                [ListMove::Scroll { .. }] => self.line,
                _ => false,
            },
            _ => false,
        }
    }
}

/// A press in the transcript, until its release.
#[derive(Debug, Clone)]
struct Hold {
    at: Point<Pixels>,
    /// The pointer moved while the button was down.
    moved: bool,
    /// The press selects by itself: a double or triple click, a Shift-click
    /// or a long press.
    selects: bool,
    /// The text selected as it began.
    selection: String,
}

impl Following {
    fn new() -> Self {
        Self {
            follow: true,
            hold: None,
            cap: None,
            opening: Vec::new(),
            followed: true,
            reader_moved: false,
        }
    }

    /// What a frame does with the end, from what its moves did. A scroll or
    /// a thumb's drag that moved the lines down a device pixel or more reads,
    /// and so do Home and a row revealed that moved them down. A scroll down
    /// that leaves the end in sight follows, also when nothing moved, and so
    /// do the thumb at the bottom of its track and the end asked for. The
    /// moves act in order, so the last that sets the choice wins. A frame
    /// follows when the choice is follow and nothing holds or caps the view.
    /// A fold a follower opened whose line its moves had to bring back to
    /// the top caps it there. The cap ends where the end shows, and with the
    /// choice to read.
    fn decide(&mut self, frame: &ListFrame<'_>) -> Follow {
        let was = self.follow;
        // (The moves of the folds a follower opened are the list's, not the
        // reader's.)
        let mut ours = vec![false; frame.moves.len()];
        let mut capping = None;
        for opening in std::mem::take(&mut self.opening) {
            let Some(at) =
                (0..frame.moves.len()).find(|&at| !ours[at] && opening.starts(&frame.moves[at..]))
            else {
                continue;
            };
            let last = at + opening.len() - 1;
            ours[at + 1..=last].fill(true);
            capping = (!frame.moves[last].end_shows).then_some(opening.fold);
        }
        for (effect, ours) in frame.moves.iter().zip(ours) {
            if ours {
                continue;
            }
            if matches!(
                effect.what,
                ListMove::Scroll { .. }
                    | ListMove::Thumb { .. }
                    | ListMove::ToEnd
                    | ListMove::ToStart
            ) {
                self.reader_moved = true;
            }
            match effect.what {
                ListMove::Scroll { delta, .. } => {
                    if effect.moved > 0 {
                        self.follow = false;
                    } else if delta > px(0.) && effect.end_shows {
                        self.follow = true;
                    }
                }
                // (Only a drag to the bottom of the track follows, since with
                // blank below the end the thumb rests there while the reader
                // reads.)
                ListMove::Thumb { to: None } => {
                    if effect.moved > 0 {
                        self.follow = false;
                    } else if effect.end_shows {
                        self.follow = true;
                    }
                }
                ListMove::Thumb { .. } => {
                    if effect.moved > 0 {
                        self.follow = false;
                    }
                }
                ListMove::ToEnd => self.follow = true,
                ListMove::ToStart | ListMove::Reveal(_) => {
                    if effect.moved > 0 {
                        self.follow = false;
                    }
                }
                ListMove::To(_) | ListMove::KeepTop { .. } | ListMove::CloseBlank => {}
                _ => {}
            }
        }
        match capping {
            Some(fold) if self.follow && !frame.end_shows => self.cap = Some(Cap::Fold(fold)),
            _ if !self.follow || frame.end_shows => self.cap = None,
            _ => {}
        }
        // (Following that starts again by a move, a scroll down to the end or
        // End, gives nothing back that earlier shorter views took.)
        let again = self.follow && !was;
        self.followed = self.follow && self.hold.is_none() && self.cap.is_none();
        match () {
            _ if !self.followed => Follow::No,
            _ if frame.width_changed => Follow::ToEnd,
            _ if again => Follow::Again,
            _ => Follow::Yes,
        }
    }
}

/// The list's state (its rows, their measured heights and where the reader
/// is), and what the reader chose.
pub(super) struct RowList {
    state: ListState,
    following: Rc<RefCell<Following>>,
    /// The marker last drawn, whose words stay while it fades.
    shown_marker: Cell<Option<Marker>>,
}

impl RowList {
    pub fn new() -> Self {
        let state = ListState::new(0, ListAlignment::Top, OVERDRAW).with_queued_moves();
        state.queue_move(ListMove::ToEnd);
        Self {
            state,
            following: Rc::new(RefCell::new(Following::new())),
            shown_marker: Cell::new(None),
        }
    }

    /// The list's state, for an element in a row that scrolls it.
    pub(super) fn handle(&self) -> ListState {
        self.state.clone()
    }

    /// Whether the reader chose to follow the end.
    pub fn is_following(&self) -> bool {
        self.following.borrow().follow
    }

    /// Whether the last frame followed the end.
    pub fn followed(&self) -> bool {
        self.following.borrow().followed
    }

    /// Whether the reader scrolled, or asked for the end or the start, since
    /// the last time this was asked.
    pub fn take_reader_moved(&self) -> bool {
        std::mem::take(&mut self.following.borrow_mut().reader_moved)
    }

    /// Whether moves wait for the next frame.
    pub fn moves_waiting(&self) -> bool {
        self.state.moves_waiting()
    }

    /// Whether the end showed in the last frame, with no device pixel row of
    /// it below the bottom edge.
    pub fn end_shows(&self) -> bool {
        self.state.report().end_shows
    }

    /// How far the end was below the bottom edge in the last frame, and
    /// below zero by the blank's height where blank showed below it.
    pub fn below(&self) -> Pixels {
        self.state.report().below
    }

    /// Starts over with `count` rows, following the end.
    pub fn reset(&self, count: usize) {
        self.state.reset(count);
        let mut following = self.following.borrow_mut();
        following.follow = true;
        following.cap = None;
        following.opening.clear();
        self.state.queue_move(ListMove::ToEnd);
    }

    /// What caps the follower's view, if anything does.
    pub fn cap(&self) -> Option<Cap> {
        self.following.borrow().cap
    }

    /// Puts the cap on the row `key` of another view, or back on its fold,
    /// or ends it (`None`), as the transcript finds what shows of it.
    pub fn set_cap(&self, cap: Option<Cap>) {
        let mut following = self.following.borrow_mut();
        if following.follow {
            following.cap = cap;
        }
    }

    pub fn splice(&self, old: Range<usize>, count: usize) {
        self.state.splice(old, count);
    }

    pub fn remeasure(&self) {
        self.state.remeasure();
    }

    pub fn remeasure_row(&self, ix: usize) {
        if ix < self.state.item_count() {
            self.state.remeasure_items(ix..ix + 1);
        }
    }

    /// Measures the rows in `range` in the next frame, wherever they are.
    pub fn measure(&self, range: Range<usize>) {
        self.state.measure_items(range);
    }

    /// The height of row `ix`, where it was measured since it last changed.
    pub fn height(&self, ix: usize) -> Option<Pixels> {
        self.state.item_height(ix)
    }

    /// The row at the top of the screen, and how far into it the screen
    /// starts.
    pub fn top(&self) -> ListOffset {
        self.state.logical_scroll_top()
    }

    /// Puts the row `ix` at the top of the screen, `offset` into it, as the
    /// rows made again keep the reader's place. The choice stays.
    pub fn scroll_to(&self, ix: usize, offset: Pixels) {
        self.state.queue_move(ListMove::To(ListOffset {
            item_ix: ix,
            offset_in_item: offset,
        }));
    }

    /// The end on the bottom edge, following from there, as End, the marker
    /// and sending ask.
    pub fn scroll_to_end(&self) {
        self.state.queue_move(ListMove::ToEnd);
    }

    /// The start on the top edge, as Home asks. It reads where the lines
    /// moved.
    pub fn scroll_to_start(&self) {
        self.state.queue_move(ListMove::ToStart);
    }

    /// Follows from where the reader is where the end shows, and at the end
    /// where it doesn't, as Esc asks. It never closes the blank below the
    /// end, and what a taller view gives back stays (rule 7).
    pub fn follow_here(&self) {
        if self.end_shows() {
            self.following.borrow_mut().follow = true;
        } else {
            self.scroll_to_end();
        }
    }

    /// The reader's scroll by `distance`, down when positive, as Page Up and
    /// Page Down ask.
    pub fn scroll_by(&self, distance: Pixels) {
        self.state.queue_move(ListMove::Scroll {
            delta: distance,
            gesture: ScrollGesture::step(),
        });
    }

    /// Where blank shows below the end and rows are hidden above, the end
    /// comes down to the bottom edge, as after another view (rule 9).
    pub fn close_blank(&self) {
        self.state.queue_move(ListMove::CloseBlank);
    }

    /// Keeps row `ix`'s top `by` below where the last frame drew it, and
    /// every row above with it. A row the reader opened or closed keeps its
    /// line still this way while the space above it changes by `-by`.
    pub fn keep_top(&self, ix: usize, by: Pixels) {
        self.state.queue_move(ListMove::KeepTop { ix, by });
    }

    /// Keeps row `ix` as [`Self::keep_top`] does, for the fold `fold` opened
    /// in it, whose control is `line` into the row. For a follower that
    /// nothing holds or caps, every line goes up as far as it takes to keep
    /// the end in view, but the control no higher than the top edge, where
    /// the fold caps the view until it closes.
    pub fn keep_opened(&self, ix: usize, by: Pixels, fold: Fold, line: Pixels) {
        self.keep_top(ix, by);
        let mut following = self.following.borrow_mut();
        // (A frame held while the button was down follows once it's up.)
        if !following.follow || following.hold.is_some() || following.cap.is_some() {
            return;
        }
        // (Over blank below the end, a row whose top was above the screen
        // keeps its line only, as the row brought to the top would bring
        // every line down.)
        let viewport = self.state.viewport_bounds();
        let above = self
            .state
            .bounds_for_item(ix)
            .is_none_or(|bounds| bounds.top() < viewport.top());
        if self.below() < px(0.) && above {
            return;
        }
        self.state.queue_move(ListMove::Thumb { to: None });
        self.state.queue_move(ListMove::Reveal(ix));
        let inside = line > px(0.);
        if inside {
            self.state.queue_move(ListMove::Scroll {
                delta: line,
                gesture: ScrollGesture::step(),
            });
        }
        following.opening.push(Opening {
            ix,
            fold,
            line: inside,
        });
    }

    /// The left button or a long press went down at `at` in the transcript,
    /// as a press that `selects` by itself (a double or triple click, a
    /// Shift-click, a long press) or not, with `selection` the text selected
    /// then. The view holds until its release.
    pub fn press(&self, at: Point<Pixels>, selects: bool, selection: String) {
        self.following.borrow_mut().hold = Some(Hold {
            at,
            moved: false,
            selects,
            selection,
        });
    }

    /// The pointer moved to `at` with the button down.
    pub fn drag(&self, at: Point<Pixels>) {
        if let Some(hold) = self.following.borrow_mut().hold.as_mut()
            && at != hold.at
        {
            hold.moved = true;
        }
    }

    /// The hold ends, as the button came up, the long press ended or the
    /// window lost the focus, with `selection` the text selected now. A
    /// press that made a selection reads, so the selection stays where it
    /// is: one that moved or selects by itself and leaves text selected, or
    /// one after which other text is selected. After any other press a
    /// follower catches up with the end that output took off the screen
    /// meanwhile. Returns whether the hold ended.
    pub fn release(&self, selection: &str) -> bool {
        let mut following = self.following.borrow_mut();
        let Some(hold) = following.hold.take() else {
            return false;
        };
        let made = !selection.trim().is_empty()
            && (hold.moved || hold.selects || selection != hold.selection);
        if made {
            following.follow = false;
            following.cap = None;
        }
        true
    }

    /// Whether a press holds the view.
    pub fn held(&self) -> bool {
        self.following.borrow().hold.is_some()
    }

    /// Whether the end is off the screen (tests).
    #[cfg(test)]
    pub fn is_scrolled_up(&self) -> bool {
        !self.end_shows()
    }

    /// Puts the row `ix` at the top of the screen, `offset` into it, as a
    /// reader who scrolled there and reads (tests).
    #[cfg(test)]
    pub fn read_at(&self, ix: usize, offset: Pixels) {
        self.following.borrow_mut().follow = false;
        self.scroll_to(ix, offset);
    }

    /// The screen's height, as last laid out.
    pub fn viewport_height(&self) -> Pixels {
        self.state.viewport_bounds().size.height
    }

    /// The screen's bounds in the window, as last laid out (tests).
    #[cfg(test)]
    pub fn viewport_bounds(&self) -> Bounds<Pixels> {
        self.state.viewport_bounds()
    }

    /// The rows on screen, wholly or in part, top to bottom, as last laid
    /// out.
    pub fn on_screen(&self) -> Vec<usize> {
        let viewport = self.state.viewport_bounds();
        let mut rows = Vec::new();
        let mut ix = self.state.logical_scroll_top().item_ix;
        while let Some(bounds) = self.state.bounds_for_item(ix) {
            if bounds.top() >= viewport.bottom() {
                break;
            }
            if bounds.bottom() > viewport.top() {
                rows.push(ix);
            }
            ix += 1;
        }
        rows
    }

    /// The row on screen at `position` in the window, as last laid out, in
    /// a window whose rem is `rem` wide. The list's bounds for a row leave
    /// out the space above the first one.
    pub fn row_at(&self, position: Point<Pixels>, rem: Pixels) -> Option<usize> {
        let position = position - point(px(0.), rem * PADDING);
        self.on_screen().into_iter().find(|&ix| {
            self.state
                .bounds_for_item(ix)
                .is_some_and(|bounds| bounds.contains(&position))
        })
    }

    /// Whether row `ix` is wholly on screen, as last laid out.
    pub fn shows_whole(&self, ix: usize) -> bool {
        let viewport = self.state.viewport_bounds();
        self.state.bounds_for_item(ix).is_some_and(|bounds| {
            bounds.top() >= viewport.top() && bounds.bottom() <= viewport.bottom()
        })
    }

    /// Scrolls row `ix` into view, by as little as it takes: to the top of
    /// the screen when it is above, its bottom to the screen's bottom when
    /// it is below (its top, if it's taller than the screen). A row that
    /// goes down onto the screen reads.
    pub fn reveal(&self, ix: usize) {
        self.state.queue_move(ListMove::Reveal(ix));
    }
}

/// What the marker of what is new below says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Marker {
    /// "↓ end", where the end is off the screen and nothing new came below.
    End,
    /// "↓ N new lines".
    New(usize),
}

impl Marker {
    pub fn words(self) -> String {
        match self {
            Marker::End => "end".into(),
            Marker::New(1) => "1 new line".into(),
            Marker::New(n) => format!("{n} new lines"),
        }
    }
}

/// Draws `list`, each row by `row`, with the marker while the end is off
/// the screen (`marker`), a click on which is End. The scrollbar counts the
/// rows not drawn yet at the heights `estimate` gives them at a width, if
/// given.
pub(super) fn render(
    id: &'static str,
    list: &RowList,
    marker: Option<Marker>,
    row: impl FnMut(usize, &mut Window, &mut App) -> AnyElement + 'static,
    estimate: Option<impl FnMut(usize, Pixels, &mut Window, &mut App) -> Pixels + 'static>,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let state = list.state.clone();
    // (The view the list is in, which draws again when the marker is clicked.)
    let view = window.current_view();
    let visibility = transition(
        "transcript-jump-button",
        if marker.is_some() { 1. } else { 0. },
        Transition::new(JUMP_BUTTON_TRANSITION),
        window,
        cx,
    );
    let theme = cx.theme();
    let (border, background, foreground) = (theme.border, theme.background, theme.foreground);
    let radius = theme.radius_full();
    let following = list.following.clone();
    let rows = gpui_kit::list(state.clone(), row)
        .follow_end(move |frame, _, _| following.borrow_mut().decide(frame));
    let rows = match estimate {
        Some(estimate) => rows.estimate_item_heights(estimate),
        None => rows,
    };
    let rows = rows.size_full().min_h_0().py(rems(PADDING));
    // (The words stay while the marker fades, and a click on it then does
    // nothing.)
    if marker.is_some() {
        list.shown_marker.set(marker);
    }
    let words = marker.or(list.shown_marker.get()).map(Marker::words);
    let fading = marker.is_none();
    div()
        .id(id)
        .relative()
        .size_full()
        .min_h_0()
        .overflow_hidden()
        .child(
            div()
                .id("transcript-viewport")
                // Rows that come are announced, as a log is.
                .role(Role::Log)
                .size_full()
                .min_h_0()
                .min_w_0()
                .child(rows)
                .vertical_scrollbar(&state),
        )
        // Vertical wheel scrolling stays in the list while it can move.
        .child(ScrollableMask::new(Axis::Vertical, &state).id("transcript-mask"))
        .when(visibility > 0. && words.is_some(), |this| {
            let words = words.unwrap_or_default();
            let jump = state.clone();
            this.child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom(rems(1.))
                    .flex()
                    .justify_center()
                    .opacity(visibility)
                    .child(
                        div()
                            .id("transcript-marker")
                            .test_support()
                            // A press on the marker holds nothing.
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(
                                Button::new("jump-to-latest")
                                    .secondary()
                                    .icon(IconName::ArrowDown)
                                    .label(words)
                                    .rounded(radius)
                                    .border_1()
                                    .border_color(border)
                                    .bg(background)
                                    .text_color(foreground)
                                    .disabled(fading)
                                    .on_click(move |_, _, cx| {
                                        jump.queue_move(ListMove::ToEnd);
                                        cx.notify(view);
                                    }),
                            ),
                    ),
            )
        })
        .into_any_element()
}
