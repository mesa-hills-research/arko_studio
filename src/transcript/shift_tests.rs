//! Measures how transcript lines move while an agent works. Each frame uses
//! the app's fonts and shows the session column, composer, and panels. A
//! scripted session repeats each step of a turn in Full, Quiet, and Messages
//! at several window sizes. The reader either follows the end or scrolls up.
//! Between steps, the approval tray, question chip, and command menu open
//! and close. The composer and window grow and shrink.
//!
//! Each generated word is unique (`w` followed by a number). The meter uses
//! the first unique word on each line to find that line in the next frame.
//! It compares the device pixel rows of the glyphs reported by
//! [`gpui_kit::Window::painted_text`].
//!
//! While following, lines may move up but not down. When the reader has
//! scrolled up, lines must stay still. Toggling a fold should leave its line
//! and those above it in place. Opening a fold while following can shift
//! those lines up to keep the end in view. The meter ignores the reader's
//! own moves (scrolls and view changes).
//!
//! There are four exceptions. New output can push "Working…" and
//! pending notes into the space below the end. A taller view can undo the
//! upward shift from a shorter view. Closing a fold that capped the view
//! while following returns to the end. Finally, when the visible transcript
//! gets shorter while following or closing a fold, lines can move down to
//! keep the end at the bottom while rows remain hidden above.
//!
//! Set `SHIFT_METER_SEEDS` to run that many sessions at more sizes and
//! `SHIFT_METER_OUT` to write tables for every step and view to a file.

use std::cell::Cell;
use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::rc::Rc;
use std::time::Duration;

use arko::remote::{Delivery, Feed, Level, Reading, Source};
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    AnyWindowHandle, AppContext as _, Bounds, ElementId, Entity, HeadlessAppContext,
    InputEvent as _, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels,
    Point, ScrollDelta, ScrollWheelEvent, WindowBounds, WindowOptions, point, px, size,
};

use super::TranscriptView;
use super::height_tests::real;
use super::model::RowKey;
use super::tests::{call, result, say, think};
use crate::live::LiveSession;
use crate::prefs::{self, TranscriptView as View};
use crate::workspace::Workspace;

/// The views, in the order the tables list them.
const VIEWS: [View; 3] = [View::Full, View::Quiet, View::Messages];

fn view_name(view: usize) -> &'static str {
    ["full", "quiet", "messages"][view]
}

/// Numbers from a seed, so a session plays the same each time.
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % n.max(1)
    }

    /// True `percent` times in a hundred.
    fn chance(&mut self, percent: u64) -> bool {
        self.below(100) < percent
    }
}

/// A session or UI event used to group the frames it produces.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Step {
    Asked,
    WorkingCall,
    WorkingThought,
    ThoughtGrows,
    ThoughtCall,
    Result,
    CallReply,
    ThoughtReply,
    ReplyGrows,
    ReplyWorking,
    WorkingReply,
    JobEnds,
    Notice,
    Waits,
    Read,
    FoldOpens,
    FoldCloses,
    TurnEnds,
    TrayOpens,
    TrayCloses,
    ChipOpens,
    ChipCloses,
    ComposerGrows,
    ComposerShrinks,
    MenuOpens,
    MenuCloses,
    Shorter,
    Taller,
    ViewAway,
    ViewBack,
}

impl Step {
    /// What makes the transcript's view shorter.
    fn takes(self) -> bool {
        matches!(
            self,
            Step::TrayOpens
                | Step::ChipOpens
                | Step::ComposerGrows
                | Step::MenuOpens
                | Step::Shorter
        )
    }

    /// What makes it taller again.
    fn gives_back(self) -> bool {
        matches!(
            self,
            Step::TrayCloses
                | Step::ChipCloses
                | Step::ComposerShrinks
                | Step::MenuCloses
                | Step::Taller
        )
    }

    const ALL: [Step; 30] = [
        Step::Asked,
        Step::WorkingCall,
        Step::WorkingThought,
        Step::ThoughtGrows,
        Step::ThoughtCall,
        Step::Result,
        Step::CallReply,
        Step::ThoughtReply,
        Step::ReplyGrows,
        Step::ReplyWorking,
        Step::WorkingReply,
        Step::JobEnds,
        Step::Notice,
        Step::Waits,
        Step::Read,
        Step::FoldOpens,
        Step::FoldCloses,
        Step::TurnEnds,
        Step::TrayOpens,
        Step::TrayCloses,
        Step::ChipOpens,
        Step::ChipCloses,
        Step::ComposerGrows,
        Step::ComposerShrinks,
        Step::MenuOpens,
        Step::MenuCloses,
        Step::Shorter,
        Step::Taller,
        Step::ViewAway,
        Step::ViewBack,
    ];

    fn name(self) -> &'static str {
        match self {
            Step::Asked => "message → Working…",
            Step::WorkingCall => "Working… → call",
            Step::WorkingThought => "Working… → thought",
            Step::ThoughtGrows => "thought streams",
            Step::ThoughtCall => "thought → call",
            Step::Result => "call → its result",
            Step::CallReply => "result → reply",
            Step::ThoughtReply => "thought → reply",
            Step::ReplyGrows => "reply streams",
            Step::ReplyWorking => "reply pauses → Working…",
            Step::WorkingReply => "Working… → reply goes on",
            Step::JobEnds => "job running → finished",
            Step::Notice => "notice",
            Step::Waits => "message waits",
            Step::Read => "waiting message read",
            Step::FoldOpens => "fold opens near the end",
            Step::FoldCloses => "fold closes near the end",
            Step::TurnEnds => "turn ends",
            Step::TrayOpens => "approval tray opens",
            Step::TrayCloses => "approval tray closes",
            Step::ChipOpens => "question chip shows",
            Step::ChipCloses => "question chip goes",
            Step::ComposerGrows => "composer grows",
            Step::ComposerShrinks => "composer shrinks",
            Step::MenuOpens => "command menu opens",
            Step::MenuCloses => "command menu closes",
            Step::Shorter => "window shorter",
            Step::Taller => "window taller again",
            Step::ViewAway => "another view",
            Step::ViewBack => "back to the view",
        }
    }
}

/// Frame count and number of frames with a line shift in one step. The
/// maximum and total use the largest shift in each frame in device pixels.
#[derive(Debug, Default, Clone, Copy)]
struct Tally {
    frames: u32,
    shifted: u32,
    max: u32,
    total: u32,
}

impl Tally {
    fn add(&mut self, moved: u32) {
        self.frames += 1;
        if moved > 0 {
            self.shifted += 1;
            self.max = self.max.max(moved);
            self.total += moved;
        }
    }

    fn sum(&mut self, other: &Tally) {
        self.frames += other.frames;
        self.shifted += other.shifted;
        self.max = self.max.max(other.max);
        self.total += other.total;
    }

    fn cell(&self) -> String {
        if self.frames == 0 {
            "–".into()
        } else if self.shifted == 0 {
            format!("{} · 0", self.frames)
        } else {
            format!(
                "{} · **{}** · {} / {}",
                self.frames, self.shifted, self.max, self.total
            )
        }
    }
}

/// Where the reader is, for the table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Reader {
    Following,
    Up,
}

/// The pattern of line movement in a frame used to identify the cause.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum How {
    /// The reader toggled a fold, and the clicked line or a line above it
    /// moved.
    Toggled,
    /// Every line moved down while following as the end reached the bottom.
    AllDown,
    /// Lines below a change moved down while following. The whole transcript
    /// fit on screen and started at the top.
    Short,
    /// Lines below a change moved down while following with space below the
    /// end.
    Gap,
    /// Lines below a change moved down while following with the end at the
    /// bottom.
    AtEnd,
    /// A line moved while the reader was scrolled up.
    Up,
}

/// The line that moved most.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum What {
    /// A message waiting to be read, at the end.
    Note,
    /// The "Working…" line.
    Working,
    Other,
}

type Cause = (How, What);

/// Window width, height, and pixel ratio in hundredths.
type WindowSize = (u32, u32, u32);

/// A move the meter allows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Allowed {
    /// New output pushed "Working…" or a pending note into the space below
    /// the end.
    Room,
    /// The view grew taller and reversed an earlier upward shift.
    GiveBack,
    /// Closing the fold that capped the view while following returned the
    /// view to the end.
    CapCloses,
    /// The visible transcript got shorter while following or closing a fold.
    /// Lines moved down to keep the end at the bottom.
    EndShorter,
}

/// What the sessions measured.
#[derive(Default)]
struct Meter {
    /// Frame counts and shifts by step, view, and reader position.
    tallies: BTreeMap<(Step, usize, Reader), Tally>,
    /// Counts and shifts by window size and pixel ratio (in hundredths),
    /// view, and reader position.
    sizes: BTreeMap<(WindowSize, usize, Reader), Tally>,
    /// Frames with a shift by cause, step, and view.
    causes: BTreeMap<(Cause, Step, usize), Tally>,
    /// The moves the meter allows, by step and view.
    allowed: BTreeMap<(Allowed, Step, usize), Tally>,
    /// Largest shift for each cause, step, and view with the frames before
    /// and after.
    examples: BTreeMap<(Cause, Step, usize), (u32, String)>,
    /// Round trips that left a line out of place after a panel, the
    /// composer, the menu, or the window returned to its original state.
    /// Tallies include the largest shift per step and view.
    trips: BTreeMap<(Step, usize), Tally>,
    trip_examples: BTreeMap<(Step, usize), (u32, String)>,
    /// Frames with horizontal movement and the largest such shift per step
    /// and view.
    sideways: BTreeMap<(Step, usize), Tally>,
    side_examples: BTreeMap<(Step, usize), (u32, String)>,
}

impl Meter {
    fn shifted(&self) -> u32 {
        self.tallies.values().map(|tally| tally.shifted).sum()
    }

    fn frames(&self) -> u32 {
        self.tallies.values().map(|tally| tally.frames).sum()
    }

    fn trips_off(&self) -> u32 {
        self.trips.values().map(|tally| tally.shifted).sum()
    }

