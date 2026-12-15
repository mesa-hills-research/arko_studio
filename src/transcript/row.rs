//! Renders individual transcript rows.

use std::cell::{Cell, OnceCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use arko::remote::{
    CallStatus, ContentKind, Delivery, Item, JobKind, JobState, JobSummary, Kind, Level, Source,
    WorkerState,
};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::base::image_cache::LruImageCache;
use gpui_kit::base::text::{TextView, TextViewMotion, TextViewStyle};
use gpui_kit::base::{Easing, SelectableText};
use gpui_kit::component::highlighter::HighlightTheme;
use gpui_kit::component::{
    ActiveTheme as _, Colorize as _, Disableable as _, Icon, IconName, Sizable as _, Theme,
    WindowExt as _,
    button::{Button, ButtonVariants as _},
    clipboard::Clipboard,
    diff_view::{Diff, DiffView},
    h_flex,
    ink::TextMetrics,
    menu::{DropdownMenu as _, PopupMenuItem},
    tooltip::{ManagedTooltipExt as _, Tooltip},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::code_run;
use super::find::{Ink, Place, QuestionPart};
use crate::figures::plural;
use crate::fonts::CodeFont as _;

use super::height::Metrics;
use super::model::{Gap, QuietRow, Rail, Row, RowKey};
use super::tool::Tool;
use super::{AgentFilter, CODE_LINES, TranscriptEvent, TranscriptView};

/// How often a label shimmers, in frames a second.
pub(crate) const SHIMMER_FPS: f32 = 12.;

/// Maximum width of the reading column in rem.
const COLUMN: f32 = 46.;
/// Width in rem allowed for a user message even if it exceeds half the
/// column. This keeps a line comfortable to read in a narrow window.
const USER_BUBBLE_WIDTH: f32 = 17.5;
/// Label for answers typed by the user or given in the answer panel.
const ANSWER_TAG: &str = "Answer";
/// Gap in rem between a question card and the answer bubble below it.
const ANSWERS_GAP: f32 = 0.5;
/// Minimum gap in rem between Regenerate and the other reply actions.
const REGENERATE_GAP: f32 = 2.;
const REGENERATE_HINT: &str = "Send your last message again";
/// The text displayed and announced by screen readers for a message sent
/// only to keep the prompt cache warm.
pub(super) const CACHE_REFRESHED: &str = "Cache refreshed";
/// Width in rem reserved for Regenerate at the right edge of the line.
const REGENERATE_ROOM: f32 = 1.75;
/// The number of output lines before the expand button ("… 12 more lines").
pub(super) const OUTPUT_LINES: usize = 40;
/// Maximum bytes of code or file text to highlight during drawing. Longer
/// texts use a background thread.
const COLOURED_NOW: usize = 8 * 1024;
/// Number of recently drawn long texts to keep highlighted.
const COLOURED_KEPT: usize = 4;

/// Highlight styles by byte range.
type Styles = Vec<(std::ops::Range<usize>, HighlightStyle)>;

/// How a call's text is coloured.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Colouring {
    Code,
    /// File lines with a line number width in columns and a language.
    Lines(usize, &'static str),
}

impl Colouring {
    /// Computes highlighting for `text` and caches it for later frames.
    fn work(self, text: &str, theme: &Arc<HighlightTheme>) -> Styles {
        match self {
            Colouring::Code => code_run::styles(&Arc::from(text), theme),
            Colouring::Lines(numbers, language) => {
                code_run::lines_styles(text, numbers, language, theme)
            }
        }
    }

    /// Computes fresh highlighting for `text` to store in [`Coloured`].
    fn work_once(self, text: &str, theme: &Arc<HighlightTheme>) -> Styles {
        match self {
            Colouring::Code => code_run::styles_once(text, code_run::LANGUAGE, theme),
            Colouring::Lines(numbers, language) => {
                code_run::lines_styles_once(text, numbers, language, theme)
            }
        }
    }
}

impl Coloured {
    /// Returns the styles once highlighting finishes.
    #[cfg(test)]
    pub(super) fn styles(&self) -> Option<&[(std::ops::Range<usize>, HighlightStyle)]> {
        self.styles.as_deref().map(Vec::as_slice)
    }
}

/// Syntax colours for long call text. A background thread computes them for
/// the given text and theme.
pub(super) struct Coloured {
    text: SharedString,
    colouring: Colouring,
    theme: Arc<HighlightTheme>,
    /// Last render that used these colours.
    used: Cell<usize>,
    /// `None` while highlighting is in progress.
    styles: Option<Arc<Styles>>,
    _task: Task<()>,
}

/// The maximum number of lines to expand in place. Longer text opens in a
/// separate window that lays out only the visible lines.
pub(super) const UNFOLD_LINES: usize = 2_500;
/// Arko's label for the control at the end of expanded text that collapses
/// it again.
const FOLD: &str = "↑ show the first lines only";
/// The inset in rem that aligns the button label with the card text. It
/// equals the card padding minus the button padding.
const DOOR_INSET: f32 = 0.5;
/// Rows of an edit's diff shown before it scrolls inside.
const DIFF_ROWS: usize = 24;
/// The gap between commands in a chain. The timeline runs through this gap
/// in the command strip.
pub(super) const CHAIN_GAP: f32 = 6.;
/// The timeline opacity relative to the muted text. Its 2 px line matches
/// the width of the `$` stem but uses a lighter colour to look thinner.
const TIMELINE_ALPHA: f32 = 0.35;
/// The distances above and below the centre of the line reached by `$` as
/// fractions of the code font size. JetBrains Mono places it slightly high.
/// The timeline leaves a gap on each side.
const DOLLAR_ABOVE: f32 = 0.58;
const DOLLAR_BELOW: f32 = 0.5;
const TIMELINE_GAP: f32 = 3.;
/// Width in rem of the marker column. It centres ▸, ▾, or the spinner.
const MARKER: f32 = 0.625;
/// The space between a line's marker and its words, and between its
/// parts, in rem.
const GAP: f32 = 0.375;
/// The offset in rem after the marker where both the line's text and the
/// expanded content start.
pub(super) const WORDS: f32 = 1.;
/// The gap in rem between the words and the parts that follow and between
/// those parts. Measured from the ink, it's about one space in the code
/// font.
const AFTER: f32 = 0.5;
/// A line of work's height, in rem, and a thought's line height.
pub(super) const LINE: f32 = 1.25;
/// The rail position in rem below the centre of an open row's marker and the
/// width of the rail in pixels.
const RAIL_AT: f32 = 0.25;
const RAIL_WIDTH: f32 = 2.;
/// A thought's text size, and "Working…"'s, in rem.
pub(super) const THOUGHT_SIZE: f32 = 0.875;
/// What the live line says while the agent waits on the model.
const WORKING: &str = "Working…";

/// What stands in a line's markers' column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Marker {
    /// Nothing, as the line shows all there is.
    None,
    /// ▸, as the line opens.
    Closed,
    /// ▾, as the line is open.
    Open,
    /// The spinner, on the one line that is live.
    Live,
}

impl Marker {
    /// The marker of a line that `opens`, `open` or not.
    fn of(opens: bool, open: bool) -> Self {
        match (opens, open) {
            (false, _) => Marker::None,
            (true, false) => Marker::Closed,
            (true, true) => Marker::Open,
        }
    }

    fn live(live: bool) -> Self {
        if live { Marker::Live } else { Marker::None }
    }
}

/// Builds a work line with `marker` in the marker column. The author `who`
/// precedes `words`. The line truncates the words to fit, then adds `after`
/// and the right-aligned `right`.
///
/// Each part is centred on the line using its ink bounds. Text spans from
/// the capitals to the baseline and from the first glyph's ink to the last.
/// This aligns the capitals, markers, and intervening marks and starts the
/// text at the words column.
fn work_line(
    marker: AnyElement,
    who: Option<AnyElement>,
    words: AnyElement,
    after: Vec<AnyElement>,
    right: Option<AnyElement>,
) -> Div {
    h_flex()
        .w_full()
        .min_w_0()
        .h_full()
        .gap(rems(GAP))
        .line_height(rems(LINE))
        .child(marker)
        .children(who)
        .child(cut(div().flex_initial().min_w_0()).child(words))
        .children(after.into_iter().map(|part| {
            div()
                .flex_none()
                .min_w_0()
                .ml(rems(AFTER - GAP))
                .child(part)
        }))
        .when_some(right, |this, right| {
            this.child(div().flex_1())
                .child(div().flex_none().child(right))
        })
}

/// `this`, cutting the text inside it to fit with an ellipsis. Text laid
/// out by its ink reaches past its box, so `this` keeps its overflow
/// visible rather than clip the glyphs.
fn cut(this: Div) -> Div {
    this.min_w_0().whitespace_nowrap().text_ellipsis()
}

/// `text` laid out by its ink, for a line of work.
fn trimmed(text: impl Into<SharedString>) -> StyledText {
    StyledText::new(text).text_box_trim()
}

/// Text with its leftmost ink at the start of its box. It aligns with work
/// lines positioned by ink while preserving the height and baseline of an
/// untrimmed line.
#[derive(IntoElement)]
struct InkStart(SharedString);

impl RenderOnce for InkStart {
    fn render(self, window: &mut Window, _: &mut App) -> impl IntoElement {
        let style = window.text_style();
        let size = style.font_size.to_pixels(window.rem_size());
        let first = self.0.chars().find(|ch| !ch.is_whitespace());
        let bearing = first
            .and_then(|first| {
                let first = first.to_string();
                let line = window.text_system().layout_line(
                    &first,
                    size,
                    &[style.to_run(first.len())],
                    None,
                );
                let run = line.runs.first()?;
                let glyph = run.glyphs.first()?;
                window
                    .glyph_ink_bounds(run.font_id, glyph.id, size, glyph.is_emoji)
                    .ok()
                    .flatten()
                    .map(|ink| ink.left() - glyph.position.x)
            })
            .unwrap_or_default();
        div()
            .min_w_0()
            .ml(-window.pixel_snap(bearing))
            .child(self.0)
    }
}

/// A marker that inherits the style and height of the first line of text
/// beside it. It centres on the capitals rather than the line box.
#[derive(IntoElement)]
struct OnCaps(AnyElement);

impl RenderOnce for OnCaps {
    fn render(self, window: &mut Window, _: &mut App) -> impl IntoElement {
        let style = window.text_style();
        let line = TextMetrics::of(&style, window);
        // The line's glyphs stand on a baseline at a whole device pixel, and
        // a capital's ink is read from the glyph as it's painted, hinting
        // included.
        let scale = window.scale_factor();
        let device = line.baseline().as_f32() * scale;
        let rounded = if (device - device.trunc()).abs() == 0.5 {
            device.trunc()
        } else {
            device.round()
        };
        let baseline = px(rounded / scale);
        let capital =
            window
                .text_system()
                .layout_line("H", line.font_size, &[style.to_run(1)], None);
        let ink = capital
            .runs
            .first()
            .and_then(|run| Some((run.font_id, run.glyphs.first()?)))
            .and_then(|(font, glyph)| {
                window
                    .glyph_ink_bounds(font, glyph.id, line.font_size, glyph.is_emoji)
                    .ok()
                    .flatten()
            });
        let caps = match ink {
            Some(ink) => baseline + (ink.top() + ink.bottom()) / 2.,
            None => line.baseline() - line.cap_height / 2.,
        };
        let down = window.pixel_snap(caps - line.line_height / 2.);
        div()
            .flex_none()
            .relative()
            .top(down)
            .h(line.line_height)
            .child(self.0)
    }
}

/// What an open line holds, under it on a rail that hangs from its
/// marker's centre, starting at the line's words.
fn on_rail(held: AnyElement, theme: &Theme) -> Div {
    div()
        .relative()
        .mt_1()
        .pl(rems(WORDS))
        .child(
            div()
                .absolute()
                .left(rems(RAIL_AT))
                .top_0()
                .bottom_0()
                .w(px(RAIL_WIDTH))
                .bg(theme.border),
        )
        .child(held)
}

/// Identifies the worker that made call `id`. The secondary fill extends
/// equally far past the ink of the worker ID on all sides.
fn who(id: u64, agent: &str, theme: &Theme) -> AnyElement {
    div()
        .id(("call-who", id))
        .test_support()
        .flex_none()
        .p_1()
        .rounded(theme.semantic_tokens().radius.sm)
        .bg(theme.secondary)
        .text_color(theme.secondary_foreground)
        .font_family(theme.font_family.clone())
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .whitespace_nowrap()
        .child(trimmed(agent.to_string()))
        .into_any_element()
}

/// The characters whose a call is takes on its line, as mono characters,
/// when the line `names` it.
fn who_chars(item: &Item, names: bool) -> usize {
    if names {
        item.agent.chars().count() + 2
    } else {
        0
    }
}

/// Returns the pixels available for words and trailing content in a list of
/// the given `width`. `inner` accounts for placement on a rail.
pub(super) fn room(width: f32, inner: bool, rem: f32) -> f32 {
    let column = width.min(COLUMN * rem) - 2. * rem;
    column - if inner { 2. * WORDS } else { WORDS } * rem
}

/// Returns the reading column width after subtracting side padding from the
/// available `width`. A row on a rail (`inner`) also leaves room for the
/// open row's marker.
pub(super) fn column_width(width: f32, inner: bool, rem: f32) -> f32 {
    width.min(COLUMN * rem) - 2. * rem - if inner { WORDS * rem } else { 0. }
}

/// The width of what a line of work holds open, from its words.
fn details_width(width: f32, inner: bool, rem: f32) -> f32 {
    column_width(width, inner, rem) - WORDS * rem
}

/// Returns the script width inside a details area of width `width` after
/// allowing for the card border, padding, and copy button.
fn code_width(width: f32, rem: f32) -> f32 {
    width - 2. - 1.5 * rem - 0.5 * rem - 1.25 * rem
}

/// Returns the width available for output or notes after subtracting the
/// card border and padding from `width`.
fn card_width(width: f32, rem: f32) -> f32 {
    width - 2. - 1.5 * rem
}

/// The width of an old session's parameters or result in details `width`
/// wide, in a block padded 0.5 rem each side.
fn block_width(width: f32, rem: f32) -> f32 {
    width - rem
}

/// The width of an output row's text in a `column`, inside its border and
/// left padding.
fn output_width(column: f32, rem: f32) -> f32 {
    column - 0.75 * rem - 2.
}

/// Returns the maximum width of trailing content in `room` pixels. The words
/// shrink first to about 8 characters.
pub(super) fn after_room(room: f32, m: &Metrics) -> f32 {
    (room - 8. * m.mono.advance() - 2. * GAP * m.rem).max(0.)
}

/// Returns the first nonblank line of a thought without Markdown bold
/// markers and whether more nonblank lines follow.
pub(super) fn first_line(text: &str) -> (String, bool) {
    let mut lines = text.lines().map(str::trim).filter(|line| !line.is_empty());
    let first = lines.next().unwrap_or_default().replace("**", "");
    (first, lines.next().is_some())
}

/// Returns the distances from the line top where the timeline stops above
/// `$` and resumes below it. `line` is the line height and `size` is the
/// font size.
pub(super) fn timeline_gaps(line: f32, size: f32) -> (f32, f32) {
    (
        (line / 2. - size * DOLLAR_ABOVE - TIMELINE_GAP).max(0.),
        line / 2. + size * DOLLAR_BELOW + TIMELINE_GAP,
    )
}

/// Returns the ranges of line numbers in `text`. Each gutter uses `numbers`
/// characters ("100  text", "-100  text"). Unnumbered lines such as a note
/// between diff sections have no range.
pub(super) fn numbered_gutters(text: &str, numbers: usize) -> Vec<std::ops::Range<usize>> {
    if numbers == 0 {
        return Vec::new();
    }
    let mut gutters = Vec::new();
    let mut at = 0;
    for line in text.split('\n') {
        let gutter = line.get(..numbers).filter(|gutter| {
            gutter
                .bytes()
                .all(|byte| byte.is_ascii_digit() || b" +-".contains(&byte))
                && gutter.bytes().any(|byte| byte.is_ascii_digit())
                && line[numbers..].starts_with("  ")
        });
        if gutter.is_some() {
            gutters.push(at..at + numbers);
        }
        at += line.len() + 1;
    }
    gutters
}

/// Builds a diff from the parameters of an edit or write. Numbering starts
/// at the line named in the edit result ("Edited a.rs at lines 40-42").
pub(crate) fn edit_diff(item: &Item) -> Option<Diff> {
    let tool = item.tool.as_deref()?;
    let parameters: serde_json::Value = serde_json::from_str(item.parameters.as_deref()?).ok()?;
    let text = |name: &str| parameters.get(name).and_then(|value| value.as_str());
    let path = text("path")?.to_string();
    match tool {
        "edit_file" => {
            let diff = Diff::between(path, text("old_string")?, text("new_string")?);
            let line = item
                .output
                .as_deref()
                .filter(|output| output.starts_with("Edited "))
                .and_then(|output| output.split_once(" at lines "))
                .and_then(|(_, lines)| {
                    lines
                        .split(|c: char| !c.is_ascii_digit())
                        .next()?
                        .parse::<usize>()
                        .ok()
                });
            Some(match line {
                Some(line) if line > 1 => from_line(diff, line - 1),
                _ => diff,
            })
        }
        "write_file" => Some(Diff::between(path, "", text("content")?)),
        _ => None,
    }
}

/// `diff` with its hunks moved `by` lines down the file.
fn from_line(diff: Diff, by: usize) -> Diff {
    let shift = |range: &str| {
        let (start, rest) = range.split_once(',').unwrap_or((range, ""));
        let start = start.parse::<usize>().map_or(0, |start| start + by);
        if rest.is_empty() {
            start.to_string()
        } else {
            format!("{start},{rest}")
        }
    };
    let mut unified = String::new();
    for line in diff.to_unified().lines() {
        match line
            .strip_prefix("@@ -")
            .and_then(|rest| rest.split_once(" @@"))
            .and_then(|(ranges, tail)| {
                let (old, new) = ranges.split_once(" +")?;
                Some(format!("@@ -{} +{} @@{tail}", shift(old), shift(new)))
            }) {
            Some(header) => unified.push_str(&header),
            None => unified.push_str(line),
        }
        unified.push('\n');
    }
    Diff::parse(&unified)
}

/// Returns the first line of a call description without repeating the
/// content. A message names the recipient and an MCP call names the tool.
/// Expanding them reveals the message or arguments.
pub(super) fn call_line(item: &Item) -> String {
    let line = item.text.lines().next().unwrap_or_default();
    let tool = item.tool.as_deref().unwrap_or_default();
    let cut = if tool == "message_agent" {
        line.split_once(" “").map(|(to, _)| to)
    } else if tool.starts_with("mcp__") {
        line.split_once(" {").map(|(name, _)| name)
    } else {
        None
    };
    cut.unwrap_or(line).to_string()
}

/// Splits `command` into trimmed ranges at `&&`, `||`, `;`, and newlines. A
/// pipeline remains one command. Quoted text, `$( )`, lines ending in `\`,
/// and heredoc bodies stay within their commands.
pub(super) fn chain(command: &str) -> Vec<std::ops::Range<usize>> {
    let bytes = command.as_bytes();
    let mut parts = Vec::new();
    let mut start = 0;
    let (mut single, mut double, mut depth) = (false, false, 0i32);
    let mut heredocs: Vec<String> = Vec::new();
    let mut at = 0;
    let mut push = |from: usize, to: usize| {
        let part = &command[from..to];
        let trimmed = part.trim();
        if !trimmed.is_empty() {
            let lead = part.len() - part.trim_start().len();
            parts.push(from + lead..from + lead + trimmed.len());
        }
    };
    while at < bytes.len() {
        let c = bytes[at];
        let next = bytes.get(at + 1).copied();
        if single {
            single = c != b'\'';
            at += 1;
            continue;
        }
        if double {
            match c {
                b'\\' => at += 2,
                b'"' => {
                    double = false;
                    at += 1;
                }
                _ => at += 1,
            }
            continue;
        }
        match c {
            b'\\' => {
                at += 2;
                continue;
            }
            b'\'' => single = true,
            b'"' => double = true,
            b'(' => depth += 1,
            b')' => depth -= 1,
            b'<' if next == Some(b'<') && bytes.get(at + 2) != Some(&b'<') => {
                // Read the delimiter after `<<` or `<<-` and strip its
                // quotes.
                let mut end = at + 2;
                if bytes.get(end) == Some(&b'-') {
                    end += 1;
                }
                while bytes.get(end) == Some(&b' ') {
                    end += 1;
                }
                let word_start = end;
                while end < bytes.len()
                    && !bytes[end].is_ascii_whitespace()
                    && !b";&|<>()".contains(&bytes[end])
                {
                    end += 1;
                }
                let word: String = command[word_start..end]
                    .chars()
                    .filter(|c| !matches!(c, '\'' | '"'))
                    .collect();
                if !word.is_empty() {
                    heredocs.push(word);
                }
                at = end;
                continue;
            }
            b'\n' if depth <= 0 && !heredocs.is_empty() => {
                // The body, up to each word's own line, is the command's.
                at += 1;
                for word in std::mem::take(&mut heredocs) {
                    while at < bytes.len() {
                        let end = command[at..].find('\n').map_or(bytes.len(), |n| at + n);
                        let done = command[at..end].trim() == word;
                        at = end;
                        if done {
                            break;
                        }
                        at += 1;
                    }
                }
                continue;
            }
            b'\n' | b';' if depth <= 0 => {
                push(start, at);
                start = at + 1;
            }
            b'&' | b'|' if depth <= 0 && next == Some(c) => {
                push(start, at);
                at += 2;
                start = at;
                continue;
            }
            _ => {}
        }
        at += 1;
    }
    push(start, bytes.len());
    parts
}

/// The input shown in a call's details.
pub(super) enum Given {
    /// The text omitted from the Full line, such as a complete command or a
    /// long query. Details show it in muted text.
    Detail(Arc<str>),
    /// Parameters under a caption or an old edit's patch for sessions saved
    /// before calls recorded what the line omitted.
    Parameters(Arc<str>),
}

impl Given {
    pub(super) fn text(&self) -> &Arc<str> {
        match self {
            Given::Detail(text) | Given::Parameters(text) => text,
        }
    }
}

/// Returns the input to show in the details or `None` if the call line or
/// diff already covers it.
pub(super) fn shown_given(item: &Item) -> Option<Given> {
    if let Some(patch) = apply_diff_patch(item) {
        // Sessions saved before `edit_file` used patches for edits.
        return Some(Given::Parameters(patch.into()));
    }
    if item.act.is_some() {
        // (The line is Full's, so what it cut is Full's detail.)
        return item
            .detail
            .as_deref()
            .map(str::trim)
            .filter(|detail| !detail.is_empty())
            .map(|detail| Given::Detail(detail.into()));
    }
    shown_parameters(item).map(Given::Parameters)
}

/// Returns an older call's parameters unless the line or diff already shows
/// them. For sessions saved before the feed kept parameters, uses the long
/// part of the line instead (a multiline command or worker task).
fn shown_parameters(item: &Item) -> Option<Arc<str>> {
    let line = item.text.trim();
    if parameters_shown_by_line(item) {
        None
    } else if let Some(parameters) = item.parameters.clone() {
        Some(parameters)
    } else if line.contains('\n') || item.detail.is_some() {
        Some(item.detail.clone().unwrap_or(line.to_string()).into())
    } else {
        None
    }
}

/// Returns the content for a call's details. This can be lines read or
/// written, command output, a message, or a result. Older sessions without
/// content use the tool result. A successful edit shows its diff instead.
///
/// A Full line with room for the complete error (`says_outcome`) doesn't
/// repeat it in the details. A Quiet row indicates only that the call
/// failed, so the details include the reason.
pub(super) fn shown_output(entry: &super::model::Entry, says_outcome: bool) -> Option<Arc<str>> {
    let item = &entry.item;
    if shows_diff(entry) && item.status == Some(CallStatus::Ok) {
        return None;
    }
    match (&entry.result, item.output.clone()) {
        (Some(result), _) => {
            let text = content_text(result);
            let said = item.outcome.as_deref().unwrap_or_default().trim();
            let failed = item.status == Some(CallStatus::Failed);
            (!(says_outcome && failed && text.trim() == said)).then_some(text)
        }
        // (From a session saved before contents. A call with a content and
        // none to show, such as a monitor's, shows its detail alone.)
        (None, Some(output)) if item.act.is_none() && !output.trim().is_empty() => Some(output),
        _ => None,
    }
}

/// Returns the width in characters of the line number gutter (zero for other
/// text) and whether to mute the content, as for a tool result or failure.
pub(super) fn output_look(entry: &super::model::Entry) -> (usize, bool) {
    use arko::remote::content;
    let Some(result) = &entry.result else {
        return (0, false);
    };
    let kind = result.content.unwrap_or(ContentKind::Muted);
    let numbers = match kind {
        ContentKind::Lines | ContentKind::Diff => {
            let text = result.whole.as_deref().unwrap_or(&result.text);
            match (kind, content::number_width(kind, text)) {
                (_, 0) => 0,
                (ContentKind::Diff, width) => width + 1,
                (_, width) => width,
            }
        }
        _ => 0,
    };
    (numbers, kind == ContentKind::Muted)
}

/// Returns the full content of `result`. File lines and diffs have a line
/// number gutter ("100  text" or "-100  text").
fn content_text(result: &Item) -> Arc<str> {
    use arko::remote::content::{self, Line, Mark};
    let Some(kind) = result
        .content
        .filter(|kind| matches!(kind, ContentKind::Lines | ContentKind::Diff))
    else {
        return result
            .whole
            .clone()
            .unwrap_or_else(|| result.text.as_str().into());
    };
    let text = result.whole.as_deref().unwrap_or(&result.text);
    let width = content::number_width(kind, text);
    let lines: Vec<String> = text
        .lines()
        .map(|line| match content::line(kind, line) {
            Line::Numbered {
                number,
                mark: Mark::None,
                text,
            } => format!("{number:>width$}  {text}"),
            Line::Numbered { number, mark, text } => {
                format!("{}{number:>width$}  {text}", mark.symbol())
            }
            Line::Plain(line) => line.to_string(),
        })
        .collect();
    lines.join("\n").into()
}

/// Returns whether to show a diff for an edit or write. Edits show a diff.
/// Writes show one only for sessions without saved content. Otherwise the
/// details show the lines written.
pub(super) fn shows_diff(entry: &super::model::Entry) -> bool {
    let item = &entry.item;
    item.parameters.is_some()
        && match item.tool.as_deref() {
            Some("edit_file") => true,
            Some("write_file") => entry.result.is_none(),
            _ => false,
        }
}

/// The diff a call's details show ([`shows_diff`]).
pub(super) fn shown_diff(entry: &super::model::Entry) -> Option<Diff> {
    shows_diff(entry).then(|| edit_diff(&entry.item)).flatten()
}

/// Returns whether the command strip shows the full command. If so, the
/// details don't need to repeat words cut from the line.
pub(super) fn strip_says_it(item: &Item) -> bool {
    item.tool.as_deref() == Some("shell") && matches!(shown_given(item), Some(Given::Detail(_)))
}

/// Returns whether a call has details to open. These can include text
/// omitted from the line, the call's content, or a diff. A failure also opens
/// to its error if the line didn't show the full outcome (`says_outcome`).
pub(super) fn opens(entry: &super::model::Entry, says_outcome: bool) -> bool {
    shown_given(&entry.item).is_some()
        || shown_output(entry, says_outcome).is_some()
        || shows_diff(entry)
        || code_run::code(entry).is_some()
}

/// The patch an `apply_diff` call applied (sessions saved before
/// `edit_file` edit with it), from its parameters.
fn apply_diff_patch(item: &Item) -> Option<String> {
    if item.tool.as_deref() != Some("apply_diff") {
        return None;
    }
    let parameters: serde_json::Value = serde_json::from_str(item.parameters.as_deref()?).ok()?;
    Some(parameters.get("diff")?.as_str()?.to_string())
}

/// The character limit for a preview line. Only the start of a minified file
/// or single-line JSON appears.
pub(super) const PREVIEW_LINE_CHARS: usize = 500;

/// Returns the first [`OUTPUT_LINES`] lines of `text` and whether any text
/// was omitted. If only one more line remains, the preview includes it
/// instead of adding an expand button. A line longer than
/// [`PREVIEW_LINE_CHARS`] ends the preview at the cut with "…". All omitted
/// text follows the visible prefix.
pub(super) fn preview(text: &str) -> (String, bool) {
    let (shown, whole) = previewed(text);
    (shown, whole.is_some())
}

/// Returns the [`preview`] and the number of complete lines shown if any
/// text was omitted.
fn previewed(text: &str) -> (String, Option<usize>) {
    let mut shown = String::new();
    let mut lines = text.lines().enumerate().peekable();
    while let Some((index, line)) = lines.next() {
        if index == OUTPUT_LINES && lines.peek().is_some() {
            return (shown, Some(index));
        }
        if index > 0 {
            shown.push('\n');
        }
        if let Some((end, _)) = line.char_indices().nth(PREVIEW_LINE_CHARS) {
            shown.push_str(&line[..end]);
            shown.push('…');
            return (shown, Some(index));
        }
        shown.push_str(line);
    }
    (shown, None)
}

/// Returns Arko's label for expanding the preview of `text` ("… 12 more
/// lines"). The count includes any partly visible line.
fn more_lines(text: &str) -> Option<String> {
    let whole = previewed(text).1?;
    let total = text.lines().count();
    Some(arko::remote::content::more_lines(Some(total - whole)))
}

/// Returns whether `text` has at most [`UNFOLD_LINES`] lines and can expand
/// in place.
pub(super) fn unfolds(text: &str) -> bool {
    text.lines().nth(UNFOLD_LINES).is_none()
}

/// Returns whether the call line already covers the parameters. Examples
/// include a one-line command, a file read or listing, and an edit
/// represented by its diff.
fn parameters_shown_by_line(item: &Item) -> bool {
    match item.tool.as_deref() {
        Some("shell") => item.detail.is_none(),
        Some("read_file" | "list_files" | "edit_file" | "write_file") => true,
        _ => false,
    }
}

/// Draws the row at `ix` of `view`'s list.
pub(super) fn render(
    view: &WeakEntity<TranscriptView>,
    ix: usize,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let Some(view) = view.upgrade() else {
        return div().into_any_element();
    };
    // A block's row gets its view the first time it is drawn, and a row of
    // plain text the handles that keep it in a selection.
    match view.read(cx).rows.get(ix).copied() {
        Some(
            row @ Row {
                key: RowKey::Block { id, block, .. },
                ..
            },
        ) => view.update(cx, |this, cx| {
            this.block_view(id, block, cx);
            this.run_handles(row, cx);
        }),
        Some(row) => view.update(cx, |this, cx| this.run_handles(row, cx)),
        None => {}
    }
    let this = view.read(cx);
    let Some(row) = this.rows.get(ix).copied() else {
        return div().into_any_element();
    };
    if let RowKey::Thinking(id) = row.key {
        this.measure_thought(id, window, cx);
    }
    this.drawing_row.set(ix);
    let content = this.row(row, &view, cx);
    let run_texts = this.drawn_runs.take();
    // Hovering over any row of an entry or the gap above it reveals the
    // actions. This keeps them visible as the pointer crosses rows or moves
    // onto the actions.
    let hover = match row.key {
        RowKey::User(_) | RowKey::Actions(_) => true,
        RowKey::Block { id, .. } => this
            .model
            .entry(id)
            .is_some_and(|entry| entry.item.kind == Kind::Reply),
        RowKey::Turn(_) | RowKey::Notice(_) => this.offers_regenerate(row.key),
        _ => false,
    };
    let hover_view = view.downgrade();
    let key = row.key;
    let gap = gap_rems(row.gap);
    let rail = row.rail;
    // The row the keyboard is on shows a ring, laid over it so nothing
    // moves, while the keyboard is in use.
    let cursor = this.is_cursor(row.key, window, cx);
    let ring = (cursor && window.last_input_was_keyboard()).then(|| {
        let theme = cx.theme();
        div()
            .absolute()
            .top_neg_0p5()
            .bottom_neg_0p5()
            .left(rems(-0.5))
            .right(rems(-0.5))
            .border_2()
            .border_color(theme.ring)
            .rounded(theme.radius)
    });
    // Assistive technology can navigate the rows as list items. The keyboard
    // cursor identifies the focused item.
    let announced = this.row_announced(row.key);
    let label = this.row_label(row.key);
    let expanded = this.row_expanded(row);
    // The centred reading column is at most about 46 rem wide including side
    // padding. In narrow windows it spans the full width.
    let element = div()
        .id(element_id(row.key))
        .test_support()
        // (A row with no role is left out of what assistive technology sees.)
        .when(announced, |this| {
            this.role(Role::ListItem)
                .aria_label(label)
                .when_some(expanded, |this, expanded| this.aria_expanded(expanded))
                .when(cursor, |this| this.aria_active_descendant())
        })
        .w_full()
        .when(rail == Rail::No, |this| this.pt(rems(gap)))
        .flex()
        .justify_center()
        .when(hover, |this| {
            this.on_hover(move |hovered, _, cx| {
                hover_view
                    .update(cx, |this, cx| this.row_hovered(key, *hovered, cx))
                    .ok();
            })
        })
        .child(
            div()
                .relative()
                .w_full()
                .max_w(rems(COLUMN))
                .px_4()
                // On an open row's rail, the rail hangs from the row's
                // marker, through the gap above unless it starts here, and
                // the row stands at the row's words.
                .when(rail != Rail::No, |this| {
                    let line = cx.theme().border;
                    this.pt(rems(gap)).pl(rems(1. + WORDS)).child(
                        div()
                            .absolute()
                            .left(rems(1. + RAIL_AT))
                            .top(rems(if rail == Rail::First { gap } else { 0. }))
                            .bottom_0()
                            .w(px(RAIL_WIDTH))
                            .bg(line),
                    )
                })
                .child(div().relative().w_full().child(content).children(ring)),
        )
        .into_any_element();
    if !run_texts.is_empty() {
        view.update(cx, |this, cx| this.keep_run_texts(run_texts, cx));
    }
    element
}

/// The space above a row, in rem.
pub(super) fn gap_rems(gap: Gap) -> f32 {
    match gap {
        Gap::None => 0.,
        Gap::Stack => 0.25,
        Gap::Small => 0.5,
        Gap::Apart => 0.75,
        Gap::Section => 1.,
        Gap::Turn => 1.5,
    }
}

/// Estimates the height of row `ix` in `view` before drawing, including the
/// space above it ([`super::height`]). The estimate depends only on the row
/// and `width`, so the list can use it to scale a measurement from a
/// different width.
pub(super) fn estimate(
    view: &Entity<TranscriptView>,
    ix: usize,
    width: Pixels,
    window: &mut Window,
    cx: &mut App,
) -> Pixels {
    let this = view.read(cx);
    let Some(row) = this.rows.get(ix).copied() else {
        return px(0.);
    };
    let Some(metrics) = &this.metrics else {
        return window.rem_size() * 2.;
    };
    px(this.row_height(row, f32::from(width), metrics, cx))
}

/// The height of `count` thumbnails wrapped in `width`, in pixels.
fn thumbnails_height(count: usize, width: f32, rem: f32) -> f32 {
    let (tile, height, gap) = (THUMBNAIL.0 * rem, THUMBNAIL.1 * rem, 0.5 * rem);
    let per_row = (((width + gap) / (tile + gap)).floor() as usize).max(1);
    let rows = count.div_ceil(per_row).max(1);
    rows as f32 * height + (rows - 1) as f32 * gap
}

impl TranscriptView {
    /// Estimates the height in pixels of `row` at the list's `width` using
    /// the layout below.
    pub(super) fn row_height(
        &self,
        row: super::model::Row,
        width: f32,
        m: &Metrics,
        cx: &App,
    ) -> f32 {
        let rem = m.rem;
        let inner = row.rail != Rail::No;
        let column = column_width(width, inner, rem);
        let body = match row.key {
            RowKey::Separator(_) | RowKey::Turn(_) => m.line_xs,
            // Lines of work, and extra-small buttons.
            RowKey::Working(_)
            | RowKey::Refresh(_)
            | RowKey::Actions(_)
            | RowKey::Thinking(_)
            | RowKey::Count(_) => LINE * rem,
            // A small button.
            RowKey::Worker(_) => 1.5 * rem,
            RowKey::User(id) => self.user_height(id, column, m),
            RowKey::Group(first) => self.group_height(first, width, column, m, cx),
            RowKey::Call(id) => self.call_height(id, width, inner, m, cx),
            RowKey::Notice(id) => self.notice_height(id, column, m),
            RowKey::Question(id) => self.question_height(id, column, m),
            RowKey::Output(id) => {
                let text = self.item(id).map_or("", |item| item.text.as_str());
                let width = output_width(column, rem);
                self.soft_rows(id, Place::Text, text, width, 0, cx) as f32 * m.line_mono
            }
            RowKey::Block {
                id, block, source, ..
            } => self.block_height(id, block, source, column, m),
        };
        gap_rems(row.gap) * rem + body
    }

    fn user_height(&self, id: u64, column: f32, m: &Metrics) -> f32 {
        let rem = m.rem;
        let Some(item) = self.item(id) else {
            return 0.;
        };
        let bubble = bubble_width(column, rem);
        let border = if item.pending { 2. } else { 0. };
        let inside = bubble - 1.5 * rem - border;
        let lines = self.ui.get(&id).map_or(&[][..], |ui| &ui.lines);
        let mut content = m.body.text_lines(lines, inside) * m.line;
        if !user_tags(item).is_empty() {
            content += m.line_xs + 0.25 * rem;
        }
        if !item.images.is_empty() {
            content += thumbnails_height(item.images.len(), inside, rem) + 0.25 * rem;
        }
        // The bubble's padding, then the actions under it.
        content + rem + border + 0.25 * rem + 1.25 * rem
    }

    /// Estimates the height of a call line and the content below it at the
    /// list's `width`. `inner` indicates a row on a rail.
    fn call_height(&self, id: u64, width: f32, inner: bool, m: &Metrics, cx: &App) -> f32 {
        let rem = m.rem;
        let Some(ui) = self.ui.get(&id) else {
            return 0.;
        };
        let mut height = LINE * rem;
        // The thumbnails and what it holds start at its words.
        let inside = details_width(width, inner, rem);
        if ui.images > 0 {
            height += 0.25 * rem + thumbnails_height(ui.images, inside, rem);
        }
        if let Some(entry) = self.model.entry(id)
            && ui.expanded == Some(true)
        {
            let room = room(width, inner, rem);
            let cut = self.call_cut(&entry.item, room, m);
            let says = !self.outcome_cut(&entry.item, room, m);
            if opens(entry, says) || cut {
                let whole = cut && !strip_says_it(&entry.item);
                let whole = whole.then(|| entry.item.text.trim());
                height += self.details_height(entry, says, whole, !inner, inside, m, cx);
            }
        }
        height
    }

    /// Estimates the height of a Quiet line and the content below it in
    /// `column` at the list's `width`.
    fn group_height(&self, first: u64, width: f32, column: f32, m: &Metrics, cx: &App) -> f32 {
        let rem = m.rem;
        let mut height = LINE * rem;
        let Some(row) = self.quiet.get(&first) else {
            return height;
        };
        let cut = self.row_cut(row, room(width, false, rem), m);
        let open = (row.opens || cut) && self.group_open(first);
        let inside = column - WORDS * rem;
        if !(open && row.merged) {
            let tiles: Vec<f32> = row
                .members
                .iter()
                .filter_map(|id| self.ui.get(id))
                .filter(|ui| ui.images > 0)
                .map(|ui| thumbnails_height(ui.images, inside, rem))
                .collect();
            if !tiles.is_empty() {
                height +=
                    0.25 * rem + tiles.iter().sum::<f32>() + 0.5 * rem * (tiles.len() - 1) as f32;
            }
        }
        if open
            && !row.merged
            && let Some(entry) = self.model.entry(first)
        {
            let whole = cut && !strip_says_it(&entry.item);
            let whole = whole.then(|| entry.item.text.trim());
            height += self.details_height(entry, false, whole, false, inside, m, cx);
        }
        height
    }

    /// The height of a call's details, as [`Self::call_details`] lays them
    /// out in `width`.
    #[allow(clippy::too_many_arguments)]
    fn details_height(
        &self,
        entry: &super::model::Entry,
        says_outcome: bool,
        whole: Option<&str>,
        full: bool,
        width: f32,
        m: &Metrics,
        cx: &App,
    ) -> f32 {
        if !opens(entry, says_outcome) && whole.is_none() {
            return 0.;
        }
        let rem = m.rem;
        let item = &entry.item;
        let id = item.id;
        // As GPUI wraps the monospaced lines, so the rows come out the same.
        let mono = |text: &str, width: f32| self.mono_rows(text, width, cx) as f32 * m.line_mono;
        // As the plans break them ([`super::wrap`]).
        let soft = |place: Place, text: &str, width: f32, numbers: usize| {
            self.soft_rows(id, place, text, width, numbers, cx) as f32 * m.line_mono
        };
        let door = |text: &str| preview(text).1.then_some(1.25 * rem);
        let given = shown_given(item);
        let output = shown_output(entry, says_outcome);
        let numbers = output_look(entry).0;
        let mut parts = Vec::new();
        parts.extend(whole.map(|whole| mono(whole, width)));
        if let Some(Given::Parameters(parameters)) = &given {
            // Captions over blocks padded 0.5 rem each side.
            let block = |place: Place, text: &Arc<str>| {
                let shown = self.shown_part(id, place, text);
                0.75 * rem + soft(place, &shown, block_width(width, rem), 0)
            };
            parts.push(m.line_xs);
            parts.push(block(Place::Parameters, parameters));
            parts.extend(door(parameters));
            if let Some(output) = &output {
                parts.push(m.line_xs);
                parts.push(block(Place::Output, output));
                parts.extend(door(output));
            }
        } else {
            if let Some(code) = code_run::code(entry) {
                let shown = self.shown_part(id, Place::Code, &code);
                let more = preview(&code).1;
                let rows = soft(Place::Code, &shown, code_width(width, rem), 0);
                parts.push(2. + 0.75 * rem + rows.max(1.25 * rem));
                if more {
                    parts.push(1.25 * rem);
                }
                if let Some(calls) =
                    code_run::calls(item).filter(|calls| code_run::calls_show(calls, full))
                {
                    parts.push(self.run_calls_height(item.id, calls, full, width, m, cx));
                }
            }
            if let Some(diff) = self.ui.get(&item.id).and_then(|ui| ui.diff.clone()) {
                let rows = diff.read(cx).row_count().clamp(1, DIFF_ROWS);
                parts.push(f32::from(DiffView::row_height(cx)) * rows as f32 + 2.);
            }
            let detail = match &given {
                Some(Given::Detail(detail)) => Some(detail.clone()),
                _ => None,
            };
            let (strip, noted) = match detail {
                Some(detail) if item.tool.as_deref() == Some("shell") => (Some(detail), None),
                detail => (None, detail),
            };
            // Inside the card's border and its sides' padding.
            let inside = width - 2. - 1.5 * rem;
            let body = (noted.is_some() || output.is_some()).then(|| {
                let mut lines = Vec::new();
                let inside = card_width(width, rem);
                if let Some(noted) = &noted {
                    lines.push(soft(Place::Parameters, noted, inside, 0));
                }
                if let Some(output) = &output {
                    let shown = self.shown_part(id, Place::Output, output);
                    lines.push(soft(Place::Output, &shown, inside, numbers));
                }
                0.75 * rem + lines.iter().sum::<f32>() + 0.25 * rem * (lines.len() - 1) as f32
            });
            let strip = strip.map(|command| {
                // Beside the copy button, after each command's `$`.
                let advance = m.mono.advance();
                let text = inside - 0.5 * rem - 1.25 * rem - 2. * advance;
                let parts = chain(&command);
                let rows: f32 = parts
                    .iter()
                    .map(|part| mono(&command[part.clone()], text))
                    .sum::<f32>()
                    + CHAIN_GAP * parts.len().saturating_sub(1) as f32;
                0.75 * rem + rows.max(1.25 * rem) + if body.is_some() { 1. } else { 0. }
            });
            if strip.is_some() || body.is_some() {
                parts.push(2. + strip.unwrap_or(0.) + body.unwrap_or(0.));
            }
            parts.extend(output.as_deref().and_then(door));
        }
        // The space above them, and the gaps between them.
        0.25 * rem + parts.iter().sum::<f32>() + 0.25 * rem * parts.len().saturating_sub(1) as f32
    }

    /// Estimates the height of code run results at `width`
    /// ([`Self::run_calls`]). Each call takes one line unless it needs
    /// wrapping. Failed calls always show in full.
    fn run_calls_height(
        &self,
        id: u64,
        calls: &arko::remote::Calls,
        full: bool,
        width: f32,
        m: &Metrics,
        cx: &App,
    ) -> f32 {
        let advance = m.mono.advance();
        let gap = AFTER * m.rem;
        let wrapped = |text: &str, width: f32| self.mono_rows(text, width, cx) as f32 * m.line_mono;
        if full {
            // As [`Self::run_calls`] fits them, a line Find landed in whole
            // where its fit leaves the match out.
            let (text, ranges) = code_run::calls_text(calls, full);
            let current = self.current_in(id, Place::Calls);
            let room = self.calls_room(m);
            calls
                .lines
                .iter()
                .enumerate()
                .map(|(n, line)| {
                    let range = &ranges[n];
                    let landed = current.as_ref().and_then(|current| {
                        (range.start <= current.start && current.end <= range.end)
                            .then(|| current.start - range.start..current.end - range.start)
                    });
                    match code_run::shown_line(line, room, landed) {
                        // After the dot's column.
                        (_, true) => wrapped(&text[range.clone()], width - 2. * advance),
                        _ => m.line_mono,
                    }
                })
                .sum()
        } else {
            code_run::quiet_lines(calls)
                .into_iter()
                .map(|line| match line {
                    code_run::QuietLine::Summary(_) => m.line_mono,
                    code_run::QuietLine::Failed(failed) => wrapped(failed, width - advance - gap),
                })
                .sum()
        }
    }

    /// The characters a call's line under a code run's code has, after its
    /// dot.
    fn calls_room(&self, m: &Metrics) -> usize {
        let advance = m.mono.advance();
        self.line_room(true).map_or(usize::MAX, |(room, _)| {
            ((room - 2. * advance) / advance).floor().max(1.) as usize
        })
    }

    fn notice_height(&self, id: u64, column: f32, m: &Metrics) -> f32 {
        let rem = m.rem;
        let Some(item) = self.item(id) else {
            return 0.;
        };
        // Past its icon, in the words' column.
        let mut width = column - WORDS * rem;
        if !item.is_main() {
            let agent = self.agent_label(item).chars().count() as f32;
            width -= agent * m.mono.advance_at(0.75 * rem) + GAP * rem;
        }
        if self.offers_regenerate(RowKey::Notice(id)) {
            width -= REGENERATE_ROOM * rem;
        }
        let lines = self.ui.get(&id).map_or(&[][..], |ui| &ui.lines);
        m.body_at(0.875).text_lines(lines, width) * m.line_sm
    }

    /// Estimates the question card height for [`Self::questions`]. The
    /// heading comes first. Once a question settles, a box shows each
    /// settled question and its outcome. A bubble below the box contains
    /// answers from the answer panel.
    fn question_height(&self, id: u64, column: f32, m: &Metrics) -> f32 {
        let rem = m.rem;
        let Some(questions) = self.item(id).and_then(|item| item.questions.as_ref()) else {
            return 0.;
        };
        // The room a question's number takes before its text, past the gap.
        let number_room = |number: Option<u32>| {
            number.map_or(0., |number| {
                let chars = number.to_string().len() as f32 + 1.;
                (chars * m.body.advance_at(rem)).max(rem) + 0.375 * rem
            })
        };
        let mut height = m.line_sm;
        let mut inside = column;
        if questions.iter().any(|question| !question.state.is_open()) {
            // The box's padding (0.75 rem) and border (1 px) on each side.
            let inset = 2. * (0.75 * rem + 1.);
            height += inset;
            inside -= inset;
        }
        let mut answers = Vec::new();
        for question in questions {
            if question.state.is_open() {
                continue;
            }
            // The text and the outcome, past its number.
            let width = inside - number_room(question.number);
            let lines = super::height::hard_lines(&crate::questions::text(question));
            height += 0.5 * rem + m.body.text_lines(&lines, width) * m.line;
            match crate::questions::answer(&question.state) {
                Some(answer) => answers.push((question.number, answer)),
                None => {
                    let outcome = crate::questions::outcome(&question.state).unwrap_or_default();
                    let lines = super::height::hard_lines(&outcome);
                    height += m.body_at(0.875).text_lines(&lines, width) * m.line_sm;
                }
            }
        }
        if !answers.is_empty() {
            // Include the gap above the bubble, padding, and tag.
            let inside = bubble_width(column, rem) - 1.5 * rem;
            height += ANSWERS_GAP * rem + rem + m.line_xs;
            for (number, answer) in answers {
                let lines = super::height::hard_lines(answer);
                height +=
                    0.25 * rem + m.body.text_lines(&lines, inside - number_room(number)) * m.line;
            }
        }
        height
    }

    fn block_height(&self, id: u64, block: usize, source: bool, column: f32, m: &Metrics) -> f32 {
        use super::height::BlockFacts;
        let rem = m.rem;
        let Some(ui) = self.ui.get(&id) else {
            return 0.;
        };
        let Some(row) = ui.doc.as_ref().and_then(|doc| doc.blocks.get(block)) else {
            return 0.;
        };
        // A thought's text is small, on lines of work's height, in the
        // words' column.
        let (body, line, column) = if ui.small {
            (m.body_at(THOUGHT_SIZE), LINE * rem, column - WORDS * rem)
        } else {
            (m.body, m.line, column)
        };
        // "Question" or "From …" over the first block.
        let label = if block == 0 && ui.labeled {
            m.line_xs + 0.25 * rem
        } else {
            0.
        };
        let text = if source {
            if self.shows_source(id) {
                m.mono.text_lines(&row.lines, column) * m.line_mono
            } else {
                body.text_lines(&row.lines, column) * line
            }
        } else {
            match &row.facts {
                BlockFacts::Prose(chars) => body.lines(*chars, column) * line,
                BlockFacts::Quote(chars) => body.lines(*chars, column - 2. * rem - 3.) * line,
                BlockFacts::Heading { level, chars } => {
                    let (font, line) = m.headings[(*level).clamp(1, 6) as usize - 1];
                    font.lines(*chars, column) * line + 0.3 * rem
                }
                BlockFacts::List(items) => items
                    .iter()
                    .map(|(depth, chars)| {
                        let indent = rem * (1. + *depth as f32);
                        body.lines(*chars, column - indent) * line
                    })
                    .sum(),
                BlockFacts::Code(lines) => {
                    let shown = if ui.uncapped.contains(&block) {
                        lines.len()
                    } else {
                        lines.len().min(CODE_LINES)
                    };
                    // Inside its padding and the hairline around it, long lines wrapped.
                    let chrome = 1.5 * rem + 2.;
                    chrome + m.mono.text_lines(&lines[..shown], column - chrome) * m.line_mono
                }
                // Each block has its own text view, so its table has no trailing gap.
                BlockFacts::Table(rows) => *rows as f32 * (line + 0.5 * rem + 1.) + 1.,
                BlockFacts::Rule => 2.,
                BlockFacts::Other => line,
            }
        };
        // "Show all N lines" under code over the cap.
        let toggle = if !source && row.code_lines > CODE_LINES {
            0.25 * rem + 1.25 * rem
        } else {
            0.
        };
        label + text + toggle
    }
}

/// Combines a block row's entry, document generation, index, and source view
/// flag into one number.
fn block_number(id: u64, generation: u32, block: usize, source: bool) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    (id, generation, block, source).hash(&mut hasher);
    hasher.finish()
}

