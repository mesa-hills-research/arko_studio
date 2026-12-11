//! Where the long lines of monospaced text break, as Arko breaks them in its
//! terminal: at a space where there is one, else in a word too long for a
//! row, each row after a line's first going on under the line's own indent
//! (a hanging indent), and a file's lines under their code, past their
//! numbers.
//!
//! GPUI's text has no hanging indent, so a [`Plan`] puts the breaks into
//! the text it draws, each a line break and the indent, and the text draws
//! without wrapping of its own. The rows drawn are then the plan's, and the
//! height estimated from the plan is the height drawn. The plan maps the
//! drawn text back to the source, so Find's marks and the code's colours
//! land where they belong, and a copy of the text holds the source as it
//! is, without the breaks.
//!
//! The widths are the code font's own advances, measured once a character
//! with the text system, so a character drawn from a fallback font is as
//! wide in the plan as on screen.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::base::{
    TextSelection, TextSelectionEvent, TextSelectionHandle, TextSelectionRegistration,
    TextSelectionRun,
};
use gpui_kit::*;
use unicode_segmentation::UnicodeSegmentation as _;

/// Room past the edge a row may take, for the sums of fractional widths.
const SLACK: f32 = 0.01;

/// The widths of the code font's characters at its size, and of the
/// clusters of characters drawn as one (an emoji of several, a flag), each
/// measured the first time it's needed.
pub(super) struct Widths {
    font: FontId,
    size: Pixels,
    text_system: Arc<TextSystem>,
    ascii: [Option<f32>; 128],
    other: HashMap<char, f32>,
    clusters: HashMap<String, f32>,
    lines: WindowTextSystem,
    spec: Font,
    /// What they were measured for: the font's family, its features and its
    /// size.
    key: (SharedString, FontFeatures, Pixels),
}

impl Widths {
    pub fn new(family: SharedString, features: FontFeatures, size: Pixels, cx: &App) -> Self {
        let text_system = cx.text_system().clone();
        let spec = Font {
            features: features.clone(),
            ..font(family.clone())
        };
        let font = text_system.resolve_font(&spec);
        Self {
            font,
            size,
            lines: WindowTextSystem::new(text_system.clone()),
            text_system,
            ascii: [None; 128],
            other: HashMap::new(),
            clusters: HashMap::new(),
            spec,
            key: (family, features, size),
        }
    }

    /// Whether these are the widths of the code font `family` with
    /// `features` at `size`.
    pub fn are_for(&self, family: &SharedString, features: &FontFeatures, size: Pixels) -> bool {
        self.key.0 == *family && self.key.1 == *features && self.key.2 == size
    }

    /// The width `c` takes in a line.
    pub fn of(&mut self, c: char) -> f32 {
        if zero_width(c) {
            return 0.;
        }
        let measure = |c| f32::from(self.text_system.layout_width(self.font, self.size, c));
        if (c as u32) < 128 {
            let slot = &mut self.ascii[c as usize];
            match *slot {
                Some(width) => width,
                None => *slot.insert(measure(c)),
            }
        } else {
            *self.other.entry(c).or_insert_with(|| measure(c))
        }
    }

    /// The width the grapheme cluster `cluster` takes in a line.
    pub fn of_cluster(&mut self, cluster: &str) -> f32 {
        let mut chars = cluster.chars();
        match (chars.next(), chars.next()) {
            (Some(c), None) => self.of(c),
            (None, _) => 0.,
            _ => {
                if let Some(width) = self.clusters.get(cluster) {
                    return *width;
                }
                let run = TextRun {
                    len: cluster.len(),
                    font: self.spec.clone(),
                    color: Hsla::default(),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                let line = self.lines.layout_line(cluster, self.size, &[run], None);
                let width = f32::from(line.width);
                self.clusters.insert(cluster.to_string(), width);
                width
            }
        }
    }
}

/// Whether `c` takes no room of its own: a mark that combines with the
/// character before it, a joiner or a variation selector (measured on its
/// own, a mark may come out as wide as the dotted circle it would sit on).
fn zero_width(c: char) -> bool {
    matches!(
        c,
        '\u{0300}'..='\u{036F}'
            | '\u{1AB0}'..='\u{1AFF}'
            | '\u{1DC0}'..='\u{1DFF}'
            | '\u{20D0}'..='\u{20FF}'
            | '\u{FE00}'..='\u{FE0F}'
            | '\u{FE20}'..='\u{FE2F}'
            | '\u{200B}'..='\u{200D}'
    )
}

/// A soft break in the drawn text: where in the source the row after it
/// starts, where that is in the drawn text, and the bytes put in before it
/// (the line break and the indent).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Break {
    source: usize,
    drawn: usize,
    inserted: usize,
}