    /// Builds a table with one row per step and one column per combination
    /// of view and reader position. Cells show "frames · shifted · max /
    /// total px".
    fn table(&self) -> String {
        let mut out = String::new();
        let columns: Vec<String> = (0..VIEWS.len())
            .flat_map(|view| {
                [
                    format!("{}, following", view_name(view)),
                    format!("{}, scrolled up", view_name(view)),
                ]
            })
            .collect();
        let _ = writeln!(out, "| Step | {} |", columns.join(" | "));
        let _ = writeln!(out, "|---|{}", "---|".repeat(columns.len()));
        let mut all = vec![Tally::default(); columns.len()];
        for step in Step::ALL {
            let mut cells = Vec::new();
            for view in 0..VIEWS.len() {
                for (at, reader) in [Reader::Following, Reader::Up].into_iter().enumerate() {
                    let tally = self
                        .tallies
                        .get(&(step, view, reader))
                        .copied()
                        .unwrap_or_default();
                    all[view * 2 + at].sum(&tally);
                    cells.push(tally.cell());
                }
            }
            let _ = writeln!(out, "| {} | {} |", step.name(), cells.join(" | "));
        }
        let cells: Vec<String> = all.iter().map(Tally::cell).collect();
        let _ = writeln!(out, "| All | {} |", cells.join(" | "));
        out
    }

    fn size_table(&self) -> String {
        let mut out = String::new();
        let _ = writeln!(
            out,
            "| Window | Pixel ratio | View | Following | Scrolled up |"
        );
        let _ = writeln!(out, "|---|---|---|---|---|");
        let mut sizes: Vec<WindowSize> = self.sizes.keys().map(|(size, ..)| *size).collect();
        sizes.dedup();
        for size in sizes {
            for view in 0..VIEWS.len() {
                let cell = |reader| {
                    self.sizes
                        .get(&(size, view, reader))
                        .copied()
                        .unwrap_or_default()
                        .cell()
                };
                let _ = writeln!(
                    out,
                    "| {}×{} | {} | {} | {} | {} |",
                    size.0,
                    size.1,
                    size.2 as f32 / 100.,
                    view_name(view),
                    cell(Reader::Following),
                    cell(Reader::Up)
                );
            }
        }
        out
    }

    fn cause_table(&self) -> String {
        let mut out = String::new();
        let _ = writeln!(out, "| Cause | Step | full | quiet | messages |");
        let _ = writeln!(out, "|---|---|---|---|---|");
        let mut keys: Vec<(Cause, Step)> = self.causes.keys().map(|(c, s, _)| (*c, *s)).collect();
        keys.dedup();
        for (cause, step) in keys {
            let cells: Vec<String> = (0..VIEWS.len())
                .map(|view| match self.causes.get(&(cause, step, view)) {
                    Some(tally) => format!("{} · {} / {}", tally.shifted, tally.max, tally.total),
                    None => "–".into(),
                })
                .collect();
            let _ = writeln!(
                out,
                "| {:?}, {:?} | {} | {} |",
                cause.0,
                cause.1,
                step.name(),
                cells.join(" | ")
            );
        }
        out
    }

    fn allowed_table(&self) -> String {
        let mut out = String::new();
        let _ = writeln!(out, "| Move | Step | full | quiet | messages |");
        let _ = writeln!(out, "|---|---|---|---|---|");
        let mut keys: Vec<(Allowed, Step)> = self
            .allowed
            .keys()
            .map(|(kind, step, _)| (*kind, *step))
            .collect();
        keys.dedup();
        for (kind, step) in keys {
            let cells: Vec<String> = (0..VIEWS.len())
                .map(|view| match self.allowed.get(&(kind, step, view)) {
                    Some(tally) => format!("{} · {} / {}", tally.frames, tally.max, tally.total),
                    None => "–".into(),
                })
                .collect();
            let kind = match kind {
                Allowed::Room => "the end makes room",
                Allowed::GiveBack => "a taller view gives back",
                Allowed::CapCloses => "the fold that capped the view closes",
                Allowed::EndShorter => "the end got shorter on the bottom edge",
            };
            let _ = writeln!(out, "| {kind} | {} | {} |", step.name(), cells.join(" | "));
        }
        out
    }

    fn trip_table(&self) -> String {
        let mut out = String::new();
        let _ = writeln!(out, "| Round trip | full | quiet | messages |");
        let _ = writeln!(out, "|---|---|---|---|");
        let mut steps: Vec<Step> = self.trips.keys().map(|(step, _)| *step).collect();
        steps.dedup();
        for step in steps {
            let cells: Vec<String> = (0..VIEWS.len())
                .map(|view| {
                    self.trips
                        .get(&(step, view))
                        .copied()
                        .unwrap_or_default()
                        .cell()
                })
                .collect();
            let _ = writeln!(out, "| {} | {} |", step.name(), cells.join(" | "));
        }
        out
    }

    fn side_table(&self) -> String {
        let mut out = String::new();
        let _ = writeln!(out, "| Step | full | quiet | messages |");
        let _ = writeln!(out, "|---|---|---|---|");
        let mut steps: Vec<Step> = self.sideways.keys().map(|(step, _)| *step).collect();
        steps.dedup();
        for step in steps {
            let cells: Vec<String> = (0..VIEWS.len())
                .map(|view| match self.sideways.get(&(step, view)) {
                    Some(tally) => format!("{} · {} / {}", tally.frames, tally.max, tally.total),
                    None => "–".into(),
                })
                .collect();
            let _ = writeln!(out, "| {} | {} |", step.name(), cells.join(" | "));
        }
        out
    }

    fn examples(&self) -> String {
        let mut out = String::new();
        for ((step, view), (_, example)) in &self.side_examples {
            let _ = writeln!(
                out,
                "### Sideways, {}, {}\n\n```text\n{example}```\n",
                step.name(),
                view_name(*view)
            );
        }
        for ((cause, step, view), (_, example)) in &self.examples {
            let _ = writeln!(
                out,
                "### {:?} {:?}, {}, {}\n\n```text\n{example}```\n",
                cause.0,
                cause.1,
                step.name(),
                view_name(*view)
            );
        }
        for ((step, view), (_, example)) in &self.trip_examples {
            let _ = writeln!(
                out,
                "### Round trip, {}, {}\n\n```text\n{example}```\n",
                step.name(),
                view_name(*view)
            );
        }
        out
    }
}

/// Returns the generated words (`w` followed by a number) in `text`,
/// skipping any truncated at an ellipsis.
fn words(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = None;
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    for (at, &(index, c)) in chars.iter().enumerate() {
        let word = c.is_ascii_alphanumeric();
        match (start, word) {
            (None, true) => start = Some(index),
            (Some(from), false) => {
                if c != '…' {
                    out.push(&text[from..index]);
                }
                start = None;
            }
            _ => {}
        }
        if at + 1 == chars.len()
            && let Some(from) = start
        {
            out.push(&text[from..]);
        }
    }
    out.retain(|word| {
        word.len() > 1 && word.starts_with('w') && word[1..].bytes().all(|b| b.is_ascii_digit())
    });
    out
}

const WORKING: &str = "Working…";

/// A line of text on the screen.
#[derive(Clone, Debug, PartialEq)]
struct Line {
    /// The device pixel row its glyphs stand on.
    row: i32,
    /// The device pixel column its first glyph starts at.
    x: i32,
    text: String,
}

/// Maps each line's first unique generated word to its index in `lines`. A
/// single "Working…" line gets its own key. Skips other lines without a
/// unique word.
fn ids(lines: &[Line]) -> HashMap<String, usize> {
    let mut seen: HashMap<&str, usize> = HashMap::new();
    let all: Vec<Vec<&str>> = lines.iter().map(|line| words(&line.text)).collect();
    for words in &all {
        let mut mine = words.clone();
        mine.sort_unstable();
        mine.dedup();
        for word in mine {
            *seen.entry(word).or_default() += 1;
        }
    }
    let working = lines
        .iter()
        .filter(|line| line.text.trim() == WORKING)
        .count();
    let mut out = HashMap::new();
    for (at, (line, words)) in lines.iter().zip(&all).enumerate() {
        let id = match words.iter().find(|word| seen[*word] == 1) {
            Some(word) => format!("w:{word}"),
            None if line.text.trim() == WORKING && working == 1 => format!("t:{WORKING}"),
            None => continue,
        };
        out.insert(id, at);
    }
    out
}

/// How the lines of a frame moved from the frame before.
#[derive(Default)]
struct Moved {
    /// Largest unexpected shift in device pixels. Only downward shifts count
    /// while following. Both directions count while reading.
    px: u32,
    /// The line that moved most, from where to where.
    line: Option<(String, i32, i32)>,
    /// The highest line both frames show moved down too, so every line did.
    all: bool,
    /// Largest shift below the change (rule 10). While following, only
    /// downward shifts into blank space count. While reading, both
    /// directions count.
    room: u32,
    /// The most any line moved up.
    up: u32,
    /// Largest horizontal shift of an unchanged line. `side_line` records
    /// the line and the old and new columns.
    side: u32,
    side_line: Option<(String, i32, i32)>,
}

/// Returns the first affected device row in `before`. For a deletion or
/// edit, uses the first missing or changed line. For an insertion, uses the
/// row immediately below the preceding line.
fn changed_from(before: &[Line], after: &[Line]) -> i32 {
    let (was, now) = (ids(before), ids(after));
    let id_of = |ids: &HashMap<String, usize>, at: usize| {
        ids.iter()
            .find(|(_, ix)| **ix == at)
            .map(|(id, _)| id.clone())
    };
    let mut from = i32::MAX;
    for (at, line) in before.iter().enumerate() {
        let Some(id) = id_of(&was, at) else {
            continue;
        };
        match now.get(&id) {
            Some(&to) if after[to].text == line.text => {}
            _ => {
                from = from.min(line.row);
                break;
            }
        }
    }
    let mut above = i32::MIN;
    for (at, _) in after.iter().enumerate() {
        let Some(id) = id_of(&now, at) else {
            continue;
        };
        match was.get(&id) {
            Some(&ix) => above = before[ix].row,
            None => {
                from = from.min(above.saturating_add(1));
                break;
            }
        }
    }
    from
}

