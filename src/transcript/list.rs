//! The virtualized transcript list lays out rows using GPUI's queued moves
//! each frame. It draws a scrollbar and a marker for new lines below the
//! screen. The transcript tracks whether the reader wants to follow the end
//! and whether a press holds the view. The list tracks line positions and
//! reports the effect of each move. [`Following`] uses those reports to
//! update the reader's choice.
//!
//! While following, each frame keeps the end at the bottom edge unless the
//! whole transcript fits. A press can hold the view and an open fold can
//! limit how far it scrolls ([`Cap`]). If the transcript shrinks while
//! following, the lines move down with the end.
//!
//! When the reader stops following, the lines don't move down on their own.
//! If the transcript shrinks, blank space remains below the end until new
//! output fills it. Scrolling up far enough to move the lines stops
//! following. Scrolling down with the end in view resumes it. End, Esc,
//! clicking the marker, and sending a message also resume following.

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

/// The reader's choice to follow the end and any hold or cap on the view.
#[derive(Debug)]
pub(super) struct Following {
    /// The reader's choice to follow the end (or read where they are).
    follow: bool,
    /// The left button is down in the transcript.
    hold: Option<Hold>,
    /// What holds a follower's view above the end, if anything does.
    cap: Option<Cap>,
    /// Folds opened while following. Their moves run next frame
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

/// A limit on scrolling while following. If opening a fold would push its
/// line above the screen, the line stays at the top instead. The cap
/// persists across views until the fold closes or the end comes back into
/// view.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Cap {
    /// The fold the follower opened.
    Fold(Fold),
    /// The row containing the same block in another view that hides the fold
    /// `by`. The fold remains open in its own view.
    Block { key: RowKey, by: Fold },
}

impl Cap {
    /// Returns the fold that capped the view.
    pub fn fold(self) -> Fold {
        match self {
            Cap::Fold(fold) | Cap::Block { by: fold, .. } => fold,
        }
    }
}

/// A fold opened while following and the moves that determine whether it
/// caps the view. The list keeps the row in place and brings the end up to
/// the bottom edge if necessary. If the row moved above the top edge, the
/// list brings it back down to that edge, accounting for the control's
/// offset within the row when `line` is set.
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
    /// Whether the press itself selects text. Double and triple clicks,
    /// Shift-clicks, and long presses do.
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

    /// Decides whether the frame should follow the end. Scrolling, dragging
    /// the thumb, pressing Home, or revealing a row switches to reading in
    /// place if the lines move down by at least one device pixel.
    ///
    /// Scrolling down with the end visible resumes following even if nothing
    /// moves. Dragging the thumb to the bottom of the track or requesting
    /// the end also resumes following. The last move that changes the choice
    /// wins.
    ///
    /// The frame follows only if there's no hold or cap. Opening a fold
    /// while following can cap the view if the list must bring the fold back
    /// to the top. The cap clears when the end becomes visible or the reader
    /// switches to reading in place.
    fn decide(&mut self, frame: &ListFrame<'_>) -> Follow {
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
        // (A follower's end stays on the bottom edge, unless the whole
        // transcript fits, so lines come down by what the end lost.)
        self.followed = self.follow && self.hold.is_none() && self.cap.is_none();
        match self.followed {
            true => Follow::ToEnd,
            false => Follow::No,
        }
    }
}

/// The list's rows, measured heights, and scroll position along with the
/// reader's choice to follow or read in place.
pub(super) struct RowList {
    state: ListState,
    following: Rc<RefCell<Following>>,
    /// The last marker drawn. Its wording stays the same while it fades.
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

    /// Returns whether the reader scrolled or requested the start or end
    /// since the previous call.
    pub fn take_reader_moved(&self) -> bool {
        std::mem::take(&mut self.following.borrow_mut().reader_moved)
    }

    /// Returns whether any moves are queued for the next frame.
    pub fn moves_waiting(&self) -> bool {
        self.state.moves_waiting()
    }

    /// Returns whether the last frame showed the end with less than one
    /// device pixel below the bottom edge.
    pub fn end_shows(&self) -> bool {
        self.state.report().end_shows
    }

    /// Returns the distance from the bottom edge to the end in the last
    /// frame. A negative value gives the height of the blank space below the
    /// end.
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

    /// Returns the current scroll cap, if any.
    pub fn cap(&self) -> Option<Cap> {
        self.following.borrow().cap
    }

    /// Moves the cap to a row in another view or back to its fold as
    /// visibility changes. `None` clears the cap.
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

    /// Schedules measurement of `range` in the next frame even for
    /// off-screen rows.
    pub fn measure(&self, range: Range<usize>) {
        self.state.measure_items(range);
    }

    /// Returns the height of row `ix` if measured since its last change.
    pub fn height(&self, ix: usize) -> Option<Pixels> {
        self.state.item_height(ix)
    }

    /// Returns the top row and the offset of the screen's top edge within
    /// it.
    pub fn top(&self) -> ListOffset {
        self.state.logical_scroll_top()
    }

    /// Positions the top edge at `offset` within row `ix` to preserve the
    /// reader's place after rebuilding rows. Leaves the choice to follow
    /// unchanged.
    pub fn scroll_to(&self, ix: usize, offset: Pixels) {
        self.state.queue_move(ListMove::To(ListOffset {
            item_ix: ix,
            offset_in_item: offset,
        }));
    }

    /// Aligns the end with the bottom edge and resumes following. End,
    /// clicking the marker, and sending a message request this move.
    pub fn scroll_to_end(&self) {
        self.state.queue_move(ListMove::ToEnd);
    }