/// A text's lines broken to a width, as it draws.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Plan {
    /// The text as it draws, with its breaks.
    pub drawn: SharedString,
    breaks: Vec<Break>,
    /// The rows it draws.
    pub rows: usize,
    /// Whether it was broken to a width, so the text draws without wrapping
    /// of its own.
    pub fixed: bool,
    /// Its parts as a [`SoftText`] lays them out, made once.
    chunks: std::cell::OnceCell<Vec<(usize, SharedString, usize)>>,
}

impl Plan {
    /// `text` broken to `width` pixels in the code font of `widths`, its
    /// lines numbered in a gutter `numbers` wide where it's a file's.
    pub fn new(
        text: &str,
        width: f32,
        numbers: usize,
        widths: &mut impl FnMut(&str) -> f32,
    ) -> Self {
        let mut drawn = String::with_capacity(text.len());
        let mut breaks = Vec::new();
        let mut copied = 0;
        let rows = each_break(text, width, numbers, widths, |at, indent| {
            drawn.push_str(&text[copied..at]);
            let before = drawn.len();
            drawn.push('\n');
            drawn.extend(std::iter::repeat_n(' ', indent));
            breaks.push(Break {
                source: at,
                drawn: drawn.len(),
                inserted: drawn.len() - before,
            });
            copied = at;
        });
        drawn.push_str(&text[copied..]);
        Self {
            drawn: drawn.into(),
            breaks,
            rows,
            fixed: true,
            chunks: Default::default(),
        }
    }

    /// `text` as it is, for a text drawn before the width is known.
    pub fn unbroken(text: &str) -> Self {
        Self {
            drawn: SharedString::from(text.to_string()),
            breaks: Vec::new(),
            rows: text.split('\n').count(),
            fixed: false,
            chunks: Default::default(),
        }
    }

    /// Where byte `at` of the source is in the drawn text. A break's
    /// insertion comes before the byte it breaks at.
    pub fn drawn_at(&self, at: usize) -> usize {
        let n = self.breaks.partition_point(|b| b.source <= at);
        match n {
            0 => at,
            n => at + self.breaks[n - 1].drawn - self.breaks[n - 1].source,
        }
    }

    /// Where the drawn text's byte `at` is in the source. A byte a break
    /// put in is where the break is.
    pub fn source_at(&self, at: usize) -> usize {
        let n = self.breaks.partition_point(|b| b.drawn - b.inserted <= at);
        match n {
            0 => at,
            n => {
                let b = self.breaks[n - 1];
                b.source + at.saturating_sub(b.drawn)
            }
        }
    }

    /// The part of the source the drawn text's `range` shows.
    pub fn source_range(&self, range: Range<usize>) -> Range<usize> {
        self.source_at(range.start)..self.source_at(range.end)
    }

    /// The source's `range` in the drawn text, in pieces that leave out
    /// what the breaks put in.
    pub fn drawn_ranges(&self, range: Range<usize>) -> impl Iterator<Item = Range<usize>> + '_ {
        let first = self.breaks.partition_point(|b| b.source <= range.start);
        let inside = self.breaks[first..]
            .iter()
            .take_while(move |b| b.source < range.end);
        let mut start = self.drawn_at(range.start);
        let end = range.end;
        inside
            .map(Some)
            .chain(std::iter::once(None))
            .filter_map(move |b| {
                let piece = match b {
                    Some(b) => {
                        let piece = start..b.drawn - b.inserted;
                        start = b.drawn;
                        piece
                    }
                    None => start..self.drawn_end(end),
                };
                (piece.start < piece.end).then_some(piece)
            })
    }

    /// Where the end of a range at source byte `at` is in the drawn text,
    /// before a break's insertion there.
    fn drawn_end(&self, at: usize) -> usize {
        let n = self.breaks.partition_point(|b| b.source < at);
        match n {
            0 => at,
            n => at + self.breaks[n - 1].drawn - self.breaks[n - 1].source,
        }
    }

    /// `styles` of the source, as they fall in the drawn text.
    pub fn drawn_styles<S: Copy>(&self, styles: Vec<(Range<usize>, S)>) -> Vec<(Range<usize>, S)> {
        if self.breaks.is_empty() {
            return styles;
        }
        styles
            .into_iter()
            .flat_map(|(range, style)| self.drawn_ranges(range).map(move |piece| (piece, style)))
            .collect()
    }
}

