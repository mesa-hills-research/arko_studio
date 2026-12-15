//! Displays the agent's JavaScript for `run_code` with syntax highlighting
//! on the editor background. The transcript shows the results of the
//! script's calls below the code.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

use arko::remote::{CallLine, CallStatus, Calls, Item};
use gpui_kit::base::input::HighlightStyleResolver as _;
use gpui_kit::component::Rope;
use gpui_kit::component::highlighter::{HighlightTheme, Language, SyntaxHighlighter};
use gpui_kit::{HighlightStyle, SharedString};

use super::model::Entry;

/// The language GPUI Kit uses to highlight the script with Mesquite's
/// grammar.
pub(super) const LANGUAGE: &str = "javascript";

/// The number of scripts with cached highlighting per thread.
const KEPT_CODES: usize = 64;

/// Returns the complete script once Arko has sent it.
pub(super) fn code(entry: &Entry) -> Option<Arc<str>> {
    let code = entry.code.as_ref()?;
    let text = code
        .whole
        .clone()
        .unwrap_or_else(|| code.text.as_str().into());
    (!text.trim().is_empty()).then_some(text)
}

/// Returns the calls Arko records for a code run.
pub(super) fn calls(item: &Item) -> Option<&Calls> {
    item.act.as_ref()?.calls.as_ref()
}

/// Returns whether any lines appear below the script. Full (`full`) shows a
/// line per call. Other views show the summary and one line per failure.
pub(super) fn calls_show(calls: &Calls, full: bool) -> bool {
    if full {
        !calls.lines.is_empty()
    } else {
        !calls.summary.is_empty() || calls.lines.iter().any(|line| !line.failed.is_empty())
    }
}

/// A line of call output in Quiet. The summary takes the place of the first
/// successful call in the sequence. Failed and refused calls each get a
/// separate line ("Couldn’t read a.rs · refused").
pub(super) enum QuietLine<'a> {
    Summary(&'a str),
    Failed(&'a str),
}

/// Returns the call lines for Quiet in display order ([`QuietLine`]).
pub(super) fn quiet_lines(calls: &Calls) -> Vec<QuietLine<'_>> {
    let mut summed = calls.summary.is_empty();
    let mut lines = Vec::new();
    for line in &calls.lines {
        if !line.failed.is_empty() {
            lines.push(QuietLine::Failed(&line.failed));
        } else if line.status != CallStatus::Running && !summed {
            lines.push(QuietLine::Summary(&calls.summary));
            summed = true;
        }
    }
    if !summed {
        lines.push(QuietLine::Summary(&calls.summary));
    }
    lines
}

/// Returns the status and outcome for the end of a Full call line. The line
/// shows ✓ or ✗ with the outcome or "…" while the call runs.
pub(super) fn after(line: &CallLine) -> (Option<bool>, String) {
    match line.status {
        CallStatus::Running => (None, "…".into()),
        CallStatus::Failed => (Some(false), line.outcome.trim().to_string()),
        _ => (Some(true), line.outcome.trim().to_string()),
    }
}

/// Non-overlapping ranges of syntax colours for a theme.
type Styles = Arc<Vec<(Range<usize>, HighlightStyle)>>;