    /// Aligns the start with the top edge for Home. Stops following if the
    /// lines moved.
    pub fn scroll_to_start(&self) {
        self.state.queue_move(ListMove::ToStart);
    }

    /// Resumes following with the end at the bottom edge on Esc.
    pub fn follow_here(&self) {
        self.scroll_to_end();
    }

    /// Scrolls by `distance` for Page Up and Page Down. Positive values
    /// scroll down.
    pub fn scroll_by(&self, distance: Pixels) {
        self.state.queue_move(ListMove::Scroll {
            delta: distance,
            gesture: ScrollGesture::step(),
        });
    }

    /// Moves the end down to the bottom edge if there's blank space below it
    /// and hidden rows above. This applies after switching views (rule 9) or
    /// closing a fold.
    pub fn close_blank(&self) {
        self.state.queue_move(ListMove::CloseBlank);
    }

    /// Moves the top of row `ix` down by `by` from its position in the last
    /// frame. Rows above it move with it. This keeps the line still when
    /// opening or closing a row changes the space above the line by `-by`.
    pub fn keep_top(&self, ix: usize, by: Pixels) {
        self.state.queue_move(ListMove::KeepTop { ix, by });
    }

    /// Keeps row `ix` in place as [`Self::keep_top`] does when `fold` opens.
    /// The control is `line` pixels below the row's top.
    ///
    /// While following without a hold or cap, the list shifts up just enough
    /// to keep the end visible. If that would push the control above the top
    /// edge, it stays at the edge and the fold caps the view until it
    /// closes.
    pub fn keep_opened(&self, ix: usize, by: Pixels, fold: Fold, line: Pixels) {
        self.keep_top(ix, by);
        let mut following = self.following.borrow_mut();
        // (A frame held while the button was down follows once it's up.)
        if !following.follow || following.hold.is_some() || following.cap.is_some() {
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

    /// Holds the view until release after a left click or long press at
    /// `at`. `selection` is the text selected at the time. `selects` is true
    /// for actions that select on their own (a double or triple click,
    /// Shift-click, or long press).
    pub fn press(&self, at: Point<Pixels>, selects: bool, selection: String) {
        self.following.borrow_mut().hold = Some(Hold {
            at,
            moved: false,
            selects,
            selection,
        });
    }

    /// Records pointer movement to `at` with the button down.
    pub fn drag(&self, at: Point<Pixels>) {
        if let Some(hold) = self.following.borrow_mut().hold.as_mut()
            && at != hold.at
        {
            hold.moved = true;
        }
    }

    /// Ends a hold on button release, the end of a long press, or loss of
    /// window focus. Returns whether a hold ended.
    ///
    /// A selection stops following to keep the selected text in place. This
    /// requires nonblank `selection` after a drag, a press that selects by
    /// itself, or a change in the selected text. Otherwise a view that was
    /// following catches up with output that pushed the end off screen
    /// during the hold.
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

    /// Returns whether a press holds the view.
    pub fn held(&self) -> bool {
        self.following.borrow().hold.is_some()
    }

    /// Returns whether the end is off screen (tests).
    #[cfg(test)]
    pub fn is_scrolled_up(&self) -> bool {
        !self.end_shows()
    }

    /// Simulates scrolling to `offset` within row `ix` at the top of the
    /// screen and reading there without following (tests).
    #[cfg(test)]
    pub fn read_at(&self, ix: usize, offset: Pixels) {
        self.following.borrow_mut().follow = false;
        self.scroll_to(ix, offset);
    }

    /// Returns the viewport height from the last layout.
    pub fn viewport_height(&self) -> Pixels {
        self.state.viewport_bounds().size.height
    }

    /// Returns the viewport bounds in the window from the last layout.
    pub fn viewport_bounds(&self) -> Bounds<Pixels> {
        self.state.viewport_bounds()
    }

    /// Returns all fully or partly visible rows from top to bottom in the
    /// last layout.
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

    /// Returns the visible row at window `position` in the last layout with
    /// a rem of `rem`. The list excludes the space above the first row from
    /// its bounds.
    pub fn row_at(&self, position: Point<Pixels>, rem: Pixels) -> Option<usize> {
        let position = position - point(px(0.), rem * PADDING);
        self.on_screen().into_iter().find(|&ix| {
            self.state
                .bounds_for_item(ix)
                .is_some_and(|bounds| bounds.contains(&position))
        })
    }

    /// Returns whether the whole row `ix` was visible in the last layout.
    pub fn shows_whole(&self, ix: usize) -> bool {
        let viewport = self.state.viewport_bounds();
        self.state.bounds_for_item(ix).is_some_and(|bounds| {
            bounds.top() >= viewport.top() && bounds.bottom() <= viewport.bottom()
        })
    }

    /// Scrolls just enough to reveal row `ix`. A row above the screen moves
    /// down to the top edge and stops following. A row below the screen
    /// aligns with the bottom edge unless it's taller than the screen. In
    /// that case it aligns with the top.
    pub fn reveal(&self, ix: usize) {
        self.state.queue_move(ListMove::Reveal(ix));
    }
}

/// The marker for new lines below the viewport.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Marker {
    /// "↓ end" when the end is off screen and nothing new has arrived below.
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

/// Draws `list` using `row` for each row. The `marker` appears when the end
/// is off screen. Clicking it acts like End. If supplied, `estimate` gives
/// the scrollbar heights for undrawn rows at the current width.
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
    // Clicking the marker redraws the view that contains the list.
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