/// The rows `text` takes broken to `width` ([`Plan::new`]), without the
/// text drawn.
pub(super) fn rows(
    text: &str,
    width: f32,
    numbers: usize,
    widths: &mut impl FnMut(&str) -> f32,
) -> usize {
    each_break(text, width, numbers, widths, |_, _| {})
}

/// The length of the gutter `line` starts with, a file's line's number
/// `numbers` wide and the two characters after it, if it has one.
fn gutter(line: &str, numbers: usize) -> usize {
    if numbers == 0 {
        return 0;
    }
    let numbered = line.get(..numbers).is_some_and(|gutter| {
        gutter
            .bytes()
            .all(|byte| byte.is_ascii_digit() || b" +-".contains(&byte))
            && gutter.bytes().any(|byte| byte.is_ascii_digit())
            && line[numbers..].starts_with("  ")
    });
    if numbered { numbers + 2 } else { 0 }
}

/// Breaks each line of `text` to `width`, calling `on_break` with where
/// in the text each row after a line's first starts and the spaces it's
/// indented by. Returns the rows. A row breaks between grapheme clusters,
/// so an emoji of several characters or a flag stays whole.
fn each_break(
    text: &str,
    width: f32,
    numbers: usize,
    widths: &mut impl FnMut(&str) -> f32,
    mut on_break: impl FnMut(usize, usize),
) -> usize {
    let space = widths(" ").max(0.1);
    let mut rows = 0;
    let mut chars: Vec<(usize, f32, bool)> = Vec::new();
    let mut start_of_line = 0;
    for line in text.split('\n') {
        rows += 1;
        let at = start_of_line;
        start_of_line += line.len() + 1;
        let lead = gutter(line, numbers);
        let lead_width: f32 = line[..lead].graphemes(true).map(&mut *widths).sum();
        chars.clear();
        let mut x = lead_width;
        let mut fits = true;
        for (ix, cluster) in line[lead..].grapheme_indices(true) {
            let w = widths(cluster);
            let blank = cluster == " " || cluster == "\t";
            x += w;
            if !blank && x > width + SLACK {
                fits = false;
            }
            chars.push((at + lead + ix, w, blank));
        }
        if fits {
            continue;
        }
        // A line that wraps goes on at its own indent, at most half the
        // room, so a deep indent leaves the line some.
        let room = width - lead_width;
        let own: f32 = if chars.iter().all(|(_, _, blank)| *blank) {
            0.
        } else {
            chars
                .iter()
                .take_while(|(_, _, blank)| *blank)
                .map(|(_, w, _)| w)
                .sum()
        };
        let indent = ((lead_width + own.min(room / 2.)) / space).floor() as usize;
        let hang = indent as f32 * space;
        let mut start = 0;
        let mut x0 = lead_width;
        loop {
            let mut x = x0;
            // After the last space that follows the row's first word: where
            // the row may break.
            let mut candidate = None;
            let mut started = false;
            let mut k = start;
            while k < chars.len() {
                let (_, w, blank) = chars[k];
                if blank {
                    x += w;
                    if started {
                        candidate = Some(k + 1);
                    }
                } else {
                    if x + w > width + SLACK && k > start {
                        break;
                    }
                    x += w;
                    started = true;
                }
                k += 1;
            }
            if k >= chars.len() {
                break;
            }
            let next = candidate.filter(|at| *at > start).unwrap_or(k);
            on_break(chars[next].0, indent);
            rows += 1;
            start = next;
            x0 = hang;
        }
    }
    rows
}