/// Returns a stable element ID for each row key. Numeric IDs avoid
/// formatting on every frame.
pub(super) fn element_id(key: RowKey) -> ElementId {
    let (name, id): (&'static str, u64) = match key {
        RowKey::Separator(id) => ("separator", id),
        RowKey::User(id) => ("user", id),
        RowKey::Refresh(id) => ("refresh", id),
        RowKey::Block {
            id,
            generation,
            block,
            source,
        } => ("block", block_number(id, generation, block, source)),
        RowKey::Actions(id) => ("actions", id),
        RowKey::Thinking(id) => ("thinking", id),
        RowKey::Call(id) => ("call", id),
        RowKey::Group(id) => ("group", id),
        RowKey::Count(id) => ("count", id),
        RowKey::Notice(id) => ("notice", id),
        RowKey::Output(id) => ("output", id),
        RowKey::Turn(id) => ("turn", id),
        RowKey::Worker(id) => ("worker", id),
        RowKey::Question(id) => ("questions", id),
        RowKey::Working(id) => ("working", id),
    };
    (name, id).into()
}

/// Builds GPUI Kit's running indicator. The spinner turns evenly on every
/// displayed frame unless the system requests reduced motion. Rotation
/// happens during paint so even many spinners don't force the transcript to
/// redraw on each step.
fn spinner(id: impl Into<ElementId>, cx: &App) -> AnyElement {
    if cx.reduce_motion() {
        return Icon::new(IconName::Loader).xsmall().into_any_element();
    }
    div()
        .id(id)
        .test_support()
        .child(crate::spinner::spinner().xsmall())
        .into_any_element()
}