/// Measures movement of lines visible in both frames. Upward shifts count
/// only when `following` is false. After a fold toggles, lines below the
/// clicked row (`below`) can move freely. The meter still checks the clicked
/// line and those above it.
///
/// `blank` is the space below the end in the previous frame. The two rows in
/// `ends` mark the start of "Working…" and pending notes before and after
/// the change.
fn moves(
    before: &[Line],
    after: &[Line],
    following: bool,
    below: Option<i32>,
    blank: i32,
    ends: (i32, i32),
) -> Moved {
    let (was, now) = (ids(before), ids(after));
    let change = changed_from(before, after);
    let mut moved = Moved::default();
    let mut highest: Option<(i32, i32)> = None;
    for (id, &ix) in &was {
        let (from, x) = (before[ix].row, before[ix].x);
        if below.is_some_and(|row| from > row) {
            continue;
        }
        let Some(&to_ix) = now.get(id) else {
            continue;
        };
        let to = after[to_ix].row;
        if after[to_ix].text == before[ix].text
            && after[to_ix].row == from
            && after[to_ix].x.abs_diff(x) > moved.side
        {
            moved.side = after[to_ix].x.abs_diff(x);
            moved.side_line = Some((id.clone(), x, after[to_ix].x));
        }
        if to < from {
            moved.up = moved.up.max(from.abs_diff(to));
        }
        let px = if to > from || !following {
            to.abs_diff(from)
        } else {
            0
        };
        // Growing output pushes lines into the available space or past the
        // bottom when the reader has scrolled up. "Working…" and pending
        // notes move with the end.
        let rides = (to >= ends.1 && to > from) || (from >= ends.0 && !following);
        if px > 0
            && below.is_none()
            && (rides || (from >= change && (!following || px as i32 <= blank + 1)))
        {
            moved.room = moved.room.max(px);
            continue;
        }
        if highest.is_none_or(|(at, _)| from < at) {
            highest = Some((from, to));
        }
        if px > moved.px {
            moved.px = px;
            moved.line = Some((id.clone(), from, to));
        }
    }
    moved.all = highest.is_some_and(|(from, to)| to > from);
    moved
}

/// Transcript text and view state for one rendered frame.
#[derive(Clone)]
struct Shot {
    /// Transcript lines from top to bottom with fragments on the same row
    /// joined.
    lines: Vec<Line>,
    following: bool,
    /// The frame followed the end.
    followed: bool,
    /// A fold the follower opened caps the view.
    capped: bool,
    /// Distance from the bottom edge to the end in device pixels. Negative
    /// values indicate blank space below the end.
    below: i32,
    /// Row keys in display order with measured heights in logical pixels.
    heights: Vec<(RowKey, Option<f32>)>,
    /// The row at the top of the screen.
    top_row: Option<RowKey>,
    /// The window's device pixels to a logical one.
    scale: f32,
    /// Blank space below the end, in device pixels.
    blank: i32,
    /// The transcript's start shows at its top.
    start: bool,
    /// Device row where "Working…" and pending notes start or the bottom of
    /// the screen if neither appears.
    end: i32,
    /// First and last visible device rows of the transcript.
    top: i32,
    bottom: i32,
}

impl Shot {
    /// Returns the decrease in height from the previous top row to the end
    /// in device pixels. Returns zero if that row is missing.
    fn lost_since(&self, last: &Shot) -> i32 {
        let Some(top) = last.top_row else {
            return 0;
        };
        let from = |shot: &Shot| -> Option<f32> {
            let at = shot.heights.iter().position(|(key, _)| *key == top)?;
            Some(
                shot.heights[at..]
                    .iter()
                    .map(|(_, h)| h.unwrap_or(0.))
                    .sum(),
            )
        };
        match (from(last), from(self)) {
            (Some(was), Some(now)) => ((was - now) * self.scale).round() as i32,
            _ => 0,
        }
    }

    fn render(&self, other: &Shot) -> String {
        let mut out = String::new();
        let rows: Vec<i32> = {
            let mut rows: Vec<i32> = self
                .lines
                .iter()
                .chain(&other.lines)
                .map(|line| line.row)
                .collect();
            rows.sort_unstable();
            rows.dedup();
            rows
        };
        let text = |shot: &Shot, y: i32| {
            shot.lines
                .iter()
                .find(|line| line.row == y)
                .map_or(String::new(), |line| line.text.chars().take(60).collect())
        };
        for y in rows {
            let _ = writeln!(out, "{y:>5} {:<60} │ {}", text(self, y), text(other, y));
        }
        out
    }
}

/// The activity at the end of the transcript determines the next step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Live {
    Working,
    Thought,
    Reply,
    Result,
}

/// A session played one change at a time in an app window. The meter records
/// each frame.
struct Run<'m> {
    cx: HeadlessAppContext,
    window: AnyWindowHandle,
    workspace: Entity<Workspace>,
    session: Entity<LiveSession>,
    feed: Feed,
    clock: Rc<Cell<i64>>,
    rng: Rng,
    word: u64,
    view: usize,
    size: (f32, f32),
    /// The window's device pixels to a logical one.
    scale: f32,
    meter: &'m mut Meter,
    last: Option<Shot>,
    /// The reader keeps scrolled up.
    scrolled: bool,
    live: Live,
    /// The fold the reader opened, to close again.
    opened: Option<(RowKey, ElementId)>,
    /// A job that runs, by its id.
    job: Option<uuid::Uuid>,
    /// A message waiting to be read.
    waiting: Option<String>,
    notes: u64,
    /// Height lost to shorter views since the reader started following, in
    /// device pixels. Taller views can restore it.
    taken: i32,
    /// The reader opened a fold while following. Its line and those above
    /// may move up to keep the end in view.
    lifting: bool,
    /// The reader closed a fold. The end stays at the bottom while earlier
    /// rows remain above the screen.
    closing: bool,
}

/// Opens a headless window with the app's fonts and a session that follows
/// `feed`. The window size is in logical pixels.
fn open(
    size: (f32, f32),
    scale: f32,
    view: View,
    thinking: bool,
) -> (
    HeadlessAppContext,
    AnyWindowHandle,
    Entity<Workspace>,
    Entity<LiveSession>,
    Feed,
) {
    let mut cx = real::app();
    cx.update(|cx| {
        prefs::update(cx, |prefs| {
            prefs.view = view;
            prefs.appearance.expand_thinking = thinking;
        })
    });
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds {
            origin: point(px(0.), px(0.)),
            size: gpui_kit::size(px(size.0), px(size.1)),
        })),
        focus: false,
        show: false,
        ..Default::default()
    };
    let (window, workspace) = cx
        .update(|cx| crate::workspace::open_window(options, cx))
        .unwrap();
    cx.simulate_window_scale_factor_change(window, scale)
        .unwrap();
    cx.run_until_parked();
    let feed = Feed::new("main");
    let session = cx.update(|cx| cx.new(|cx| LiveSession::for_tests("s1", cx)));
    cx.update(|cx| crate::live::LiveSessions::add_for_tests(session.clone(), cx));
    cx.update(|cx| session.update(cx, |session, cx| session.follow_feed(feed.clone(), cx)));
    cx.update_window(window, |_, window, cx| {
        workspace.update(cx, |workspace, cx| {
            workspace.show_session(session.clone(), window, cx)
        })
    })
    .unwrap();
    real::settle(&mut cx, window);
    (cx, window, workspace, session, feed)
}

impl<'m> Run<'m> {
    fn new(
        seed: u64,
        view: usize,
        (size, scale): ((f32, f32), f32),
        scrolled: bool,
        thinking: bool,
        meter: &'m mut Meter,
    ) -> Self {
        let mut run = Self::bare(seed, view, (size, scale), scrolled, thinking, meter);
        // Varies the amount of history so only some sessions fill the
        // screen.
        let earlier = run.rng.below(4);
        run.history(earlier);
        run
    }