/// The cache key combines language, source text, and theme identity. An
/// edited theme keeps its name when reloaded, so the key uses the theme
/// itself.
type CodeKey = (&'static str, Arc<str>, usize);

thread_local! {
    /// Highlighting for recently displayed code. The cache retains each
    /// theme to prevent reuse of its address.
    static KEPT: RefCell<HashMap<CodeKey, (Arc<HighlightTheme>, Styles)>> =
        RefCell::new(HashMap::new());
}

/// Returns the highlighting for `code` in `language` and `theme` and caches
/// it for the next frame.
fn kept_styles(code: &Arc<str>, language: &'static str, theme: &Arc<HighlightTheme>) -> Styles {
    let key = (language, code.clone(), Arc::as_ptr(theme) as usize);
    if let Some(styles) =
        KEPT.with(|kept| kept.borrow().get(&key).map(|(_, styles)| styles.clone()))
    {
        return styles;
    }
    let styles = worked_styles(code, language, theme);
    KEPT.with(|kept| {
        let mut kept = kept.borrow_mut();
        if kept.len() >= KEPT_CODES {
            kept.clear();
        }
        kept.insert(key, (theme.clone(), styles.clone()));
    });
    styles
}

/// Computes the highlighting for `code` in `language` from scratch.
fn worked_styles(code: &str, language: &'static str, theme: &HighlightTheme) -> Styles {
    let mut highlighter = SyntaxHighlighter::new(language);
    highlighter.update(None, &Rope::from_str(code), None);
    let names = highlighter.highlight_names(&(0..code.len()));
    Arc::new(resolve(code, &names, theme))
}

/// Highlights `code` in `language` without caching the result here. The
/// caller caches the colours elsewhere.
pub(super) fn styles_once(
    code: &str,
    language: &'static str,
    theme: &HighlightTheme,
) -> Vec<(Range<usize>, HighlightStyle)> {
    Arc::unwrap_or_clone(worked_styles(code, language, theme))
}

/// Resolves highlight `names` for `code` in `theme` into non-overlapping
/// ranges. Later names take precedence over earlier ones. A single pass in
/// order tracks only the names covering the current span. Few names are
/// active at once because they nest.
fn resolve(
    code: &str,
    names: &[(Range<usize>, SharedString)],
    theme: &HighlightTheme,
) -> Vec<(Range<usize>, HighlightStyle)> {
    let len = code.len();
    let styled: Vec<(Range<usize>, HighlightStyle)> = names
        .iter()
        .filter_map(|(range, name)| {
            let range = range.start.min(len)..range.end.min(len);
            (!range.is_empty())
                .then(|| theme.style(name).map(|style| (range, style)))
                .flatten()
        })
        .collect();
    let mut bounds: Vec<usize> = styled
        .iter()
        .flat_map(|(range, _)| [range.start, range.end])
        .collect();
    bounds.sort_unstable();
    bounds.dedup();
    let mut by_start: Vec<usize> = (0..styled.len()).collect();
    by_start.sort_by_key(|&ix| styled[ix].0.start);
    let mut next = 0;
    let mut active: Vec<usize> = Vec::new();
    let mut styles: Vec<(Range<usize>, HighlightStyle)> = Vec::new();
    for pair in bounds.windows(2) {
        let segment = pair[0]..pair[1];
        active.retain(|&ix| styled[ix].0.end > segment.start);
        while let Some(&ix) = by_start.get(next) {
            if styled[ix].0.start > segment.start {
                break;
            }
            if styled[ix].0.end > segment.start {
                active.push(ix);
            }
            next += 1;
        }
        if active.is_empty() || code.get(segment.clone()).is_none() {
            continue;
        }
        // (In the names' order, so a later one covers an earlier one.)
        active.sort_unstable();
        let style = active.iter().fold(HighlightStyle::default(), |style, &ix| {
            style.highlight(styled[ix].1)
        });
        match styles.last_mut() {
            Some((last, last_style)) if last.end == segment.start && *last_style == style => {
                last.end = segment.end;
            }
            _ => styles.push((segment, style)),
        }
    }
    styles
}

/// Highlights `code` as JavaScript in the current theme. The returned ranges
/// don't overlap. Later names take precedence over earlier ones.
pub(super) fn styles(
    code: &Arc<str>,
    theme: &Arc<HighlightTheme>,
) -> Vec<(Range<usize>, HighlightStyle)> {
    styles_in(code, LANGUAGE, theme)
}

/// Returns the highlighting language GPUI Kit associates with `extension`,
/// if any. Arko supplies extensions such as "rs" with file lines.
pub(super) fn language_of(extension: &str) -> Option<&'static str> {
    let language = Language::from_str(&extension.to_ascii_lowercase());
    (language != Language::Plain).then(|| language.name())
}

/// Highlights `code` in `language`. The returned ranges don't overlap. Later
/// names take precedence over earlier ones.
pub(super) fn styles_in(
    code: &Arc<str>,
    language: &'static str,
    theme: &Arc<HighlightTheme>,
) -> Vec<(Range<usize>, HighlightStyle)> {
    kept_styles(code, language, theme).to_vec()
}

/// Highlights file lines together in `language` and maps the colours back to
/// `shown`. Each line starts with `numbers` columns for the line number and
/// any diff marker, then two spaces and the text. Unnumbered lines are notes
/// rather than code.
pub(super) fn lines_styles(
    shown: &str,
    numbers: usize,
    language: &'static str,
    theme: &Arc<HighlightTheme>,
) -> Vec<(Range<usize>, HighlightStyle)> {
    lines_styles_kept(shown, numbers, language, theme, true)
}

/// Computes [`lines_styles`] without caching the result here. The caller
/// caches the colours elsewhere.
pub(super) fn lines_styles_once(
    shown: &str,
    numbers: usize,
    language: &'static str,
    theme: &Arc<HighlightTheme>,
) -> Vec<(Range<usize>, HighlightStyle)> {
    lines_styles_kept(shown, numbers, language, theme, false)
}

