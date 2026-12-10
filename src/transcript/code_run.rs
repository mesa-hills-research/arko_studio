//! A code run (`run_code`): the agent's JavaScript, highlighted on the
//! editor's surface, and what the calls its code made did.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

use arko::remote::{CallLine, CallStatus, Calls, Item};
use gpui_kit::base::input::HighlightStyleResolver as _;
use gpui_kit::component::Rope;
use gpui_kit::component::highlighter::{HighlightTheme, SyntaxHighlighter};
use gpui_kit::{HighlightStyle, SharedString};

use super::model::Entry;

/// The language the kit highlights a run's code in (Mesquite's grammar).
const LANGUAGE: &str = "javascript";

/// The highlightings kept, by the code they were made for, for each thread.
const KEPT: usize = 64;

/// A code run's code, whole, once Arko has sent it.
pub(super) fn code(entry: &Entry) -> Option<Arc<str>> {
    let code = entry.code.as_ref()?;
    let text = code
        .whole
        .clone()
        .unwrap_or_else(|| code.text.as_str().into());
    (!text.trim().is_empty()).then_some(text)
}

/// The calls a code run's code made, as Arko counts them on its call.
pub(super) fn calls(item: &Item) -> Option<&Calls> {
    item.act.as_ref()?.calls.as_ref()
}

/// Whether the run's calls show anything under its code: in Full (`full`)
/// each call's line, else what they did and a line for each that failed.
pub(super) fn calls_show(calls: &Calls, full: bool) -> bool {
    if full {
        !calls.lines.is_empty()
    } else {
        !calls.summary.is_empty() || calls.lines.iter().any(|line| !line.failed.is_empty())
    }
}

/// What a call of the code shows in Quiet, in order: the summary stands
/// where the first call that went well ended, and each that failed or was
/// refused has a line of its own ("Couldn’t read a.rs · refused").
pub(super) enum QuietLine<'a> {
    Summary(&'a str),
    Failed(&'a str),
}

/// The lines a run's calls show in Quiet ([`QuietLine`]).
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

/// What a call's line says after its words in Full: ✓ or ✗ and its
/// outcome, or "…" while it runs.
pub(super) fn after(line: &CallLine) -> (Option<bool>, String) {
    match line.status {
        CallStatus::Running => (None, "…".into()),
        CallStatus::Failed => (Some(false), line.outcome.trim().to_string()),
        _ => (Some(true), line.outcome.trim().to_string()),
    }
}

/// The highlight names that cover each stretch of a code.
type Names = Arc<Vec<(Range<usize>, SharedString)>>;

thread_local! {
    static KEPT_NAMES: RefCell<HashMap<Arc<str>, Names>> = RefCell::new(HashMap::new());
}

/// The highlight names of `code` as JavaScript, kept for the next frame.
fn names(code: &Arc<str>) -> Names {
    if let Some(names) = KEPT_NAMES.with(|kept| kept.borrow().get(code).cloned()) {
        return names;
    }
    let mut highlighter = SyntaxHighlighter::new(LANGUAGE);
    highlighter.update(None, &Rope::from_str(code), None);
    let names = Arc::new(highlighter.highlight_names(&(0..code.len())));
    KEPT_NAMES.with(|kept| {
        let mut kept = kept.borrow_mut();
        if kept.len() >= KEPT {
            kept.clear();
        }
        kept.insert(code.clone(), names.clone());
    });
    names
}

/// The colours of `code` as JavaScript in the theme's highlighting, where a
/// later name covers an earlier one it overlaps, in ranges that don't
/// overlap.
pub(super) fn styles(
    code: &Arc<str>,
    theme: &HighlightTheme,
) -> Vec<(Range<usize>, HighlightStyle)> {
    let names = names(code);
    let mut bounds: Vec<usize> = names
        .iter()
        .flat_map(|(range, _)| [range.start, range.end])
        .filter(|at| *at <= code.len())
        .collect();
    bounds.sort_unstable();
    bounds.dedup();
    let mut styles: Vec<(Range<usize>, HighlightStyle)> = Vec::new();
    for pair in bounds.windows(2) {
        let segment = pair[0]..pair[1];
        if code.get(segment.clone()).is_none() {
            continue;
        }
        let mut style = HighlightStyle::default();
        for (range, name) in names.iter() {
            if range.start <= segment.start
                && segment.end <= range.end
                && let Some(named) = theme.style(name)
            {
                style = style.highlight(named);
            }
        }
        if style == HighlightStyle::default() {
            continue;
        }
        match styles.last_mut() {
            Some((last, last_style)) if last.end == segment.start && *last_style == style => {
                last.end = segment.end;
            }
            _ => styles.push((segment, style)),
        }
    }
    styles
}