    /// A session's window with nothing in it yet.
    fn bare(
        seed: u64,
        view: usize,
        (size, scale): ((f32, f32), f32),
        scrolled: bool,
        thinking: bool,
        meter: &'m mut Meter,
    ) -> Self {
        let (cx, window, workspace, session, feed) = open(size, scale, VIEWS[view], thinking);
        Self {
            cx,
            window,
            workspace,
            session,
            feed,
            clock: Rc::new(Cell::new(1_000_000)),
            rng: Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1),
            word: 0,
            view,
            size,
            scale,
            meter,
            last: None,
            scrolled,
            live: Live::Working,
            opened: None,
            job: None,
            waiting: None,
            notes: 0,
            taken: 0,
            lifting: false,
            closing: false,
        }
    }

    /// A session with `earlier` turns of history and nothing else.
    fn with_history(
        view: usize,
        (size, scale): ((f32, f32), f32),
        earlier: u64,
        meter: &'m mut Meter,
    ) -> Self {
        let mut run = Self::bare(1, view, (size, scale), false, false, meter);
        run.history(earlier);
        run
    }

    /// Draws `earlier` turns of history and waits for the layout to settle.
    fn history(&mut self, earlier: u64) {
        let run = self;
        for _ in 0..earlier {
            let text = format!("Earlier {}", run.words(4));
            run.feed.user(&text, Source::App, Delivery::Turn);
            run.feed.turn_started();
            let reply = run.some(10, 30);
            run.feed.reply(&reply);
            run.feed.turn_ended("3 s · $0.01", None);
        }
        run.settle();
        let clock = run.clock.clone();
        run.with_transcript(|transcript, cx| {
            transcript.set_clock(move || clock.get(), cx);
        });
        run.settle();
        let shot = run.shot();
        run.last = Some(shot);
    }

    /// Generates `n` unique words.
    fn words(&mut self, n: u64) -> String {
        let words: Vec<String> = (0..n.max(1))
            .map(|_| {
                self.word += 1;
                format!("w{}", self.word)
            })
            .collect();
        words.join(" ")
    }

    /// Generates a name that can recur on several lines. The meter ignores
    /// these names when matching lines.
    fn name(&mut self, kind: char) -> String {
        self.word += 1;
        format!("{kind}{}", self.word)
    }

    fn some(&mut self, least: u64, more: u64) -> String {
        let n = least + self.rng.below(more);
        self.words(n)
    }

    fn transcript(&mut self) -> Option<Entity<TranscriptView>> {
        let workspace = self.workspace.clone();
        self.cx.update(|cx| {
            let view = workspace.read(cx).session_view().clone();
            view.read(cx).transcript(cx).cloned()
        })
    }

    fn with_transcript(
        &mut self,
        f: impl FnOnce(&mut TranscriptView, &mut gpui_kit::Context<TranscriptView>),
    ) {
        if let Some(transcript) = self.transcript() {
            self.cx.update(|cx| transcript.update(cx, f));
        }
    }

    /// Moves the clocks on by `ms`.
    fn wait(&mut self, ms: u64) {
        self.clock.set(self.clock.get() + ms as i64);
        self.cx.advance_clock(Duration::from_millis(ms));
    }

    /// Draws until nothing waits, without measuring.
    fn settle(&mut self) {
        real::settle(&mut self.cx, self.window);
    }

    /// Processes pending work and draws a frame.
    fn draw(&mut self) {
        self.wait(20);
        self.cx.run_until_parked();
        real::frame(&mut self.cx, self.window);
    }

    /// Returns the transcript as drawn in the latest frame.
    fn shot(&mut self) -> Shot {
        let transcript = self.transcript();
        let window = self.window;
        // Exclude text in overlays above the transcript.
        let (lines, scale, over, rem) = self
            .cx
            .update_window(window, |_, window, _| {
                let over: Vec<Bounds<Pixels>> = ["answer-panel", "slash-menu"]
                    .into_iter()
                    .filter_map(|id| window.try_find(id).map(|found| found.bounds()))
                    .collect();
                (
                    window.painted_text(),
                    window.scale_factor(),
                    over,
                    window.rem_size(),
                )
            })
            .unwrap();
        let Some(transcript) = transcript else {
            return Shot {
                lines: Vec::new(),
                following: true,
                followed: true,
                capped: false,
                below: 0,
                heights: Vec::new(),
                top_row: None,
                scale: 1.,
                blank: 0,
                start: true,
                end: i32::MAX,
                top: 0,
                bottom: 0,
            };
        };
        let device = |y: Pixels| (f32::from(y) * scale).round() as i32;
        self.cx.update(|cx| {
            let view = transcript.read(cx);
            let state = view.list.handle();
            let viewport = state.viewport_bounds();
            let (top, bottom) = (device(viewport.top()), device(viewport.bottom()));
            let mut pieces: Vec<(i32, i32, String)> = lines
                .into_iter()
                .filter_map(|line| {
                    let y = line.baseline.0 as i32;
                    let inside = line.bounds.left() >= viewport.left() - px(1.)
                        && line.mask.top() >= viewport.top() - px(1.)
                        && line.mask.bottom() <= viewport.bottom() + px(1.)
                        && !over.iter().any(|over| over.contains(&line.bounds.origin))
                        && y > top
                        && y <= bottom;
                    (inside && !line.text.trim().is_empty())
                        .then(|| (y, line.x.0 as i32, line.text.to_string()))
                })
                .collect();
            pieces.sort();
            // (Pieces of one line in other fonts stand a pixel or two apart.)
            let mut rows: Vec<Vec<(i32, i32, String)>> = Vec::new();
            for piece in pieces {
                match rows.last_mut() {
                    Some(row) if piece.0 - row[0].0 <= 3 => row.push(piece),
                    _ => rows.push(vec![piece]),
                }
            }
            let lines: Vec<Line> = rows
                .into_iter()
                .map(|mut row| {
                    row.sort_by_key(|(_, x, _)| *x);
                    let (y, x) = (row[0].0, row[0].1);
                    let text: Vec<String> = row.into_iter().map(|(_, _, text)| text).collect();
                    Line {
                        row: y,
                        x,
                        text: text.join(" "),
                    }
                })
                .collect();
            // (The list's bounds for a row leave out the space above the
            // first, and the space below the last is the transcript's own.)
            let last = view.rows.len().checked_sub(1);
            let end_bottom = last
                .and_then(|ix| state.bounds_for_item(ix))
                .map(|bounds| device(bounds.bottom() + rem * super::list::PADDING * 2.));
            let blank = end_bottom.map_or(0, |end| (bottom - end).max(0));
            let start = state.logical_scroll_top().item_ix == 0
                && f32::from(state.logical_scroll_top().offset_in_item) <= 0.;
            let end = if view.core_rows < view.rows.len() {
                state
                    .bounds_for_item(view.core_rows)
                    .map_or(i32::MAX, |bounds| device(bounds.top()))
            } else {
                i32::MAX
            };
            Shot {
                lines,
                following: view.is_following(cx),
                followed: view.list.followed(),
                capped: view.list.cap().is_some(),
                below: device(view.list.below()),
                heights: view
                    .rows
                    .iter()
                    .enumerate()
                    .map(|(ix, row)| (row.key, view.list.height(ix).map(f32::from)))
                    .collect(),
                top_row: view
                    .rows
                    .get(state.logical_scroll_top().item_ix)
                    .map(|row| row.key),
                scale,
                blank,
                start,
                end,
                top,
                bottom,
            }
        })
    }

    /// Draws until frames stop changing and counts each under `step`. The
    /// first frame excludes movement below the toggled fold at row `below`
    /// in the previous frame.
    fn frames_below(&mut self, step: Step, below: Option<i32>) {
        let mut below = below;
        for _ in 0..4 {
            self.draw();
            let shot = self.shot();
            let same = self
                .last
                .as_ref()
                .is_some_and(|last| last.lines == shot.lines);
            self.measure(step, &shot, below);
            below = None;
            self.last = Some(shot);
            if same {
                break;
            }
        }
    }

    fn frames(&mut self, step: Step) {
        self.frames_below(step, None);
    }

    /// Measures line shifts since the previous frame. Ignores lines below
    /// `below` and checks for shifts in either direction above it.
    fn measure(&mut self, step: Step, shot: &Shot, below: Option<i32>) {
        let Some(last) = &self.last else {
            return;
        };
        if std::env::var("SHIFT_METER_DEBUG").is_ok() {
            eprintln!(
                "{step:?} below {below:?} following {} lines {} top {} bottom {} end {} blank {}\n{}",
                shot.following,
                shot.lines.len(),
                shot.top,
                shot.bottom,
                shot.end,
                shot.blank,
                last.render(shot)
            );
        }
        let following = shot.following && last.following;
        // Following allows lines to move up with new output. During a fold
        // toggle, only opening a fold while following allows this.
        let moved = moves(
            &last.lines,
            &shot.lines,
            following && (below.is_none() || self.lifting),
            below,
            last.blank,
            (last.end, shot.end),
        );
        if moved.room > 0 {
            self.meter
                .allowed
                .entry((Allowed::Room, step, self.view))
                .or_default()
                .add(moved.room);
        }
        let mut px = moved.px;
        // When the transcript gets shorter while following or closing a
        // fold, the end stays at the bottom. If everything fits, the start
        // stays at the top. Lines above the change can move down by the same
        // amount.
        if px > 0 && (shot.below.abs() <= 1 || shot.start) && (following || self.closing) {
            // Subtract the previous distance below the bottom edge and any
            // blank space now visible below the end.
            let lost = shot.lost_since(last) - last.below + shot.below.min(0);
            let (was, now) = (ids(&last.lines), ids(&shot.lines));
            // Lines below the first missing or changed line follow the end.
            // Ignore lines newly visible at the top of the view.
            let gone = was
                .iter()
                .filter(|(id, from)| {
                    now.get(*id)
                        .is_none_or(|to| shot.lines[*to].text != last.lines[**from].text)
                })
                .map(|(_, from)| last.lines[*from].row)
                .min()
                .unwrap_or(i32::MAX);
            // Find a new line below one visible in both frames.
            let mut above = None;
            let mut came = i32::MAX;
            let mut order: Vec<(&String, &usize)> = now.iter().collect();
            order.sort_by_key(|(_, at)| **at);
            for (id, _) in order {
                match was.get(id) {
                    Some(from) => above = Some(last.lines[*from].row),
                    None => {
                        if let Some(above) = above {
                            came = above + 1;
                            break;
                        }
                    }
                }
            }
            let change = gone.min(came).min(last.end);
            let moves: Vec<i32> = was
                .iter()
                .filter(|(_, from)| {
                    let row = last.lines[**from].row;
                    row < change && below.is_none_or(|below| row <= below)
                })
                .filter_map(|(id, from)| {
                    let to = &shot.lines[*now.get(id)?];
                    let from = &last.lines[*from];
                    (to.text == from.text).then_some(to.row - from.row)
                })
                .collect();
            if lost > 0 && !moves.is_empty() && moves.iter().all(|by| (by - lost).abs() <= 1) {
                self.meter
                    .allowed
                    .entry((Allowed::EndShorter, step, self.view))
                    .or_default()
                    .add(px);
                px = 0;
            }
        }
        // A line whose text stays keeps its column.
        let side = moved.side;
        // While following, the view can grow back by as much as it shrank.
        if following && step.takes() {
            self.taken += moved.up as i32;
        }
        if step.gives_back() && following && px > 0 && px as i32 <= self.taken {
            self.meter
                .allowed
                .entry((Allowed::GiveBack, step, self.view))
                .or_default()
                .add(px);
            self.taken -= px as i32;
            px = 0;
        }
        if !last.following && shot.following {
            self.taken = 0;
        }
        // (Sideways moves are counted on their own.)
        if side > 0 {
            self.meter
                .sideways
                .entry((step, self.view))
                .or_default()
                .add(side);
            if let Some((id, from, to)) = moved.side_line.clone() {
                let key = (step, self.view);
                if self
                    .meter
                    .side_examples
                    .get(&key)
                    .is_none_or(|(most, _)| side > *most)
                {
                    let example = format!(
                        "{}×{} at {}: {id} went from column {from} to {to} (device px)\n{}",
                        self.size.0,
                        self.size.1,
                        self.scale,
                        last.render(shot)
                    );
                    self.meter.side_examples.insert(key, (side, example));
                }
            }
        }
        let reader = if following {
            Reader::Following
        } else {
            Reader::Up
        };
        let size = (
            self.size.0 as u32,
            self.size.1 as u32,
            (self.scale * 100.).round() as u32,
        );
        self.meter
            .tallies
            .entry((step, self.view, reader))
            .or_default()
            .add(px);
        self.meter
            .sizes
            .entry((size, self.view, reader))
            .or_default()
            .add(px);
        if let Some((id, from, to)) = moved.line.clone().filter(|_| px > 0) {
            let text = last
                .lines
                .iter()
                .find(|line| line.row == from)
                .map_or("", |line| line.text.as_str());
            let what = if text.trim() == WORKING {
                What::Working
            } else if text.starts_with("Also") {
                What::Note
            } else {
                What::Other
            };
            let how = match () {
                _ if below.is_some() => How::Toggled,
                _ if !following => How::Up,
                _ if moved.all => How::AllDown,
                _ if last.start && shot.start => How::Short,
                _ if last.blank > 0 => How::Gap,
                _ => How::AtEnd,
            };
            let cause = (how, what);
            let key = (cause, step, self.view);
            self.meter.causes.entry(key).or_default().add(px);
            if self
                .meter
                .examples
                .get(&key)
                .is_none_or(|(most, _)| px > *most)
            {
                let example = format!(
                    "{}×{} at {}: {id} went from {from} to {to} (device px), {} px blank below the end, then {}{}\n{}",
                    size.0,
                    size.1,
                    self.scale,
                    last.blank,
                    shot.blank,
                    if last.start {
                        ", the start at the top"
                    } else {
                        ""
                    },
                    last.render(shot)
                );
                self.meter.examples.insert(key, (px, example));
            }
        }
    }

    /// Records the largest line shift from the previous frame to `shot`
    /// under the permitted movement `allowed`.
    fn allow(&mut self, allowed: Allowed, step: Step, shot: &Shot) {
        let Some(last) = &self.last else {
            return;
        };
        let (was, now) = (ids(&last.lines), ids(&shot.lines));
        let most = was
            .iter()
            .filter_map(|(id, from)| {
                let to = now.get(id)?;
                Some(last.lines[*from].row.abs_diff(shot.lines[*to].row))
            })
            .max()
            .unwrap_or(0);
        self.meter
            .allowed
            .entry((allowed, step, self.view))
            .or_default()
            .add(most);
    }

    fn row_count(&mut self) -> usize {
        self.transcript().map_or(0, |transcript| {
            self.cx.update(|cx| transcript.read(cx).rows.len())
        })
    }

    /// Updates the reference frame after the reader's own move without
    /// counting the shift.
    fn moved(&mut self) {
        for _ in 0..3 {
            self.draw();
        }
        let shot = self.shot();
        self.last = Some(shot);
    }

    /// Scrolls over the transcript. A positive `dy` scrolls up.
    fn wheel(&mut self, dy: f32) {
        let Some(last) = &self.last else {
            return;
        };
        let middle = (last.top + last.bottom) as f32 / 2. / self.scale;
        let position = point(px(self.size.0 * 0.6), px(middle));
        self.cx
            .update_window(self.window, |_, window, cx| {
                window.dispatch_event(
                    ScrollWheelEvent {
                        position,
                        delta: ScrollDelta::Pixels(point(px(0.), px(dy))),
                        ..Default::default()
                    }
                    .to_platform_input(),
                    cx,
                );
            })
            .unwrap();
    }

    /// Scrolls up a few lines if a reader who wants to stay scrolled up
    /// starts following again.
    fn scroll_up(&mut self) {
        let following = self.last.as_ref().is_some_and(|last| last.following);
        if self.scrolled && following {
            let lines = 2 + self.rng.below(6);
            self.wheel(lines as f32 * 20.);
            self.moved();
            self.taken = 0;
        }
    }

    /// Occasionally inserts a notice, job completion, user message, fold
    /// toggle, panel change, or resize. The composer and menu can change
    /// too. Returns true after a notice because subsequent agent text starts
    /// a new item.
    fn meanwhile(&mut self) -> bool {
        let notice = self.rng.chance(6);
        if notice {
            let text = self.some(3, 12);
            let level = if self.rng.chance(50) {
                Level::Warn
            } else {
                Level::Info
            };
            self.feed.notice(level, &text);
            self.frames(Step::Notice);
        }
        if let Some(job) = self.job
            && self.rng.chance(5)
        {
            self.job = None;
            self.feed.job_ended(
                job,
                arko::remote::JobState::Finished,
                Some("finished".into()),
            );
            self.frames(Step::JobEnds);
        }
        if self.waiting.is_none() && self.rng.chance(2) {
            let text = format!("Also {}", self.some(2, 8));
            self.notes += 1;
            self.feed.note(&text, Source::App, self.notes, Vec::new());
            self.waiting = Some(text);
            self.frames(Step::Waits);
        }
        if self.rng.chance(8) {
            self.toggle();
        }
        if self.rng.chance(4) {
            self.round_trip();
        }
        notice
    }

    /// The agent reads the message waiting.
    fn read_waiting(&mut self) {
        if let Some(text) = self.waiting.take() {
            self.feed.notes_sent(&[text]);
            self.frames(Step::Read);
        }
    }

    /// Changes a panel, the composer, the menu, the window height, or the
    /// view and then changes it back. The session sometimes produces output
    /// in between. Without new output, lines should return to their original
    /// rows.
    fn round_trip(&mut self) {
        let before = self.last.clone();
        let output = self.rng.chance(25);
        let kind = self.rng.below(6);
        let (open, close) = match kind {
            0 => (Step::TrayOpens, Step::TrayCloses),
            1 => (Step::ChipOpens, Step::ChipCloses),
            2 => (Step::ComposerGrows, Step::ComposerShrinks),
            3 => (Step::MenuOpens, Step::MenuCloses),
            4 => (Step::Shorter, Step::Taller),
            _ => (Step::ViewAway, Step::ViewBack),
        };
        self.change(kind, true);
        if open == Step::ViewAway {
            // (Another view is the reader's own move.)
            self.moved();
        } else {
            self.frames(open);
        }
        if output {
            let text = self.some(3, 10);
            self.feed.notice(Level::Info, &text);
            self.frames(Step::Notice);
        }
        self.change(kind, false);
        if close == Step::ViewBack {
            self.moved();
        } else {
            self.frames(close);
        }
        // The question chip comes with new output. Switching views while
        // following removes blank space like End does. If a fold pushed the
        // end off screen and another view reveals it, switching back also
        // returns to the end.
        let closes = kind == 5
            && before
                .as_ref()
                .is_some_and(|b| b.following && (b.blank > 0 || !b.followed));
        if !output
            && kind != 1
            && !closes
            && let (Some(before), Some(after)) = (before, self.last.clone())
        {
            let (was, now) = (ids(&before.lines), ids(&after.lines));
            let off = was
                .iter()
                .filter_map(|(id, from)| {
                    let (from, to) = (&before.lines[*from], &after.lines[*now.get(id)?]);
                    Some(to.row.abs_diff(from.row).max(to.x.abs_diff(from.x)))
                })
                .max()
                .unwrap_or(0);
            self.meter
                .trips
                .entry((open, self.view))
                .or_default()
                .add(off);
            let key = (open, self.view);
            if off > 0
                && self
                    .meter
                    .trip_examples
                    .get(&key)
                    .is_none_or(|(most, _)| off > *most)
            {
                let example = format!(
                    "{}×{} at {}: a line ended {off} device px off its place\n{}",
                    self.size.0,
                    self.size.1,
                    self.scale,
                    before.render(&after)
                );
                self.meter.trip_examples.insert(key, (off, example));
            }
        }
    }

    /// Opens (`on`) or closes what `kind` names.
    fn change(&mut self, kind: u64, on: bool) {
        let window = self.window;
        let workspace = self.workspace.clone();
        let session = self.session.clone();
        match kind {
            0 => {
                let reading = Reading {
                    approvals: if on {
                        vec![crate::approvals_tests::profile("a1", "reviewer")]
                    } else {
                        Vec::new()
                    },
                    ..Reading::default()
                };
                self.cx.update(|cx| {
                    session.update(cx, |session, cx| {
                        session.set_status(reading, arko::remote::Activity::default(), cx)
                    })
                });
            }
            1 => {
                let questions = if on {
                    let text = format!("Which {}?", self.words(2));
                    crate::questions::ask(&self.feed, &[("q1", &text)], true);
                    self.feed.open_questions()
                } else {
                    self.feed.set_question_state(
                        "q1",
                        arko::questions::QuestionState::Answered {
                            answer: "Yes".into(),
                        },
                    );
                    Vec::new()
                };
                let reading = Reading {
                    questions,
                    ..Reading::default()
                };
                self.cx.update(|cx| {
                    session.update(cx, |session, cx| {
                        session.set_status(reading, arko::remote::Activity::default(), cx)
                    })
                });
            }
            2 | 3 => {
                let text = match (kind, on) {
                    (2, true) => "One\ntwo\nthree\nfour".to_string(),
                    (3, true) => "/".to_string(),
                    _ => String::new(),
                };
                self.cx
                    .update_window(window, |_, window, cx| {
                        let view = workspace.read(cx).session_view().clone();
                        let composer = view.read(cx).composer().clone();
                        composer.update(cx, |composer, cx| composer.set_text(&text, window, cx));
                    })
                    .unwrap();
            }
            5 => {
                let view = if on {
                    VIEWS[(self.view + 1 + self.rng.below(2) as usize) % VIEWS.len()]
                } else {
                    VIEWS[self.view]
                };
                self.cx
                    .update(|cx| prefs::update(cx, |prefs| prefs.view = view));
            }
            _ => {
                let height = if on { self.size.1 - 120. } else { self.size.1 };
                let width = self.size.0;
                self.cx
                    .update_window(window, |_, window, _| {
                        window.resize(size(px(width), px(height)));
                    })
                    .unwrap();
            }
        }
    }

    /// Simulates a mouse press and release at `position`.
    fn click(&mut self, position: Point<Pixels>) {
        self.cx
            .update_window(self.window, |_, window, cx| {
                window.dispatch_event(
                    MouseMoveEvent {
                        position,
                        pressed_button: None,
                        modifiers: Modifiers::default(),
                    }
                    .to_platform_input(),
                    cx,
                );
                window.dispatch_event(
                    MouseDownEvent {
                        button: MouseButton::Left,
                        position,
                        modifiers: Modifiers::default(),
                        click_count: 1,
                        first_mouse: false,
                    }
                    .to_platform_input(),
                    cx,
                );
                window.dispatch_event(
                    MouseUpEvent {
                        button: MouseButton::Left,
                        position,
                        modifiers: Modifiers::default(),
                        click_count: 1,
                    }
                    .to_platform_input(),
                    cx,
                );
            })
            .unwrap();
        // A single click closes an open thought once the double-click
        // interval expires.
        self.wait(600);
    }

    /// Returns the row key and toggle ID of each visible fold from bottom to
    /// top.
    fn folds(&mut self) -> Vec<(RowKey, ElementId)> {
        let Some(transcript) = self.transcript() else {
            return Vec::new();
        };
        let keys: Vec<RowKey> = self.cx.update(|cx| {
            let view = transcript.read(cx);
            view.list
                .on_screen()
                .into_iter()
                .rev()
                .filter_map(|ix| view.rows.get(ix).map(|row| row.key))
                .collect()
        });
        keys.into_iter()
            .filter_map(|key| {
                let id = match key {
                    RowKey::Call(id) => ElementId::from(("call-toggle", id)),
                    RowKey::Thinking(id) => ElementId::from(("thinking-toggle", id)),
                    RowKey::Group(first) => ElementId::from(("group-toggle", first)),
                    RowKey::Count(first) => ElementId::from(("count-toggle", first)),
                    _ => return None,
                };
                Some((key, id))
            })
            .collect()
    }

    /// Returns the height of row `key` at its last layout, if available.
    fn row_height(&mut self, key: RowKey) -> Option<f32> {
        let transcript = self.transcript()?;
        self.cx.update(|cx| {
            let view = transcript.read(cx);
            let ix = view.rows.iter().position(|row| row.key == key)?;
            view.list
                .handle()
                .bounds_for_item(ix)
                .map(|bounds| f32::from(bounds.size.height))
        })
    }

    /// Returns a click position on the first line of toggle `id` if fully
    /// visible in the transcript.
    fn toggle_at(&mut self, id: &ElementId) -> Option<Point<Pixels>> {
        let last = self.last.clone()?;
        let id = id.clone();
        let bounds = self
            .cx
            .update_window(self.window, |_, window, _| {
                window
                    .try_find(id)
                    .filter(|found| found.visible())
                    .map(|found| found.bounds())
            })
            .ok()??;
        let (top, bottom) = (f32::from(bounds.top()), f32::from(bounds.bottom()));
        if top * self.scale < last.top as f32 || (top + 30.) * self.scale > last.bottom as f32 {
            return None;
        }
        let width = f32::from(bounds.size.width);
        Some(point(
            bounds.left() + px(24f32.min(width / 2.)),
            bounds.top() + px(12f32.min((bottom - top) / 2.).max(2.)),
        ))
    }

    /// Toggles the lowest fold among the last visible rows or reverses the
    /// previous toggle.
    fn toggle(&mut self) {
        let candidates = match self.opened.take() {
            Some(fold) => vec![fold],
            None => self.folds().into_iter().take(6).collect(),
        };
        let Some((key, id, at)) = candidates
            .into_iter()
            .find_map(|(key, id)| self.toggle_at(&id).map(|at| (key, id, at)))
        else {
            return;
        };
        let Some(last) = self.last.clone() else {
            return;
        };
        // The line clicked, and how tall a line is.
        let y = (f32::from(at.y) * self.scale).round() as i32;
        let line = last
            .lines
            .windows(2)
            .map(|pair| pair[1].row - pair[0].row)
            .filter(|gap| *gap > 0)
            .min()
            .unwrap_or(24)
            .max((16. * self.scale) as i32)
            + 2;
        let Some(row) = last
            .lines
            .iter()
            .map(|line| line.row)
            .filter(|row| (row - y).abs() <= line)
            .min_by_key(|row| (row - y).abs())
        else {
            return;
        };
        let height = self.row_height(key);
        let count = self.row_count();
        self.click(at);
        self.draw();
        let shot = self.shot();
        // (A turn's count opens to rows of its own.)
        let opened = self.row_count() > count
            || match (height, self.row_height(key)) {
                (Some(before), Some(after)) => after > before,
                _ => shot.lines.len() > last.lines.len(),
            };
        let step = if opened {
            Step::FoldOpens
        } else {
            Step::FoldCloses
        };
        if opened {
            self.opened = Some((key, id));
        }
        // The clicked line and those above it should stay in place. While
        // following, opening a fold can move lines up to keep the end
        // visible. Closing a fold that capped the view returns to the end.
        let capped_closes = last.capped && !opened && !shot.capped;
        self.lifting = last.followed && opened;
        self.closing = !opened;
        let mut shot = shot;
        let mut row = Some(row);
        for _ in 0..4 {
            let same = self
                .last
                .as_ref()
                .is_some_and(|last| last.lines == shot.lines);
            if capped_closes {
                self.allow(Allowed::CapCloses, step, &shot);
            } else {
                self.measure(step, &shot, row);
            }
            row = row.and_then(|clicked| {
                let was = ids(&self.last.as_ref()?.lines);
                let now = ids(&shot.lines);
                let last = &self.last.as_ref()?.lines;
                let id = was.iter().find(|(_, at)| last[**at].row == clicked)?.0;
                Some(shot.lines[*now.get(id)?].row)
            });
            self.last = Some(shot);
            if same {
                break;
            }
            self.draw();
            shot = self.shot();
        }
        self.lifting = false;
        self.closing = false;
        self.scroll_up();
    }

    /// Streams a thought after the current activity.
    fn think(&mut self) {
        if self.live == Live::Reply {
            return;
        }
        let text = self.some(2, 4);
        think(&self.feed, &text);
        self.live = Live::Thought;
        self.frames(Step::WorkingThought);
        for _ in 0..self.rng.below(5) {
            let n = 2 + self.rng.below(10);
            let more = match self.rng.below(6) {
                0 => format!("\n\n{}", self.words(n)),
                _ => format!(" {}", self.words(n)),
            };
            think(&self.feed, &more);
            self.frames(Step::ThoughtGrows);
            self.meanwhile();
        }
    }

    /// Adds a call after the current activity, then the result and
    /// "Working…".
    fn call(&mut self) {
        let step = if self.live == Live::Thought {
            Step::ThoughtCall
        } else {
            Step::WorkingCall
        };
        let file = format!("src/{}/{}.rs", self.name('d'), self.words(1));
        let lines = 1 + self.rng.below(6);
        let (tool, parameters, output) = match self.rng.below(10) {
            0..=4 => {
                let text: Vec<String> = (0..lines)
                    .map(|n| format!("{} | {}", n + 1, self.some(2, 6)))
                    .collect();
                (
                    "read_file",
                    vec![("path", serde_json::Value::from(file.clone()))],
                    text.join("\n"),
                )
            }
            5..=6 => {
                let old = self.some(2, 3);
                let new = self.some(2, 3);
                (
                    "edit_file",
                    vec![
                        ("path", serde_json::Value::from(file.clone())),
                        ("old_string", old.clone().into()),
                        ("new_string", new.clone().into()),
                    ],
                    format!("Edited {file} at line 3:\n3 | {new}"),
                )
            }
            7..=8 => {
                let command = format!("cargo test {}", self.words(2));
                let text: Vec<String> = (0..lines)
                    .map(|_| format!("{} ok", self.some(2, 5)))
                    .collect();
                (
                    "shell",
                    vec![("command", serde_json::Value::from(command))],
                    format!("exit code 0, 1.0 s\n{}", text.join("\n")),
                )
            }
            _ => {
                let command = format!("npm run {}", self.words(2));
                (
                    "terminal_start",
                    vec![("command", serde_json::Value::from(command.clone()))],
                    "Started a job.".to_string(),
                )
            }
        };
        let id = call(&self.feed, "main", tool, &parameters);
        self.frames(step);
        self.meanwhile();
        result(&self.feed, "main", id, tool, &output);
        if tool == "terminal_start" && self.job.is_none() {
            let job = uuid::Uuid::new_v4();
            self.feed.job_started(
                arko::remote::JobStart::new(job, "main", arko::remote::JobKind::Command, "npm run")
                    .made_by(id),
            );
            self.job = Some(job);
        }
        self.live = Live::Result;
        self.frames(Step::Result);
        self.meanwhile();
    }

    /// Streams the reply in chunks after the current activity. Pauses can
    /// bring back "Working…" and lead to a call.
    fn reply(&mut self) {
        let step = match self.live {
            Live::Result => Step::CallReply,
            Live::Thought => Step::ThoughtReply,
            _ => Step::WorkingReply,
        };
        let first = self.some(1, 4);
        say(&self.feed, "main", &first);
        self.live = Live::Reply;
        self.frames(step);
        let mut bold = false;
        for _ in 0..6 + self.rng.below(20) {
            let words = self.some(1, 6);
            let piece = match self.rng.below(100) {
                0..=9 => format!("\n\n{words}"),
                10..=19 if bold => {
                    bold = false;
                    format!(" {words}**")
                }
                10..=19 => {
                    bold = true;
                    format!(" **{words}")
                }
                20..=25 if !bold => format!("\n- {words}"),
                26..=28 if !bold => format!("\n\n## {words}\n\n"),
                29..=32 => format!(" `{words}`"),
                _ => format!(" {words}"),
            };
            say(&self.feed, "main", &piece);
            self.frames(Step::ReplyGrows);
            self.meanwhile();
            if self.rng.chance(8) {
                if bold {
                    say(&self.feed, "main", "**");
                    bold = false;
                }
                // It pauses, and Working… shows after a while.
                self.wait(2_500);
                self.live = Live::Working;
                self.frames(Step::ReplyWorking);
                if self.rng.chance(50) {
                    self.call();
                    let more = self.some(1, 4);
                    say(&self.feed, "main", &more);
                    self.live = Live::Reply;
                    self.frames(Step::CallReply);
                } else {
                    let more = format!(" {}", self.some(1, 4));
                    say(&self.feed, "main", &more);
                    self.live = Live::Reply;
                    self.frames(Step::WorkingReply);
                }
            }
        }
        if bold {
            say(&self.feed, "main", "**");
            self.frames(Step::ReplyGrows);
        }
    }

    /// A turn, from the user's message to its end.
    fn turn(&mut self) {
        self.scroll_up();
        let text = format!("Please {}", self.some(3, 12));
        self.feed.user(&text, Source::App, Delivery::Turn);
        self.feed.turn_started();
        self.live = Live::Working;
        self.frames(Step::Asked);
        self.meanwhile();
        for _ in 0..1 + self.rng.below(3) {
            if self.rng.chance(60) {
                self.think();
            }
            for _ in 0..self.rng.below(5) {
                if self.rng.chance(30) {
                    self.think();
                }
                self.call();
            }
            if self.rng.chance(30) {
                self.read_waiting();
            }
            self.reply();
        }
        self.read_waiting();
        let ended = format!("{} s · $0.01", self.words(1));
        self.feed.turn_ended(&ended, None);
        self.frames(Step::TurnEnds);
        if self.opened.is_some() {
            self.toggle();
        }
    }
}

