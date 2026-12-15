//! Find (Mod+F) highlights matches in the transcript, including text in
//! collapsed rows. Moving to a match opens anything that hides it, such as a
//! thought, call details, a Quiet row, or a long code block. Moving on closes
//! it again.
//!
//! Find ignores case and differences in how accents are encoded
//! ([`super::fold`]). It tracks matches separately for each entry and caches
//! folded text for the duration of the search. Transcript updates trigger a
//! new search of just the changed entries. Extending the query narrows the
//! search to entries that matched the shorter query. For long transcripts
//! the initial folding runs off the UI thread.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;

use arko::remote::Kind;
use gpui_kit::base::SelectableText;
use gpui_kit::base::text::{RangeHighlight, RenderedText};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::text::TextBlockContent;
use gpui_kit::*;

use super::fold::{Folded, fold};
use super::model::{self, Entry, RowKey, Show};
use super::{CODE_LINES, TranscriptEvent, TranscriptView, row};
use crate::prefs::TranscriptView as View;

/// The bytes of text above which the first search of a find folds
/// the transcript's texts off the UI thread.
const FOLD_IN_BACKGROUND: usize = 256 * 1024;

/// A stretch of text and how a match paints it.
pub(super) type Mark = (Range<usize>, HighlightStyle);

/// Match locations within an entry in display order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum Place {
    /// The words of the Quiet row a call starts, as the row says them.
    Row,
    /// Plain text in a user message, notice, output, call line, turn footer,
    /// or worker card title.
    Text,
    /// Why a call failed, beside its line.
    Outcome,
    /// Block `n` of the entry's Markdown, as it renders.
    Block(usize),
    /// Block `n` of the entry's Markdown, shown as its source.
    Source(usize),
    /// A call's parameters, as its details show them (all of them).
    Parameters,
    /// A code run's code, as its block shows it (all of it).
    Code,
    /// What the calls of a code run's code did, as the lines under its code
    /// say it, whole ([`super::code_run::calls_text`]).
    Calls,
    /// A call's output, as its details show them (all of it).
    Output,
    /// Markdown source for an entry whose rows aren't ready yet.
    Unready,
    /// The text of question `n` on a question card or the outcome recorded
    /// below it.
    Question(usize, QuestionPart),
    /// The answer to question `n` of a card, given in the answer panel, in
    /// the bubble under the card.
    Answer(usize),
}

/// A part of a recorded question in reading order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum QuestionPart {
    Words,
    /// What became of it, when that isn't the user's answer.
    Outcome,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Match {
    pub entry: u64,
    pub place: Place,
    /// Bytes of the place's text.
    pub range: Range<usize>,
    /// Which match of its place it is, in order.
    pub ordinal: usize,
}

/// The current match number and total match count shown in the Find bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FindStatus {
    /// Zero-based index of the current match.
    pub current: Option<usize>,
    pub total: usize,
    /// Whether Find is still preparing the text. The count appears once it's
    /// ready.
    pub searching: bool,
    /// Whether the current match lies beyond the visible part of an output
    /// too long to expand in place. A separate window shows the full output.
    pub in_full_output: bool,
}

/// Text collected on the UI thread for one entry. Markdown blocks are
/// extracted from the rendered text later. On the first search of a long
/// transcript, extraction runs off the UI thread.
enum Gathered {
    Texts(Vec<(Place, String)>),
    Rendered {
        text: RenderedText,
        /// Each block's source bytes.
        blocks: Vec<(usize, Range<usize>)>,
    },
}

impl Gathered {
    /// About how many bytes it holds.
    fn size(&self) -> usize {
        match self {
            Self::Texts(texts) => texts.iter().map(|(_, text)| text.len()).sum(),
            Self::Rendered { blocks, .. } => blocks.iter().map(|(_, range)| range.len()).sum(),
        }
    }

    fn folded(self) -> Vec<(Place, Folded)> {
        match self {
            Self::Texts(texts) => texts
                .into_iter()
                .map(|(place, text)| (place, Folded::new(&text)))
                .collect(),
            Self::Rendered { text, blocks } => blocks
                .into_iter()
                .filter_map(|(block, source)| {
                    let range = text.range_for_source(source)?;
                    let block_text = text.as_str().get(range)?;
                    Some((Place::Block(block), Folded::new(block_text)))
                })
                .collect(),
        }
    }
}

/// Returns successive matches of `needle` as byte ranges in `haystack`.
/// Ignores case and differences in how accents are encoded.
#[cfg(test)]
pub(crate) fn find_all(haystack: &str, needle: &str) -> Vec<Range<usize>> {
    Folded::new(haystack).find(&fold(needle))
}

/// Counts the initial bytes of a call's text displayed verbatim in its
/// details. Stops before the first truncated line.
pub(crate) fn shown_prefix(text: &str) -> usize {
    let mut end = 0;
    let mut lines = text.split_inclusive('\n').enumerate().peekable();
    while let Some((index, line)) = lines.next() {
        // (A text of one line more shows whole.)
        if index == row::OUTPUT_LINES && lines.peek().is_some() {
            break;
        }
        let content = line.strip_suffix('\n').unwrap_or(line);
        // The preview cuts long lines, and reads lines without their `\r`.
        if let Some((cut, _)) = content.char_indices().nth(row::PREVIEW_LINE_CHARS) {
            return end + cut;
        }
        if content.ends_with('\r') {
            return end + content.len() - 1;
        }
        end += line.len();
    }
    end.min(text.len())
}

/// Returns the byte ranges of code inside fenced blocks in Markdown
/// `source`, excluding the fences. A list item or quote may indent a block.
fn code_regions(source: &str) -> Vec<Range<usize>> {
    let mut regions = Vec::new();
    // The opening fence determines the character, fence length, and starting
    // offset of the code.
    let mut open: Option<(char, usize, usize)> = None;
    let mut at = 0;
    for line in source.split_inclusive('\n') {
        // A list item's or a quote's marks come before the fence.
        let trimmed = line.trim_start_matches([' ', '\t', '>', '-', '*', '+', '.', ')']);
        let trimmed = trimmed.trim_start_matches(|c: char| c.is_ascii_digit());
        let trimmed = trimmed.trim_start_matches([' ', '.', ')']);
        let fence = ['`', '~'].into_iter().find_map(|mark| {
            let length = trimmed.chars().take_while(|c| *c == mark).count();
            (length >= 3).then_some((mark, length))
        });
        match (open, fence) {
            (None, Some((mark, length))) => open = Some((mark, length, at + line.len())),
            (Some((mark, length, start)), Some((closing, closing_length)))
                if closing == mark
                    && closing_length >= length
                    && trimmed[closing_length..].trim().is_empty() =>
            {
                regions.push(start..at);
                open = None;
            }
            _ => {}
        }
        at += line.len();
    }
    if let Some((_, _, start)) = open {
        regions.push(start..source.len());
    }
    regions
}

/// A match identified by location and position within it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Key {
    entry: u64,
    place: Place,
    ordinal: usize,
}

/// Matches in one entry grouped by location in display order.
#[derive(Default)]
struct Found {
    places: Vec<(Place, Vec<Range<usize>>)>,
    count: usize,
}

/// Something landing opened for the reader to see a match.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Opening {
    /// A call's details or a thinking's text.
    Entry(u64),
    /// A Quiet group of calls, by its first.
    Group(u64),
    /// A long code block, whole.
    Code(u64, usize),
    /// Call text expanded in place. The entry and location identify the
    /// text.
    Fold(u64, Place),
}

/// What landing opened, and how it was before.
#[derive(Debug, Clone, Copy)]
struct Opened {
    what: Opening,
    before: Option<bool>,
}

/// State of an active transcript search.
#[derive(Default)]
pub(crate) struct Find {
    pub query: String,
    /// Identifies the scope snapshot sent to the background task.
    generation: u64,
    /// The search term after case folding.
    needle: String,
    /// The entries with matches, in the transcript's order (their ids).
    found: BTreeMap<u64, Found>,
    total: usize,
    /// Cached folded text for each entry during a search. Changing an entry
    /// invalidates its text.
    texts: HashMap<u64, Vec<(Place, Folded)>>,
    current: Option<Key>,
    /// The Markdown blocks whose views show highlights now.
    pub highlighted: HashSet<(u64, usize)>,
    /// Entries whose matches changed since the views were painted.
    touched: HashSet<u64>,
    /// The block to reveal on its next draw. Find sets this when it moves to
    /// a match, not when it repeats a search.
    reveal: Option<(u64, usize)>,
    /// The plain-text match to reveal when its actual line is laid out.
    plain_reveal: std::rc::Rc<plain::Reveal>,
    /// The entry the find lands on once its rows are ready, and which of
    /// its matches.
    pending: Option<(u64, usize)>,
    /// What landing opened, closed again as the find moves on.
    opened: Vec<Opened>,
    /// Folds the texts off the UI thread (a long transcript's first
    /// search).
    folding: Option<Task<()>>,
    /// Entries changed during background folding. Their text must be folded
    /// again.
    changed_meanwhile: HashSet<u64>,
    /// Styled Markdown spans for each highlighted block. A cached entry
    /// lasts as long as the view, its text, and the entry's link definitions
    /// stay the same.
    parts: HashMap<(u64, usize), BlockParts>,
    /// The labels of the link definitions of each entry with highlighted
    /// blocks, kept while its text stays the same, as written for parsing
    /// a block with them.
    definitions: HashMap<u64, (DocKey, String)>,
    /// The highlights given to each block view (tests).
    #[cfg(test)]
    pub installed: HashMap<(u64, usize), Vec<RangeHighlight>>,
}