fn lines_styles_kept(
    shown: &str,
    numbers: usize,
    language: &'static str,
    theme: &Arc<HighlightTheme>,
    keep: bool,
) -> Vec<(Range<usize>, HighlightStyle)> {
    // Record each line's length and its starting offsets in `shown` and in
    // the code.
    let mut code = String::new();
    let mut places: Vec<(usize, usize, usize)> = Vec::new();
    let mut at = 0;
    for (index, line) in shown.split('\n').enumerate() {
        let numbered = numbers > 0
            && line.get(..numbers).is_some_and(|gutter| {
                gutter
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || b" +-".contains(&byte))
                    && gutter.bytes().any(|byte| byte.is_ascii_digit())
            })
            && line[numbers..].starts_with("  ");
        if index > 0 {
            code.push('\n');
        }
        if numbered {
            let text = &line[numbers + 2..];
            places.push((at + numbers + 2, code.len(), text.len()));
            code.push_str(text);
        }
        at += line.len() + 1;
    }
    if places.is_empty() {
        return Vec::new();
    }
    let code: Arc<str> = code.into();
    let coloured = if keep {
        kept_styles(&code, language, theme)
    } else {
        worked_styles(&code, language, theme)
    };
    let mut styles = Vec::new();
    for (range, style) in coloured.iter() {
        // The lines it covers, from the one it starts in.
        let first = places
            .partition_point(|(_, code_at, len)| code_at + len <= range.start)
            .min(places.len());
        for &(shown_at, code_at, len) in &places[first..] {
            if code_at >= range.end {
                break;
            }
            let start = range.start.max(code_at);
            let end = range.end.min(code_at + len);
            if start < end {
                styles.push((shown_at + start - code_at..shown_at + end - code_at, *style));
            }
        }
    }
    styles
}

/// Returns complete call lines in display order and their ranges in the text
/// searched by Find. Full shows each call ("read a.rs · ✓ 2 lines" or "$
/// cargo test …" while running). Quiet shows the summary and a line for each
/// failure.
pub(super) fn calls_text(calls: &Calls, full: bool) -> (String, Vec<Range<usize>>) {
    let lines: Vec<String> = if full {
        calls
            .lines
            .iter()
            .map(|line| match after(line) {
                (Some(ok), outcome) => {
                    let mark = if ok { "✓" } else { "✗" };
                    format!("{} · {mark} {outcome}", line.text)
                        .trim_end()
                        .to_string()
                }
                (None, outcome) => format!("{} {outcome}", line.text),
            })
            .collect()
    } else {
        quiet_lines(calls)
            .into_iter()
            .map(|line| match line {
                QuietLine::Summary(text) | QuietLine::Failed(text) => text.to_string(),
            })
            .collect()
    };
    let mut text = String::new();
    let mut ranges = Vec::new();
    for line in lines {
        if !text.is_empty() {
            text.push('\n');
        }
        ranges.push(text.len()..text.len() + line.len());
        text.push_str(&line);
    }
    (text, ranges)
}

/// A call line fitted to `room` characters. It includes placeholders for
/// omitted text and tracks where each visible part came from.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Fitted {
    pub text: String,
    /// Ranges copied verbatim into `text` and their starting offsets in the
    /// original line.
    pub parts: Vec<(Range<usize>, usize)>,
}

impl Fitted {
    /// Keeps `text` in full.
    pub fn of(text: &str) -> Self {
        Self::whole(text)
    }

    fn whole(text: &str) -> Self {
        Self {
            text: text.to_string(),
            parts: vec![(0..text.len(), 0)],
        }
    }

    fn push(&mut self, line: &str, from: Range<usize>) {
        let at = self.text.len();
        self.text.push_str(&line[from.clone()]);
        if !from.is_empty() {
            self.parts.push((at..self.text.len(), from.start));
        }
    }

    /// Maps `range` in the original line to ranges in `text`, one per
    /// visible part it intersects.
    pub fn shown(&self, range: Range<usize>) -> Vec<Range<usize>> {
        self.parts
            .iter()
            .filter_map(|(shown, from)| {
                let len = shown.len();
                let start = range.start.max(*from);
                let end = range.end.min(from + len);
                (start < end).then(|| shown.start + start - from..shown.start + end - from)
            })
            .collect()
    }
}