/// Pixel ratios used in rotation.
const SCALES: [f32; 4] = [1., 1.25, 1.5, 2.];

/// Window sizes for the meter. The default run uses the first three.
const SIZES: [(f32, f32); 6] = [
    (900., 640.),
    (1300., 900.),
    (700., 480.),
    (1100., 560.),
    (640., 820.),
    (1500., 1000.),
];

/// Runs each view both while following and while scrolled up. With `seeds`,
/// runs that many sessions at every size with thinking both folded and
/// expanded. Otherwise, runs one at each of the first three sizes and
/// alternates between folded and expanded thinking.
fn measure(seeds: Option<u64>) -> Meter {
    let mut meter = Meter::default();
    let (sizes, turns) = match seeds {
        Some(_) => (&SIZES[..], 4),
        None => (&SIZES[..3], 2),
    };
    for seed in 0..seeds.unwrap_or(1) {
        for (at, size) in sizes.iter().enumerate() {
            for view in 0..VIEWS.len() {
                let whole = match seeds {
                    Some(_) => vec![false, true],
                    None => vec![(at + view) % 2 == 1],
                };
                for thinking in whole {
                    for scrolled in [false, true] {
                        let seed = 1
                            + seed * 1000
                            + at as u64 * 20
                            + view as u64 * 4
                            + u64::from(thinking) * 2
                            + u64::from(scrolled);
                        let scale = SCALES[(at + view + seed as usize) % SCALES.len()];
                        let mut run =
                            Run::new(seed, view, (*size, scale), scrolled, thinking, &mut meter);
                        for _ in 0..turns {
                            run.turn();
                        }
                    }
                }
            }
        }
    }
    meter
}