/// What a copy of a text drawn with breaks takes, the part of its source
/// the selection holds, as last drawn, kept while its row isn't drawn.
#[derive(Default)]
pub(super) struct Copied {
    source: SharedString,
    selected: Option<String>,
}

/// Makes the copies of the text `handle` keeps in the selection take its
/// source as [`Copied`] says, and returns what they take and what keeps
/// it current.
pub(super) fn copy_source(
    handle: &TextSelectionHandle,
    cx: &mut App,
) -> (Rc<RefCell<Copied>>, Subscription) {
    let copied = Rc::new(RefCell::new(Copied::default()));
    let copy = copied.clone();
    handle.copy_with(
        move |_| {
            let copy = copy.borrow();
            copy.selected
                .clone()
                .unwrap_or_else(|| copy.source.to_string())
        },
        cx,
    );
    // (A selection made while the text isn't drawn covers all of it.)
    let cleared = copied.clone();
    let subscription = handle.subscribe(
        move |event, _| {
            if matches!(
                event,
                TextSelectionEvent::Cleared | TextSelectionEvent::SelectionChanged(None)
            ) {
                cleared.borrow_mut().selected = None;
            }
        },
        cx,
    );
    (copied, subscription)
}

/// The drawn lines of each part of a [`SoftText`], which lays out and
/// paints only the parts near the screen, so a long text unfolded costs a
/// frame what the lines in sight cost.
const CHUNK_LINES: usize = 64;

/// The parts of `drawn`, [`CHUNK_LINES`] lines each: where each starts, its
/// text (without the line break that ends it) and its lines.
fn chunks(drawn: &SharedString) -> Vec<(usize, SharedString, usize)> {
    let mut chunks = Vec::new();
    let mut start = 0;
    let mut lines = 0;
    for (at, _) in drawn.match_indices('\n') {
        lines += 1;
        if lines == CHUNK_LINES {
            let text = SharedString::from(drawn[start..at].to_string());
            chunks.push((start, text, lines));
            start = at + 1;
            lines = 0;
        }
    }
    if chunks.is_empty() {
        chunks.push((0, drawn.clone(), lines + 1));
    } else {
        let text = SharedString::from(drawn[start..].to_string());
        chunks.push((start, text, lines + 1));
    }
    chunks
}

/// A part of a [`SoftText`]: where it starts in the drawn text, its text,
/// its lines, and how it lays out, its text shaped only near the screen.
struct Chunk {
    start: usize,
    text: SharedString,
    lines: usize,
    styled: StyledText,
    layout: Option<LayoutId>,
    shaped: bool,
    bounds: Option<Bounds<Pixels>>,
}

/// A [`SoftText`]'s own handle where it has no other, where it was in the
/// last frame and the window's part of it in sight then, by which it knows
/// which parts to shape.
#[derive(Default)]
struct Seen {
    handle: Option<TextSelectionHandle>,
    last: Option<(Bounds<Pixels>, Bounds<Pixels>)>,
}

/// Text drawn as its [`Plan`] breaks it, in the window's selection, whose
/// copies take its source. It lays out and takes part in the selection
/// whole, and paints only its parts in sight.
pub(super) struct SoftText {
    id: ElementId,
    handle: Option<TextSelectionHandle>,
    position: Option<(u64, u64)>,
    chunks: Vec<Chunk>,
    source: SharedString,
    plan: Rc<Plan>,
    copied: Option<Rc<RefCell<Copied>>>,
    /// A byte of the drawn text whose part is shaped wherever it is (the
    /// match Find lands on).
    keep: Option<usize>,
    seen: Option<Rc<RefCell<Seen>>>,
}