/// A version of an entry's Markdown. Its text only grows while its
/// generation stays the same.
type DocKey = (u32, usize);

/// The parts of a block view's Markdown that look their own way, and what
/// they were found in.
struct BlockParts {
    rendered: RenderedText,
    definitions: String,
    parts: std::rc::Rc<[(Range<usize>, Look)]>,
}

impl Find {
    /// Releases the saved state for the view of `block` in `entry` when the
    /// view goes away.
    pub(super) fn view_released(&mut self, entry: u64, block: usize) {
        self.parts.remove(&(entry, block));
        #[cfg(test)]
        self.installed.remove(&(entry, block));
    }

    /// The block views it keeps the parts of (tests).
    #[cfg(test)]
    pub(super) fn kept_parts(&self) -> Vec<(u64, usize)> {
        self.parts.keys().copied().collect()
    }

    fn forget(&mut self, entry: u64) {
        if let Some(found) = self.found.remove(&entry) {
            self.total -= found.count;
            self.touched.insert(entry);
        }
    }

    /// Searches the entry's texts kept.
    fn search_kept(&mut self, entry: u64) {
        self.forget(entry);
        let Some(texts) = self.texts.get(&entry) else {
            return;
        };
        let mut found = Found::default();
        for (place, text) in texts {
            let ranges = text.find(&self.needle);
            if !ranges.is_empty() {
                found.count += ranges.len();
                found.places.push((*place, ranges));
            }
        }
        if found.count > 0 {
            self.total += found.count;
            self.found.insert(entry, found);
            self.touched.insert(entry);
        }
    }

    fn range(&self, key: Key) -> Option<Range<usize>> {
        let found = self.found.get(&key.entry)?;
        let (_, ranges) = found.places.iter().find(|(place, _)| *place == key.place)?;
        ranges.get(key.ordinal).cloned()
    }

    fn matched(&self, key: Key) -> Option<Match> {
        Some(Match {
            entry: key.entry,
            place: key.place,
            range: self.range(key)?,
            ordinal: key.ordinal,
        })
    }

    /// Where `key` is among all the matches, from 0.
    fn index_of(&self, key: Key) -> Option<usize> {
        let before: usize = self
            .found
            .range(..key.entry)
            .map(|(_, found)| found.count)
            .sum();
        let found = self.found.get(&key.entry)?;
        let mut index = before;
        for (place, ranges) in &found.places {
            if *place == key.place {
                return (key.ordinal < ranges.len()).then_some(index + key.ordinal);
            }
            index += ranges.len();
        }
        None
    }

    /// The match `n` of all, from 0.
    fn nth(&self, mut n: usize) -> Option<Key> {
        for (entry, found) in &self.found {
            if n >= found.count {
                n -= found.count;
                continue;
            }
            return Self::nth_in(*entry, found, n);
        }
        None
    }

    /// The match `n` of the entry's, from 0.
    fn nth_in(entry: u64, found: &Found, mut n: usize) -> Option<Key> {
        for (place, ranges) in &found.places {
            if n < ranges.len() {
                return Some(Key {
                    entry,
                    place: *place,
                    ordinal: n,
                });
            }
            n -= ranges.len();
        }
        None
    }

    /// Which match of its entry's `key` is, from 0.
    fn ordinal_in_entry(&self, key: Key) -> usize {
        let Some(found) = self.found.get(&key.entry) else {
            return 0;
        };
        found
            .places
            .iter()
            .take_while(|(place, _)| *place != key.place)
            .map(|(_, ranges)| ranges.len())
            .sum::<usize>()
            + key.ordinal
    }

    /// Returns the first match at or after `at` (entry, location, and byte
    /// offset).
    fn first_from(&self, at: (u64, Place, usize)) -> Option<Key> {
        let (entry, place, start) = at;
        for (id, found) in self.found.range(entry..) {
            for (found_place, ranges) in &found.places {
                let ordinal = if *id > entry || *found_place > place {
                    Some(0)
                } else if *found_place == place {
                    ranges.iter().position(|range| range.start >= start)
                } else {
                    None
                };
                if let Some(ordinal) = ordinal {
                    return Some(Key {
                        entry: *id,
                        place: *found_place,
                        ordinal,
                    });
                }
            }
        }
        None
    }

    fn last(&self) -> Option<Key> {
        self.total.checked_sub(1).and_then(|n| self.nth(n))
    }

    /// Keeps the same match after a new search or selects the next one.
    fn settle_current(&mut self, anchor: Option<(u64, Place, usize)>) {
        let old = self.current;
        self.current = anchor.and_then(|anchor| self.first_from(anchor));
        if old != self.current {
            for key in [old, self.current].into_iter().flatten() {
                self.touched.insert(key.entry);
            }
        }
    }

    /// Returns the entry, location, and first byte of the current match.
    fn current_at(&self) -> Option<(u64, Place, usize)> {
        let key = self.current?;
        Some((key.entry, key.place, self.range(key)?.start))
    }
}

impl TranscriptView {
    /// Searches the displayed transcript for `query` without regard to case.
    /// Keeps the current match as the query grows or selects the latest
    /// match otherwise. An empty query ends the search.
    pub fn find(&mut self, query: &str, cx: &mut Context<Self>) -> FindStatus {
        if query.trim().is_empty() {
            self.clear_find(cx);
            return FindStatus::default();
        }
        let needle = fold(query);
        let mut find = self.find.take().unwrap_or_default();
        let anchor = find.current_at();
        // Longer words match only where the shorter ones did.
        let narrowing = !find.needle.is_empty()
            && find.folding.is_none()
            && needle.contains(find.needle.as_str());
        find.query = query.to_string();
        find.needle = needle;
        find.current = None;
        find.pending = None;
        if narrowing {
            let candidates: Vec<u64> = find.found.keys().copied().collect();
            for entry in candidates {
                find.search_kept(entry);
            }
        } else if find.folding.is_none() && !self.fold_in_background(&mut find, cx) {
            self.search_all(&mut find, cx);
        }
        if find.folding.is_none() {
            find.current = anchor
                .and_then(|anchor| find.first_from(anchor))
                .or_else(|| find.last());
        }
        self.find = Some(find);
        self.land(cx);
        self.find_status()
    }

    /// Moves to the next match down the transcript if `forward` is set or to
    /// the previous match otherwise. Wraps at either end.
    pub fn find_next(&mut self, forward: bool, cx: &mut Context<Self>) -> FindStatus {
        let Some(find) = self.find.as_mut() else {
            return FindStatus::default();
        };
        if find.folding.is_some() {
            return self.find_status();
        }
        let total = find.total;
        let index = find.current.and_then(|key| find.index_of(key));
        let next = match (index, forward) {
            _ if total == 0 => None,
            (None, true) => Some(0),
            (None, false) => Some(total - 1),
            (Some(current), true) => Some((current + 1) % total),
            (Some(current), false) => Some((current + total - 1) % total),
        };
        let old = find.current;
        find.current = next.and_then(|n| find.nth(n));
        for key in [old, find.current].into_iter().flatten() {
            find.touched.insert(key.entry);
        }
        find.pending = None;
        self.land(cx);
        self.find_status()
    }

    /// Returns the current match index and total count. The status also
    /// indicates whether Find is preparing text and whether the current
    /// match requires opening the full output.
    pub fn find_status(&self) -> FindStatus {
        let Some(find) = &self.find else {
            return FindStatus::default();
        };
        FindStatus {
            current: find.current.and_then(|key| find.index_of(key)),
            total: find.total,
            searching: find.folding.is_some(),
            in_full_output: self.current_in_full_output(),
        }
    }

    /// Ends the search and clears highlights. Anything opened to reveal the
    /// current match stays open so the reader can continue there.
    pub fn clear_find(&mut self, cx: &mut Context<Self>) {
        let Some(find) = self.find.take() else {
            return;
        };
        for (entry, block) in find.highlighted {
            if let Some(view) = self.existing_block_view(entry, block) {
                view.update(cx, |view, cx| view.clear_range_highlights(cx));
            }
        }
        cx.emit(TranscriptEvent::FindStatus(FindStatus::default()));
        cx.notify();
    }

    pub(super) fn current_match(&self) -> Option<Match> {
        let find = self.find.as_ref()?;
        find.matched(find.current?)
    }