/// "12 s", "1 m 5 s", "2 h 3 m".
pub(crate) fn duration(ms: i64) -> String {
    let seconds = (ms.max(0) + 500) / 1000;
    match seconds {
        0..60 => format!("{seconds} s"),
        60..3600 => format!("{} m {} s", seconds / 60, seconds % 60),
        _ => format!("{} h {} m", seconds / 3600, seconds % 3600 / 60),
    }
}

/// Formats elapsed time for a background job as Arko does (`40 s`, `4 min`,
/// `2 h 5 min`).
pub(super) fn job_time(ms: i64) -> String {
    let seconds = ms.max(0) / 1000;
    match seconds {
        0..60 => format!("{seconds} s"),
        60..3600 => format!("{} min", seconds / 60),
        _ if seconds % 3600 < 60 => format!("{} h", seconds / 3600),
        _ => format!("{} h {} min", seconds / 3600, seconds % 3600 / 60),
    }
}

/// The status shown for a call's background job. A call can move to the
/// background, start a command there (`terminal_start`), or start a monitor
/// (`monitor_start`).
#[derive(Debug, Clone, PartialEq)]
pub(super) enum JobLine {
    /// The job runs, since `since` (Unix milliseconds). The row offers to
    /// stop it.
    Running { job: SharedString, since: i64 },
    /// The monitor `job` runs, has alerted `alerts` times so far, and ends
    /// at `ends_at` (Unix milliseconds). The row offers to stop it.
    Monitoring {
        job: SharedString,
        alerts: u32,
        ends_at: Option<i64>,
    },
    /// The call moved to the background, and how its job does isn't known.
    Moved,
    /// Arko's description of the outcome ("Finished in the background · 4
    /// min", "Stopped", "Ended after 30 min · 4 alerts"). Failed jobs also
    /// show a failure mark.
    Outcome { text: String, failed: bool },
}

impl TranscriptView {
    pub(super) fn job_line(&self, item: &Item) -> Option<JobLine> {
        let job = item.job.as_deref()?;
        let summary = self.model.job(job);
        if let Some(summary) = summary.filter(|job| job.kind == JobKind::Monitor) {
            return Some(match summary.state.is_running() {
                true => JobLine::Monitoring {
                    job: job.to_string().into(),
                    alerts: summary.alerts.unwrap_or(0),
                    ends_at: summary.expires_at,
                },
                false => {
                    let (text, failed) = monitor_ended(summary);
                    JobLine::Outcome { text, failed }
                }
            });
        }
        if let Some(summary) = summary.filter(|job| job.state.is_running()) {
            return Some(JobLine::Running {
                job: job.to_string().into(),
                since: summary.started_at,
            });
        }
        // A call moved to the background shows "in the background · job
        // 4d2c1a9b" until the job ends. A running monitor shows "monitoring
        // · 3 alerts". Arko then replaces each message with the outcome. The
        // monitor's line still gives the outcome after the transcript drops
        // old job summaries.
        let outcome = item.outcome.as_deref()?;
        if outcome.starts_with("in the background") {
            return Some(JobLine::Moved);
        }
        let monitor = item.tool.as_deref() == Some("monitor_start")
            || (item.tool.is_none() && Tool::of(item) == Tool::Monitor);
        let shown = outcome.starts_with("finished in the background")
            || outcome.starts_with("failed in the background")
            || outcome == "stopped"
            || outcome == "interrupted"
            || (monitor
                && ["monitoring", "ended", "stopped", "command exited"]
                    .iter()
                    .any(|start| outcome.starts_with(start)));
        shown.then(|| JobLine::Outcome {
            text: capitalized(outcome),
            failed: item.status == Some(CallStatus::Failed) && !outcome.starts_with("stopped"),
        })
    }

    /// What a call's row says of its job, `line`, now.
    fn job_words(&self, line: &JobLine) -> String {
        match line {
            JobLine::Running { since, .. } => {
                format!("In the background · {}", job_time((self.clock)() - since))
            }
            JobLine::Monitoring {
                alerts, ends_at, ..
            } => monitoring(*alerts, ends_at.map(|at| at - (self.clock)())),
            JobLine::Moved => "In the background".into(),
            JobLine::Outcome { text, .. } => text.clone(),
        }
    }

    /// What the row of the call `item` says of its job, as it draws now.
    #[cfg(test)]
    pub(crate) fn job_text(&self, item: u64) -> Option<String> {
        let line = self.job_line(&self.model.entry(item)?.item)?;
        Some(self.job_words(&line))
    }
}

/// Returns the outcome and failure status of a finished monitor from Arko's
/// call line ("Ended after 30 min · 4 alerts", "Stopped · 2 alerts",
/// "Command exited (exit 1)").
pub(super) fn monitor_ended(job: &JobSummary) -> (String, bool) {
    let alerts = match job.alerts.unwrap_or(0) {
        0 => String::new(),
        count => format!(" · {}", plural(count, "alert", "alerts")),
    };
    match job.state {
        JobState::Expired => (
            match job.ended_at {
                Some(at) => format!("Ended after {}{alerts}", job_time(at - job.started_at)),
                None => format!("Ended{alerts}"),
            },
            false,
        ),
        JobState::Finished => (format!("Command exited{alerts}"), false),
        JobState::Failed => (
            match &job.outcome {
                Some(how) => format!("Command exited ({how}){alerts}"),
                None => format!("Command exited{alerts}"),
            },
            true,
        ),
        JobState::Interrupted => ("Interrupted".to_string(), true),
        _ => (format!("Stopped{alerts}"), false),
    }
}

/// Formats the status of a running monitor with `left` milliseconds
/// remaining ("Monitoring · 3 alerts · ends in 22 min"). Minutes round as in
/// Arko's `/jobs`.
pub(super) fn monitoring(alerts: u32, left: Option<i64>) -> String {
    let mut parts = vec!["Monitoring".to_string()];
    if alerts > 0 {
        parts.push(plural(alerts, "alert", "alerts"));
    }
    if let Some(left) = left {
        parts.push(match left.max(0) / 1000 {
            0..60 => "ends in less than a minute".to_string(),
            seconds => format!("ends in {} min", (seconds + 30) / 60),
        });
    }
    parts.join(" · ")
}

/// Returns the delay until the monitor's "ends in" text changes given `left`
/// milliseconds remaining. Returns `None` once it shows less than a minute.
/// The feed reports when the monitor ends.
pub(super) fn monitoring_changes_in(left: i64) -> Option<Duration> {
    if left < 60_000 {
        return None;
    }
    // The minutes round to the nearest one, and the last minute reads
    // "less than a minute".
    let rounded = (left + 30_000) % 60_000;
    let last = left - 60_000;
    Some(Duration::from_millis(rounded.min(last) as u64 + 50))
}

/// `text` with its first letter in capitals.
pub(super) fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// Returns the label above a message for transcript `filter`. Incoming
/// messages identify the sender ("From the lead", "From r1"). The main
/// transcript labels worker messages to the user with the worker ID ("r3 to
/// you").
pub(super) fn message_label(filter: &AgentFilter, item: &Item) -> Option<String> {
    if item.kind != Kind::Message {
        return None;
    }
    match &item.from {
        Some(from) if from == arko::remote::MAIN_AGENT => Some("From the lead".to_string()),
        Some(from) => Some(format!("From {from}")),
        None => super::model::to_you(filter, item),
    }
}

/// The muted words on the first line of a user's message, for what its
/// place doesn't already show. A note the agent hasn't read is "Pending", and
/// once it has, it is a message like any other. A slash command reads as one
/// by itself.
fn user_tags(item: &Item) -> Vec<String> {
    let mut tags = Vec::new();
    match item.delivery {
        Some(Delivery::Note) if item.pending => tags.push("Pending".into()),
        Some(Delivery::Answer) => tags.push(ANSWER_TAG.into()),
        Some(Delivery::Queued) => tags.push("Queued".into()),
        // Other deliveries include turns, read notes, commands, refreshes,
        // and any future additions to Arko.
        _ => {}
    }
    if item.source == Some(Source::Web) {
        tags.push("From the web page".into());
    }
    tags
}

/// Returns the code lines from a fenced or indented block's source.
pub(crate) fn code_lines(source: &str) -> usize {
    let fence = |line: &str| {
        let line = line.trim();
        line.starts_with("```") || line.starts_with("~~~")
    };
    let mut lines = source.lines();
    let mut count = 0;
    let mut first = true;
    let mut last_is_fence = false;
    let mut fenced = false;
    for line in lines.by_ref() {
        if first {
            first = false;
            if fence(line) {
                fenced = true;
                continue;
            }
        }
        count += 1;
        last_is_fence = fence(line);
    }
    if fenced && last_is_fence {
        count -= 1;
    }
    count
}

/// Images in Markdown come only from the text itself (`data:` URLs), never
/// from the network.
fn local_images_only(uri: &SharedUri) -> ImageSource {
    if uri.starts_with("data:") {
        ImageSource::from(uri.clone())
    } else {
        ImageSource::Resource(Resource::Embedded("".into()))
    }
}

/// Uses the theme's text style for Markdown rows. As in GPUI Kit's Markdown,
/// code blocks use the editor background with a hairline border. Tables
/// scroll horizontally inside the row instead of squeezing their columns.
pub(super) fn text_style(cx: &App) -> TextViewStyle {
    let theme = cx.theme();
    let radius = theme.semantic_tokens().radius.md;
    let mut rounded = StyleRefinement::default();
    rounded.corner_radii.top_left = Some(radius.into());
    rounded.corner_radii.top_right = Some(radius.into());
    rounded.corner_radii.bottom_left = Some(radius.into());
    rounded.corner_radii.bottom_right = Some(radius.into());
    let mut table = rounded.clone();
    table.overflow.x = Some(Overflow::Scroll);
    TextViewStyle::default()
        .with_foreground(theme.foreground)
        .with_muted_foreground(theme.muted_foreground)
        .with_link(theme.link)
        .with_selection(theme.selection)
        .with_code_background(theme.editor_background())
        .with_code_border(theme.border)
        .with_border(theme.border)
        .with_code_block(rounded)
        .with_table(table)
        .with_table_head(
            StyleRefinement::default()
                .bg(theme.table_head)
                .text_color(theme.table_head_foreground),
        )
        .with_inline_code(HighlightStyle {
            background_color: Some(theme.accent),
            ..Default::default()
        })
        .with_dark(theme.is_dark())
}

/// Counts lines in the longest fenced code block in `source`, including
/// blocks inside a list or quote.
pub(crate) fn longest_code(source: &str) -> usize {
    // A line without its indentation and quote markers.
    let bare = |line: &str| {
        let mut line = line.trim_start();
        while let Some(rest) = line.strip_prefix('>') {
            line = rest.trim_start();
        }
        line.to_string()
    };
    let fence = |line: &str| {
        let mark = line.chars().next().filter(|c| *c == '`' || *c == '~')?;
        let length = line.chars().take_while(|c| *c == mark).count();
        (length >= 3).then_some((mark, length))
    };
    let mut longest = 0;
    let mut open: Option<(char, usize, usize)> = None;
    for line in source.lines() {
        let line = bare(line);
        match &mut open {
            Some((mark, length, lines)) => {
                let closes = fence(&line).is_some_and(|(m, n)| m == *mark && n >= *length)
                    && line.trim_start_matches(*mark).trim().is_empty();
                if closes {
                    longest = longest.max(*lines);
                    open = None;
                } else {
                    *lines += 1;
                }
            }
            None => open = fence(&line).map(|(mark, length)| (mark, length, 0)),
        }
    }
    open.map_or(longest, |(_, _, lines)| longest.max(lines))
}

fn stream_motion(fade: bool) -> TextViewMotion {
    if fade {
        TextViewMotion::default()
            .with_stream_fade(std::time::Duration::from_millis(280))
            .with_stream_fade_stagger(std::time::Duration::from_millis(10))
            .with_stream_fade_easing(Easing::EaseOut)
    } else {
        TextViewMotion::default()
    }
}

