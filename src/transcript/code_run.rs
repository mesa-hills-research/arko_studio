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

/// The codes whose colours are kept, for each thread.
const KEPT_CODES: usize = 64;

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

/// The colours of a code in a theme, in ranges that don't overlap.
type Styles = Arc<Vec<(Range<usize>, HighlightStyle)>>;

/// A code by its language, its text and the theme's name.
type CodeKey = (&'static str, Arc<str>, String);

thread_local! {
    /// The colours of the codes drawn lately.
    static KEPT: RefCell<HashMap<CodeKey, Styles>> = RefCell::new(HashMap::new());
}

/// The colours of `code` in `language` in `theme`, kept for the next frame.
fn kept_styles(code: &Arc<str>, language: &'static str, theme: &HighlightTheme) -> Styles {
    let key = (language, code.clone(), theme.name.clone());
    if let Some(styles) = KEPT.with(|kept| kept.borrow().get(&key).cloned()) {
        return styles;
    }
    let mut highlighter = SyntaxHighlighter::new(language);
    highlighter.update(None, &Rope::from_str(code), None);
    let names = highlighter.highlight_names(&(0..code.len()));
    let styles = Arc::new(resolve(code, &names, theme));
    KEPT.with(|kept| {
        let mut kept = kept.borrow_mut();
        if kept.len() >= KEPT_CODES {
            kept.clear();
        }
        kept.insert(key, styles.clone());
    });
    styles
}

/// The colours the highlight `names` of `code` take in `theme`, where a
/// later name covers an earlier one it overlaps, in ranges that don't
/// overlap. It goes through the names once in order, keeping those that
/// cover the stretch it is at, which are few as names nest.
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

/// The colours of `code` as JavaScript in the theme's highlighting, where a
/// later name covers an earlier one it overlaps, in ranges that don't
/// overlap.
pub(super) fn styles(
    code: &Arc<str>,
    theme: &HighlightTheme,
) -> Vec<(Range<usize>, HighlightStyle)> {
    styles_in(code, LANGUAGE, theme)
}

/// The language the kit highlights a file whose name ends in `extension`
/// in ("rs", as Arko gives a file's lines), if it has one.
pub(super) fn language_of(extension: &str) -> Option<&'static str> {
    let extension = extension.to_ascii_lowercase();
    let language = KNOWN
        .iter()
        .find(|(_, extensions)| extensions.contains(&extension.as_str()))
        .map(|(language, _)| *language)?;
    gpui_kit::component::highlighter::LanguageRegistry::singleton()
        .language(language)
        .is_some()
        .then_some(language)
}

/// The languages a file's lines are highlighted in, by their extensions.
const KNOWN: &[(&str, &[&str])] = &[
    ("rust", &["rs"]),
    ("python", &["py", "pyi"]),
    ("javascript", &["js", "jsx", "mjs", "cjs"]),
    ("typescript", &["ts", "mts", "cts"]),
    ("tsx", &["tsx"]),
    ("json", &["json", "jsonc", "json5"]),
    ("toml", &["toml"]),
    ("yaml", &["yaml", "yml"]),
    ("bash", &["sh", "bash", "zsh"]),
    ("c", &["c", "h"]),
    ("cpp", &["cpp", "cc", "cxx", "hpp", "hh", "hxx"]),
    ("csharp", &["cs"]),
    ("go", &["go"]),
    ("java", &["java"]),
    ("kotlin", &["kt", "kts"]),
    ("swift", &["swift"]),
    ("ruby", &["rb"]),
    ("php", &["php"]),
    ("lua", &["lua"]),
    ("css", &["css", "scss"]),
    ("html", &["html", "htm"]),
    ("sql", &["sql"]),
    ("markdown", &["md", "mdx"]),
    ("make", &["mk"]),
];

/// The colours of `code` in `language`, where a later name covers an
/// earlier one it overlaps, in ranges that don't overlap.
pub(super) fn styles_in(
    code: &Arc<str>,
    language: &'static str,
    theme: &HighlightTheme,
) -> Vec<(Range<usize>, HighlightStyle)> {
    kept_styles(code, language, theme).to_vec()
}

/// The colours of a file's lines as a content shows them in `shown`, each
/// line its number in `numbers` columns (a diff's mark among them), two
/// spaces and its text, highlighted together in `language`, at their
/// places in `shown`. A line without a number (a note) isn't code.
pub(super) fn lines_styles(
    shown: &str,
    numbers: usize,
    language: &'static str,
    theme: &HighlightTheme,
) -> Vec<(Range<usize>, HighlightStyle)> {
    // Each line's code: where it starts in `shown` and in the code, and how
    // long it is.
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
    let mut styles = Vec::new();
    for (range, style) in kept_styles(&code, language, theme).iter() {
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