    /// Updates an active search for new and modified entries in `changed`
    /// and discards matches for `removed`. Preserves the current position.
    pub(super) fn find_changed(
        &mut self,
        removed: &[u64],
        changed: impl IntoIterator<Item = u64>,
        cx: &mut Context<Self>,
    ) {
        let Some(mut find) = self.find.take() else {
            return;
        };
        let anchor = find.current_at();
        for id in removed {
            find.texts.remove(id);
            find.forget(*id);
        }
        let mut searched = false;
        for id in changed.into_iter().collect::<HashSet<_>>() {
            find.texts.remove(&id);
            if find.folding.is_some() {
                find.changed_meanwhile.insert(id);
                continue;
            }
            self.search_entry(&mut find, id, cx);
            searched = true;
        }
        if !searched && removed.is_empty() {
            self.find = Some(find);
            return;
        }
        find.settle_current(anchor);
        self.find = Some(find);
        if !self.land_pending(cx) {
            self.highlight(cx);
            cx.emit(TranscriptEvent::FindStatus(self.find_status()));
        }
        cx.notify();
    }

    /// Searches the whole transcript again without losing the current
    /// position after a view change, a switch to or from Markdown, or a new
    /// history.
    pub(super) fn find_changed_all(&mut self, cx: &mut Context<Self>) {
        let Some(mut find) = self.find.take() else {
            return;
        };
        let anchor = find.current_at();
        find.texts.clear();
        find.generation += 1;
        find.folding = None;
        if !self.fold_in_background(&mut find, cx) {
            self.search_all(&mut find, cx);
        }
        find.settle_current(anchor);
        self.find = Some(find);
        self.highlight(cx);
        cx.emit(TranscriptEvent::FindStatus(self.find_status()));
        cx.notify();
    }

    /// Searches every entry the find covers.
    fn search_all(&self, find: &mut Find, cx: &App) {
        find.found.clear();
        find.total = 0;
        let ids: Vec<u64> = self
            .model
            .entries()
            .iter()
            .map(|entry| entry.item.id)
            .collect();
        find.texts.retain(|id, _| self.model.entry(*id).is_some());
        for id in ids {
            self.search_entry(find, id, cx);
        }
        find.touched
            .extend(find.highlighted.iter().map(|(entry, _)| *entry));
    }

    /// Searches entry `id` using cached text if available. Otherwise
    /// prepares the text first.
    fn search_entry(&self, find: &mut Find, id: u64, cx: &App) {
        if !self
            .model
            .entry(id)
            .is_some_and(|entry| self.finds_in(entry))
        {
            find.texts.insert(id, Vec::new());
        }
        find.texts.entry(id).or_insert_with(|| {
            self.model
                .entry(id)
                .filter(|entry| self.finds_in(entry))
                .map(|entry| self.gather(entry, cx).folded())
                .unwrap_or_default()
        });
        find.search_kept(id);
    }

    /// Returns whether Find searches `entry` in the current view. Messages
    /// includes entries under a turn count the reader opened.
    fn finds_in(&self, entry: &Entry) -> bool {
        let filter = self.model.filter();
        let view = if self.seen_quiet.contains(&entry.item.id) {
            View::Quiet
        } else {
            self.settings.view
        };
        model::show(filter, view, &entry.item) == Show::Item && !model::is_refresh(&entry.item)
    }

    /// Returns whether the line for call `id` shows the outcome. Full lines
    /// do and single-call Quiet rows don't.
    fn says_outcome(&self, id: u64) -> bool {
        self.quiet.get(&id).is_none_or(|row| row.merged)
    }

    /// Starts folding text off the UI thread if many entries remain
    /// unsearched. Find searches them once the text is ready. Returns
    /// whether background folding started.
    fn fold_in_background(&self, find: &mut Find, cx: &mut Context<Self>) -> bool {
        let mut texts: Vec<(u64, Gathered)> = Vec::new();
        let mut bytes = 0;
        for entry in self.model.entries() {
            let id = entry.item.id;
            if find.texts.contains_key(&id) || !self.finds_in(entry) {
                continue;
            }
            let gathered = self.gather(entry, cx);
            bytes += gathered.size();
            texts.push((id, gathered));
        }
        if bytes < FOLD_IN_BACKGROUND {
            for (id, gathered) in texts {
                find.texts.insert(id, gathered.folded());
            }
            return false;
        }
        find.found.clear();
        find.total = 0;
        find.changed_meanwhile.clear();
        let folding = cx.background_spawn(async move {
            texts
                .into_iter()
                .map(|(id, gathered)| (id, gathered.folded()))
                .collect::<Vec<_>>()
        });
        let generation = find.generation;
        find.folding = Some(cx.spawn(async move |this, cx| {
            let folded = folding.await;
            this.update(cx, |this, cx| this.folded(generation, folded, cx))
                .ok();
        }));
        true
    }

    /// Runs the search once the background task finishes folding the text.
    fn folded(
        &mut self,
        generation: u64,
        folded: Vec<(u64, Vec<(Place, Folded)>)>,
        cx: &mut Context<Self>,
    ) {
        if self
            .find
            .as_ref()
            .is_none_or(|find| find.generation != generation)
        {
            return;
        }
        let Some(mut find) = self.find.take() else {
            return;
        };
        find.folding = None;
        let changed = std::mem::take(&mut find.changed_meanwhile);
        for (id, texts) in folded {
            if !changed.contains(&id) && self.model.entry(id).is_some() {
                find.texts.insert(id, texts);
            }
        }
        self.search_all(&mut find, cx);
        find.current = find.last();
        self.find = Some(find);
        self.land(cx);
        cx.notify();
    }

    /// The texts of an entry the reader can find words in, as its rows
    /// show them.
    fn gather(&self, entry: &Entry, cx: &App) -> Gathered {
        let item = &entry.item;
        let texts = match item.kind {
            Kind::User | Kind::Notice | Kind::Output | Kind::Turn => {
                vec![(Place::Text, item.text.clone())]
            }
            Kind::WorkerLine => {
                // The worker summary supplies the task shown as the card
                // title.
                let title = item
                    .worker
                    .as_deref()
                    .and_then(|worker| self.model.worker(worker))
                    .map(|summary| summary.title.clone())
                    .filter(|title| !title.is_empty())
                    .unwrap_or_else(|| item.text.clone());
                vec![(Place::Text, title)]
            }
            // The record's questions, each with what became of it, then the
            // answers given in the answer panel, in the bubble under it. The
            // open ones are the panel's.
            Kind::Question if super::model::has_questions(item) => {
                let questions = item.questions.iter().flatten().enumerate();
                let answers = questions.clone().filter_map(|(n, question)| {
                    let answer = crate::questions::answer(&question.state)?;
                    Some((Place::Answer(n), answer.to_string()))
                });
                questions
                    .filter(|(_, question)| !question.state.is_open())
                    .flat_map(|(n, question)| {
                        let words = crate::questions::text(question);
                        let outcome = crate::questions::record_outcome(&question.state);
                        [
                            Some((Place::Question(n, QuestionPart::Words), words)),
                            outcome.map(|outcome| {
                                (Place::Question(n, QuestionPart::Outcome), outcome)
                            }),
                        ]
                    })
                    .flatten()
                    .chain(answers)
                    .collect()
            }
            Kind::Text | Kind::Reply | Kind::Message | Kind::Question | Kind::Thinking => {
                let doc = self
                    .ui
                    .get(&item.id)
                    .and_then(|ui| ui.doc.as_ref())
                    .filter(|doc| !doc.blocks.is_empty());
                let Some(doc) = doc else {
                    // The source stands in for an entry that isn't ready to
                    // display.
                    return Gathered::Texts(if item.text.trim().is_empty() {
                        Vec::new()
                    } else {
                        vec![(Place::Unready, item.text.clone())]
                    });
                };
                let source = !self.settings.render_markdown || self.shows_source(item.id);
                if !source {
                    return Gathered::Rendered {
                        text: doc.state.read(cx).rendered_text(),
                        blocks: doc
                            .blocks
                            .iter()
                            .enumerate()
                            .filter_map(|(block, row)| Some((block, row.range.clone()?)))
                            .collect(),
                    };
                }
                doc.blocks
                    .iter()
                    .enumerate()
                    .filter_map(|(block, row)| {
                        let text = doc.text.get(row.range.clone()?)?.trim_end().to_string();
                        Some((Place::Source(block), text))
                    })
                    .collect()
            }
            Kind::Call => {
                // A Quiet row uses the first call's line for the group
                // summary. A single-call row omits the Full line and its
                // outcome, so failure details must include the error.
                let mut texts = Vec::new();
                if let Some(row) = self.quiet.get(&item.id) {
                    texts.push((Place::Row, row.words.text.clone()));
                }
                let says_outcome = self.says_outcome(item.id);
                if says_outcome {
                    texts.push((Place::Text, row::call_line(item)));
                    if item.status == Some(arko::remote::CallStatus::Failed)
                        && let Some(outcome) = &item.outcome
                    {
                        texts.push((Place::Outcome, outcome.clone()));
                    }
                }
                if let Some(parameters) = row::shown_given(item).map(|given| given.text().clone()) {
                    texts.push((Place::Parameters, parameters.to_string()));
                }
                if let Some(code) = super::code_run::code(entry) {
                    texts.push((Place::Code, code.to_string()));
                    let full = !self.quiet.contains_key(&item.id);
                    if let Some(calls) = super::code_run::calls(item)
                        .filter(|calls| super::code_run::calls_show(calls, full))
                    {
                        texts.push((Place::Calls, super::code_run::calls_text(calls, full).0));
                    }
                }
                if let Some(output) = row::shown_output(entry, says_outcome) {
                    texts.push((Place::Output, output.to_string()));
                }
                texts
            }
            _ => Vec::new(),
        };
        Gathered::Texts(texts)
    }