impl TranscriptView {
    fn row(&self, row: Row, view: &Entity<Self>, cx: &App) -> AnyElement {
        let inner = row.rail != Rail::No;
        match row.key {
            RowKey::Separator(id) => self.separator(id, cx),
            RowKey::User(id) => self.user(id, view, cx),
            RowKey::Refresh(_) => self.refresh(cx),
            RowKey::Block {
                id, block, source, ..
            } => self.block(id, block, source, view, cx),
            RowKey::Actions(id) => self.actions(id, view, cx),
            RowKey::Thinking(id) => self.thinking(id, inner, view, cx),
            RowKey::Call(id) => self.call(id, inner, view, cx),
            RowKey::Group(id) => self.group(id, view, cx),
            RowKey::Count(id) => self.count(id, view, cx),
            RowKey::Notice(id) => self.notice(id, view, cx),
            RowKey::Output(id) => self.output(id, cx),
            RowKey::Turn(id) => self.turn(id, view, cx),
            RowKey::Worker(id) => self.worker(id, view, cx),
            RowKey::Question(id) => self.questions(id, view, cx),
            RowKey::Working(id) => self.working(id, cx),
        }
    }

    fn item(&self, id: u64) -> Option<&Item> {
        self.model.entry(id).map(|entry| &entry.item)
    }

    fn separator(&self, id: u64, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let text = self
            .item(id)
            .map(|item| item.text.clone())
            .unwrap_or_default();
        let line = || div().flex_1().h_px().bg(theme.border);
        h_flex()
            .w_full()
            .gap_3()
            .text_xs()
            .text_color(theme.muted_foreground)
            .child(line())
            .child(text)
            .child(line())
            .into_any_element()
    }

    /// The quiet line of a message that only kept the prompt cache warm, a
    /// line of work in the words' column.
    fn refresh(&self, cx: &App) -> AnyElement {
        let theme = cx.theme();
        div()
            .w_full()
            .h(rems(LINE))
            .pl(rems(WORDS))
            .flex()
            .items_center()
            .text_sm()
            .text_color(theme.muted_foreground)
            .child(CACHE_REFRESHED)
            .into_any_element()
    }