#[path = "following_tests.rs"]
mod following;

#[test]
fn no_line_moves_down_as_an_agent_works() {
    let seeds = std::env::var("SHIFT_METER_SEEDS")
        .ok()
        .and_then(|seeds| seeds.parse().ok());
    let meter = measure(seeds);
    let table = format!(
        "{} frames, {} moved a line, and {} round trips left a line off its row. Each cell is frames · frames that moved a line · the most device px / all device px.\n\n{}\n{}\n{}\n{}",
        meter.frames(),
        meter.shifted(),
        meter.trips_off(),
        meter.table(),
        meter.size_table(),
        meter.cause_table(),
        meter.trip_table(),
    );
    let table = format!(
        "{table}\nLines that moved sideways on their rows, which the test reports and doesn't fail on: a thought shown whole stands a device pixel right of the lines beside it at a pixel ratio of 1.5, and the lines take each other's column as it ends. Each cell is frames · the most device px / all device px.\n\n{}",
        meter.side_table()
    );
    let table = format!(
        "{table}\nThe moves the test allows. \"Working…\" and a note waiting at the end go down into the blank space below the end as what comes above them takes their place. A taller view gives back what a shorter one took. Each cell is frames · the most device px / all device px.\n\n{}",
        meter.allowed_table()
    );
    if let Ok(path) = std::env::var("SHIFT_METER_OUT") {
        std::fs::write(
            &path,
            format!(
                "{table}\n## The largest move of each cause, step and view\n\n{}",
                meter.examples()
            ),
        )
        .unwrap();
    }
    assert!(meter.frames() > 500, "{} frames", meter.frames());
    assert_eq!(
        meter.shifted() + meter.trips_off(),
        0,
        "\n{table}\n{}",
        meter.examples()
    );
}