    /// Whether the current match is past what its call's details show, in
    /// a text too long to unfold in place.
    fn current_in_full_output(&self) -> bool {
        let Some(found) = self.current_match() else {
            return false;
        };
        self.full_text(&found)
            .is_some_and(|text| found.range.end > shown_prefix(&text) && !row::unfolds(&text))
    }

    /// Returns whether `found` lies past the first lines of call text that
    /// can expand in place.
    fn hides_in_fold(&self, found: &Match) -> bool {
        self.full_text(found)
            .is_some_and(|text| found.range.end > shown_prefix(&text) && row::unfolds(&text))
    }

    /// The whole text of a call's parameters or output `found` is in.
    fn full_text(&self, found: &Match) -> Option<std::sync::Arc<str>> {
        let entry = self.model.entry(found.entry)?;
        match found.place {
            Place::Parameters => row::shown_given(&entry.item).map(|given| given.text().clone()),
            Place::Code => super::code_run::code(entry),
            Place::Output => row::shown_output(entry, self.says_outcome(found.entry)),
            _ => None,
        }
    }

    /// Opens the full output or parameters at the current match if the first
    /// lines in the row hide it.
    pub fn show_match_in_full(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(found) = self.current_match() else {
            return;
        };
        let Some(text) = self.full_text(&found) else {
            return;
        };
        let line = self
            .model
            .entry(found.entry)
            .map(|entry| entry.item.text.trim().to_string())
            .unwrap_or_default();
        let title = match found.place {
            Place::Parameters => format!("Parameters of {line}"),
            Place::Code => format!("Code of {line}"),
            _ => format!("Output of {line}"),
        };
        let syntax = self
            .model
            .entry(found.entry)
            .and_then(|entry| row::syntax_of(entry, found.place));
        row::open_output_at(title.into(), text, Some(found.range), syntax, window, cx);
    }

    /// Opens what hides the current match, scrolls to it if it isn't on
    /// screen, and highlights. What the last landing opened closes again,
    /// unless this one needs it.
    fn land(&mut self, cx: &mut Context<Self>) {
        let found = self.current_match();
        let needs = found
            .as_ref()
            .map(|found| self.openings_for(found, cx))
            .unwrap_or_default();
        let opened = self
            .find
            .as_mut()
            .map(|find| std::mem::take(&mut find.opened))
            .unwrap_or_default();
        let mut kept = Vec::new();
        for opened in opened {
            if needs.contains(&opened.what) {
                kept.push(opened);
            } else {
                self.close_opening(opened, cx);
            }
        }
        for what in needs {
            if !kept.iter().any(|opened| opened.what == what)
                && let Some(opened) = self.open(what, cx)
            {
                kept.push(opened);
            }
        }
        if let Some(find) = self.find.as_mut() {
            find.opened = kept;
        }
        if let Some(found) = found {
            self.go_to(&found, cx);
        }
        self.highlight(cx);
        cx.emit(TranscriptEvent::FindStatus(self.find_status()));
        cx.notify();
    }

    /// Scrolls just enough to reveal `found`. The block view shows the line
    /// when it draws.
    fn go_to(&mut self, found: &Match, cx: &mut Context<Self>) {
        if let Some(find) = self.find.as_mut() {
            find.plain_reveal.set(None);
        }
        // If an older entry needs loading, Find moves to the match once the
        // rows are ready.
        if self.loaded_from.is_some_and(|from| found.entry < from) {
            self.load_from(found.entry, cx);
        }
        if found.place == Place::Unready {
            if let Some(find) = self.find.as_mut()
                && let Some(key) = find.current
            {
                find.pending = Some((found.entry, find.ordinal_in_entry(key)));
            }
            return;
        }
        let row = match found.place {
            Place::Block(block) | Place::Source(block) => self.rows.iter().position(|row| {
                matches!(row.key, RowKey::Block { id, block: b, .. }
                        if id == found.entry && b == block)
            }),
            _ => self.row_of(found.entry),
        };
        let Some(ix) = row else {
            return;
        };
        match found.place {
            Place::Block(block) => {
                if !self.list.on_screen().contains(&ix) {
                    self.list.reveal(ix);
                }
                if let Some(find) = self.find.as_mut() {
                    find.reveal = Some((found.entry, block));
                    find.touched.insert(found.entry);
                }
            }
            // Plain text scrolls to the line the match is laid out on,
            // once its row draws (see `FoundText`).
            _ => {
                if !self.list.on_screen().contains(&ix) {
                    self.list.reveal(ix);
                }
                if let Some(find) = self.find.as_mut() {
                    find.plain_reveal.set(find.current);
                }
            }
        }
    }

    /// Moves to the pending match once its entry is ready. Returns whether
    /// the move occurred.
    fn land_pending(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(find) = self.find.as_mut() else {
            return false;
        };
        let Some((entry, ordinal)) = find.pending else {
            return false;
        };
        let Some(found) = find.found.get(&entry) else {
            return false;
        };
        if found
            .places
            .iter()
            .any(|(place, _)| *place == Place::Unready)
        {
            return false;
        }
        let ordinal = ordinal.min(found.count.saturating_sub(1));
        find.current = Find::nth_in(entry, found, ordinal);
        find.pending = None;
        self.land(cx);
        true
    }

    /// Makes the entries from `id` on ready to show at once (a find lands
    /// on an older entry).
    fn load_from(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(from) = self.loaded_from else {
            return;
        };
        let entries = self.model.entries();
        let start = self.model.position(id).unwrap_or_else(|ix| ix);
        let end = self.model.position(from).unwrap_or_else(|ix| ix);
        let ids: Vec<u64> = entries[start..end].iter().map(|e| e.item.id).collect();
        self.loaded_from = entries.get(start).map(|e| e.item.id).filter(|_| start > 0);
        for id in ids {
            if !self.ui.contains_key(&id) {
                self.add_ui(id, cx);
            }
        }
        self.refresh_rows(cx);
    }

    /// Lists the folds to open to reveal `found`. These can include a group
    /// of calls, a thought, call details, or a long code block.
    fn openings_for(&self, found: &Match, cx: &App) -> Vec<Opening> {
        let Some(entry) = self.model.entry(found.entry) else {
            return Vec::new();
        };
        let mut needs = Vec::new();
        // A Quiet row that holds it opens first, unless its own line shows
        // the match.
        if found.place != Place::Row
            && let Some(&first) = self.quiet_of.get(&found.entry)
        {
            needs.push(Opening::Group(first));
        }
        match (entry.item.kind, found.place) {
            (Kind::Thinking, _)
            | (Kind::Call, Place::Parameters | Place::Code | Place::Calls | Place::Output) => {
                needs.push(Opening::Entry(found.entry))
            }
            _ => {}
        }
        if let Place::Block(block) = found.place
            && self.hides_in_code(found, block, cx)
        {
            needs.push(Opening::Code(found.entry, block));
        }
        if matches!(found.place, Place::Parameters | Place::Code | Place::Output)
            && self.hides_in_fold(found)
        {
            needs.push(Opening::Fold(found.entry, found.place));
        }
        needs
    }

    /// Returns whether a long code block in `block` hides `found`. Only the
    /// first [`CODE_LINES`] lines of each code block are visible at first.
    /// The limit applies at the top level and inside list items and quotes.
    fn hides_in_code(&self, found: &Match, block: usize, cx: &App) -> bool {
        let Some(doc) = self.ui.get(&found.entry).and_then(|ui| ui.doc.as_ref()) else {
            return false;
        };
        let Some(row) = doc.blocks.get(block) else {
            return false;
        };
        let Some(source) = row.range.clone() else {
            return false;
        };
        if row.code_lines <= CODE_LINES {
            return false;
        }
        let rendered = doc.state.read(cx).rendered_text();
        let Some(start) = rendered
            .range_for_source(source.clone())
            .map(|range| range.start)
        else {
            return false;
        };
        let at = start + found.range.start;
        let text = doc.text.get(source.clone()).unwrap_or_default();
        code_regions(text).into_iter().any(|code| {
            let code = source.start + code.start..source.start + code.end;
            rendered.range_for_source(code).is_some_and(|code| {
                code.contains(&at)
                    && rendered
                        .as_str()
                        .get(code.start..at)
                        .is_some_and(|before| before.matches('\n').count() >= CODE_LINES)
            })
        })
    }