    fn user(&self, id: u64, view: &Entity<Self>, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let Some(item) = self.item(id) else {
            return div().into_any_element();
        };
        let tags = user_tags(item);
        // Made when the message comes, not with each frame.
        let text = self
            .ui
            .get(&id)
            .and_then(|ui| ui.text.clone())
            .unwrap_or_else(|| item.text.clone().into());
        let muted = theme.muted_foreground;
        // An unread note uses an outlined bubble and muted text until the
        // agent reads it.
        let ink = if item.pending {
            Ink::new(muted)
        } else {
            Ink::on(theme.foreground, bubble_color(theme))
        };
        let copy_view = view.downgrade();
        // Edit and Branch, for a message the conversation still has.
        let changes = self.is_editable(id).then(|| {
            let busy = self.busy_reason();
            // Alt+↑ in an empty composer also edits the latest message.
            let last = self.model.last_message() == Some(id);
            (busy, last, view.downgrade(), view.downgrade())
        });
        // Edit, Branch, and Copy show on hover, in a row under the bubble at
        // its right edge.
        let actions = HoverActions {
            id: ("user-actions", id).into(),
            shown: self.hovered == Some(id),
            build: Box::new(move |shown| {
                let action = |name: &'static str, icon: Lucide| {
                    Button::new((name, id))
                        .ghost()
                        .xsmall()
                        .icon(Icon::new(icon))
                        .text_color(muted)
                        .tab_stop(shown)
                };
                h_flex()
                    .when_some(changes, |this, (busy, last, edit_view, branch_view)| {
                        let edit = action("edit-message", Lucide::SquarePen)
                            .disabled(busy.is_some())
                            .accessibility_label("Edit");
                        let edit = match busy {
                            Some(busy) => edit.tooltip(busy),
                            None if last => edit.tooltip_with_action(
                                "Edit",
                                &crate::composer::EditLastMessage,
                                Some(crate::composer::CONTEXT),
                            ),
                            None => edit.tooltip("Edit"),
                        };
                        this.child(
                            edit
                                .on_click(move |_, _, cx| {
                                    edit_view
                                        .update(cx, |this, cx| {
                                            this.change(TranscriptEvent::Edit(id), cx)
                                        })
                                        .ok();
                                }),
                        )
                        .child(
                            action("branch-message", Lucide::GitBranch)
                                .disabled(busy.is_some())
                                .tooltip(busy.unwrap_or(
                                    "Branch into a new session with the conversation before this message",
                                ))
                                .accessibility_label("Branch")
                                .on_click(move |_, _, cx| {
                                    branch_view
                                        .update(cx, |this, cx| {
                                            this.change(TranscriptEvent::Branch(id), cx)
                                        })
                                        .ok();
                                }),
                        )
                    })
                    .child(
                        div().id(("copy-user", id)).test_support().child(
                            Clipboard::new("button")
                                .tooltip("Copy")
                                .accessibility_label("Copy message")
                                .text_color(muted)
                                .tab_stop(shown)
                                .value_fn(move |_, cx| {
                                    copy_view
                                        .upgrade()
                                        .and_then(|view| view.read(cx).source_text(id))
                                        .unwrap_or_default()
                                        .into()
                                }),
                        ),
                    )
                    .into_any_element()
            }),
        };
        // Reserve space below the message for actions even when hidden to
        // avoid a layout shift.
        let bubble = bubble(item.pending, theme)
            .id(("user-message", id))
            .test_support()
            .when(!tags.is_empty(), |this| {
                this.child(div().text_xs().text_color(muted).child(tags.join(" · ")))
            })
            .children(self.thumbnails(item, view, cx))
            // The bubble fits the text on one line until it reaches its
            // maximum width, then wraps.
            .child(self.marked(("user-text", id), id, Place::Text, text, ink, cx));
        at_right(bubble, Some(actions.into_any_element())).into_any_element()
    }

    fn block(
        &self,
        id: u64,
        block: usize,
        source: bool,
        view: &Entity<Self>,
        cx: &App,
    ) -> AnyElement {
        let theme = cx.theme();
        let (Some(item), Some(ui)) = (self.item(id), self.ui.get(&id)) else {
            return div().into_any_element();
        };
        let Some(doc) = ui.doc.as_ref() else {
            return div().into_any_element();
        };
        let Some(row) = doc.blocks.get(block) else {
            return div().into_any_element();
        };
        let thinking = item.kind == Kind::Thinking;
        let label = (block == 0 && item.kind == Kind::Question).then(|| {
            h_flex()
                .gap_1()
                .pb_1()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(Icon::new(Lucide::MessageCircleQuestionMark).xsmall())
                .child("Arko asked")
        });
        let from = (block == 0)
            .then(|| message_label(self.model.filter(), item))
            .flatten()
            .map(|from| {
                div()
                    .pb_1()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(from)
            });
        let body = if source {
            // Source view uses the code font for raw Markdown. With Markdown
            // disabled the text appears as typed.
            let text = row
                .range
                .clone()
                .and_then(|range| doc.text.get(range))
                .unwrap_or_default()
                .trim_end()
                .to_string();
            div()
                .when(self.shows_source(id), |this| {
                    this.code_font(theme).text_size(theme.mono_font_size)
                })
                .child(self.marked(
                    ("source", id),
                    id,
                    Place::Source(block),
                    text,
                    Ink::new(if thinking {
                        theme.muted_foreground
                    } else {
                        theme.foreground
                    }),
                    cx,
                ))
                .into_any_element()
        } else {
            // The longest code block may be at the top level or inside a
            // list item or quote. The limit and header apply to every code
            // block in the row.
            let lines = row.code_lines;
            let uncapped = ui.uncapped.contains(&block);
            let Some(row_view) = row.view.as_ref() else {
                return div().into_any_element();
            };
            let text_view = TextView::new(row_view)
                .style(if thinking {
                    text_style(cx).with_foreground(theme.muted_foreground)
                } else {
                    text_style(cx)
                })
                .selectable(true)
                .document_position(self.document, self.selection_position(Place::Block(block)))
                .image_source(local_images_only)
                .motion(stream_motion(self.settings.stream_fade && !thinking))
                .code_block_actions(|code, _, cx| {
                    let theme = cx.theme();
                    let copy = code.code();
                    // (A click on them is theirs, not the open thought's
                    // around them.)
                    h_flex()
                        .id("code-actions")
                        .on_click(|_, _, cx| cx.stop_propagation())
                        .gap_1()
                        .pl_1()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .when_some(code.lang(), |this, lang| this.child(lang))
                        .child(Clipboard::new("copy").tooltip("Copy").value(copy))
                })
                .when(!uncapped, |this| this.code_block_max_lines(CODE_LINES));
            let toggle = (lines > CODE_LINES).then(|| {
                let view = view.downgrade();
                Button::new("button")
                    .ghost()
                    .xsmall()
                    .label(if uncapped {
                        format!("Show the first {CODE_LINES} lines")
                    } else {
                        format!("Show all {lines} lines")
                    })
                    .on_click(move |_, _, cx| {
                        // (Its click is its own, not the open thought's.)
                        cx.stop_propagation();
                        view.update(cx, |this, cx| this.toggle_code(id, block, cx))
                            .ok();
                    })
            });
            let controls = self.code_controls.clone();
            v_flex()
                .w_full()
                .child(text_view)
                .children(toggle.map(|toggle| {
                    h_flex().pt_1().child(
                        div()
                            .id("show-all")
                            .test_support()
                            .relative()
                            .child(toggle)
                            // While following, the control stays at or below
                            // the top edge as the block opens.
                            .child(
                                canvas(
                                    move |bounds, _, _| {
                                        controls.borrow_mut().insert((id, block), bounds.top());
                                    },
                                    |_, _, _, _| {},
                                )
                                .absolute()
                                .top_0()
                                .left_0()
                                .size_full(),
                            ),
                    )
                }))
                .into_any_element()
        };
        if thinking {
            // Expanded thoughts use muted italics in the text column and
            // show a spinner beside the first block while streaming. A
            // single click closes the thought after the double-click
            // interval. A double-click selects a word and a drag selects
            // text.
            let live = block == 0
                && self
                    .model
                    .position(id)
                    .is_ok_and(|ix| self.model.is_streaming(ix));
            let view = view.downgrade();
            let down_view = view.clone();
            return h_flex()
                .id(("thought-text", block_number(id, 0, block, false)))
                .w_full()
                .items_start()
                .gap(rems(GAP))
                .text_color(theme.muted_foreground)
                .text_size(rems(THOUGHT_SIZE))
                .line_height(rems(LINE))
                .italic()
                .cursor_pointer()
                .child(OnCaps(self.marker(("live", id), Marker::live(live), cx)))
                .child(div().flex_1().min_w_0().child(body))
                .on_mouse_down(MouseButton::Left, move |event, _, cx| {
                    if event.click_count > 1 {
                        down_view
                            .update(cx, |this, _| this.closing.remove(&id))
                            .ok();
                    }
                })
                .on_click(move |event, _, cx| {
                    let ClickEvent::Mouse(click) = event else {
                        view.update(cx, |this, cx| this.toggle(id, cx)).ok();
                        return;
                    };
                    let moved = click.up.position - click.down.position;
                    let far = f32::from(moved.x).abs() > 3. || f32::from(moved.y).abs() > 3.;
                    if !far && click.down.click_count == 1 {
                        view.update(cx, |this, cx| this.close_soon(id, cx)).ok();
                    }
                })
                .into_any_element();
        }
        div()
            .w_full()
            .children(label)
            .children(from)
            .child(body)
            .into_any_element()
    }

    /// Builds hover actions below the reply. Their space stays reserved so
    /// showing them doesn't shift the layout.
    fn actions(&self, id: u64, view: &Entity<Self>, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let source = self.shows_source(id);
        let render_markdown = self.settings.render_markdown;
        let muted = theme.muted_foreground;
        let view = view.downgrade();
        // Regenerate, under the latest reply. It waits while anything runs.
        let regenerate = self.offers_regenerate(RowKey::Actions(id));
        let busy = self.busy_reason();
        HoverActions {
            id: ("reply-actions", id).into(),
            shown: self.hovered == Some(id),
            build: Box::new(move |shown| {
                let copy_view = view.clone();
                let menu_view = view.clone();
                h_flex()
                    .w_full()
                    .gap_1()
                    .child(
                        div().id(("copy-reply", id)).test_support().child(
                            Clipboard::new("button")
                                .tooltip("Copy")
                                .accessibility_label("Copy message")
                                .text_color(muted)
                                .tab_stop(shown)
                                .value_fn(move |_, cx| {
                                    copy_view
                                        .upgrade()
                                        .and_then(|view| view.read(cx).source_text(id))
                                        .unwrap_or_default()
                                        .into()
                                }),
                        ),
                    )
                    // The source is of use only while Markdown shows
                    // formatted, so the menu has nothing to offer otherwise.
                    .when(render_markdown, |this| {
                        this.child(
                            div().id(("reply-menu", id)).test_support().child(
                                Button::new("button")
                                    .ghost()
                                    .xsmall()
                                    .icon(Icon::new(Lucide::Ellipsis))
                                    .tooltip("More")
                                    .accessibility_label("More actions")
                                    .text_color(muted)
                                    .tab_stop(shown)
                                    .dropdown_menu(move |menu, _, _| {
                                        let view = menu_view.clone();
                                        menu.item(
                                            PopupMenuItem::new(source_label(source)).on_click(
                                                move |_, _, cx| {
                                                    view.update(cx, |this, cx| {
                                                        this.toggle_source(id, cx)
                                                    })
                                                    .ok();
                                                },
                                            ),
                                        )
                                    }),
                            ),
                        )
                    })
                    .when(regenerate, |this| {
                        // Alone at the right end, away from the others, so a
                        // click meant for one of them can't land on it.
                        this.child(div().flex_1().min_w(rems(REGENERATE_GAP)))
                            .child(regenerate_button(
                                id,
                                busy.unwrap_or(REGENERATE_HINT),
                                busy.is_some(),
                                shown,
                                muted,
                                view.clone(),
                            ))
                    })
                    .into_any_element()
            }),
        }
        .into_any_element()
    }

    /// The running indicator of the entry `id`.
    fn spinner(&self, id: u64, cx: &App) -> AnyElement {
        spinner(("running", id), cx)
    }

    /// Centres ▸, ▾, the spinner, or an empty space in the marker column
    /// using the line's font.
    fn marker(&self, id: impl Into<ElementId>, marker: Marker, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let glyph = match marker {
            Marker::Closed => Some("▸"),
            Marker::Open => Some("▾"),
            Marker::None | Marker::Live => None,
        };
        div()
            .flex_none()
            .w(rems(MARKER))
            .h_full()
            .flex()
            .items_center()
            .justify_center()
            .code_font(theme)
            .text_color(theme.muted_foreground)
            .whitespace_nowrap()
            .when(marker == Marker::Live, |this| this.child(spinner(id, cx)))
            .children(glyph.map(trimmed))
            .into_any_element()
    }

    /// Describes the running call `id` in the last line when Messages counts
    /// it or other rows follow it. Otherwise the line shows "Working…".
    /// Outside Messages, a long call that hasn't stood alone yet may still
    /// join the preceding Quiet row. Until it appears, the line keeps
    /// showing "Working…".
    pub(super) fn working_words(&self, id: u64) -> String {
        let says = |item: &Item| {
            self.settings.view == crate::prefs::TranscriptView::Messages
                || item.stood
                || !item.act.as_ref().is_some_and(arko::remote::quiet::long)
        };
        self.item(id)
            .filter(|item| item.kind == Kind::Call && item.status == Some(CallStatus::Running))
            .filter(|item| says(item))
            .and_then(|item| item.act.as_ref())
            .map_or_else(
                || WORKING.to_string(),
                |act| format!("{}…", arko::remote::quiet::doing(act)),
            )
    }

    /// "Working…" while the agent waits on the model and no other row says
    /// it's busy, or what the call that runs does where the last row
    /// doesn't say it ([`Self::working_words`]). The spinner stands in the
    /// markers' column and the words where a thought's start, so the
    /// thought that takes its place starts where it stood. The spinner
    /// alone moves.
    fn working(&self, id: u64, cx: &App) -> AnyElement {
        let theme = cx.theme();
        h_flex()
            .w_full()
            .h(rems(LINE))
            .gap(rems(GAP))
            .text_size(rems(THOUGHT_SIZE))
            .line_height(rems(LINE))
            .text_color(theme.muted_foreground)
            // Its words keep the height and baseline a thought's line gives
            // them, as the thought takes their place, and start their ink at
            // the words' column. The spinner centres on their capitals.
            .child(OnCaps(self.marker(
                ("working-spinner", id),
                Marker::Live,
                cx,
            )))
            .child(cut(div().min_w_0()).child(InkStart(self.working_words(id).into())))
            .into_any_element()
    }

    /// Returns whether thoughts open by default unless the reader chooses
    /// otherwise.
    pub(super) fn thinking_open_by_default(&self) -> bool {
        self.settings.expand_thinking && self.settings.view == crate::prefs::TranscriptView::Full
    }

    /// Returns whether thought `id` can expand because the first line is
    /// truncated or more lines follow. `inner` indicates a row on a rail.
    pub(super) fn thought_opens(&self, id: u64, inner: bool) -> bool {
        let Some(item) = self.item(id) else {
            return false;
        };
        let (first, more) = first_line(&item.text);
        more || self.line_room(inner).is_some_and(|(room, m)| {
            // As drawn, else from the font's average advance.
            let width = self
                .thought_widths
                .borrow()
                .get(&id)
                .filter(|(measured, _)| *measured == first)
                .map(|(_, width)| *width)
                .unwrap_or_else(|| {
                    first.chars().count() as f32 * m.body.advance_at(THOUGHT_SIZE * m.rem)
                });
            width > room
        })
    }

    /// Measures the first line of the thought `id` as its line draws it,
    /// for [`Self::thought_opens`].
    fn measure_thought(&self, id: u64, window: &mut Window, cx: &App) {
        if let Some(item) = self.item(id) {
            let (first, _) = first_line(&item.text);
            self.thought_width(id, &first, window.text_system(), window.rem_size(), cx);
        }
    }

    /// The width of `first`, the first line of the thought `id`, as its
    /// line draws it, in italic at a thought's size. It's laid out once for
    /// each text, and again when the fonts change ([`Self::measure_heights`]).
    fn thought_width(
        &self,
        id: u64,
        first: &str,
        text_system: &WindowTextSystem,
        rem: Pixels,
        cx: &App,
    ) -> f32 {
        if let Some((measured, width)) = self.thought_widths.borrow().get(&id)
            && measured == first
        {
            return *width;
        }
        let theme = cx.theme();
        let font = Font {
            style: FontStyle::Italic,
            ..font(theme.font_family.clone())
        };
        let run = TextRun {
            len: first.len(),
            font,
            color: theme.muted_foreground,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let width = f32::from(
            text_system
                .layout_line(first, rem * THOUGHT_SIZE, &[run], None)
                .width,
        );
        self.thought_widths
            .borrow_mut()
            .insert(id, (first.to_string(), width));
        width
    }

    /// Returns whether thought `id` fits entirely on its first line at the
    /// current column width. Returns `false` until the width and fonts are
    /// known. `text_system` lays out the line if needed.
    pub(super) fn thought_fits(
        &self,
        id: u64,
        text_system: &OnceCell<WindowTextSystem>,
        cx: &App,
    ) -> bool {
        let Some(item) = self.item(id) else {
            return false;
        };
        let (first, more) = first_line(&item.text);
        let Some((room, m)) = self.line_room(false).filter(|_| !more) else {
            return false;
        };
        // Prose draws within about a third of its estimate, so a line
        // estimated at twice the room shows whole without being laid out.
        if first.chars().count() as f32 * m.body.advance_at(THOUGHT_SIZE * m.rem) > 2. * room {
            return false;
        }
        let text_system =
            text_system.get_or_init(|| WindowTextSystem::new(cx.text_system().clone()));
        self.thought_width(id, &first, text_system, px(m.rem), cx) <= room
    }

    /// Draws the first line of a thought in muted italics in the words
    /// column. The line has no label or marker and is truncated to fit. A
    /// click or Enter expands it if any text is hidden. While the thought
    /// streams, a spinner turns in the marker column.
    fn thinking(&self, id: u64, inner: bool, view: &Entity<Self>, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let Ok(ix) = self.model.position(id) else {
            return div().into_any_element();
        };
        let item = &self.model.entries()[ix].item;
        let live = self.model.is_streaming(ix);
        let (first, more) = first_line(&item.text);
        let words: SharedString = if more {
            format!("{first} …").into()
        } else {
            first.into()
        };
        let line = h_flex()
            .w_full()
            .min_w_0()
            .h_full()
            .gap(rems(GAP))
            .text_size(rems(THOUGHT_SIZE))
            .line_height(rems(LINE))
            .italic()
            .text_color(theme.muted_foreground)
            // Its words keep the place the thought's first line has when
            // it opens, and the spinner centres on their capitals.
            .child(OnCaps(self.marker(("live", id), Marker::live(live), cx)))
            .child(cut(div().flex_1().min_w_0()).child(words.clone()));
        let view = view.downgrade();
        div()
            .id(("thinking-row", id))
            .test_support()
            .child(Disclosure {
                id: ("thinking-toggle", id).into(),
                open: false,
                label: words,
                inert: !self.thought_opens(id, inner),
                content: line.into_any_element(),
                on_toggle: Rc::new(move |_, cx| {
                    view.update(cx, |this, cx| this.toggle(id, cx)).ok();
                }),
            })
            .into_any_element()
    }

    /// Returns the pixel width for text and trailing elements after the
    /// marker column and any inner rail (`inner`), along with the metrics.
    /// Returns `None` before layout.
    fn line_room(&self, inner: bool) -> Option<(f32, &Metrics)> {
        let m = self.metrics.as_ref()?;
        let width = self.list_width.get();
        (width > 0.).then(|| (room(width, inner, m.rem), m))
    }

    /// Returns the maximum width in pixels for trailing elements on the line
    /// or inner rail (`inner`). Shorten the text to about eight characters
    /// before shortening these elements.
    fn widest_after(&self, inner: bool) -> Option<Pixels> {
        self.line_room(inner)
            .map(|(room, m)| px(after_room(room, m)))
    }

    /// Returns the elements after the call text in Full and their character
    /// count. They show ✓ or ✗ with the outcome, the job state, or elapsed
    /// time and a spinner while the call runs.
    fn call_after(
        &self,
        item: &Item,
        job: Option<&JobLine>,
        inner: bool,
        cx: &App,
    ) -> (Vec<AnyElement>, usize) {
        let theme = cx.theme();
        let id = item.id;
        let muted = theme.muted_foreground;
        let widest = self.widest_after(inner);
        let part =
            |mark: Option<(&'static str, Hsla)>, words: AnyElement| {
                h_flex()
                    .id(("outcome", id))
                    .test_support()
                    .flex_none()
                    .min_w_0()
                    .when_some(widest, |this, widest| this.max_w(widest))
                    .gap(rems(AFTER))
                    .whitespace_nowrap()
                    .text_color(muted)
                    .child(div().flex_none().child(trimmed("·")))
                    .children(mark.map(|(mark, color)| {
                        div().flex_none().text_color(color).child(trimmed(mark))
                    }))
                    .child(cut(div().min_w_0()).child(words))
                    .into_any_element()
            };
        let outcome = item
            .outcome
            .as_deref()
            .map(str::trim)
            .unwrap_or_default()
            .to_string();
        match (job, item.status) {
            (Some(JobLine::Outcome { text, failed: true }), _) => (
                vec![part(
                    Some(("✗", theme.danger)),
                    trimmed(text.clone()).into_any_element(),
                )],
                text.chars().count() + 4,
            ),
            (Some(job), _) => {
                let words = self.job_words(job);
                let chars = words.chars().count() + 2;
                (vec![part(None, trimmed(words).into_any_element())], chars)
            }
            (None, Some(CallStatus::Running)) => {
                let time = duration((self.clock)() - item.at);
                let chars = time.chars().count() + 4;
                (
                    vec![
                        part(None, trimmed(time).into_any_element()),
                        div()
                            .flex_none()
                            .child(self.spinner(id, cx))
                            .into_any_element(),
                    ],
                    chars,
                )
            }
            (None, Some(CallStatus::Ok)) => {
                let chars = outcome.chars().count() + 4;
                (
                    vec![part(
                        Some(("✓", theme.success)),
                        trimmed(outcome).into_any_element(),
                    )],
                    chars,
                )
            }
            (None, Some(CallStatus::Failed)) => {
                let chars = outcome.chars().count() + 4;
                let words =
                    self.marked_line(id, Place::Outcome, outcome, call_line_ink(muted, theme), cx);
                (vec![part(Some(("✗", theme.danger)), words)], chars)
            }
            _ => (Vec::new(), 0),
        }
    }

    /// How many characters what a call's Full line says after its words
    /// takes ([`Self::call_after`]).
    fn call_after_chars(&self, item: &Item, job: Option<&JobLine>) -> usize {
        let outcome = item
            .outcome
            .as_deref()
            .map_or(0, |outcome| outcome.trim().chars().count());
        match (job, item.status) {
            (Some(JobLine::Outcome { text, failed: true }), _) => text.chars().count() + 4,
            (Some(job), _) => self.job_words(job).chars().count() + 2,
            (None, Some(CallStatus::Running)) => {
                duration((self.clock)() - item.at).chars().count() + 6
            }
            (None, Some(_)) => outcome + 4,
            _ => 0,
        }
    }

    /// The width of what a call offers beside its line while it or its job
    /// runs ([`Self::call_action`]), in pixels.
    fn action_width(&self, item: &Item, job: Option<&JobLine>, m: &Metrics) -> f32 {
        let label = match job {
            Some(JobLine::Running { .. } | JobLine::Monitoring { .. }) => "Stop",
            None if item.status == Some(CallStatus::Running) && self.movable.contains(&item.id) => {
                "Move to background"
            }
            _ => return 0.,
        };
        // An extra-small button's padding, and the gap before it.
        label.chars().count() as f32 * m.body.advance_at(0.75 * m.rem) + 1.25 * m.rem
    }

    /// Returns whether the Full line truncates a call's words in `room`
    /// pixels. If so, the call can expand to show them in full.
    pub(super) fn call_cut(&self, item: &Item, room: f32, m: &Metrics) -> bool {
        let job = self.job_line(item);
        let advance = m.mono.advance();
        let after = self.call_after_chars(item, job.as_ref()) as f32 * advance;
        let names = self.names_agent(item);
        let words = (call_line(item).chars().count() + who_chars(item, names)) as f32 * advance;
        let actions = self.action_width(item, job.as_ref(), m);
        words + after.min(after_room(room, m)) + actions + 2. * GAP * m.rem > room
    }

    /// Returns whether a Full call line truncates the outcome in `room`
    /// pixels after shortening the preceding words as far as possible.
    pub(super) fn outcome_cut(&self, item: &Item, room: f32, m: &Metrics) -> bool {
        let job = self.job_line(item);
        self.call_after_chars(item, job.as_ref()) as f32 * m.mono.advance() > after_room(room, m)
    }

    /// Returns whether call `id` has details to show or words cut from its
    /// line. Either makes the call expandable. `inner` indicates a row on a
    /// rail.
    pub(super) fn call_opens(&self, id: u64, inner: bool) -> bool {
        self.model.entry(id).is_some_and(|entry| {
            let (cut, says) = self.line_room(inner).map_or((false, true), |(room, m)| {
                (
                    self.call_cut(&entry.item, room, m),
                    !self.outcome_cut(&entry.item, room, m),
                )
            });
            opens(entry, says) || cut
        })
    }

    /// Returns whether Quiet row `first` can expand to show details or text
    /// omitted from its line.
    pub(super) fn group_opens(&self, first: u64) -> bool {
        self.quiet.get(&first).is_some_and(|row| {
            row.opens
                || self
                    .line_room(false)
                    .is_some_and(|(room, m)| self.row_cut(row, room, m))
        })
    }

    /// Draws a Full call line with its marker, words, and outcome. The main
    /// transcript identifies the worker for a worker call. Actions are
    /// available while the call or its job runs.
    ///
    /// Expanded details appear on a rail below the line. Inside an open row
    /// (`inner`), the line is muted and details share the outer rail at the
    /// start of the words.
    fn call(&self, id: u64, inner: bool, view: &Entity<Self>, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let Some(entry) = self.model.entry(id) else {
            return div().into_any_element();
        };
        let item = &entry.item;
        let line = call_line(item);
        let job = self.job_line(item);
        let (after, _) = self.call_after(item, job.as_ref(), inner, cx);
        // (A row's line says what its calls offer.)
        let action = (!inner)
            .then(|| self.call_action(item, job.as_ref(), view))
            .flatten();
        let (cut, says) = self.line_room(inner).map_or((false, true), |(room, m)| {
            (
                self.call_cut(item, room, m),
                !self.outcome_cut(item, room, m),
            )
        });
        let opens = opens(entry, says) || cut;
        let open = opens && self.ui.get(&id).and_then(|ui| ui.expanded) == Some(true);
        let color = if inner {
            theme.muted_foreground
        } else {
            theme.foreground
        };
        let words = div().text_color(color).child(self.marked_line(
            id,
            Place::Text,
            line.clone(),
            call_line_ink(color, theme),
            cx,
        ));
        let who = self.names_agent(item).then(|| who(id, &item.agent, theme));
        let content = work_line(
            self.marker(("call-mark", id), Marker::of(opens, open), cx),
            who,
            words.into_any_element(),
            after,
            None,
        )
        .code_font(theme)
        .text_size(theme.mono_font_size)
        .into_any_element();
        let header_view = view.downgrade();
        let header = Disclosure {
            id: ("call-toggle", id).into(),
            open,
            label: line.into(),
            inert: !opens,
            content,
            on_toggle: Rc::new(move |_, cx| {
                header_view.update(cx, |this, cx| this.toggle(id, cx)).ok();
            }),
        };
        // What the line cut shows first, unless the command's strip says it.
        let whole = (cut && !strip_says_it(item)).then(|| item.text.trim().to_string());
        v_flex()
            .w_full()
            .child(
                h_flex()
                    .id(("call-row", id))
                    .test_support()
                    .w_full()
                    .min_w_0()
                    .gap_1()
                    .child(div().flex_1().min_w_0().child(header))
                    .children(action.map(|action| div().flex_none().child(action))),
            )
            .children(
                self.thumbnails(item, view, cx)
                    .map(|thumbnails| div().pl(rems(WORDS)).pt_1().child(thumbnails)),
            )
            .when(open, |this| {
                let held = self.call_details(id, says, whole, !inner, view, cx);
                this.child(if inner {
                    div().pl(rems(WORDS)).pt_1().child(held)
                } else {
                    on_rail(held, theme)
                })
            })
            .into_any_element()
    }

    /// What a call offers to do with itself while it runs (Move to
    /// background) or with its job while that runs (Stop).
    fn call_action(
        &self,
        item: &Item,
        job: Option<&JobLine>,
        view: &Entity<Self>,
    ) -> Option<AnyElement> {
        let id = item.id;
        match job {
            Some(JobLine::Running { job, .. } | JobLine::Monitoring { job, .. }) => {
                let (view, job) = (view.downgrade(), job.clone());
                Some(
                    Button::new(("stop-job", id))
                        .ghost()
                        .xsmall()
                        .label("Stop")
                        .on_click(move |_, _, cx| {
                            view.update(cx, |_, cx| cx.emit(TranscriptEvent::StopJob(job.clone())))
                                .ok();
                        })
                        .into_any_element(),
                )
            }
            None if item.status == Some(CallStatus::Running) && self.movable.contains(&id) => {
                let view = view.downgrade();
                let button = Button::new(("move-call", id))
                    .ghost()
                    .xsmall()
                    .label("Move to background");
                // Ctrl+B moves the main agent's call.
                let button = if item.is_main() {
                    button.tooltip_with_action(
                        "Move to background",
                        &crate::menus::MoveToBackground,
                        None,
                    )
                } else {
                    button
                };
                Some(
                    button
                        .on_click(move |_, _, cx| {
                            view.update(cx, |_, cx| cx.emit(TranscriptEvent::MoveToBackground(id)))
                                .ok();
                        })
                        .into_any_element(),
                )
            }
            _ => None,
        }
    }

    /// Builds the details card for a finished call. It shows text omitted
    /// from the line before the call content or edit diff. A command gets a
    /// strip at the top. Other details appear in muted text in the body.
    ///
    /// Older sessions show parameters and results under captions. If nothing
    /// else shows the truncated words, `whole` supplies them first in muted
    /// text.
    fn call_details(
        &self,
        id: u64,
        says_outcome: bool,
        whole: Option<String>,
        full: bool,
        view: &Entity<Self>,
        cx: &App,
    ) -> AnyElement {
        use super::find::Place;
        let theme = cx.theme();
        let Some(entry) = self.model.entry(id) else {
            return div().into_any_element();
        };
        let item = &entry.item;
        let line = item.text.trim().to_string();
        let given = shown_given(item);
        let output = shown_output(entry, says_outcome);
        let diff = self.ui.get(&id).and_then(|ui| ui.diff.clone());
        // The widths their monospaced texts break to, once known.
        let room = self.drawing_details_width();
        let within = |of: fn(f32, f32) -> f32| room.map(|(width, rem)| of(width, rem));
        let details = v_flex().w_full().gap_1().children(whole.map(|whole| {
            div()
                .id(("whole", id))
                .test_support()
                .w_full()
                .code_font(theme)
                .text_size(theme.mono_font_size)
                .text_color(theme.muted_foreground)
                .child(whole)
        }));
        // The first lines of a long text show, and its door unfolds the
        // rest in place, or opens a window for a text too long for that.
        // Unfolded, the line at its end folds it again.
        let door = |text: Arc<str>,
                    place: Place,
                    key: &'static str,
                    title: String,
                    syntax: Option<Syntax>| {
            let more = more_lines(&text)?;
            let in_place = unfolds(&text);
            let unfolded = in_place && self.unfolded(id, place);
            let title: SharedString = title.into();
            let view = view.downgrade();
            let doors = self.doors.clone();
            let frame = self.renders;
            // (Its words start where the text's do in the card above.)
            Some(
                h_flex()
                    .relative()
                    .pl(rems(DOOR_INSET))
                    // The control stays in place as the row opens.
                    .child(
                        canvas(
                            move |bounds, _, _| {
                                doors.borrow_mut().insert((id, place), (frame, bounds));
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full(),
                    )
                    .child(
                        Button::new((key, id))
                            .ghost()
                            .xsmall()
                            .label(if unfolded { FOLD.to_string() } else { more })
                            .on_click(move |_, window, cx| {
                                if in_place {
                                    view.update(cx, |this, cx| {
                                        this.unfold(id, place, !unfolded, cx)
                                    })
                                    .ok();
                                } else {
                                    open_output(title.clone(), text.clone(), syntax, window, cx)
                                }
                            }),
                    ),
            )
        };
        if let Some(Given::Parameters(parameters)) = &given {
            let caption = |text: &str| {
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(text.to_string())
            };
            let block = |text: &Arc<str>, key: &'static str, place: Place| {
                let shown = self.shown_part(id, place, text);
                div()
                    .w_full()
                    .px_2()
                    .py_1p5()
                    .rounded(theme.radius)
                    .bg(theme.muted)
                    .code_font(theme)
                    .text_size(theme.mono_font_size)
                    .child(self.mono_text(
                        (key, id),
                        id,
                        place,
                        shown,
                        (within(block_width), 0),
                        Ink::on(theme.foreground, theme.muted),
                        Vec::new(),
                        cx,
                    ))
            };
            return details
                .child(caption("Parameters"))
                .child(block(parameters, "parameters", Place::Parameters))
                .children(door(
                    parameters.clone(),
                    Place::Parameters,
                    "all-parameters",
                    format!("Parameters of {line}"),
                    None,
                ))
                .when_some(output, |this, output| {
                    this.child(caption("Result"))
                        .child(block(&output, "output", Place::Output))
                        .children(door(
                            output,
                            Place::Output,
                            "all-output",
                            format!("Result of {line}"),
                            None,
                        ))
                })
                .into_any_element();
        }
        let detail = match given {
            Some(Given::Detail(detail)) => Some(detail),
            _ => None,
        };
        let (strip, noted) = match detail {
            Some(detail) if item.tool.as_deref() == Some("shell") => (Some(detail), None),
            detail => (None, detail),
        };
        let editor = theme.editor_background();
        // Show the highlighted script in a frame on the editor background
        // like a command block. The preview shows the first lines and Copy
        // takes the entire script. The results of its calls follow.
        let code = code_run::code(entry);
        let code_card =
            code.as_ref().map(|code| {
                let shown = self.shown_part(id, Place::Code, code);
                let source: Arc<str> = if shown.len() == code.len() {
                    code.clone()
                } else {
                    shown.as_ref().into()
                };
                let syntax = self.colours(
                    (id, Place::Code),
                    &SharedString::from(source.clone()),
                    Colouring::Code,
                    view,
                    cx,
                );
                h_flex()
                    .id(("run-code", id))
                    .test_support()
                    .w_full()
                    .items_start()
                    .gap_2()
                    .px_3()
                    .py_1p5()
                    .rounded(theme.radius)
                    .border_1()
                    .border_color(theme.border)
                    .bg(editor)
                    .code_font(theme)
                    .text_size(theme.mono_font_size)
                    .child(div().flex_1().min_w_0().text_color(theme.foreground).child(
                        self.mono_text(
                            ("code", id),
                            id,
                            Place::Code,
                            shown,
                            (within(code_width), 0),
                            Ink::on(theme.foreground, editor),
                            syntax,
                            cx,
                        ),
                    ))
                    .child(
                        Clipboard::new(("code-copy", id))
                            .xsmall()
                            .value(code.to_string())
                            .tooltip("Copy the code"),
                    )
            });
        let code_door = code.clone().and_then(|code| {
            door(
                code,
                Place::Code,
                "all-code",
                format!("Code of {line}"),
                syntax_of(entry, Place::Code),
            )
        });
        let run_calls = code
            .is_some()
            .then(|| code_run::calls(item))
            .flatten()
            .filter(|calls| code_run::calls_show(calls, full))
            .map(|calls| self.run_calls(id, calls, full, cx));
        let body = (noted.is_some() || output.is_some()).then(|| {
            let (numbers, muted) = output_look(entry);
            let ink = if muted {
                theme.muted_foreground
            } else {
                theme.foreground
            };
            v_flex()
                .w_full()
                .gap_1()
                .px_3()
                .py_1p5()
                .bg(editor)
                .code_font(theme)
                .text_size(theme.mono_font_size)
                .when_some(noted, |this, noted| {
                    this.child(div().w_full().text_color(theme.muted_foreground).child(
                        self.mono_text(
                            ("detail", id),
                            id,
                            Place::Parameters,
                            SharedString::from(noted.to_string()),
                            (within(card_width), 0),
                            Ink::on(theme.muted_foreground, editor),
                            Vec::new(),
                            cx,
                        ),
                    ))
                })
                .when_some(output.clone(), |this, output| {
                    let shown = self.shown_part(id, Place::Output, &output);
                    let gutters = numbered_gutters(&shown, numbers);
                    // A file's lines in their language, as the file's
                    // extension says it.
                    let language = entry
                        .result
                        .as_ref()
                        .filter(|result| {
                            matches!(result.content, Some(ContentKind::Lines | ContentKind::Diff))
                        })
                        .and_then(|result| result.language.as_deref())
                        .and_then(code_run::language_of);
                    let muted = HighlightStyle {
                        color: Some(theme.muted_foreground),
                        ..HighlightStyle::default()
                    };
                    let mut styles: Vec<_> =
                        gutters.into_iter().map(|range| (range, muted)).collect();
                    if let Some(language) = language {
                        styles.extend(self.colours(
                            (id, Place::Output),
                            &shown,
                            Colouring::Lines(numbers, language),
                            view,
                            cx,
                        ));
                    }
                    let text = self.mono_text(
                        ("output", id),
                        id,
                        Place::Output,
                        shown,
                        (within(card_width), numbers),
                        Ink::on(ink, editor),
                        styles,
                        cx,
                    );
                    this.child(
                        div()
                            .id(("call-output", id))
                            .test_support()
                            .w_full()
                            .text_color(ink)
                            .child(text),
                    )
                })
        });
        let has_body = body.is_some();
        // The command uses the same editor background, padding, and copy
        // button position as a script.
        let strip = strip.map(|command| {
            h_flex()
                .w_full()
                .items_start()
                .gap_2()
                .px_3()
                .py_1p5()
                .bg(editor)
                .when(has_body, |this| {
                    this.border_b_1().border_color(theme.border)
                })
                .child(self.timeline(id, &command, cx))
                .child(
                    Clipboard::new(("command-copy", id))
                        .xsmall()
                        .value(command.to_string())
                        .tooltip("Copy the command"),
                )
        });
        let card = (strip.is_some() || has_body).then(|| {
            v_flex()
                .w_full()
                .rounded(theme.radius)
                .border_1()
                .border_color(theme.border)
                .overflow_hidden()
                .children(strip)
                .children(body)
        });
        let framed = diff.map(|diff| {
            div()
                .w_full()
                .rounded(theme.radius)
                .border_1()
                .border_color(theme.border)
                .overflow_hidden()
                .child(DiffView::new(&diff).max_rows(DIFF_ROWS))
        });
        details
            .children(code_card)
            .children(code_door)
            .children(run_calls)
            .children(framed)
            .children(card)
            .children(output.and_then(|output| {
                door(
                    output,
                    Place::Output,
                    "all-output",
                    format!("Output of {line}"),
                    syntax_of(entry, Place::Output),
                )
            }))
            .into_any_element()
    }

    /// Returns whether the reader expanded `place` in entry `id`.
    pub(super) fn unfolded(&self, id: u64, place: Place) -> bool {
        self.ui
            .get(&id)
            .is_some_and(|ui| ui.unfolded.contains(&place))
    }

    /// Applies `colouring` to `text` for entry part `key`. Short text gets
    /// its colours immediately. Long text appears plain until a background
    /// task finishes highlighting it. The colours don't affect size so the
    /// layout stays fixed.
    ///
    /// The cache keeps a few recently drawn expanded texts or all the texts
    /// drawn in one frame if there are more.
    pub(super) fn colours(
        &self,
        key: (u64, Place),
        text: &SharedString,
        colouring: Colouring,
        view: &Entity<Self>,
        cx: &App,
    ) -> Vec<(std::ops::Range<usize>, HighlightStyle)> {
        let theme = &cx.theme().highlight_theme;
        if text.len() <= COLOURED_NOW {
            return colouring.work(text, theme);
        }
        let frame = self.renders;
        if let Some(coloured) = self.coloured.borrow().get(&key)
            && coloured.text == *text
            && coloured.colouring == colouring
            && Arc::ptr_eq(&coloured.theme, theme)
        {
            coloured.used.set(frame);
            return coloured
                .styles
                .as_ref()
                .map(|styles| styles.to_vec())
                .unwrap_or_default();
        }
        let (owned, theme) = (text.clone(), theme.clone());
        let job = cx.background_executor().spawn({
            let theme = theme.clone();
            async move { colouring.work_once(&owned, &theme) }
        });
        let (view, text_now) = (view.downgrade(), text.clone());
        let task = cx.spawn(async move |cx| {
            let styles = job.await;
            view.update(cx, |this, cx| {
                if let Some(coloured) = this.coloured.borrow_mut().get_mut(&key)
                    && coloured.text == text_now
                {
                    coloured.styles = Some(Arc::new(styles));
                }
                cx.notify();
            })
            .ok();
        });
        // (Those this frame drew stay, however many.)
        let mut coloured = self.coloured.borrow_mut();
        if coloured.len() >= COLOURED_KEPT
            && !coloured.contains_key(&key)
            && let Some(oldest) = coloured
                .iter()
                .filter(|(_, coloured)| coloured.used.get() < frame)
                .min_by_key(|(_, coloured)| coloured.used.get())
                .map(|(key, _)| *key)
        {
            coloured.remove(&oldest);
        }
        coloured.insert(
            key,
            Coloured {
                text: text.clone(),
                colouring,
                theme,
                used: Cell::new(frame),
                styles: None,
                _task: task,
            },
        );
        Vec::new()
    }

    /// Returns the full `text` of `place` if the reader expanded it or the
    /// preview otherwise.
    pub(super) fn shown_part(&self, id: u64, place: Place, text: &Arc<str>) -> SharedString {
        if self.unfolded(id, place) && unfolds(text) {
            SharedString::from(text.clone())
        } else {
            preview(text).0.into()
        }
    }

    /// Returns the width of the current call details and the rem size once
    /// the list width and fonts are known.
    fn drawing_details_width(&self) -> Option<(f32, f32)> {
        let m = self.metrics.as_ref()?;
        let width = self.list_width.get();
        let inner = self
            .rows
            .get(self.drawing_row.get())
            .is_some_and(|row| row.rail != Rail::No);
        (width > 0.).then(|| (details_width(width, inner, m.rem), m.rem))
    }

    /// Draws monospaced `text` for `place` in entry `id` with the width and
    /// line number gutter specified by `room` ([`super::wrap`]). Uses `ink`
    /// and `styles` for syntax colours and muted file line numbers and
    /// highlights Find matches.
    #[allow(clippy::too_many_arguments)]
    fn mono_text(
        &self,
        key: (&'static str, u64),
        id: u64,
        place: Place,
        text: SharedString,
        (width, numbers): (Option<f32>, usize),
        ink: Ink,
        styles: Vec<(std::ops::Range<usize>, HighlightStyle)>,
        cx: &App,
    ) -> AnyElement {
        let plan = self.plan(id, place, &text, width, numbers, cx);
        self.marked_soft(key, id, place, text, ink, styles, plan, cx)
    }

    /// Draws muted call results below the script. In Full (`full`), each
    /// call shows ✓ or ✗ with the outcome or "…" while running. Lines are
    /// shortened to fit except that failed calls show in full.
    ///
    /// Other views summarize successful calls in one line and give each
    /// failure its own line with ✗ on the right. The lines follow call
    /// order.
    fn run_calls(&self, id: u64, calls: &arko::remote::Calls, full: bool, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let ink = Ink::on(muted, theme.background);
        let size = f32::from(theme.mono_font_size);
        let advance = self
            .metrics
            .as_ref()
            .map_or(size * 0.6, |m| m.mono.advance());
        let mark_style = |color: Hsla| HighlightStyle {
            color: Some(color),
            ..HighlightStyle::default()
        };
        // Find searches the lines whole, and each draws as it fits, with
        // its matches from those of all of them.
        let (text, ranges) = code_run::calls_text(calls, full);
        let marks = self.marks(id, Place::Calls, &text, ink, cx);
        let line_of =
            |n: usize,
             fitted: &code_run::Fitted,
             styles: Vec<(std::ops::Range<usize>, HighlightStyle)>| {
                self.marked_fitted(
                    ("run-call-text", (id as usize) << 16 | n),
                    id,
                    Place::Calls,
                    (&marks, ranges[n].clone(), n),
                    fitted,
                    styles,
                )
            };
        // Where Find landed in the lines, if it did.
        let current = self.current_in(id, Place::Calls);
        let lines: Vec<AnyElement> = if full {
            // Each line starts with a dot. The text starts one column in so
            // wrapped failures align with the words. Other lines fit the
            // available space on the rail.
            let room = self
                .metrics
                .as_ref()
                .map_or(usize::MAX, |m| self.calls_room(m));
            calls
                .lines
                .iter()
                .enumerate()
                .map(|(n, line)| {
                    let (mark, _) = code_run::after(line);
                    // If truncation would hide part of the current Find
                    // match, the full line wraps instead.
                    let landed = current.as_ref().and_then(|current| {
                        let range = &ranges[n];
                        (range.start <= current.start && current.end <= range.end)
                            .then(|| current.start - range.start..current.end - range.start)
                    });
                    let (fitted, failed) = code_run::shown_line(line, room, landed);
                    let styles = mark
                        .map(|ok| {
                            let glyph = if ok { "✓" } else { "✗" };
                            let at = line.text.len() + " · ".len();
                            let color = if ok { theme.success } else { theme.danger };
                            fitted
                                .shown(at..at + glyph.len())
                                .into_iter()
                                .map(|range| (range, mark_style(color)))
                                .collect()
                        })
                        .unwrap_or_default();
                    let words = line_of(n, &fitted, styles);
                    h_flex()
                        .id(("run-call", n))
                        .w_full()
                        .min_w_0()
                        .items_start()
                        .child(div().flex_none().w(px(2. * advance)).child("·"))
                        .child(if failed {
                            div().flex_1().min_w_0().child(words)
                        } else {
                            cut(div().flex_1()).child(words)
                        })
                        .into_any_element()
                })
                .collect()
        } else {
            code_run::quiet_lines(calls)
                .into_iter()
                .enumerate()
                .map(|(n, line)| match line {
                    code_run::QuietLine::Summary(summary) => cut(div().w_full())
                        .id(("run-summary", n))
                        .child(line_of(n, &code_run::Fitted::of(summary), Vec::new()))
                        .into_any_element(),
                    code_run::QuietLine::Failed(failed) => h_flex()
                        .id(("run-failed", n))
                        .w_full()
                        .items_start()
                        .gap(rems(AFTER))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_color(theme.foreground)
                                .child(line_of(n, &code_run::Fitted::of(failed), Vec::new())),
                        )
                        .child(div().flex_none().text_color(theme.danger).child("✗"))
                        .into_any_element(),
                })
                .collect()
        };
        v_flex()
            .id(("run-calls", id))
            .test_support()
            .w_full()
            .code_font(theme)
            .text_size(theme.mono_font_size)
            .text_color(muted)
            .children(lines)
            .into_any_element()
    }

    /// Draws the command strip on the card. Each command in a chain gets a
    /// separate row starting with `$`. A timeline connects successive `$`
    /// markers without touching them.
    fn timeline(&self, id: u64, command: &Arc<str>, cx: &App) -> AnyElement {
        use super::find::Place;
        let theme = cx.theme();
        let size = f32::from(theme.mono_font_size);
        let (line, advance) = self
            .metrics
            .as_ref()
            .map_or((size * super::height::LINE_HEIGHT, size * 0.6), |m| {
                (m.line_mono, m.mono.advance())
            });
        let parts = chain(command);
        let count = parts.len();
        let rule = theme.muted_foreground.opacity(TIMELINE_ALPHA);
        // 2 px wide, as the `$`'s stem is, and centred under it.
        let x = (advance / 2. - 1.).round();
        let (above, below) = timeline_gaps(line, size);
        let rows: Vec<Div> = parts
            .into_iter()
            .enumerate()
            .map(|(at, part)| {
                let (first, last) = (at == 0, at + 1 == count);
                let gutter = div()
                    .flex_none()
                    .relative()
                    .w(px(2. * advance))
                    .child("$")
                    .when(!first, |this| {
                        this.child(
                            div()
                                .absolute()
                                .left(px(x))
                                .top_0()
                                .w(px(2.))
                                .h(px(above))
                                .bg(rule),
                        )
                    })
                    .when(!last, |this| {
                        this.child(
                            div()
                                .absolute()
                                .left(px(x))
                                .top(px(below))
                                .bottom_0()
                                .w(px(2.))
                                .bg(rule),
                        )
                    });
                h_flex()
                    .w_full()
                    .min_w_0()
                    .items_stretch()
                    .child(gutter)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .when(!last, |this| this.pb(px(CHAIN_GAP)))
                            .child(self.marked_part(
                                (SharedString::from(format!("command-{id}")), at),
                                id,
                                Place::Parameters,
                                command,
                                part,
                                Ink::on(theme.muted_foreground, theme.editor_background()),
                                cx,
                            )),
                    )
            })
            .collect();
        v_flex()
            .flex_1()
            .min_w_0()
            .code_font(theme)
            .text_size(theme.mono_font_size)
            .text_color(theme.muted_foreground)
            .children(rows)
            .into_any_element()
    }

    /// Returns the elements after the text of a Quiet row and their
    /// character count. They can show test counts, job status, or updates. A
    /// running call adds its elapsed time and spinner.
    fn row_after(
        &self,
        row: &QuietRow,
        running: Option<&Item>,
        cx: &App,
    ) -> (Vec<AnyElement>, usize) {
        let mut parts = Vec::new();
        let mut chars = 0;
        let words = &row.words;
        if let Some(news) = &words.news {
            let news = format!("({news})");
            chars += news.chars().count() + 1;
            parts.push(
                div()
                    .flex_none()
                    .whitespace_nowrap()
                    .child(trimmed(news))
                    .into_any_element(),
            );
        }
        let mut note: Vec<String> = words.note.iter().cloned().collect();
        // The call count for a code run precedes the running call. The
        // status uses the space after the words and drops trailing parts
        // first.
        note.extend(self.live_shown(row));
        if let Some(running) = running {
            note.push(duration((self.clock)() - running.at));
        }
        if !note.is_empty() {
            let note = format!("· {}", note.join(" · "));
            chars += note.chars().count() + 1;
            parts.push(
                cut(div().flex_none().min_w_0())
                    .when_some(self.widest_after(false), |this, widest| this.max_w(widest))
                    .child(trimmed(note))
                    .into_any_element(),
            );
        }
        if let Some(running) = running.filter(|_| words.running) {
            chars += 3;
            parts.push(
                div()
                    .flex_none()
                    .child(self.spinner(running.id, cx))
                    .into_any_element(),
            );
        }
        (parts, chars)
    }

    /// Returns the latest running call in a Quiet row.
    fn running_call(&self, row: &QuietRow) -> Option<&Item> {
        row.members
            .iter()
            .rev()
            .filter_map(|id| self.item(*id))
            .find(|item| item.kind == Kind::Call && item.status == Some(CallStatus::Running))
    }

    /// Returns the leading parts of [`quiet::Words::live`] that fit after
    /// the words and other content of a Quiet line. Returns an empty list
    /// until the available space can be measured.
    pub(super) fn live_shown(&self, row: &QuietRow) -> Vec<String> {
        if row.words.live.is_empty() {
            return Vec::new();
        }
        let Some((room, m)) = self.line_room(false) else {
            return Vec::new();
        };
        let advance = m.mono.advance();
        let mut left = room - self.row_width(row, room, m);
        let mut shown = Vec::new();
        for part in &row.words.live {
            // (After " · ", and the gap before the note when it starts it.)
            let width = (part.chars().count() + 3) as f32 * advance;
            if width > left {
                break;
            }
            left -= width;
            shown.push(part.clone());
        }
        shown
    }

    /// Returns whether a Quiet line truncates its text in `room` pixels. If
    /// so, expanding it shows the original call.
    pub(super) fn row_cut(&self, row: &QuietRow, room: f32, m: &Metrics) -> bool {
        self.row_width(row, room, m) > room
    }

    /// How wide a Quiet row's line is with its words whole, in a line
    /// `room` pixels wide, without how it runs ([`Self::live_shown`]).
    fn row_width(&self, row: &QuietRow, room: f32, m: &Metrics) -> f32 {
        let words = &row.words;
        let advance = m.mono.advance();
        let mut after = 0.;
        if let Some(news) = &words.news {
            after += (news.chars().count() + 2) as f32 * advance + GAP * m.rem;
        }
        let mut note = words
            .note
            .as_deref()
            .map_or(0, |note| note.chars().count() + 2);
        let running = self.running_call(row);
        if let Some(running) = running {
            note += duration((self.clock)() - running.at).chars().count() + 3;
        }
        if note > 0 {
            after += (note as f32 * advance).min(after_room(room, m)) + GAP * m.rem;
        }
        if running.is_some() && words.running {
            after += 0.75 * m.rem + GAP * m.rem;
        }
        if words.failed {
            after += advance + GAP * m.rem;
        }
        for id in &row.members {
            if let Some(item) = self.item(*id).filter(|item| item.kind == Kind::Call) {
                after += self.action_width(item, self.job_line(item).as_ref(), m);
            }
        }
        words.text.chars().count() as f32 * advance + after + GAP * m.rem
    }

    /// Draws a Quiet row with a marker and a summary truncated to fit. The
    /// status, job progress, and elapsed time of the running call stay
    /// intact. A single ✗ on the right indicates a failure. Running calls
    /// offer actions such as Move to background and Stop. Images appear
    /// below the row.
    ///
    /// Opening a single-call row shows the call's details and content on the
    /// rail. If the summary was cut short, the original call comes first. A
    /// group expands into separate rows on the rail for each call and the
    /// thoughts between calls.
    fn group(&self, first: u64, view: &Entity<Self>, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let Some(row) = self.quiet.get(&first) else {
            return div().into_any_element();
        };
        let calls: Vec<&Item> = row
            .members
            .iter()
            .filter_map(|id| self.item(*id))
            .filter(|item| item.kind == Kind::Call)
            .collect();
        let running = self.running_call(row);
        let (after, _) = self.row_after(row, running, cx);
        let cut = self
            .line_room(false)
            .is_some_and(|(room, m)| self.row_cut(row, room, m));
        let opens = row.opens || cut;
        let open = opens && self.group_open(first);
        let words = &row.words;
        let color = if words.muted {
            theme.muted_foreground
        } else {
            theme.foreground
        };
        let failed = words.failed.then(|| {
            div()
                .whitespace_nowrap()
                .text_color(theme.danger)
                .child(trimmed("✗"))
                .into_any_element()
        });
        let content = work_line(
            self.marker(("group-mark", first), Marker::of(opens, open), cx),
            None,
            div()
                .text_color(color)
                .child(self.marked_line(
                    first,
                    Place::Row,
                    words.text.clone(),
                    call_line_ink(color, theme),
                    cx,
                ))
                .into_any_element(),
            after,
            failed,
        )
        .code_font(theme)
        .text_size(theme.mono_font_size)
        .text_color(theme.muted_foreground)
        .into_any_element();
        // What its calls offer while they or their jobs run.
        let actions: Vec<AnyElement> = calls
            .iter()
            .filter_map(|item| self.call_action(item, self.job_line(item).as_ref(), view))
            .collect();
        let toggle_view = view.downgrade();
        let header = Disclosure {
            id: ("group-toggle", first).into(),
            open,
            label: words.said().into(),
            inert: !opens,
            content,
            on_toggle: Rc::new(move |_, cx| {
                toggle_view
                    .update(cx, |this, cx| this.toggle_group(first, cx))
                    .ok();
            }),
        };
        // The images its calls' tools returned, under its line. (A row of
        // several open shows them under each call.)
        let images = (!(open && row.merged))
            .then(|| {
                let tiles: Vec<AnyElement> = calls
                    .iter()
                    .filter_map(|item| self.thumbnails(item, view, cx))
                    .collect();
                (!tiles.is_empty()).then(|| {
                    v_flex()
                        .pl(rems(WORDS))
                        .pt_1()
                        .gap_2()
                        .children(tiles)
                        .into_any_element()
                })
            })
            .flatten();
        let held = (open && !row.merged).then(|| {
            let item = calls.first().copied();
            let whole = item
                .filter(|item| cut && !strip_says_it(item))
                .map(|item| item.text.trim().to_string());
            on_rail(
                self.call_details(first, false, whole, false, view, cx),
                theme,
            )
        });
        v_flex()
            .w_full()
            .child(
                h_flex()
                    .id(("group-row", first))
                    .test_support()
                    .w_full()
                    .min_w_0()
                    .gap_1()
                    .child(div().flex_1().min_w_0().child(header))
                    .children(
                        actions
                            .into_iter()
                            .map(|action| div().flex_none().child(action)),
                    ),
            )
            .children(images)
            .children(held)
            .into_any_element()
    }

    /// Shows a single line in Messages with the turn's total calls,
    /// failures, and running status. Expanding it shows the work in Quiet
    /// format below the line starting with the first thought.
    fn count(&self, first: u64, view: &Entity<Self>, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let count = self.counts.get(&first).cloned().unwrap_or_default();
        let open = self.counts_open.contains(&first);
        let words = plural(count.calls, "tool call", "tool calls");
        let mut after = Vec::new();
        if count.failed > 0 {
            after.push(
                h_flex()
                    .flex_none()
                    .gap(rems(AFTER))
                    .whitespace_nowrap()
                    .child(trimmed("·"))
                    .child(
                        div()
                            .text_color(theme.danger)
                            .child(trimmed(format!("{} failed", count.failed))),
                    )
                    .into_any_element(),
            );
        }
        if count.running > 0 {
            after.push(
                div()
                    .flex_none()
                    .whitespace_nowrap()
                    .child(trimmed("· running"))
                    .into_any_element(),
            );
        }
        let content = work_line(
            self.marker(("count-mark", first), Marker::of(true, open), cx),
            None,
            div()
                .text_color(theme.foreground)
                .child(trimmed(words.clone()))
                .into_any_element(),
            after,
            None,
        )
        .code_font(theme)
        .text_size(theme.mono_font_size)
        .text_color(theme.muted_foreground)
        .into_any_element();
        let view = view.downgrade();
        div()
            .id(("count", first))
            .test_support()
            .child(Disclosure {
                id: ("count-toggle", first).into(),
                open,
                label: words.into(),
                inert: false,
                content,
                on_toggle: Rc::new(move |_, cx| {
                    view.update(cx, |this, cx| this.toggle_count(first, cx))
                        .ok();
                }),
            })
            .into_any_element()
    }

    /// The images an item shows (the user's attachments, what a tool
    /// returned), as tiles of a fixed size, so a row's height doesn't change
    /// when an image is decoded. Each is scaled down on a background thread
    /// through the transcript's image cache.
    fn thumbnails(&self, item: &Item, view: &Entity<Self>, cx: &App) -> Option<AnyElement> {
        if item.images.is_empty() {
            return None;
        }
        let theme = cx.theme();
        let entry = item.id;
        Some(
            h_flex()
                .flex_wrap()
                .gap_2()
                .children(item.images.iter().map(|image| {
                    let view = view.downgrade();
                    let id = image.id;
                    Thumbnail {
                        id: ("image", id).into(),
                        image: self.image(id),
                        cache: self.image_cache.clone(),
                        caption: super::image_caption(&image.label, image.bytes).into(),
                        on_open: Rc::new(move |window, cx| {
                            view.update(cx, |this, cx| this.open_image(entry, id, window, cx))
                                .ok();
                        }),
                    }
                    .into_any_element()
                }))
                .text_color(theme.muted_foreground)
                .into_any_element(),
        )
    }

    /// Returns whether a call line names its agent. It does in another
    /// agent's transcript. A worker's own view shows the ID in the header.
    /// Notices keep the worker ID before the text ("r2 failed (…)").
    pub(super) fn names_agent(&self, item: &Item) -> bool {
        !self.model.filter().owns(item)
    }

    /// Returns the worker ID for a notice. In the main transcript Arko also
    /// names the parent worker ("r2 (under r1)"). A stop notice already
    /// identifies the worker. The worker's own transcript omits the
    /// redundant label.
    pub(super) fn agent_label(&self, item: &Item) -> String {
        let parent = matches!(self.model.filter(), AgentFilter::Main)
            .then(|| {
                item.parent.as_deref().or_else(|| {
                    self.model
                        .worker(&item.agent)
                        .and_then(|worker| worker.parent.as_deref())
                })
            })
            .flatten();
        match parent {
            Some(parent) => format!("{} (under {parent})", item.agent),
            None => item.agent.clone(),
        }
    }

    /// Builds a question card. Its heading ("Arko asked 2 questions") opens
    /// the answer panel for unresolved questions. Those appear only in the
    /// panel. The card records each settled question and its outcome.
    /// Answers from the panel appear in a user bubble below the card.
    fn questions(&self, id: u64, view: &Entity<Self>, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let Some(item) = self.item(id) else {
            return div().into_any_element();
        };
        let questions = item.questions.as_deref().unwrap_or_default();
        let open = questions.iter().any(|question| question.state.is_open());
        let view = view.downgrade();
        let line = h_flex()
            .id(("question-line", id))
            .test_support()
            .gap_1()
            .text_sm()
            .text_color(theme.muted_foreground)
            .child(Icon::new(Lucide::MessageCircleQuestionMark).xsmall())
            .child(item.text.clone())
            .when(open, |this| {
                this.role(Role::Button)
                    .cursor_pointer()
                    .hover(|style| style.text_color(theme.foreground))
                    .managed_tooltip(|window, cx| {
                        Tooltip::new("Answer")
                            .action(&crate::questions::AnswerQuestions, None)
                            .build(window, cx)
                    })
                    .on_click(move |_, _, cx| {
                        view.update(cx, |_, cx| cx.emit(TranscriptEvent::OpenQuestions(id)))
                            .ok();
                    })
            });
        let muted = theme.muted_foreground;
        let record = questions.iter().enumerate().filter_map(|(n, question)| {
            if question.state.is_open() {
                return None;
            }
            // The user's own answer is in the bubble under the card.
            let outcome = crate::questions::record_outcome(&question.state);
            Some(
                h_flex()
                    .id(("question", id * 8 + n as u64))
                    .test_support()
                    .items_baseline()
                    .gap_1p5()
                    .pt_2()
                    .when_some(question.number, |this, number| {
                        // At least a rem, so the texts line up.
                        this.child(
                            div()
                                .flex_none()
                                .min_w(rems(1.))
                                .text_color(muted)
                                .child(format!("{number}.")),
                        )
                    })
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .id(("question-text", id * 8 + n as u64))
                                    .test_support()
                                    .child(self.marked(
                                        ("question-words", id * 8 + n as u64),
                                        id,
                                        Place::Question(n, QuestionPart::Words),
                                        crate::questions::text(question),
                                        Ink::new(theme.foreground),
                                        cx,
                                    )),
                            )
                            .children(outcome.map(|outcome| {
                                div()
                                    .id(("question-outcome", id * 8 + n as u64))
                                    .test_support()
                                    .text_sm()
                                    .text_color(muted)
                                    .child(self.marked(
                                        ("question-outcome-words", id * 8 + n as u64),
                                        id,
                                        Place::Question(n, QuestionPart::Outcome),
                                        outcome,
                                        Ink::new(muted),
                                        cx,
                                    ))
                            })),
                    ),
            )
        });
        // Panel answers appear in a user message bubble with the same tag as
        // typed answers. When questions are numbered, each answer keeps the
        // corresponding number.
        let answers: Vec<AnyElement> = questions
            .iter()
            .enumerate()
            .filter_map(|(n, question)| {
                let answer = crate::questions::answer(&question.state)?;
                Some(
                    h_flex()
                        .id(("answer", id * 8 + n as u64))
                        .test_support()
                        // The number and the words are in the same font, so
                        // their first lines line up.
                        .items_start()
                        .gap_1p5()
                        .when_some(question.number, |this, number| {
                            this.child(
                                div()
                                    .id(("answer-number", id * 8 + n as u64))
                                    .test_support()
                                    .flex_none()
                                    .min_w(rems(1.))
                                    .text_color(muted)
                                    .child(format!("{number}.")),
                            )
                        })
                        .child(
                            div()
                                .id(("answer-text", id * 8 + n as u64))
                                .test_support()
                                .min_w_0()
                                .child(self.marked(
                                    ("answer-words", id * 8 + n as u64),
                                    id,
                                    Place::Answer(n),
                                    answer.to_string(),
                                    Ink::on(theme.foreground, bubble_color(theme)),
                                    cx,
                                )),
                        )
                        .into_any_element(),
                )
            })
            .collect();
        let answers = (!answers.is_empty()).then(|| {
            let bubble = bubble(false, theme)
                .id(("question-answers", id))
                .test_support()
                .child(div().text_xs().text_color(muted).child(ANSWER_TAG))
                .children(answers);
            at_right(bubble, None).pt(rems(ANSWERS_GAP))
        });
        // Once any question settles, the card uses the same subdued box as
        // the answer panel. Its line becomes the heading of the record.
        let settled = questions.iter().any(|question| !question.state.is_open());
        let card = v_flex()
            .w_full()
            .when(settled, |this| {
                this.p_3()
                    .border_1()
                    .border_color(theme.border)
                    .rounded(theme.radius_lg)
            })
            .child(line)
            .children(record);
        v_flex()
            .w_full()
            .child(card)
            .children(answers)
            .into_any_element()
    }

    fn notice(&self, id: u64, view: &Entity<Self>, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let Some(item) = self.item(id) else {
            return div().into_any_element();
        };
        // Messages hides turn footers. The notice explaining why the turn
        // ended without a reply offers Regenerate instead.
        let regenerate = self.end_line_regenerate(RowKey::Notice(id), view, cx);
        let (color, text_color) = match item.level {
            Some(Level::Error) => (theme.danger, theme.foreground),
            Some(Level::Warn) => (theme.warning, theme.warning),
            _ => (theme.muted_foreground, theme.muted_foreground),
        };
        let icon = notice_icon(item);
        // Its icon in the markers' column, on its first line, and its words
        // after whose it is.
        let line: DefiniteLength = self
            .metrics
            .as_ref()
            .map_or(rems(1.5).into(), |m| px(m.line_sm).into());
        h_flex()
            .relative()
            .w_full()
            .items_start()
            .gap(rems(GAP))
            .text_sm()
            .text_color(text_color)
            .child(
                div()
                    .flex_none()
                    .w(rems(MARKER))
                    .h(line)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(Icon::new(icon).xsmall().text_color(color)),
            )
            .when(!item.is_main(), |this| {
                this.child(
                    div()
                        .flex_none()
                        .h(line)
                        .flex()
                        .items_center()
                        .text_xs()
                        .code_font(theme)
                        .text_color(theme.muted_foreground)
                        .child(self.agent_label(item)),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .when(regenerate.is_some(), |this| this.pr(rems(REGENERATE_ROOM)))
                    .child(self.marked(
                        ("notice-text", id),
                        id,
                        Place::Text,
                        item.text.clone(),
                        Ink::new(text_color),
                        cx,
                    )),
            )
            .when_some(regenerate, |this, regenerate| {
                this.child(div().absolute().top_0().right_0().child(regenerate))
            })
            .into_any_element()
    }

    fn output(&self, id: u64, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let Some(item) = self.item(id) else {
            return div().into_any_element();
        };
        let border = match item.level {
            Some(Level::Error) => theme.danger,
            Some(Level::Warn) => theme.warning,
            _ => theme.border,
        };
        let width = self.metrics.as_ref().and_then(|m| {
            let width = self.list_width.get();
            let inner = self
                .rows
                .get(self.drawing_row.get())
                .is_some_and(|row| row.rail != Rail::No);
            (width > 0.).then(|| output_width(column_width(width, inner, m.rem), m.rem))
        });
        div()
            .w_full()
            .pl_3()
            .border_l_2()
            .border_color(border)
            .code_font(theme)
            .text_size(theme.mono_font_size)
            .child(self.mono_text(
                ("output-text", id),
                id,
                Place::Text,
                SharedString::from(item.text.clone()),
                (width, 0),
                Ink::new(theme.foreground),
                Vec::new(),
                cx,
            ))
            .into_any_element()
    }

    fn turn(&self, id: u64, view: &Entity<Self>, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let Some(item) = self.item(id) else {
            return div().into_any_element();
        };
        let regenerate = self.end_line_regenerate(RowKey::Turn(id), view, cx);
        div()
            .relative()
            .w_full()
            .text_xs()
            .text_color(theme.muted_foreground)
            // Align the footer with the start of the reply text.
            .child(
                div()
                    .id(("turn-text", id))
                    .test_support()
                    .truncate()
                    .when(regenerate.is_some(), |this| this.pr(rems(REGENERATE_ROOM)))
                    .child(self.marked_plain(
                        id,
                        Place::Text,
                        item.text.clone(),
                        Ink::new(theme.muted_foreground),
                        cx,
                    )),
            )
            // Over the line, centred on it, so the line keeps its height.
            .when_some(regenerate, |this, regenerate| {
                this.child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .right_0()
                        .flex()
                        .items_center()
                        .child(regenerate),
                )
            })
            .into_any_element()
    }

    /// Regenerate on the last line of a turn that ended without a reply
    /// (its footer, or the notice that says why), when row `key` is it.
    fn end_line_regenerate(
        &self,
        key: RowKey,
        view: &Entity<Self>,
        cx: &App,
    ) -> Option<AnyElement> {
        if !self.offers_regenerate(key) {
            return None;
        }
        let id = key.entry();
        let muted = cx.theme().muted_foreground;
        let view = view.downgrade();
        Some(
            HoverActions {
                id: ("end-actions", id).into(),
                shown: self.hovered == Some(id),
                build: Box::new(move |shown| {
                    regenerate_button(id, REGENERATE_HINT, false, shown, muted, view)
                        .into_any_element()
                }),
            }
            .into_any_element(),
        )
    }

    /// Returns whether row `key` offers Regenerate. It appears in the
    /// actions for the latest reply or on the last line of a turn that ended
    /// without a reply.
    pub(super) fn offers_regenerate(&self, key: RowKey) -> bool {
        match key {
            RowKey::Actions(id) => {
                self.model.last_reply() == Some(id)
                    && matches!(self.model.filter(), AgentFilter::Main)
            }
            RowKey::Turn(_) | RowKey::Notice(_) => self.regenerate_end() == Some(key),
            _ => false,
        }
    }

    /// Returns the last row of the latest user message's turn if it ended
    /// without a reply and nothing is running. This is the footer or, in
    /// Messages, the notice explaining why the turn ended. Messages hides
    /// footers.
    pub(super) fn regenerate_end(&self) -> Option<RowKey> {
        if !matches!(self.model.filter(), AgentFilter::Main) {
            return None;
        }
        let message = self.model.regenerable_message()?;
        let turn = self.item(message)?.turn;
        // The latest message's turn occupies the last rows.
        self.rows
            .iter()
            .rev()
            .map(|row| row.key)
            .take_while(|key| *key != RowKey::User(message))
            .find(|key| {
                matches!(key, RowKey::Turn(_) | RowKey::Notice(_))
                    && self
                        .item(key.entry())
                        .is_some_and(|item| item.is_main() && item.turn == turn)
            })
    }

    fn worker(&self, id: u64, view: &Entity<Self>, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let Some(item) = self.item(id) else {
            return div().into_any_element();
        };
        let worker_id = item.worker.clone().unwrap_or_default();
        let summary = self.model.worker(&worker_id);
        let title = summary
            .map(|summary| summary.title.clone())
            .filter(|title| !title.is_empty())
            .unwrap_or_else(|| item.text.clone());
        let now = (self.clock)();
        // Once available, show the worker's profile or the model and effort
        // if they differ from the defaults.
        let setup = summary.and_then(|summary| crate::workers::card_setup(summary, &self.usual));
        // The skills and servers it was narrowed to, in full on hover.
        let narrowed = summary.and_then(crate::workers::narrowed_sentence);
        let state: AnyElement = match summary.map(|summary| summary.state) {
            Some(WorkerState::Running) => {
                let elapsed = summary
                    .and_then(|summary| summary.started_at)
                    .map(|started| duration(now - started))
                    .unwrap_or_default();
                h_flex()
                    .gap_1()
                    .child(self.spinner(id, cx))
                    .child(elapsed)
                    .into_any_element()
            }
            Some(WorkerState::Queued) => "Queued".into_any_element(),
            Some(WorkerState::Finished) => "Finished".into_any_element(),
            Some(WorkerState::Failed) => div()
                .text_color(theme.danger)
                .child("Failed")
                .into_any_element(),
            Some(WorkerState::Stopped) => "Stopped".into_any_element(),
            // No summary yet, or a state a later arko adds.
            _ => div().into_any_element(),
        };
        let open: SharedString = worker_id.clone().into();
        let view = view.downgrade();
        let title = self.marked_plain(id, Place::Text, title, worker_title_ink(theme), cx);
        let card = Button::new(("worker-card", id))
            .outline()
            .small()
            .w_full()
            .tooltip("Open in the workers panel")
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .gap_2()
                    .child(Icon::new(Lucide::Bot).small().flex_none())
                    .child(
                        div()
                            .flex_none()
                            .code_font(theme)
                            .text_size(theme.mono_font_size)
                            .child(worker_id),
                    )
                    .child(div().flex_1().min_w_0().truncate().text_left().child(title))
                    // The title gives way first, and then the setup.
                    .children(setup.map(|setup| {
                        div()
                            .id(("worker-setup", id))
                            .test_support()
                            .flex_shrink(1.)
                            .min_w_0()
                            .max_w(rems(14.))
                            .truncate()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .when_some(narrowed.clone(), |this, narrowed| {
                                this.managed_tooltip(move |window, cx| {
                                    Tooltip::new(narrowed.clone()).build(window, cx)
                                })
                            })
                            .child(setup)
                    }))
                    .child(
                        div()
                            .flex_none()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(state),
                    ),
            )
            .on_click(move |_, _, cx| {
                let open = open.clone();
                view.update(cx, |this, cx| this.open_worker(open, cx)).ok();
            });
        div()
            .id(("worker-row", id))
            .test_support()
            .child(card)
            .into_any_element()
    }
}