impl SoftText {
    /// `source` drawn as `plan` breaks it with `highlights` (in the drawn
    /// text), in the selection with `handle` (or its own) at `position` of
    /// its document, its copies taking what `copied` says.
    pub fn new(
        id: impl Into<ElementId>,
        handle: Option<TextSelectionHandle>,
        position: Option<(u64, u64)>,
        source: SharedString,
        plan: Rc<Plan>,
        highlights: Vec<(Range<usize>, HighlightStyle)>,
        copied: Option<Rc<RefCell<Copied>>>,
    ) -> Self {
        let parts = plan.chunks.get_or_init(|| chunks(&plan.drawn)).clone();
        let mut highlights = highlights.into_iter().peekable();
        let chunks = parts
            .into_iter()
            .map(|(start, text, lines)| {
                let end = start + text.len();
                let mut local = Vec::new();
                // (In order and apart, so each part takes those in it, and
                // one across a part's end goes on in the next.)
                while let Some((range, style)) = highlights.peek_mut() {
                    if range.start >= end {
                        break;
                    }
                    let piece = range.start.max(start)..range.end.min(end);
                    if piece.start < piece.end {
                        local.push((piece.start - start..piece.end - start, *style));
                    }
                    if range.end <= end + 1 {
                        highlights.next();
                    } else {
                        range.start = end + 1;
                    }
                }
                let styled = if local.is_empty() {
                    StyledText::new(text.clone())
                } else {
                    StyledText::new(text.clone()).with_highlights(local)
                };
                Chunk {
                    start,
                    text,
                    lines,
                    shaped: false,
                    styled,
                    layout: None,
                    bounds: None,
                }
            })
            .collect();
        Self {
            id: id.into(),
            handle,
            position,
            chunks,
            source,
            plan,
            copied,
            keep: None,
            seen: None,
        }
    }

    /// Shapes the part that holds byte `offset` of the drawn text wherever
    /// it is.
    pub fn keeping(mut self, offset: usize) -> Self {
        self.keep = Some(offset);
        self
    }

    /// Where byte `offset` of the drawn text is laid out, as wide as a
    /// caret, once the text is laid out.
    pub fn line(&self, offset: usize) -> Option<Bounds<Pixels>> {
        let chunk = self
            .chunks
            .iter()
            .rev()
            .find(|chunk| chunk.start <= offset)
            .filter(|chunk| chunk.shaped)?;
        let layout = chunk.styled.layout();
        let position = layout.position_for_index(offset - chunk.start)?;
        Some(Bounds::new(position, size(px(1.), layout.line_height())))
    }
}