    /// Opens `what`, if it isn't open. Returns what it opened.
    fn open(&mut self, what: Opening, cx: &mut Context<Self>) -> Option<Opened> {
        match what {
            Opening::Group(first) => {
                if self.group_open(first) {
                    return None;
                }
                // It shows what the reader's own click shows, an edit's diff
                // too.
                if self.quiet.get(&first).is_some_and(|row| !row.merged) {
                    self.ensure_diff(first, cx);
                }
                let before = self.ui.get(&first).and_then(|ui| ui.group_open);
                self.ui.entry(first).or_default().group_open = Some(true);
                self.refresh_rows_after_opening(cx);
                Some(Opened { what, before })
            }
            Opening::Entry(id) => {
                if self.shown_open(id) {
                    return None;
                }
                let before = self.ui.get(&id).and_then(|ui| ui.expanded);
                self.set_expanded(id, true, cx);
                Some(Opened { what, before })
            }
            Opening::Code(id, block) => {
                if self
                    .ui
                    .get(&id)
                    .is_some_and(|ui| ui.uncapped.contains(&block))
                {
                    return None;
                }
                self.toggle_code(id, block, cx);
                Some(Opened { what, before: None })
            }
            Opening::Fold(id, place) => {
                if self.unfolded(id, place) {
                    return None;
                }
                self.unfold(id, place, true, cx);
                Some(Opened { what, before: None })
            }
        }
    }

    /// Closes what landing opened, unless the reader changed it since.
    fn close_opening(&mut self, opened: Opened, cx: &mut Context<Self>) {
        match opened.what {
            Opening::Group(first) => {
                let Some(ui) = self.ui.get_mut(&first) else {
                    return;
                };
                if ui.group_open == Some(true) {
                    ui.group_open = opened.before;
                    self.refresh_rows(cx);
                }
            }
            Opening::Entry(id) => {
                if self.ui.get(&id).and_then(|ui| ui.expanded) == Some(true) {
                    if let Some(ix) = self.rows.iter().position(|row| {
                        matches!(row.key, RowKey::Call(entry) | RowKey::Thinking(entry) if entry == id)
                    }) {
                        self.list.remeasure_row(ix);
                    }
                    if let Some(ui) = self.ui.get_mut(&id) {
                        ui.expanded = opened.before;
                    }
                    self.refresh_rows(cx);
                }
            }
            Opening::Code(id, block) => {
                if self
                    .ui
                    .get(&id)
                    .is_some_and(|ui| ui.uncapped.contains(&block))
                {
                    self.toggle_code(id, block, cx);
                }
            }
            Opening::Fold(id, place) => self.unfold(id, place, false, cx),
        }
    }

    /// The view of a block, if its row was drawn.
    fn existing_block_view(
        &self,
        entry: u64,
        block: usize,
    ) -> Option<Entity<gpui_kit::component::text::TextViewState>> {
        self.ui
            .get(&entry)?
            .doc
            .as_ref()?
            .blocks
            .get(block)?
            .view
            .clone()
    }

    /// Paints the matches on the block views drawn whose matches changed,
    /// and clears those whose matches went.
    fn highlight(&mut self, cx: &mut Context<Self>) {
        let Some(find) = self.find.as_mut() else {
            return;
        };
        let touched = std::mem::take(&mut find.touched);
        let mut now: HashSet<(u64, usize)> = find
            .highlighted
            .iter()
            .filter(|(entry, _)| !touched.contains(entry))
            .copied()
            .collect();
        for entry in &touched {
            if let Some(found) = find.found.get(entry) {
                for (place, _) in &found.places {
                    if let Place::Block(block) = place {
                        now.insert((*entry, *block));
                    }
                }
            }
        }
        let before = std::mem::take(&mut find.highlighted);
        find.parts.retain(|block, _| now.contains(block));
        let entries: HashSet<u64> = now.iter().map(|(entry, _)| *entry).collect();
        find.definitions.retain(|entry, _| entries.contains(entry));
        #[cfg(test)]
        find.installed.retain(|block, _| now.contains(block));
        for (entry, block) in before.difference(&now) {
            if let Some(view) = self.existing_block_view(*entry, *block) {
                view.update(cx, |view, cx| view.clear_range_highlights(cx));
            }
        }
        for (entry, block) in &now {
            if !touched.contains(entry) {
                continue;
            }
            if let Some(view) = self.existing_block_view(*entry, *block) {
                self.highlight_block(*entry, *block, &view, cx);
            }
        }
        if let Some(find) = self.find.as_mut() {
            find.highlighted = now;
        }
    }

    /// Repaints matches in the block views with the theme's colors without
    /// moving the current match.
    pub(super) fn recolor_matches(&mut self, cx: &mut App) {
        let Some(find) = &self.find else {
            return;
        };
        let blocks: Vec<_> = find.highlighted.iter().copied().collect();
        for (entry, block) in blocks {
            if let Some(view) = self.existing_block_view(entry, block) {
                self.paint_matches(entry, block, &view, false, cx);
            }
        }
    }

    /// Highlights matches in the view for `block` of `entry`. The search
    /// uses the view's text so the ranges match its offsets. The current
    /// match gets a stronger highlight. Text colors adjust for contrast. If
    /// Find just moved to the current match, the view reveals its line.
    pub(super) fn highlight_block(
        &mut self,
        entry: u64,
        block: usize,
        view: &Entity<gpui_kit::component::text::TextViewState>,
        cx: &mut App,
    ) {
        self.paint_matches(entry, block, view, true, cx);
    }

    /// Highlights the matches in `block` of `entry`. Reveals the current
    /// line if `reveal` is true and Find just moved there.
    fn paint_matches(
        &mut self,
        entry: u64,
        block: usize,
        view: &Entity<gpui_kit::component::text::TextViewState>,
        reveal: bool,
        cx: &mut App,
    ) {
        let Some(find) = &mut self.find else {
            return;
        };
        let Some(found) = find.found.get(&entry) else {
            return;
        };
        if !found
            .places
            .iter()
            .any(|(place, _)| *place == Place::Block(block))
        {
            return;
        }
        let current = find
            .current
            .filter(|key| key.entry == entry && key.place == Place::Block(block))
            .map(|key| key.ordinal);
        let reveal = reveal && current.is_some() && find.reveal == Some((entry, block));
        if reveal {
            find.reveal = None;
        }
        let needle = find.needle.clone();
        let (ranges, highlights) = self.block_highlights(entry, block, view, &needle, current, cx);
        #[cfg(test)]
        if let Some(find) = self.find.as_mut() {
            find.installed.insert((entry, block), highlights.clone());
        }
        view.update(cx, |view, cx| {
            let _ = view.set_range_highlights(highlights, cx);
            if reveal && let Some(range) = current.and_then(|ordinal| ranges.get(ordinal)) {
                let _ = view.reveal_range(range.clone(), cx);
            }
        });
    }

    /// Returns matches of `needle` and their highlights in the Markdown
    /// `view` for `block` of `entry`. The match at `current` gets a stronger
    /// highlight.
    pub(super) fn block_highlights(
        &mut self,
        entry: u64,
        block: usize,
        view: &Entity<gpui_kit::component::text::TextViewState>,
        needle: &str,
        current: Option<usize>,
        cx: &App,
    ) -> (Vec<Range<usize>>, Vec<RangeHighlight>) {
        let state = view.read(cx);
        let text = state.rendered_text();
        let ranges = Folded::new(text.as_str()).find(needle);
        if ranges.is_empty() {
            return (ranges, Vec::new());
        }
        let definitions = self.definitions(entry);
        let kept = self
            .find
            .as_ref()
            .and_then(|find| find.parts.get(&(entry, block)))
            .filter(|kept| kept.rendered == text && kept.definitions == definitions)
            .map(|kept| kept.parts.clone());
        let parts = match kept {
            Some(parts) => parts,
            None => {
                let blocks: Vec<_> = state
                    .blocks()
                    .iter()
                    .filter_map(|block| block.source_range())
                    .collect();
                let parts: std::rc::Rc<[_]> = markdown_parts(&text, &blocks, &definitions).into();
                if let Some(find) = self.find.as_mut() {
                    find.parts.insert(
                        (entry, block),
                        BlockParts {
                            rendered: text,
                            definitions,
                            parts: parts.clone(),
                        },
                    );
                }
                parts
            }
        };
        let thinking = self
            .model
            .entry(entry)
            .is_some_and(|entry| entry.item.kind == Kind::Thinking);
        let inks = MarkdownInks::of(thinking, cx);
        let highlights = markdown_highlights(&parts, &ranges, current, inks, cx);
        (ranges, highlights)
    }

    /// Returns link definitions with placeholder destinations for parsing
    /// Markdown blocks in `entry`. Links in any block can use labels defined
    /// at the top level, in a quote, or in a list.
    fn definitions(&mut self, entry: u64) -> String {
        let Some(doc) = self.ui.get(&entry).and_then(|ui| ui.doc.as_ref()) else {
            return String::new();
        };
        let key = (doc.generation, doc.text.len());
        if let Some((kept, labels)) = self
            .find
            .as_ref()
            .and_then(|find| find.definitions.get(&entry))
            && *kept == key
        {
            return labels.clone();
        }
        let mut labels = String::new();
        for block in &doc.blocks {
            if !matches!(
                block.content,
                TextBlockContent::Definition | TextBlockContent::Quote | TextBlockContent::List
            ) {
                continue;
            }
            let Some(text) = block.range.clone().and_then(|range| doc.text.get(range)) else {
                continue;
            };
            // Every definition has a label closed by "]:".
            if !text.contains("]:") {
                continue;
            }
            if let Ok(root) = markdown::to_mdast(text, &markdown::ParseOptions::gfm()) {
                add_definitions(&root, &mut labels);
            }
        }
        if let Some(find) = self.find.as_mut() {
            find.definitions.insert(entry, (key, labels.clone()));
        }
        labels
    }