/// Shows a command's whole output in a dialog, as a list that lays out only
/// the lines on screen, coloured as `syntax` says.
fn open_output(
    title: SharedString,
    text: Arc<str>,
    syntax: Option<Syntax>,
    window: &mut Window,
    cx: &mut App,
) {
    open_output_at(title, text, None, syntax, window, cx);
}

/// The syntax highlighting for a complete text in `language`. File lines
/// have a line number gutter `numbers` columns wide. Code runs have none.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Syntax {
    pub language: &'static str,
    pub numbers: usize,
}

/// Returns the syntax highlighting for `place` if the call contains code or
/// file lines in its output.
pub(super) fn syntax_of(entry: &super::model::Entry, place: Place) -> Option<Syntax> {
    match place {
        Place::Code => code_run::code(entry).map(|_| Syntax {
            language: "javascript",
            numbers: 0,
        }),
        Place::Output => {
            let result = entry.result.as_ref()?;
            if !matches!(result.content, Some(ContentKind::Lines | ContentKind::Diff)) {
                return None;
            }
            let language = code_run::language_of(result.language.as_deref()?)?;
            Some(Syntax {
                language,
                numbers: output_look(entry).0,
            })
        }
        _ => None,
    }
}

/// Opens the full command output in a dialog at byte range `at`. Marks that
/// Find match and colours the output according to `syntax`.
pub(super) fn open_output_at(
    title: SharedString,
    text: Arc<str>,
    at: Option<std::ops::Range<usize>>,
    syntax: Option<Syntax>,
    window: &mut Window,
    cx: &mut App,
) {
    let viewer = cx.new(|cx| OutputViewer::new(text, at, syntax, cx));
    window.open_dialog(cx, move |dialog, _, _| {
        let viewer = viewer.clone();
        dialog
            .title(title.clone())
            .w(px(760.))
            .content(move |content, _, _| content.child(viewer.clone()))
    });
}