impl IntoElement for SoftText {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for SoftText {
    type RequestLayoutState = TextSelectionHandle;
    type PrepaintState = Hitbox;

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let seen = window.with_element_state(
            id.expect("SoftText has an id"),
            |seen: Option<Rc<RefCell<Seen>>>, _| {
                let seen = seen.unwrap_or_default();
                (seen.clone(), seen)
            },
        );
        let handle = self.handle.clone().unwrap_or_else(|| {
            seen.borrow_mut()
                .handle
                .get_or_insert_with(|| TextSelectionHandle::new(self.source.to_string(), cx))
                .clone()
        });
        // Where the screen was in the text as last drawn, a screen's height
        // more each way for scrolling, unless all of it is shaped: while the
        // selection holds any of it, or before its rows are its plan's.
        let line = window.line_height();
        let selected = handle.snapshot(cx).is_some() || handle.has_local_selection(cx);
        let sight = seen
            .borrow()
            .last
            .filter(|_| self.plan.fixed && !selected)
            .map(|(bounds, mask)| {
                let margin = mask.size.height;
                let top = mask.top() - bounds.top() - margin;
                top..top + mask.size.height + margin * 2.
            });
        self.seen = Some(seen);
        // A text broken to its width draws its rows as they are.
        let style = self.plan.fixed.then(|| TextStyleRefinement {
            white_space: Some(WhiteSpace::Nowrap),
            ..TextStyleRefinement::default()
        });
        let mut children = Vec::with_capacity(self.chunks.len());
        let mut y = px(0.);
        for chunk in &mut self.chunks {
            let height = line * chunk.lines as f32;
            let end = chunk.start + chunk.text.len();
            let kept = self
                .keep
                .is_some_and(|keep| chunk.start <= keep && keep <= end);
            chunk.shaped = match &sight {
                None => true,
                Some(sight) => kept || (y < sight.end && y + height > sight.start),
            };
            y += height;
            let layout = if chunk.shaped {
                window
                    .with_text_style(style.clone(), |window| {
                        chunk.styled.request_layout(None, None, window, cx)
                    })
                    .0
            } else {
                // As tall as its lines, unshaped.
                let style = Style {
                    size: Size {
                        width: Length::Auto,
                        height: height.into(),
                    },
                    ..Style::default()
                };
                window.request_layout(style, [], cx)
            };
            chunk.layout = Some(layout);
            children.push(layout);
        }
        let style = Style {
            display: Display::Flex,
            flex_direction: FlexDirection::Column,
            ..Style::default()
        };
        (window.request_layout(style, children, cx), handle)
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        handle: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        for chunk in &mut self.chunks {
            let Some(layout) = chunk.layout else {
                continue;
            };
            let at = window.layout_bounds(layout);
            if chunk.shaped {
                chunk.styled.prepaint(None, None, at, &mut (), window, cx);
            }
            chunk.bounds = Some(at);
        }
        let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
        let text_bounds = self
            .chunks
            .iter()
            .filter(|chunk| chunk.shaped)
            .filter_map(|chunk| chunk.bounds)
            .collect();
        let registration = TextSelectionRegistration::new(hitbox.clone(), bounds)
            .with_text_bounds(text_bounds)
            .with_rendered_element(handle, window, cx);
        let registration = match self.position {
            Some((document, position)) => registration.with_document_position(document, position),
            None => registration,
        };
        handle.register(registration, window, cx);
        hitbox
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        handle: &mut Self::RequestLayoutState,
        _: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        // The parts shaped, in order: all of them while the selection holds
        // any of the text.
        let shaped: Vec<usize> = (0..self.chunks.len())
            .filter(|n| self.chunks[*n].shaped)
            .collect();
        let runs: Vec<TextSelectionRun> = shaped
            .iter()
            .map(|&n| {
                let chunk = &self.chunks[n];
                TextSelectionRun::new(
                    chunk.text.clone(),
                    chunk.styled.layout().clone(),
                    chunk.bounds.unwrap_or(bounds),
                )
                .with_document_order(n as u64)
            })
            .collect();
        let before = TextSelection::selected_text(window, cx);
        let projection = handle.update_runs(&runs, cx);
        if before != TextSelection::selected_text(window, cx) {
            window.refresh();
        }
        let selected: Vec<(usize, Range<usize>)> = shaped
            .iter()
            .zip(projection.ranges())
            .filter_map(|(n, range)| Some((*n, range.clone()?)))
            .collect();
        let color = gpui_kit::base::Theme::global(cx).tokens.colors.selection;
        let sight = window.content_mask().bounds;
        if let Some(seen) = &self.seen {
            seen.borrow_mut().last = Some((bounds, sight));
        }
        let mut unshaped_in_sight = false;
        for (n, chunk) in self.chunks.iter_mut().enumerate() {
            let Some(at) = chunk.bounds else {
                continue;
            };
            if !at.intersects(&sight) {
                continue;
            }
            if !chunk.shaped {
                unshaped_in_sight = true;
                continue;
            }
            if let Some((_, range)) = selected.iter().find(|(part, _)| *part == n) {
                paint_selection(chunk.styled.layout(), range.clone(), color, window);
            }
            chunk
                .styled
                .paint(None, None, at, &mut (), &mut (), window, cx);
        }
        // (A part that came into sight unshaped, by a jump, is shaped in the
        // next frame.)
        if unshaped_in_sight {
            window.refresh();
        }
        let Some(copied) = &self.copied else {
            return;
        };
        // What the selection holds of the drawn text, as the source has it.
        let mut drawn: Option<Range<usize>> = None;
        for (n, range) in &selected {
            let start = self.chunks[*n].start;
            let range = start + range.start..start + range.end;
            drawn = Some(match drawn {
                Some(held) => held.start.min(range.start)..held.end.max(range.end),
                None => range,
            });
        }
        let selected = drawn.map(|range| {
            let range = self.plan.source_range(range);
            self.source.get(range).unwrap_or_default().to_string()
        });
        let mut copied = copied.borrow_mut();
        if copied.source != self.source {
            copied.source = self.source.clone();
        }
        copied.selected = selected;
    }
}