    /// Returns the match ranges for `place` in a plain text row of `entry`
    /// and identifies the current match. For call parameters and output,
    /// excludes matches beyond the first lines shown.
    pub(super) fn match_ranges(&self, entry: u64, place: Place) -> Vec<(Range<usize>, bool)> {
        let Some(find) = &self.find else {
            return Vec::new();
        };
        let Some(found) = find.found.get(&entry) else {
            return Vec::new();
        };
        let Some((_, ranges)) = found.places.iter().find(|(found, _)| *found == place) else {
            return Vec::new();
        };
        let shown = match place {
            Place::Parameters | Place::Code | Place::Output => self
                .model
                .entry(entry)
                .and_then(|item| match place {
                    Place::Parameters => {
                        row::shown_given(&item.item).map(|given| given.text().clone())
                    }
                    Place::Code => super::code_run::code(item),
                    _ => row::shown_output(item, self.says_outcome(entry)),
                })
                .map_or(0, |text| {
                    if self.unfolded(entry, place) && row::unfolds(&text) {
                        usize::MAX
                    } else {
                        shown_prefix(&text)
                    }
                }),
            _ => usize::MAX,
        };
        let current = find
            .current
            .filter(|key| key.entry == entry && key.place == place)
            .map(|key| key.ordinal);
        ranges
            .iter()
            .enumerate()
            .filter(|(_, range)| range.end <= shown)
            .map(|(ordinal, range)| (range.clone(), Some(ordinal) == current))
            .collect()
    }

    /// Draws selectable plain `text` for `place` in `ink` with matches
    /// highlighted.
    pub(super) fn marked(
        &self,
        id: impl Into<ElementId>,
        entry: u64,
        place: Place,
        text: impl Into<SharedString>,
        ink: Ink,
        cx: &App,
    ) -> AnyElement {
        let text = text.into();
        let highlights = self.highlights(entry, place, &text, ink, cx);
        let selectable = self.selectable(id, entry, place, text);
        if highlights.is_empty() {
            return selectable.into_any_element();
        }
        self.found(entry, place, selectable.highlights(highlights))
    }

    /// Draws selectable `text` for `place` with the breaks from `plan`
    /// ([`super::wrap`]). Match highlights take precedence over `styles` for
    /// syntax colors and muted file line numbers.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn marked_soft(
        &self,
        id: impl Into<ElementId>,
        entry: u64,
        place: Place,
        text: SharedString,
        ink: Ink,
        styles: Vec<(Range<usize>, HighlightStyle)>,
        plan: std::rc::Rc<super::wrap::Plan>,
        cx: &App,
    ) -> AnyElement {
        let found = self.highlights(entry, place, &text, ink, cx);
        let has_found = !found.is_empty();
        let styles = styles
            .into_iter()
            .filter(|(range, _)| text.get(range.clone()).is_some())
            .collect();
        let mut highlights = around(styles, &found);
        highlights.extend(found);
        highlights.sort_by_key(|(range, _)| range.start);
        let highlights = plan.drawn_styles(highlights);
        let at = |offset: usize| plan.drawn_at(offset);
        let current = has_found
            .then(|| {
                let find = self.find.as_ref()?;
                let key = find
                    .current
                    .filter(|key| key.entry == entry && key.place == place)?;
                let found = self.current_match()?;
                Some((key, at(found.range.start), find.plain_reveal.clone()))
            })
            .flatten();
        let soft = self.soft_text(id, entry, place, text, plan.clone(), highlights);
        match current {
            // (The part of the text that holds the match is shaped wherever
            // it is, for the find to scroll to its line.)
            Some((key, offset, reveal)) => plain::FoundText::new(
                soft.keeping(offset),
                key,
                offset,
                reveal,
                self.list.handle(),
            )
            .into_any_element(),
            None => soft.into_any_element(),
        }
    }

    /// Returns the position of the current match if it's in `place` of
    /// `entry`.
    pub(super) fn current_in(&self, entry: u64, place: Place) -> Option<Range<usize>> {
        self.find
            .as_ref()?
            .current
            .filter(|key| key.entry == entry && key.place == place)?;
        self.current_match().map(|found| found.range)
    }

    /// Returns highlights for matches in `text` at `place` in order. Each
    /// line can share the same highlights in `ink` as [`Self::marked`] uses.
    pub(super) fn marks(
        &self,
        entry: u64,
        place: Place,
        text: &str,
        ink: Ink,
        cx: &App,
    ) -> Vec<(Range<usize>, HighlightStyle)> {
        let mut marks = self.highlights(entry, place, text, ink, cx);
        marks.sort_by_key(|(range, _)| range.start);
        marks
    }

    /// Displays `line` from `place` as a separately selectable line `n` in
    /// the row details. Applies `marks` ([`Self::marks`]) from the original
    /// text and `styles` from the displayed text in `fitted`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn marked_fitted(
        &self,
        id: impl Into<ElementId>,
        entry: u64,
        place: Place,
        (marks, line, n): (&[Mark], Range<usize>, usize),
        fitted: &super::code_run::Fitted,
        styles: Vec<(Range<usize>, HighlightStyle)>,
    ) -> AnyElement {
        let inside = |range: &Range<usize>| line.start <= range.start && range.end <= line.end;
        // Sorted marks for a line form a contiguous range.
        let first = marks.partition_point(|(range, _)| range.start < line.start);
        let found: Vec<(Range<usize>, HighlightStyle)> = marks[first..]
            .iter()
            .take_while(|(range, _)| range.start < line.end)
            .filter(|(range, _)| inside(range))
            .cloned()
            .flat_map(|(range, style)| {
                fitted
                    .shown(range.start - line.start..range.end - line.start)
                    .into_iter()
                    .map(move |shown| (shown, style))
            })
            .collect();
        let mut highlights = around(styles, &found);
        highlights.extend(found);
        highlights.sort_by_key(|(range, _)| range.start);
        let selectable = SelectableText::new(id, SharedString::from(fitted.text.clone()))
            .document_position(self.document, self.line_position(n));
        let selectable = if highlights.is_empty() {
            selectable
        } else {
            selectable.highlights(highlights)
        };
        if let Some(find) = &self.find
            && let Some(key) = find
                .current
                .filter(|key| key.entry == entry && key.place == place)
            && let Some(current) = self.current_match()
            && inside(&current.range)
            && let Some(at) = fitted
                .shown(current.range.start - line.start..current.range.end - line.start)
                .first()
                .map(|shown| shown.start)
        {
            return plain::FoundText::new(
                selectable,
                key,
                at,
                find.plain_reveal.clone(),
                self.list.handle(),
            )
            .into_any_element();
        }
        selectable.into_any_element()
    }

    /// Displays `part` of `text` at `place` as a separate selection with its
    /// own matches highlighted. One command in a chain is an example.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn marked_part(
        &self,
        id: impl Into<ElementId>,
        entry: u64,
        place: Place,
        text: &str,
        part: Range<usize>,
        ink: Ink,
        cx: &App,
    ) -> AnyElement {
        let shown = SharedString::from(text.get(part.clone()).unwrap_or_default().to_string());
        let highlights: Vec<_> = self
            .highlights(entry, place, text, ink, cx)
            .into_iter()
            .filter(|(range, _)| part.start <= range.start && range.end <= part.end)
            .map(|(range, style)| (range.start - part.start..range.end - part.start, style))
            .collect();
        let selectable = SelectableText::new(id, shown);
        if highlights.is_empty() {
            return selectable.into_any_element();
        }
        let selectable = selectable.highlights(highlights);
        // (The transcript scrolls to the current match from the part it's in.)
        if let Some(find) = &self.find
            && let Some(key) = find
                .current
                .filter(|key| key.entry == entry && key.place == place)
            && let Some(found) = self.current_match()
            && part.start <= found.range.start
            && found.range.end <= part.end
        {
            return plain::FoundText::new(
                selectable,
                key,
                found.range.start - part.start,
                find.plain_reveal.clone(),
                self.list.handle(),
            )
            .into_any_element();
        }
        selectable.into_any_element()
    }

    /// Highlights matches for `place` in nonselectable `text` such as a call
    /// line in a button.
    pub(super) fn marked_plain(
        &self,
        entry: u64,
        place: Place,
        text: impl Into<SharedString>,
        ink: Ink,
        cx: &App,
    ) -> AnyElement {
        let text = text.into();
        let highlights = self.highlights(entry, place, &text, ink, cx);
        if highlights.is_empty() {
            return text.into_any_element();
        }
        self.found(
            entry,
            place,
            StyledText::new(text).with_highlights(highlights),
        )
    }

    /// Highlights matches for `place` in the `text` of a work line. The
    /// layout uses the text's ink bounds.
    pub(super) fn marked_line(
        &self,
        entry: u64,
        place: Place,
        text: impl Into<SharedString>,
        ink: Ink,
        cx: &App,
    ) -> AnyElement {
        let text = text.into();
        let highlights = self.highlights(entry, place, &text, ink, cx);
        let words = StyledText::new(text).text_box_trim();
        if highlights.is_empty() {
            return words.into_any_element();
        }
        self.found(entry, place, words.with_highlights(highlights))
    }

    /// Highlights the matches in `text` for `place` and emphasizes the
    /// current match. Text uses a shade of `ink` that contrasts with the
    /// highlight.
    fn highlights(
        &self,
        entry: u64,
        place: Place,
        text: &str,
        ink: Ink,
        cx: &App,
    ) -> Vec<(Range<usize>, HighlightStyle)> {
        let ranges = self.match_ranges(entry, place);
        if ranges.is_empty() {
            return Vec::new();
        }
        let (all, strong) = match_colors(cx);
        let (on_all, on_strong) = (readable_on(ink, all, cx), readable_on(ink, strong, cx));
        ranges
            .into_iter()
            .filter(|(range, _)| text.get(range.clone()).is_some())
            .map(|(range, current)| {
                (
                    range,
                    HighlightStyle {
                        color: Some(if current { on_strong } else { on_all }),
                        background_color: Some(if current { strong } else { all }),
                        ..HighlightStyle::default()
                    },
                )
            })
            .collect()
    }

    /// Displays `text` with highlights for `place` and scrolls to the
    /// current match when Find moves to it.
    fn found<T: plain::Lines>(&self, entry: u64, place: Place, text: T) -> AnyElement {
        if let Some(find) = &self.find
            && let Some(key) = find
                .current
                .filter(|key| key.entry == entry && key.place == place)
            && let Some(found) = self.current_match()
        {
            return plain::FoundText::new(
                text,
                key,
                found.range.start,
                find.plain_reveal.clone(),
                self.list.handle(),
            )
            .into_any_element();
        }
        text.into_any_element()
    }
}