/// Fits a Full call line to `room` characters using Arko's rules
/// ([`quiet::file_fit`], [`quiet::fit`]). The status mark stays visible (✓
/// or "…" while running). Failed calls wrap without truncation.
///
/// For a file, the fit drops whole folders before shortening the name ("read
/// …/a.rs · ✓"). The outcome appears only if the whole name fits. Other
/// lines break at word boundaries and retain a few words before dropping the
/// outcome.
pub(super) fn fit(line: &CallLine, room: usize) -> Fitted {
    use arko::remote::quiet;
    let (mark, outcome) = after(line);
    let words = line.text.as_str();
    let full = match mark {
        Some(ok) => {
            let mark = if ok { "✓" } else { "✗" };
            format!("{words} · {mark} {outcome}").trim_end().to_string()
        }
        None => format!("{words} {outcome}"),
    };
    let chars = |text: &str| text.chars().count();
    if chars(&full) <= room || mark == Some(false) {
        return Fitted::whole(&full);
    }
    // What never gives way after the words, and the outcome's words.
    let fixed = match mark {
        Some(_) => words.len()..words.len() + " · ✓".len(),
        None => words.len()..full.len(),
    };
    let outcome = fixed.end..full.len();
    let (fixed_width, outcome_width) = (chars(&full[fixed.clone()]), chars(&full[outcome.clone()]));
    // Each character of `text` as a cluster one column wide.
    let clusters =
        |text: &str| -> Vec<(String, usize)> { text.chars().map(|c| (c.to_string(), 1)).collect() };
    // The first `count` characters of `text`, from `at` in the line.
    let byte_of = |text: &str, count: usize| {
        text.char_indices()
            .nth(count)
            .map_or(text.len(), |(at, _)| at)
    };
    let mut fitted = Fitted {
        text: String::new(),
        parts: Vec::new(),
    };
    let file = line.path.filter(|(start, end)| {
        start < end
            && *end <= words.len()
            && words.is_char_boundary(*start)
            && words.is_char_boundary(*end)
    });
    let shows_outcome = match file {
        Some((start, end)) => {
            let name_at = words[start..end]
                .rfind('/')
                .map_or(start, |slash| start + slash + 1);
            let (lead, folders, name) =
                (&words[..start], &words[start..name_at], &words[name_at..]);
            let fit = quiet::file_fit(
                chars(lead) + fixed_width,
                outcome_width,
                chars(folders),
                chars(name),
                chars("…/"),
                room,
            );
            fitted.push(&full, 0..start);
            if fit.folders >= chars(folders) {
                fitted.push(&full, start..name_at);
            } else {
                let from = quiet::folders_from(
                    &clusters(folders),
                    fit.folders.saturating_sub(chars("…/")),
                );
                fitted.text.push_str("…/");
                fitted.push(&full, start + byte_of(folders, from)..name_at);
            }
            if fit.name >= chars(name) {
                fitted.push(&full, name_at..words.len());
            } else {
                let kept = quiet::cut_at_word(
                    &clusters(name),
                    fit.name.saturating_sub(1),
                    quiet::WORDS_KEEP,
                );
                fitted.push(&full, name_at..name_at + byte_of(name, kept));
                fitted.text.push('…');
            }
            fit.outcome
        }
        None => {
            let parts: Vec<quiet::Part> = (outcome_width > 0)
                .then_some(quiet::Part {
                    width: outcome_width,
                    keep: quiet::WORDS_KEEP,
                })
                .into_iter()
                .collect();
            let fit = quiet::fit(chars(words), fixed_width, &parts, room);
            if fit.words >= chars(words) {
                fitted.push(&full, 0..words.len());
            } else {
                let kept = quiet::cut_at_word(
                    &clusters(words),
                    fit.words.saturating_sub(1),
                    quiet::WORDS_KEEP,
                );
                fitted.push(&full, 0..byte_of(words, kept));
                fitted.text.push('…');
            }
            fit.parts > 0
        }
    };
    fitted.push(&full, fixed);
    if shows_outcome {
        fitted.push(&full, outcome);
    }
    fitted
}

/// Returns the Full call line fitted to `room` characters ([`fit`]) and
/// whether to wrap it in full. The line wraps for a failed call or if
/// truncation would hide any part of the current Find match (`landed`).
pub(super) fn shown_line(
    line: &CallLine,
    room: usize,
    landed: Option<Range<usize>>,
) -> (Fitted, bool) {
    let fitted = fit(line, room);
    let failed = after(line).0 == Some(false);
    // (A match the fit shows only part of shows whole too.)
    let hides = |landed: Range<usize>| {
        let shown: usize = fitted.shown(landed.clone()).iter().map(Range::len).sum();
        shown < landed.len()
    };
    if !failed && landed.is_some_and(hides) {
        let whole = fit(line, usize::MAX);
        return (whole, true);
    }
    (fitted, failed)
}