/// Paints the selection of `range` of the text laid out as `layout`, as
/// the kit's selectable text paints its own.
fn paint_selection(layout: &TextLayout, range: Range<usize>, color: Hsla, window: &mut Window) {
    let (Some(start), Some(end)) = (
        layout.position_for_index(range.start),
        layout.position_for_index(range.end),
    ) else {
        return;
    };
    let (bounds, line) = (layout.bounds(), layout.line_height());
    let mut quads = Vec::new();
    if start.y == end.y {
        quads.push(Bounds::from_corners(start, point(end.x, end.y + line)));
    } else {
        quads.push(Bounds::from_corners(
            start,
            point(bounds.right(), start.y + line),
        ));
        if end.y > start.y + line {
            quads.push(Bounds::from_corners(
                point(bounds.left(), start.y + line),
                point(bounds.right(), end.y),
            ));
        }
        quads.push(Bounds::from_corners(
            point(bounds.left(), end.y),
            point(end.x, end.y + line),
        ));
    }
    for quad in quads {
        window.paint_quad(fill(quad, color));
    }
}

#[cfg(test)]
mod tests {
    use super::{Plan, rows};

    /// Every character one wide, a wide one (漢) two, an emoji of several
    /// two.
    fn cells(cluster: &str) -> f32 {
        match cluster {
            "漢" => 2.,
            _ if cluster.chars().count() > 1 => 2.,
            _ => 1.,
        }
    }

    fn drawn(text: &str, width: f32, numbers: usize) -> String {
        Plan::new(text, width, numbers, &mut cells)
            .drawn
            .to_string()
    }

    #[test]
    fn a_line_breaks_at_a_space_and_a_long_word_anywhere() {
        assert_eq!(
            drawn("the quick brown fox", 10., 0),
            "the quick \nbrown fox"
        );
        assert_eq!(drawn("abcdefghij", 4., 0), "abcd\nefgh\nij");
        assert_eq!(drawn("short\nlines", 10., 0), "short\nlines");
        // Spaces past the edge don't break a row.
        assert_eq!(drawn("abcd      ", 4., 0), "abcd      ");
        assert_eq!(drawn("漢漢漢", 4., 0), "漢漢\n漢");
        // A cluster of characters drawn as one stays whole.
        let coder = "\u{1F469}\u{200D}\u{1F4BB}";
        assert_eq!(
            drawn(&format!("000{coder}XYZ"), 4., 0),
            format!("000\n{coder}XY\nZ")
        );
    }

    #[test]
    fn rows_after_the_first_hang_at_the_lines_own_indent() {
        assert_eq!(
            drawn("    one two three", 12., 0),
            "    one two \n    three"
        );
        // At most half the room.
        assert_eq!(
            drawn("        aaaa bbbb", 12., 0),
            "        aaaa \n      bbbb"
        );
        // A word too long for a hanging row breaks where the room ends.
        assert_eq!(drawn("  ab cdefghijk", 6., 0), "  ab \n  cdef\n  ghij\n  k");
    }

    #[test]
    fn a_files_lines_hang_under_their_code_past_their_numbers() {
        let text = " 9  fn a() {}\n10      let x = 1;";
        assert_eq!(
            drawn(text, 14., 2),
            " 9  fn a() {}\n10      let x \n        = 1;"
        );
        // A line without a number has no gutter.
        assert_eq!(drawn("plain line of text", 12., 2), "plain line \nof text");
    }

    #[test]
    fn the_plan_maps_the_drawn_text_back_to_its_source() {
        let source = "    one two three";
        let plan = Plan::new(source, 12., 0, &mut cells);
        assert_eq!(plan.rows, 2);
        assert_eq!(rows(source, 12., 0, &mut cells), 2);
        let drawn = plan.drawn.to_string();
        // "three" in each.
        let at = source.find("three").unwrap();
        let shown = drawn.find("three").unwrap();
        assert_eq!(plan.drawn_at(at), shown);
        assert_eq!(plan.source_at(shown), at);
        // What the break put in is where the break is.
        assert_eq!(plan.source_at(shown - 1), at);
        assert_eq!(plan.source_at(shown - 4), at);
        // A range across the break, in pieces that leave it out.
        let two = source.find("two").unwrap();
        let pieces: Vec<_> = plan.drawn_ranges(two..source.len()).collect();
        let texts: Vec<_> = pieces.iter().map(|r| &drawn[r.clone()]).collect();
        assert_eq!(texts, ["two ", "three"]);
        assert_eq!(&source[plan.source_range(0..drawn.len())], source);
        let selected = plan.source_range(drawn.find("two").unwrap()..shown + 3);
        assert_eq!(&source[selected], "two thr");
    }
}