/// The background of matches, and of the current one.
pub(super) fn match_colors(cx: &App) -> (Hsla, Hsla) {
    let theme = cx.theme();
    (theme.search_match, theme.search_match_active)
}

/// The minimum contrast for highlighted text under WCAG's body text
/// guidelines.
pub(super) const MATCH_CONTRAST: f32 = 4.5;

/// The text and background colors for a row.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Ink {
    pub text: Hsla,
    /// The normal and hover fills between the text and transcript. The fill
    /// can be transparent, a box background with optional translucency, or a
    /// control background. A control's pressed fill appears only during the
    /// press that moves past the match.
    pub fills: [Hsla; 2],
}

impl Ink {
    /// Sets `text` directly on the transcript background.
    pub fn new(text: Hsla) -> Self {
        Self::on(text, transparent_black())
    }

    /// Sets `text` on `fill` for a message bubble or call details.
    pub fn on(text: Hsla, fill: Hsla) -> Self {
        Self {
            text,
            fills: [fill; 2],
        }
    }

    /// Sets `text` on a control's normal and hover `fills`.
    pub fn in_control(text: Hsla, fills: [Hsla; 2]) -> Self {
        Self { text, fills }
    }

    /// Layers `fill` over the existing background and keeps the text color,
    /// as for inline code in a table.
    pub fn over(self, fill: Hsla) -> Self {
        Self::on(self.text, composite(self.fills[0], fill))
    }

    /// Returns the opaque backgrounds the text can appear on. Each fill
    /// overlays the window background in a session or the sidebar over that
    /// background in the workers panel.
    pub(super) fn surfaces(&self, cx: &App) -> [Hsla; 4] {
        let theme = cx.theme();
        let transcripts = [theme.background, theme.background.blend(theme.sidebar)];
        std::array::from_fn(|at| transcripts[at / 2].blend(self.fills[at % 2]))
    }
}

/// Composites `over` on `under` into a single color. Either may be
/// translucent.
pub(super) fn composite(under: Hsla, over: Hsla) -> Hsla {
    if over.a >= 1. || under.a <= 0. {
        return over;
    }
    if over.a <= 0. {
        return under;
    }
    let alpha = over.a + under.a * (1. - over.a);
    let (under_rgb, over_rgb) = (under.to_rgb(), over.to_rgb());
    let mix = |low: f32, high: f32| (high * over.a + low * under.a * (1. - over.a)) / alpha;
    Rgba {
        r: mix(under_rgb.r, over_rgb.r),
        g: mix(under_rgb.g, over_rgb.g),
        b: mix(under_rgb.b, over_rgb.b),
        a: alpha,
    }
    .into()
}

/// The styling of a Markdown span independent of the current theme.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) struct Look {
    pub text: Text,
    /// The row of a table it's in.
    pub table: Option<TableRow>,
    pub code: Option<Code>,
}

/// The text color for a span unless a table header overrides it.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) enum Text {
    /// The block's text colour.
    #[default]
    Block,
    Quote,
    Link,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TableRow {
    Head,
    Body,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Code {
    Inline,
    Block,
}

/// Text colors for distinct spans of a Markdown block. Rows set the styles
/// ([`row::text_style`]) and GPUI Kit paints them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct MarkdownInks {
    /// The block's own text, muted in a thinking.
    pub text: Hsla,
    pub quote: Hsla,
    pub link: Hsla,
    /// The background of inline code.
    pub inline_code: Hsla,
    /// The background of a code block.
    pub code_block: Hsla,
    /// The background of a table, under its head too.
    pub table: Hsla,
    /// The background of a table's head, over the table's.
    pub table_head: Hsla,
    /// The text of a table's head.
    pub table_head_text: Hsla,
}

impl MarkdownInks {
    /// Returns the Markdown colors for a thought if `thinking` is set or for
    /// a reply or message otherwise.
    pub fn of(thinking: bool, cx: &App) -> Self {
        let theme = cx.theme();
        let style = row::text_style(cx);
        Self {
            text: if thinking {
                theme.muted_foreground
            } else {
                style.foreground()
            },
            quote: style.muted_foreground(),
            link: style.link(),
            // GPUI Kit paints inline code on the code's background when its
            // style sets none.
            inline_code: style
                .inline_code()
                .background_color
                .unwrap_or(style.code_background()),
            code_block: style.code_background(),
            // GPUI Kit paints a table on the theme's surface, the popover's
            // color.
            table: cx
                .try_global::<gpui_kit::base::Theme>()
                .map_or(theme.popover, |base| base.tokens.colors.surface),
            table_head: theme.table_head,
            table_head_text: theme.table_head_foreground,
        }
    }

    /// The ink of a part that looks like `look`.
    pub fn ink(&self, look: Look) -> Ink {
        let text = match (look.text, look.table) {
            (Text::Link, _) => self.link,
            (_, Some(TableRow::Head)) => self.table_head_text,
            (Text::Quote, _) => self.quote,
            (Text::Block, _) => self.text,
        };
        let mut ink = Ink::new(text);
        if let Some(row) = look.table {
            ink = ink.over(self.table);
            if row == TableRow::Head {
                ink = ink.over(self.table_head);
            }
        }
        match look.code {
            Some(Code::Inline) => ink.over(self.inline_code),
            Some(Code::Block) => ink.over(self.code_block),
            None => ink,
        }
    }
}

/// Adds link definitions from `node` and its descendants to `labels`. Each
/// definition covers just the label referenced by the link.
fn add_definitions(node: &markdown::mdast::Node, labels: &mut String) {
    if let markdown::mdast::Node::Definition(definition) = node {
        let label = definition.label.as_ref().unwrap_or(&definition.identifier);
        labels.push_str(&format!("[{label}]: x\n\n"));
    }
    for child in node.children().into_iter().flatten() {
        add_definitions(child, labels);
    }
}