/// Checks that downward shifts count when the end remains at the bottom and
/// the transcript hasn't shrunk. If it has shrunk, the lines can move down
/// by the height lost.
#[test]
fn the_meter_counts_a_line_that_jumps_down_at_the_end() {
    // (The row at the top got `by` shorter.)
    let lose = |shot: &mut Shot, by: f32| {
        let top = shot.top_row;
        let row = shot
            .heights
            .iter_mut()
            .find(|(key, _)| Some(*key) == top)
            .unwrap();
        row.1 = row.1.map(|height| height - by);
    };
    let mut meter = Meter::default();
    {
        let mut run = Run::with_history(0, ((900., 640.), 1.), 4, &mut meter);
        run.feed.user("Please w9991", Source::App, Delivery::Turn);
        run.feed.turn_started();
        let text = format!("{}\n\n{}", run.some(30, 5), run.some(30, 5));
        say(&run.feed, "main", &text);
        run.frames(Step::ReplyGrows);
        let last = run.last.clone().unwrap();
        assert!(
            last.followed && last.below == 0,
            "the end on the bottom edge"
        );
        let (id, at) = ids(&last.lines)
            .into_iter()
            .min_by_key(|(_, at)| (*at as i32 - last.lines.len() as i32 / 2).abs())
            .unwrap();
        let mut shot = last.clone();
        shot.lines[at].row += 5;
        run.measure(Step::ReplyGrows, &shot, None);
        assert_eq!(run.meter.shifted(), 1, "{id} went down 5 device px");
        // All lines moved down by the height lost.
        let mut shot = last.clone();
        for line in &mut shot.lines {
            line.row += 5;
        }
        lose(&mut shot, 5.);
        run.measure(Step::ReplyGrows, &shot, None);
        assert_eq!(run.meter.shifted(), 1);
        // A single line moving down by that amount still counts as a shift.
        let mut shot = last.clone();
        shot.lines[at].row += 5;
        lose(&mut shot, 5.);
        run.measure(Step::ReplyGrows, &shot, None);
        assert_eq!(run.meter.shifted(), 2);
        // Everything fits now. The start aligns with the top edge, so
        // subtract the new gap below the end from the allowed movement.
        let mut shot = last.clone();
        for line in &mut shot.lines {
            line.row += 30;
        }
        lose(&mut shot, 48.);
        (shot.start, shot.below) = (true, -18);
        run.measure(Step::ReplyGrows, &shot, None);
        assert_eq!(run.meter.shifted(), 2);
        // Moving by the full height lost would overshoot.
        for line in &mut shot.lines {
            line.row += 18;
        }
        run.measure(Step::ReplyGrows, &shot, None);
        assert_eq!(run.meter.shifted(), 3);
        // An upward shift also counts when the reader has scrolled up.
        run.last.as_mut().unwrap().following = false;
        let mut shot = last.clone();
        shot.following = false;
        shot.lines[at].row -= 5;
        run.measure(Step::ReplyGrows, &shot, None);
        assert_eq!(run.meter.shifted(), 4);
    }
}

/// Opens a Quiet session for answer panel tests and waits for twelve turns
/// of history to settle. The window size is in logical pixels.
fn with_turns(
    size: (f32, f32),
) -> (
    HeadlessAppContext,
    AnyWindowHandle,
    Entity<Workspace>,
    Entity<LiveSession>,
    Feed,
) {
    let (mut cx, window, workspace, session, feed) = open(size, 1., View::Quiet, false);
    for n in 0..12 {
        feed.user(&format!("Question {n}"), Source::App, Delivery::Turn);
        feed.turn_started();
        feed.reply(&format!(
            "Reply {n}. The parser reads its input as it arrives, a chunk at a time."
        ));
        feed.turn_ended("3 s · $0.01", None);
    }
    real::settle(&mut cx, window);
    (cx, window, workspace, session, feed)
}

/// The session's status with `questions` open and `approvals` waiting.
fn ask(
    cx: &mut HeadlessAppContext,
    session: &Entity<LiveSession>,
    feed: &Feed,
    questions: &[&str],
    approvals: usize,
) {
    let asked: Vec<(String, &str)> = questions
        .iter()
        .enumerate()
        .map(|(n, text)| (format!("q{n}"), *text))
        .collect();
    let asked: Vec<(&str, &str)> = asked
        .iter()
        .map(|(id, text)| (id.as_str(), *text))
        .collect();
    if !asked.is_empty() {
        crate::questions::ask(feed, &asked, true);
    }
    let reading = Reading {
        questions: feed.open_questions(),
        approvals: (0..approvals)
            .map(|n| crate::approvals_tests::profile(&format!("a{n}"), "reviewer"))
            .collect(),
        ..Reading::default()
    };
    cx.update(|cx| {
        session.update(cx, |session, cx| {
            session.set_status(reading, arko::remote::Activity::default(), cx)
        })
    });
}