/// The maximum text size the viewer highlights. Highlighting runs on a
/// separate thread and takes about 2.7 s per MiB in a debug build (0.4 s for
/// 64 KiB). Larger files stay plain to avoid occupying a core for seconds.
const COLOURED_BYTES: usize = 1024 * 1024;

/// A long output, one row per line.
struct OutputViewer {
    text: Arc<str>,
    lines: Vec<std::ops::Range<usize>>,
    list: ListState,
    /// The bytes of a match it opened at, marked.
    marked: Option<std::ops::Range<usize>>,
    /// Its colours, in order, once they're worked out.
    styles: Vec<(std::ops::Range<usize>, HighlightStyle)>,
    /// How it's coloured, and the highlighting the colours were worked out
    /// in, so another theme's colours it again.
    syntax: Option<Syntax>,
    coloured_in: Option<Arc<gpui_kit::component::highlighter::HighlightTheme>>,
    _colouring: Option<Task<()>>,
}

impl OutputViewer {
    fn new(
        text: Arc<str>,
        at: Option<std::ops::Range<usize>>,
        syntax: Option<Syntax>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut lines = Vec::new();
        let mut start = 0;
        for line in text.split_inclusive('\n') {
            let end = start + line.len();
            lines.push(start..start + line.trim_end_matches(['\n', '\r']).len());
            start = end;
        }
        let list = ListState::new(lines.len(), ListAlignment::Top, px(400.));
        // A few lines above the match show where it is.
        if let Some(at) = &at
            && let Some(line) = lines.iter().position(|line| at.start <= line.end)
        {
            list.scroll_to(ListOffset {
                item_ix: line.saturating_sub(3),
                offset_in_item: px(0.),
            });
        }
        let mut viewer = Self {
            text,
            lines,
            list,
            marked: at,
            styles: Vec::new(),
            syntax,
            coloured_in: None,
            _colouring: None,
        };
        viewer.colour(cx);
        viewer
    }

    /// Works its colours out in the theme's highlighting, unless they are
    /// already. They're worked out off the window's thread, and the text
    /// keeps the colours it has (plain at first) until they come.
    fn colour(&mut self, cx: &mut Context<Self>) {
        let Some(syntax) = self.syntax.filter(|_| self.text.len() <= COLOURED_BYTES) else {
            return;
        };
        let theme = cx.theme().highlight_theme.clone();
        if self
            .coloured_in
            .as_ref()
            .is_some_and(|coloured| Arc::ptr_eq(coloured, &theme))
        {
            return;
        }
        self.coloured_in = Some(theme.clone());
        let text = self.text.clone();
        let styles = cx.background_spawn(async move {
            if syntax.numbers > 0 {
                code_run::lines_styles(&text, syntax.numbers, syntax.language, &theme)
            } else {
                code_run::styles_in(&text, syntax.language, &theme)
            }
        });
        self._colouring = Some(cx.spawn(async move |this, cx| {
            let styles = styles.await;
            this.update(cx, |this, cx| {
                this.styles = styles;
                cx.notify();
            })
            .ok();
        }));
    }

    /// The colours of `line` of the text, from its start.
    fn line_styles(
        &self,
        line: std::ops::Range<usize>,
    ) -> Vec<(std::ops::Range<usize>, HighlightStyle)> {
        let first = self
            .styles
            .partition_point(|(range, _)| range.end <= line.start);
        self.styles[first..]
            .iter()
            .take_while(|(range, _)| range.start < line.end)
            .filter_map(|(range, style)| {
                let start = range.start.max(line.start);
                let end = range.end.min(line.end);
                (start < end).then(|| (start - line.start..end - line.start, *style))
            })
            .collect()
    }

    /// Returns the shared output for Copy all instead of copying it every
    /// frame.
    fn copy_value(&self) -> SharedString {
        self.text.clone().into()
    }
}

impl Render for OutputViewer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.colour(cx);
        let theme = cx.theme();
        let viewer = cx.entity().downgrade();
        v_flex()
            .gap_2()
            .child(
                div()
                    .id("output-lines")
                    .test_support()
                    .h(rems(28.))
                    .w_full()
                    .rounded(theme.radius)
                    .bg(theme.muted)
                    .code_font(theme)
                    .text_size(theme.mono_font_size)
                    .child(
                        list(self.list.clone(), move |ix, _, cx| {
                            let Some(viewer) = viewer.upgrade() else {
                                return div().into_any_element();
                            };
                            let viewer = viewer.read(cx);
                            let range = viewer.lines.get(ix).cloned().unwrap_or_default();
                            let line = viewer
                                .text
                                .get(range.clone())
                                .unwrap_or_default()
                                .to_string();
                            // The match it opened at, on its line.
                            let marked = viewer
                                .marked
                                .clone()
                                .filter(|at| {
                                    at.start < range.end.max(range.start + 1)
                                        && at.end > range.start
                                })
                                .map(|at| {
                                    at.start.max(range.start) - range.start
                                        ..at.end.min(range.end) - range.start
                                });
                            let styles = viewer.line_styles(range.clone());
                            // (The line it opened at stays selectable.)
                            let styles = match marked {
                                Some(marked) if line.get(marked.clone()).is_some() => {
                                    let (_, strong) = super::find::match_colors(cx);
                                    let hit = HighlightStyle {
                                        background_color: Some(strong),
                                        ..HighlightStyle::default()
                                    };
                                    let mut styles =
                                        super::find::around(styles, &[(marked.clone(), hit)]);
                                    styles.push((marked, hit));
                                    styles.sort_by_key(|(range, _)| range.start);
                                    styles
                                }
                                _ => styles,
                            };
                            let text = SelectableText::new(("output-line", ix as u64), line);
                            let text = if styles.is_empty() {
                                text
                            } else {
                                text.highlights(styles)
                            };
                            div().px_2().child(text).into_any_element()
                        })
                        .size_full(),
                    ),
            )
            .child(
                h_flex().justify_end().child(
                    Clipboard::new("copy-output")
                        .tooltip("Copy all")
                        .value(self.copy_value()),
                ),
            )
    }
}

/// A notice's icon, by its level. The line that opens a turn Arko started
/// for news (a worker's report, a job that finished, a monitor's alert)
/// has an inbox, so it stands apart from notices about how a turn goes.
fn notice_icon(item: &Item) -> Lucide {
    match item.level {
        Some(Level::Error) => Lucide::CircleX,
        Some(Level::Warn) => Lucide::TriangleAlert,
        _ if item.opens_turn => Lucide::Inbox,
        _ => Lucide::Info,
    }
}

/// A focusable button that toggles the details of a line and reports the
/// expanded state to assistive technology. It matches the line height.
/// Padding extends past the line edges to keep the marker in its column.
#[derive(IntoElement)]
struct Disclosure {
    id: ElementId,
    open: bool,
    /// What it's called, read by assistive technology.
    label: SharedString,
    content: AnyElement,
    /// Whether the disclosure has nothing to reveal. Only the content
    /// appears in its usual position.
    inert: bool,
    on_toggle: Callback,
}

impl RenderOnce for Disclosure {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let focus = window
            .use_keyed_state(self.id.clone(), cx, |_, cx| {
                cx.focus_handle().tab_stop(true)
            })
            .read(cx)
            .clone();
        let theme = cx.theme();
        let [_, hover] = disclosure_fills(theme);
        let ring = theme.ring;
        // The inset is the extra-small button padding minus the focus ring
        // border.
        let inset = window.rem_size() * 0.25;
        let sized = |this: Div| {
            this.h(rems(LINE))
                .mx(-inset)
                .min_w_0()
                .flex()
                .items_center()
                .px(inset - px(1.))
                .text_xs()
                .border_1()
                .border_color(transparent_black())
        };
        if self.inert {
            return sized(div()).child(self.content).into_any_element();
        }
        sized(div())
            .id(self.id)
            .role(Role::Button)
            .aria_expanded(self.open)
            .aria_label(self.label)
            .test_support()
            .track_focus(&focus)
            .rounded(theme.radius)
            .hover(move |this| this.bg(hover))
            .focus_visible(move |this| this.border_color(ring))
            .child(self.content)
            // A click, or Enter or Space while it has the focus.
            .on_click(move |_, window, cx| (self.on_toggle)(window, cx))
            .into_any_element()
    }
}