/// Returns the distinct styles in Markdown `rendered` as ordered,
/// non-overlapping ranges. The source in `blocks` can include quotes, links,
/// inline code, code blocks, and tables. Links can refer to `definitions`
/// anywhere in the entry.
///
/// Nested spans inherit styles they don't specify. In a quote, a link keeps
/// its link color while inline code inherits the muted color.
pub(super) fn markdown_parts(
    rendered: &RenderedText,
    blocks: &[Range<usize>],
    definitions: &str,
) -> Vec<(Range<usize>, Look)> {
    use markdown::mdast::Node;

    /// The block containing a span. It starts at `start` in the source for
    /// `rendered` and has length `len`.
    struct Source<'a> {
        rendered: &'a RenderedText,
        start: usize,
        len: usize,
    }

    /// Adds `node`'s part and those inside it, in the order they start,
    /// each before the parts inside it. `outer` is the look of the part
    /// it's in, and `row` the table row it is when it's one.
    fn add(
        node: &Node,
        outer: Look,
        row: Option<TableRow>,
        source: &Source,
        parts: &mut Vec<(Range<usize>, Look)>,
    ) {
        let look = match node {
            _ if row.is_some() => Look {
                table: row,
                ..outer
            },
            Node::Blockquote(_) => Look {
                text: Text::Quote,
                ..outer
            },
            Node::Link(_) | Node::LinkReference(_) => Look {
                text: Text::Link,
                ..outer
            },
            Node::Table(_) => Look {
                table: Some(TableRow::Body),
                ..outer
            },
            Node::InlineCode(_) => Look {
                code: Some(Code::Inline),
                ..outer
            },
            Node::Code(_) => Look {
                code: Some(Code::Block),
                ..outer
            },
            _ => outer,
        };
        // The definitions parsed after the block are no part of it.
        if look != outer
            && let Some(at) = node.position()
            && at.start.offset < source.len
            && let Some(range) = source.rendered.range_for_source(
                source.start + at.start.offset..source.start + at.end.offset.min(source.len),
            )
        {
            parts.push((range, look));
        }
        for (ix, child) in node.children().into_iter().flatten().enumerate() {
            let row = matches!(node, Node::Table(_)).then_some(if ix == 0 {
                TableRow::Head
            } else {
                TableRow::Body
            });
            add(child, look, row, source, parts);
        }
    }

    // The source covers the entire entry and may be long. Parse only the
    // view's blocks and append the entry's link definitions to each.
    let mut nested = Vec::new();
    for block in blocks {
        let Some(text) = rendered.source().get(block.clone()) else {
            continue;
        };
        #[cfg(test)]
        BLOCKS_PARSED.with(|parsed| parsed.set(parsed.get() + 1));
        let parsed = if definitions.is_empty() {
            markdown::to_mdast(text, &markdown::ParseOptions::gfm())
        } else {
            let text = format!("{text}\n\n{definitions}");
            markdown::to_mdast(&text, &markdown::ParseOptions::gfm())
        };
        let Ok(root) = parsed else {
            continue;
        };
        let source = Source {
            rendered,
            start: block.start,
            len: text.len(),
        };
        add(&root, Look::default(), None, &source, &mut nested);
    }
    // Keep only the text outside nested spans for each part. Inner spans
    // follow their parents.
    let mut parts = Vec::with_capacity(nested.len());
    let mut add_piece = |range: Range<usize>, look: Look| {
        if range.start < range.end {
            parts.push((range, look));
        }
    };
    // The parts the text has reached and not left, the innermost last, by
    // where they end.
    let mut open: Vec<(usize, Look)> = Vec::new();
    let mut at = 0;
    for (range, look) in nested {
        while let Some(&(end, outer)) = open.last()
            && end <= range.start
        {
            add_piece(at..end, outer);
            at = at.max(end);
            open.pop();
        }
        let start = range.start.max(at);
        if let Some(&(_, outer)) = open.last() {
            add_piece(at..start, outer);
        }
        at = start;
        let end = open
            .last()
            .map_or(range.end, |(end, _)| range.end.min(*end));
        open.push((end.max(start), look));
    }
    while let Some((end, look)) = open.pop() {
        add_piece(at..end, look);
        at = at.max(end);
    }
    parts
}

/// Highlights matching `ranges` in a Markdown view and emphasizes the
/// current match. Text uses a shade of the block color or the color of a
/// styled span in `parts` that contrasts with the highlight. Each match has
/// a single text color, replacing any syntax colors in matched code.
pub(super) fn markdown_highlights(
    parts: &[(Range<usize>, Look)],
    ranges: &[Range<usize>],
    current: Option<usize>,
    inks: MarkdownInks,
    cx: &App,
) -> Vec<RangeHighlight> {
    let block = inks.ink(Look::default());
    let (all, strong) = match_colors(cx);
    let mut highlights = Vec::with_capacity(ranges.len());
    for (ordinal, range) in ranges.iter().enumerate() {
        let background = if Some(ordinal) == current {
            strong
        } else {
            all
        };
        highlights.push(
            RangeHighlight::new(range.clone(), background)
                .with_text_color(readable_on(block, background, cx)),
        );
        // The parts in the match recolor their text over it, and paint
        // nothing, so the match's background stays one piece.
        let first = parts.partition_point(|(part, _)| part.end <= range.start);
        for (part, look) in parts[first..]
            .iter()
            .take_while(|(part, _)| part.start < range.end)
        {
            let piece = part.start.max(range.start)..part.end.min(range.end);
            highlights.push(
                RangeHighlight::new(piece, transparent_black()).with_text_color(readable_on(
                    inks.ink(*look),
                    background,
                    cx,
                )),
            );
        }
    }
    highlights
}

/// Returns the text color in `ink` if it meets [`MATCH_CONTRAST`] on
/// `highlight`. Otherwise darkens the text or lightens it on a dark
/// highlight until it meets the threshold. In most dark themes plain text is
/// too light on the current highlight. In light themes amber warning text is
/// too light on both highlights.
///
/// If no color meets the threshold on both the normal and hover fills of a
/// control, the normal fill takes priority. The chosen color maximizes
/// contrast on the hover fill subject to that constraint.
pub(super) fn readable_on(ink: Ink, highlight: Hsla, cx: &App) -> Hsla {
    let theme = cx.theme();
    // Worked out once for each color, fill, highlight, and theme.
    let key = ShadeKey::new([
        ink.text,
        ink.fills[0],
        ink.fills[1],
        highlight,
        theme.background,
        theme.sidebar,
    ]);
    if let Some(shade) = SHADES.with_borrow(|shades| shades.get(&key).copied()) {
        return shade;
    }
    let shade = work_out_shade(ink, highlight, cx);
    SHADES.with_borrow_mut(|shades| {
        // A few themes' worth.
        if shades.len() >= SHADES_KEPT {
            shades.clear();
        }
        shades.insert(key, shade);
    });
    shade
}

/// Returns the number of shades computed by [`readable_on`] (tests).
#[cfg(test)]
pub(super) fn shades_worked() -> usize {
    SHADES_WORKED.with(std::cell::Cell::get)
}

/// The cache capacity for shades computed by [`readable_on`].
const SHADES_KEPT: usize = 256;

thread_local! {
    static SHADES: std::cell::RefCell<HashMap<ShadeKey, Hsla>> = Default::default();
    /// How many shades were worked out (tests).
    #[cfg(test)]
    static SHADES_WORKED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// How many blocks of Markdown were parsed for their parts (tests).
    #[cfg(test)]
    static BLOCKS_PARSED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Returns the number of Markdown blocks parsed for styled spans (tests).
#[cfg(test)]
pub(super) fn blocks_parsed() -> usize {
    BLOCKS_PARSED.with(std::cell::Cell::get)
}

/// The colors a shade is worked out from, by their bits.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct ShadeKey([u32; 24]);

impl ShadeKey {
    fn new(colors: [Hsla; 6]) -> Self {
        let mut bits = [0; 24];
        for (at, color) in colors.iter().enumerate() {
            bits[at * 4..at * 4 + 4]
                .copy_from_slice(&[color.h, color.s, color.l, color.a].map(f32::to_bits));
        }
        Self(bits)
    }
}

fn work_out_shade(ink: Ink, highlight: Hsla, cx: &App) -> Hsla {
    use gpui_kit::component::contrast_ratio;
    #[cfg(test)]
    SHADES_WORKED.with(|worked| worked.set(worked.get() + 1));
    let under = ink.surfaces(cx).map(|surface| surface.blend(highlight));
    // The least it reads at on the surfaces it may be drawn on, or on
    // those where its control shows normally (the even ones).
    let least = |color: Hsla, normal_only: bool| {
        under
            .iter()
            .enumerate()
            .filter(|(at, _)| !normal_only || at % 2 == 0)
            .map(|(_, under)| contrast_ratio(under.blend(color), *under))
            .fold(f32::INFINITY, f32::min)
    };
    // Black or white, whichever stands out more.
    let (black, white) = (gpui_kit::black(), gpui_kit::white());
    let (toward, away) = if least(black, false) >= least(white, false) {
        (black, white)
    } else {
        (white, black)
    };
    let reads = |color: Hsla, normal_only: bool| least(color, normal_only) >= MATCH_CONTRAST;
    (0..=20)
        .map(|step| ink.text.blend(toward.opacity(step as f32 / 20.)))
        .find(|shade| reads(*shade, false))
        .unwrap_or(if reads(toward, true) || !reads(away, true) {
            toward
        } else {
            away
        })
}

#[path = "find_text.rs"]
mod plain;

#[cfg(test)]
#[path = "find_tests.rs"]
mod tests;

/// Removes the ranges covered by `found` from `styles` in one ordered pass
/// over both lists. Matches supply their own color. The original style
/// remains on either side of each match.
pub(super) fn around(
    mut styles: Vec<(Range<usize>, HighlightStyle)>,
    found: &[(Range<usize>, HighlightStyle)],
) -> Vec<(Range<usize>, HighlightStyle)> {
    if found.is_empty() {
        return styles;
    }
    let mut hits: Vec<Range<usize>> = found.iter().map(|(hit, _)| hit.clone()).collect();
    hits.sort_by_key(|hit| hit.start);
    styles.sort_by_key(|(range, _)| range.start);
    let mut kept = Vec::with_capacity(styles.len() + hits.len());
    let mut first = 0;
    for (range, style) in styles {
        while hits.get(first).is_some_and(|hit| hit.end <= range.start) {
            first += 1;
        }
        let mut start = range.start;
        for hit in hits[first..].iter().take_while(|hit| hit.start < range.end) {
            if hit.start > start {
                kept.push((start..hit.start, style));
            }
            start = start.max(hit.end);
        }
        if start < range.end {
            kept.push((start..range.end, style));
        }
    }
    kept
}