/// The bounds of the element `id` in `window`, if it shows.
fn bounds_of(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    id: impl Into<ElementId>,
) -> Option<Bounds<Pixels>> {
    let id = id.into();
    cx.update_window(window, |_, window, _| {
        window.try_find(id).map(|found| found.bounds())
    })
    .unwrap()
}

/// The bounds of the transcript's screen, as last laid out.
fn transcript_bounds(cx: &mut HeadlessAppContext, workspace: &Entity<Workspace>) -> Bounds<Pixels> {
    cx.update(|cx| {
        let view = workspace.read(cx).session_view().clone();
        let transcript = view.read(cx).transcript(cx).cloned().unwrap();
        transcript.read(cx).list.viewport_bounds()
    })
}

/// The transcript's screen and its last row, as drawn.
fn transcript_end(
    cx: &mut HeadlessAppContext,
    window: AnyWindowHandle,
    workspace: &Entity<Workspace>,
) -> (Bounds<Pixels>, Bounds<Pixels>) {
    let last = cx.update(|cx| {
        let view = workspace.read(cx).session_view().clone();
        let transcript = view.read(cx).transcript(cx).cloned().unwrap();
        transcript.read(cx).rows.last().unwrap().key
    });
    let transcript = transcript_bounds(cx, workspace);
    let row = bounds_of(cx, window, super::row::element_id(last)).unwrap();
    (transcript, row)
}

/// Checks that the answer panel takes space from the transcript above the
/// composer. While following, the end stays visible with the same gap below
/// it as the panel opens, closes, and reopens.
#[test]
fn a_followers_end_stays_above_the_answer_panel() {
    // The panel here takes less space than the transcript keeps. The tall
    // tray test below covers the opposite case.
    let (mut cx, window, workspace, session, feed) = with_turns((900., 900.));
    let (before, end) = transcript_end(&mut cx, window, &workspace);
    let blank = before.bottom() - end.bottom();
    let check = |cx: &mut HeadlessAppContext, what: &str| {
        let (shown, end) = transcript_end(cx, window, &workspace);
        assert!(
            (shown.bottom() - end.bottom() - blank).abs() < px(1.),
            "{what}: the end {end:?} in {shown:?}, {blank:?} below it before"
        );
        shown
    };
    ask(
        &mut cx,
        &session,
        &feed,
        &["Tabs or spaces?", "Push now?"],
        0,
    );
    real::settle(&mut cx, window);
    let panel = bounds_of(&mut cx, window, "answer-panel").expect("the panel opens");
    let asked = check(&mut cx, "asked");
    assert!(asked.bottom() <= panel.top(), "{asked:?} {panel:?}");
    let view = cx.update(|cx| workspace.read(cx).session_view().clone());
    // The chip above the composer indicates pending questions after the
    // panel closes.
    cx.update(|cx| {
        let panel = view.read(cx).answer_panel().cloned().unwrap();
        panel.update(cx, |_, cx| {
            cx.emit(crate::questions::AnswerPanelEvent::Close)
        });
    });
    real::settle(&mut cx, window);
    assert!(bounds_of(&mut cx, window, "answer-panel").is_none());
    let closed = check(&mut cx, "closed");
    assert!(closed.size.height > asked.size.height);
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |view, cx| view.answer_questions(window, cx))
    })
    .unwrap();
    real::settle(&mut cx, window);
    assert!(bounds_of(&mut cx, window, "answer-panel").is_some());
    let opened = check(&mut cx, "opened again");
    assert_eq!(opened.size.height, asked.size.height);
}

/// Checks that opening the answer panel preserves line positions when the
/// reader has scrolled up.
#[test]
fn a_reader_keeps_their_place_as_the_answer_panel_opens() {
    let (mut cx, window, workspace, session, feed) = with_turns((900., 700.));
    let transcript = transcript_bounds(&mut cx, &workspace);
    cx.update_window(window, |_, window, cx| {
        window.dispatch_event(
            ScrollWheelEvent {
                position: transcript.center(),
                delta: ScrollDelta::Pixels(point(px(0.), px(300.))),
                ..Default::default()
            }
            .to_platform_input(),
            cx,
        );
    })
    .unwrap();
    real::settle(&mut cx, window);
    let rows = |cx: &mut HeadlessAppContext| {
        cx.update(|cx| {
            let view = workspace.read(cx).session_view().clone();
            let transcript = view.read(cx).transcript(cx).cloned().unwrap();
            transcript
                .read(cx)
                .rows
                .iter()
                .map(|row| row.key)
                .collect::<Vec<_>>()
        })
    };
    // The first row drawn whole at the top.
    let top = rows(&mut cx)
        .into_iter()
        .filter_map(|key| {
            let found = bounds_of(&mut cx, window, super::row::element_id(key))?;
            (found.top() >= transcript.top()).then_some((key, found.top()))
        })
        .next()
        .unwrap();
    ask(&mut cx, &session, &feed, &["Tabs or spaces?"], 0);
    real::settle(&mut cx, window);
    assert!(bounds_of(&mut cx, window, "answer-panel").is_some());
    let now = bounds_of(&mut cx, window, super::row::element_id(top.0)).unwrap();
    assert!((now.top() - top.1).abs() < px(0.5), "{top:?} now {now:?}");
}

/// Checks that the answer panel and approval tray scroll together in a short
/// window with the composer expanded. The newest lines and composer stay
/// visible with room for a whole button. At the smallest window size and
/// 150% zoom, the transcript also gives up space. At 200%, the composer
/// scrolls with the panels so every button remains accessible.
#[test]
fn the_panel_and_the_tray_give_way_in_a_short_window() {
    for (size, zoom) in [
        ((900., 460.), 1.),
        ((400., 300.), 1.),
        ((400., 300.), 1.5),
        ((400., 300.), 2.),
    ] {
        let (mut cx, window, workspace, session, feed) = with_turns(size);
        cx.update(|cx| {
            prefs::update(cx, |prefs| {
                prefs.input.composer_expanded = true;
                prefs.appearance.zoom = zoom;
            })
        });
        real::settle(&mut cx, window);
        ask(
            &mut cx,
            &session,
            &feed,
            &[
                "Tabs or spaces for the new files?",
                "Which tests should I run before I push?",
                "Which branch should the change go to?",
            ],
            5,
        );
        real::settle(&mut cx, window);
        let rem = cx
            .update_window(window, |_, window, _| window.rem_size())
            .unwrap();
        let transcript = transcript_bounds(&mut cx, &workspace);
        // Exclude space reserved for shadows. The transcript and composer
        // extend under the shadows.
        let room = px(12.);
        let column = bounds_of(&mut cx, window, "composer-above").unwrap();
        let above = Bounds::from_corners(
            point(column.left() + room, column.top() + room),
            point(column.right() - room, column.bottom() - room),
        );
        let composer = bounds_of(&mut cx, window, "composer").unwrap();
        let send = bounds_of(&mut cx, window, "answer-send").unwrap();
        let approve = bounds_of(&mut cx, window, "approval-approve").unwrap();
        if zoom == 1. {
            assert!(
                transcript.size.height >= rem * 4. - px(0.5),
                "{size:?} {transcript:?}"
            );
            assert!(transcript.bottom() <= above.top() + px(0.5), "{size:?}");
        }
        let composer_scrolls = cx
            .update_window(window, |_, window, _| {
                window
                    .within("composer-above")
                    .try_find("composer")
                    .is_some()
            })
            .unwrap();
        if !composer_scrolls {
            assert!(
                above.bottom() <= composer.top(),
                "{size:?} {above:?} {composer:?}"
            );
            assert!(composer.bottom() <= px(size.1), "{size:?} {composer:?}");
        }
        for button in [send, approve] {
            assert!(
                above.size.height >= button.size.height,
                "{size:?} {above:?} can't hold {button:?}"
            );
        }
        // The wheel over their column brings each button whole into sight.
        let wheel = |cx: &mut HeadlessAppContext, by: f32| {
            cx.update_window(window, |_, window, cx| {
                window.dispatch_event(
                    ScrollWheelEvent {
                        position: point(above.left() + px(2.), above.top() + px(2.)),
                        delta: ScrollDelta::Pixels(point(px(0.), px(by))),
                        ..Default::default()
                    }
                    .to_platform_input(),
                    cx,
                );
            })
            .unwrap();
            real::settle(cx, window);
        };
        let ids: &[&str] = if composer_scrolls {
            &["answer-send", "approval-approve", "send"]
        } else {
            &["answer-send", "approval-approve"]
        };
        for &id in ids {
            wheel(&mut cx, 2000.);
            let whole = (0..60).any(|_| {
                let button = bounds_of(&mut cx, window, id).unwrap();
                let whole = button.top() >= above.top() - px(0.5)
                    && button.bottom() <= above.bottom() + px(0.5);
                if !whole {
                    wheel(&mut cx, -20.);
                }
                whole
            });
            assert!(
                whole,
                "{size:?} at {zoom}: {id} never shows whole in {above:?}"
            );
        }
    }
}

/// Checks that closing a tall approval tray restores the lines without
/// leaving extra space below the end while following. The end can fall more
/// than a full viewport below the bottom edge while the tray is open.
#[test]
fn a_tall_tray_that_closes_gives_the_lines_back() {
    let (mut cx, window, workspace, session, feed) = with_turns((900., 700.));
    let (before, end) = transcript_end(&mut cx, window, &workspace);
    let blank = before.bottom() - end.bottom();
    ask(&mut cx, &session, &feed, &[], 8);
    real::settle(&mut cx, window);
    ask(&mut cx, &session, &feed, &[], 0);
    real::settle(&mut cx, window);
    let (closed, end) = transcript_end(&mut cx, window, &workspace);
    assert!(
        (closed.bottom() - end.bottom() - blank).abs() < px(1.),
        "the end {end:?} in {closed:?}, {blank:?} below it before"
    );
}