/// Returns the colours for a call line and adjacent failure in a
/// [`Disclosure`] with text colour `text`.
pub(super) fn call_line_ink(text: Hsla, theme: &Theme) -> Ink {
    Ink::in_control(text, disclosure_fills(theme))
}

/// Returns the label colours of the outline button that displays a worker
/// card title.
pub(super) fn worker_title_ink(theme: &Theme) -> Ink {
    Ink::in_control(theme.button_foreground, outline_button_fills(theme))
}

/// Returns the normal and hover fills of a [`Disclosure`]. It's transparent
/// until hovered, then uses the ghost button hover fill.
pub(super) fn disclosure_fills(theme: &Theme) -> [Hsla; 2] {
    let hover = if theme.is_dark() {
        theme.accent.opacity(0.5)
    } else {
        theme.accent
    };
    [transparent_black(), hover]
}

/// Returns the normal and hover fills behind the label of a GPUI Kit outline
/// button.
pub(super) fn outline_button_fills(theme: &Theme) -> [Hsla; 2] {
    [
        theme.input_background(),
        theme.input.mix_oklab(theme.transparent, 0.5),
    ]
}

/// Returns the menu label for switching between a formatted reply and its
/// Markdown source. `shown` indicates whether the source is visible.
pub(super) fn source_label(shown: bool) -> &'static str {
    if shown {
        "View formatted"
    } else {
        "View source"
    }
}

/// Actions visible on hover over the entry or while an action has focus.
/// Hidden actions reserve their space to prevent layout shifts and stay out
/// of the Tab order.
#[derive(IntoElement)]
struct HoverActions {
    id: ElementId,
    /// Whether the pointer is over the entry.
    shown: bool,
    /// Builds the actions, as Tab stops when they show.
    build: Box<dyn FnOnce(bool) -> AnyElement>,
}

impl RenderOnce for HoverActions {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let focus = window
            .use_keyed_state(self.id.clone(), cx, |_, cx| cx.focus_handle())
            .read(cx)
            .clone();
        let shown = self.shown || focus.contains_focused(window, cx);
        div()
            .id(self.id)
            .test_support()
            .track_focus(&focus)
            .opacity(if shown { 1. } else { 0. })
            .child((self.build)(shown))
    }
}

/// Builds a bubble for a user message or answers from the answer panel.
/// Until the agent reads a note (`pending`), the bubble has an outline and
/// muted text.
fn bubble(pending: bool, theme: &Theme) -> Div {
    v_flex()
        .min_w_0()
        .gap_1()
        .px_3()
        .py_2()
        .rounded(theme.radius)
        .map(|this| {
            if pending {
                this.border_1()
                    .border_color(theme.border)
                    .text_color(theme.muted_foreground)
            } else {
                this.bg(bubble_color(theme)).text_color(theme.foreground)
            }
        })
}

/// Aligns `bubble` with the right edge of the column and places `below`
/// under it at the same edge. The bubble fits its text up to half the
/// column. As the column narrows, the left margin shrinks first to preserve
/// a comfortable line length. A very narrow column lets the bubble take the
/// full width.
fn at_right(bubble: impl IntoElement, below: Option<AnyElement>) -> Div {
    h_flex()
        .w_full()
        .items_start()
        .child(
            div()
                .flex_grow(1000.)
                .flex_basis(px(0.))
                .max_w(relative(0.5)),
        )
        .child(
            v_flex()
                .flex_grow(1.)
                .flex_basis(rems(USER_BUBBLE_WIDTH))
                .min_w_0()
                .items_end()
                .gap_1()
                .child(h_flex().w_full().justify_end().child(bubble))
                .children(below),
        )
}

/// Returns the larger of half the reading column and a comfortable line
/// width in pixels. The bubble never exceeds the full `column` width.
fn bubble_width(column: f32, rem: f32) -> f32 {
    column.min((column * 0.5).max(USER_BUBBLE_WIDTH * rem))
}

/// The fraction of the distance from background to text colour used to
/// distinguish a user bubble. Light themes use a larger fraction because the
/// same step is less visible on a light background.
const BUBBLE_STEP_DARK: f32 = 0.09;
const BUBBLE_STEP_LIGHT: f32 = 0.13;

/// Tints the theme background toward its text colour to give the user bubble
/// a colour from the same palette.
pub(super) fn bubble_color(theme: &Theme) -> Hsla {
    let step = if theme.is_dark() {
        BUBBLE_STEP_DARK
    } else {
        BUBBLE_STEP_LIGHT
    };
    blend(theme.background, theme.foreground, step)
}

/// Interpolates from `from` toward `to` by `amount` in each sRGB channel to
/// preserve the hue of greys and tints.
fn blend(from: Hsla, to: Hsla, amount: f32) -> Hsla {
    let (from, to) = (from.to_rgb(), to.to_rgb());
    let mix = |a: f32, b: f32| a + (b - a) * amount;
    Rgba {
        r: mix(from.r, to.r),
        g: mix(from.g, to.g),
        b: mix(from.b, to.b),
        a: from.a,
    }
    .into()
}

/// Builds the Regenerate button for entry `id`. It asks for confirmation and
/// then resends the latest user message.
fn regenerate_button(
    id: u64,
    tooltip: &'static str,
    disabled: bool,
    shown: bool,
    color: Hsla,
    view: WeakEntity<TranscriptView>,
) -> impl IntoElement {
    div().id(("regenerate", id)).test_support().child(
        Button::new("button")
            .ghost()
            .xsmall()
            .icon(Icon::new(Lucide::RotateCcw))
            .text_color(color)
            .tab_stop(shown)
            .disabled(disabled)
            .tooltip(tooltip)
            .accessibility_label("Regenerate")
            .on_click(move |_, _, cx| {
                view.update(cx, |this, cx| this.change(TranscriptEvent::Regenerate, cx))
                    .ok();
            }),
    )
}

/// The thumbnail size in rem. Up to four fit in the reading column.
pub(super) const THUMBNAIL: (f32, f32) = (10., 7.5);

/// What a click on a thumbnail or a toggle does.
type Callback = Rc<dyn Fn(&mut Window, &mut App)>;

/// A row image displayed as a tile. Clicking the tile or pressing Enter
/// while it has focus opens the image viewer. Focus returns to the tile when
/// the viewer closes.
#[derive(IntoElement)]
struct Thumbnail {
    id: ElementId,
    /// `None` when the session's store no longer keeps the image.
    image: Option<Arc<Image>>,
    cache: Entity<LruImageCache>,
    caption: SharedString,
    on_open: Callback,
}

impl RenderOnce for Thumbnail {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let focus = window
            .use_keyed_state(self.id.clone(), cx, |_, cx| {
                cx.focus_handle().tab_stop(true)
            })
            .read(cx)
            .clone();
        let theme = cx.theme();
        let caption = self.caption.clone();
        let name: SharedString = format!("Open image {}", self.caption).into();
        let click_focus = focus.clone();
        div()
            .id(self.id)
            .role(Role::Button)
            .aria_label(name)
            .test_support()
            .track_focus(&focus)
            .flex_none()
            .w(rems(THUMBNAIL.0))
            .h(rems(THUMBNAIL.1))
            .flex()
            .items_center()
            .justify_center()
            .overflow_hidden()
            .rounded(theme.radius)
            .border_1()
            .border_color(theme.border)
            .bg(theme.muted)
            // Ringed only while the keyboard is in use.
            .focus_visible(|this| this.border_color(theme.ring))
            .managed_tooltip(move |window, cx| Tooltip::new(caption.clone()).build(window, cx))
            .map(|this| match self.image {
                Some(image) => {
                    // The tile size for decoding depends on the rem (UI font
                    // size and zoom). The cache applies the screen scale.
                    let rem = window.rem_size();
                    let fit = size(rem * THUMBNAIL.0, rem * THUMBNAIL.1);
                    let source = LruImageCache::source(&self.cache, image, Some(fit));
                    this.child(img(source).size_full().object_fit(ObjectFit::Contain))
                }
                None => this
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child("Image not kept"),
            })
            // A click, or Enter or Space while it has the focus.
            .on_click(move |_, window, cx| {
                click_focus.focus(window, cx);
                (self.on_open)(window, cx);
            })
    }
}

#[cfg(test)]
mod tests {
    use super::super::find::shown_prefix;
    use super::{
        AgentFilter, CACHE_REFRESHED, Lucide, OutputViewer, PREVIEW_LINE_CHARS, REGENERATE_HINT,
        apply_diff_patch, code_lines, duration, edit_diff, longest_code, message_label, more_lines,
        notice_icon, preview, unfolds, user_tags,
    };
    use arko::remote::{Delivery, Item, Kind, Level, Source};
    use gpui_kit::AppContext as _;
    use std::sync::Arc;

    /// The line that opens a turn Arko started has an inbox, and other
    /// notices their level's icon.
    #[test]
    fn a_turns_opening_line_has_an_icon_of_its_own() {
        let notice = |text: &str, level: Level| Item::new(Kind::Notice, text).level(level);
        let icon = |item: &Item| notice_icon(item).path();
        assert_eq!(
            icon(&notice("r1 reported", Level::Info).opens_turn()),
            Lucide::Inbox.path()
        );
        assert_eq!(
            icon(&notice("Resumed the session.", Level::Info)),
            Lucide::Info.path()
        );
        assert_eq!(
            icon(&notice("rate limited", Level::Warn)),
            Lucide::TriangleAlert.path()
        );
        assert_eq!(
            icon(&notice("The request failed.", Level::Error)),
            Lucide::CircleX.path()
        );
    }

    #[gpui_kit::test]
    fn the_output_dialogs_copy_shares_the_output(cx: &mut gpui_kit::TestAppContext) {
        let text: Arc<str> = "line\n".repeat(100_000).into();
        let viewer = cx.new(|cx| OutputViewer::new(text.clone(), None, None, cx));
        let copy = cx.read(|cx| viewer.read(cx).copy_value());
        assert_eq!(copy.as_ptr(), text.as_ptr());
    }

    /// Show all colours a code run's code and a file's lines, past their
    /// numbers, once their colours come from their own thread, and leaves a
    /// text past its size plain.
    #[gpui_kit::test]
    fn the_output_dialog_keeps_the_codes_colours(cx: &mut gpui_kit::TestAppContext) {
        super::super::tests::start(cx);
        let open = |text: &str, syntax, cx: &mut gpui_kit::TestAppContext| {
            let text: Arc<str> = text.into();
            let viewer = cx.new(|cx| OutputViewer::new(text, None, Some(syntax), cx));
            cx.run_until_parked();
            viewer
        };
        let code = super::Syntax {
            language: "javascript",
            numbers: 0,
        };
        let viewer = open("const a = 1;\nreturn a;", code, cx);
        let first = cx.read(|cx| viewer.read(cx).line_styles(0..12));
        assert!(!first.is_empty());
        let second = cx.read(|cx| viewer.read(cx).line_styles(13..22));
        assert!(
            second.iter().any(|(range, _)| range.start == 0),
            "{second:?}"
        );
        let lines = super::Syntax {
            language: "rust",
            numbers: 2,
        };
        let viewer = open(" 9  fn a() {}\n10  let b = 1;", lines, cx);
        let styles = cx.read(|cx| viewer.read(cx).styles.clone());
        assert!(!styles.is_empty());
        assert!(
            styles.iter().all(|(range, _)| range.start >= 4),
            "{styles:?}"
        );
        let huge = "let a = 1;\n".repeat(super::COLOURED_BYTES / 10);
        let viewer = open(&huge, code, cx);
        assert!(cx.read(|cx| viewer.read(cx).styles.is_empty()));
    }

    /// Show all colours its text again in a theme switched to while it's
    /// open, and the line it opened at, a match marked on it, stays
    /// selectable.
    #[gpui_kit::test]
    fn the_output_dialog_follows_the_theme_and_keeps_its_found_line_selectable(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use gpui_kit::component::ActiveTheme as _;
        use gpui_kit::test::TestWindowExt as _;
        super::super::tests::start(cx);
        let code = super::Syntax {
            language: "javascript",
            numbers: 0,
        };
        let text: Arc<str> = "const a = 1;\nreturn a;".into();
        let options = gpui_kit::WindowOptions {
            window_bounds: Some(gpui_kit::WindowBounds::Windowed(gpui_kit::Bounds {
                origin: gpui_kit::Point::default(),
                size: gpui_kit::size(gpui_kit::px(800.), gpui_kit::px(600.)),
            })),
            ..Default::default()
        };
        let (window, viewer) = cx
            .update(|cx| {
                gpui_kit::open_window(options, cx, |_, cx| {
                    cx.new(|cx| OutputViewer::new(text, Some(13..19), Some(code), cx))
                })
            })
            .unwrap();
        cx.run_until_parked();
        let colours = |cx: &mut gpui_kit::TestAppContext| {
            cx.read(|cx| {
                let viewer = viewer.read(cx);
                let coloured = viewer.coloured_in.clone().unwrap();
                (
                    Arc::ptr_eq(&coloured, &cx.theme().highlight_theme),
                    viewer.styles.clone(),
                )
            })
        };
        let (current, light) = colours(cx);
        assert!(current && !light.is_empty());
        cx.update(|cx| {
            crate::prefs::update(cx, |prefs| {
                prefs.appearance.theme_mode = crate::prefs::ThemeMode::Dark
            })
        });
        cx.run_until_parked();
        cx.update_window(window, |_, window, cx| window.draw(cx).clear(cx))
            .unwrap();
        cx.run_until_parked();
        let (current, dark) = colours(cx);
        assert!(current);
        assert_ne!(light, dark);
        // A drag across both lines selects the one with the match too.
        let selected = cx
            .update_window(window, |_, window, cx| {
                window.draw(cx).clear(cx);
                let list = window.find("output-lines").bounds();
                let from = list.origin + gpui_kit::point(gpui_kit::px(2.), gpui_kit::px(2.));
                let to = list.origin + gpui_kit::point(gpui_kit::px(300.), gpui_kit::px(36.));
                window.drag(from, to, cx);
                gpui_kit::base::TextSelection::selected_text(window, cx)
            })
            .unwrap();
        assert!(selected.contains("return a"), "{selected:?}");
    }

    #[test]
    fn an_edits_diff_is_numbered_from_the_line_it_changed() {
        let mut item = Item::new(Kind::Call, "edit src/a.rs");
        item.tool = Some("edit_file".into());
        item.parameters =
            Some(r#"{"new_string":"b\nc\n","old_string":"b\n","path":"src/a.rs"}"#.into());
        let diff = edit_diff(&item).unwrap();
        assert!(
            diff.to_unified().contains("@@ -1,1 +1,2 @@"),
            "{}",
            diff.to_unified()
        );
        item.output = Some("Edited src/a.rs at lines 40-41: ...".into());
        let diff = edit_diff(&item).unwrap();
        assert!(
            diff.to_unified().contains("@@ -40,1 +40,2 @@"),
            "{}",
            diff.to_unified()
        );
        assert_eq!((diff.added_lines(), diff.removed_lines()), (1, 0));
    }

    #[test]
    fn durations_read_as_people_say_them() {
        assert_eq!(duration(0), "0 s");
        assert_eq!(duration(12_400), "12 s");
        assert_eq!(duration(65_000), "1 m 5 s");
        assert_eq!(duration(7_380_000), "2 h 3 m");
    }

    #[test]
    fn the_longest_code_block_counts_inside_lists_and_quotes() {
        let code: String = (0..50).map(|n| format!("   let x{n} = {n};\n")).collect();
        let list = format!("1. Run this:\n\n   ```rust\n{code}   ```\n2. Done.\n");
        assert_eq!(longest_code(&list), 50);
        let quote = "> ```\n> a\n> b\n> ```\n> text";
        assert_eq!(longest_code(quote), 2);
        // A block still streaming counts what came.
        assert_eq!(longest_code("- step\n\n  ~~~~\n  a\n  ```\n  b\n"), 3);
        assert_eq!(longest_code("no code here"), 0);
    }

    #[test]
    fn a_preview_shows_forty_lines_of_at_most_500_characters() {
        let long = "x".repeat(300_000);
        let (shown, more) = preview(&long);
        assert!(more);
        assert_eq!(shown.chars().count(), 501);
        let many: String = (0..100).map(|n| format!("line {n}\n")).collect();
        let (shown, more) = preview(&many);
        assert_eq!((shown.lines().count(), more), (40, true));
        assert_eq!(more_lines(&many).as_deref(), Some("… 60 more lines"));
        // A single extra line appears in full rather than behind an expand
        // button.
        let one_more: String = (0..41).map(|n| format!("line {n}\n")).collect();
        assert_eq!(preview(&one_more), (one_more.trim_end().to_string(), false));
        assert_eq!(&one_more[..shown_prefix(&one_more)], one_more);
        let two_more: String = (0..42).map(|n| format!("line {n}\n")).collect();
        assert_eq!(more_lines(&two_more).as_deref(), Some("… 2 more lines"));
        let thousands: String = (0..1300).map(|n| format!("line {n}\n")).collect();
        assert_eq!(
            more_lines(&thousands).as_deref(),
            Some("… 1,260 more lines")
        );
    }

    /// A text unfolds in place up to 2,500 lines.
    #[test]
    fn a_text_unfolds_in_place_up_to_2500_lines() {
        let lines = |count: usize| -> String { (0..count).map(|n| format!("{n}\n")).collect() };
        assert!(unfolds(&lines(2_500)));
        assert!(unfolds(lines(2_500).trim_end()));
        assert!(!unfolds(&lines(2_501)));
    }

    /// Checks that a truncated line ends the preview. The rest of that line
    /// and later lines stay hidden. Find counts only the displayed text as
    /// visible.
    #[test]
    fn a_cut_line_ends_the_preview_and_its_door_opens_the_rest() {
        let first = format!("{}tail.", "x".repeat(PREVIEW_LINE_CHARS));
        let text = format!("{first}\n\nSecond paragraph.");
        let (shown, more) = preview(&text);
        assert_eq!(shown, format!("{}…", "x".repeat(PREVIEW_LINE_CHARS)));
        assert!(more);
        assert_eq!(more_lines(&text).as_deref(), Some("… 3 more lines"));
        assert_eq!(&text[..shown_prefix(&text)], shown.trim_end_matches('…'));
        assert_eq!(more_lines(&first).as_deref(), Some("… 1 more line"));
        assert_eq!(preview("a\nb"), ("a\nb".to_string(), false));
        assert_eq!(more_lines("a\nb"), None);
    }

    #[test]
    fn an_apply_diff_call_shows_its_patch() {
        let mut item = Item::new(Kind::Call, "edit a.rs");
        item.tool = Some("apply_diff".into());
        item.parameters = Some(
            r#"{"diff":"<<<<<<< SEARCH\na\n=======\nb\n>>>>>>> REPLACE","path":"a.rs"}"#.into(),
        );
        assert_eq!(
            apply_diff_patch(&item).as_deref(),
            Some("<<<<<<< SEARCH\na\n=======\nb\n>>>>>>> REPLACE")
        );
    }

    #[test]
    fn code_lines_leave_out_the_fences() {
        assert_eq!(code_lines("```rust\nfn a() {}\nfn b() {}\n```\n"), 2);
        assert_eq!(code_lines("```rust\nfn a() {}\nfn b() {}"), 2);
        assert_eq!(code_lines("    indented\n    code\n"), 2);
    }

    /// Checks the shared tooltip for Regenerate in the reply actions and on
    /// the last line of a turn.
    #[test]
    fn the_regenerate_buttons_share_their_words() {
        assert_eq!(REGENERATE_HINT, "Send your last message again");
        assert_eq!(CACHE_REFRESHED, "Cache refreshed");
    }

    /// The line over a message says who sent it to an agent, and in the
    /// main transcript whose a worker's message to the user is. The worker's
    /// own transcript and the main agent's messages need none.
    #[test]
    fn a_message_says_whose_it_is() {
        let message = |agent: &str, from: Option<&str>| {
            let mut item = Item::new(Kind::Message, "Found it.").agent(agent);
            item.from = from.map(str::to_string);
            item
        };
        let main = AgentFilter::Main;
        let own = AgentFilter::Worker("r3".into());
        let label = |filter, item| message_label(filter, &item);
        assert_eq!(
            label(&main, message("r3", None)).as_deref(),
            Some("r3 to you")
        );
        assert_eq!(label(&own, message("r3", None)), None);
        assert_eq!(label(&main, message("main", None)), None);
        assert_eq!(
            label(&own, message("r3", Some("main"))).as_deref(),
            Some("From the lead")
        );
        assert_eq!(
            label(&own, message("r3", Some("r1"))).as_deref(),
            Some("From r1")
        );
        let text = Item::new(Kind::Text, "Found it.").agent("r3");
        assert_eq!(label(&main, text), None);
    }

    #[test]
    fn a_message_is_tagged_by_what_became_of_it() {
        let tags = |delivery, pending, source| {
            let mut item = Item::new(Kind::User, "Hello.");
            item.delivery = delivery;
            item.pending = pending;
            item.source = source;
            user_tags(&item)
        };
        // A note the agent hasn't read is "Pending" alone, and a message
        // like any other once it has.
        assert_eq!(tags(Some(Delivery::Note), true, None), ["Pending"]);
        assert!(tags(Some(Delivery::Note), false, None).is_empty());
        assert_eq!(tags(Some(Delivery::Answer), false, None), ["Answer"]);
        assert_eq!(tags(Some(Delivery::Queued), false, None), ["Queued"]);
        // A command shows its slash, and a turn is the usual.
        assert!(tags(Some(Delivery::Command), false, None).is_empty());
        assert!(tags(Some(Delivery::Turn), false, None).is_empty());
        assert_eq!(
            tags(Some(Delivery::Note), true, Some(Source::Web)),
            ["Pending", "From the web page"]
        );
    }
}
