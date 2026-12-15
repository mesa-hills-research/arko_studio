//! In agent sessions the composer ranks files by the text after an
//! @-mention. It lists files in the session folder off the UI thread and
//! respects git ignore rules.

use std::path::Path;

/// The maximum number of files to list. In larger trees, users can type
/// the full path of a deeper file.
pub const MAX_FILES: usize = 50_000;

/// The most files and folders listing a folder looks at, to keep the
/// shallowest [`MAX_FILES`] of a larger tree.
const VISITS: usize = 200_000;

/// Lists files under `root` as relative paths with `/` separators.
/// Respects `.gitignore`, `.ignore` and git excludes. Includes hidden
/// files but skips `.git` itself. Keeps the shallowest files in larger
/// trees. This call blocks, so run it off the UI thread.
pub fn list(root: &Path) -> Vec<String> {
    list_within(root, MAX_FILES, VISITS)
}

/// Returns at most `most` files from the first `visits` files and folders
/// under `root`. Prefers shallow paths. Searches hidden folders
/// (`.cache`, `.venv`) after the rest and puts their files last.
fn list_within(root: &Path, most: usize, visits: usize) -> Vec<String> {
    use std::collections::BinaryHeap;
    use std::sync::{Arc, Mutex};
    // Keep the shallowest files seen so far with the first eviction
    // candidate on top.
    let mut kept: BinaryHeap<(bool, usize, String)> = BinaryHeap::new();
    let mut visited = 0;
    let hidden_folders: Arc<Mutex<Vec<std::path::PathBuf>>> = Arc::default();
    let mut walk = |start: &Path, hidden: bool, kept: &mut BinaryHeap<(bool, usize, String)>| {
        let later = hidden_folders.clone();
        let walker = ignore::WalkBuilder::new(start)
            .hidden(false)
            .require_git(false)
            .filter_entry(move |entry| {
                if entry.file_name() == ".git" {
                    return false;
                }
                let folder = entry.file_type().is_some_and(|kind| kind.is_dir());
                let dot = entry.file_name().to_string_lossy().starts_with('.');
                if !hidden && folder && dot && entry.depth() > 0 {
                    if let Ok(mut later) = later.lock() {
                        later.push(entry.path().to_path_buf());
                    }
                    return false;
                }
                true
            })
            .build();
        for entry in walker.filter_map(Result::ok) {
            visited += 1;
            if visited > visits {
                break;
            }
            if !entry.file_type().is_some_and(|kind| kind.is_file()) {
                continue;
            }
            let Ok(relative) = entry.path().strip_prefix(root) else {
                continue;
            };
            let path = relative.to_string_lossy().replace('\\', "/");
            let key = (hidden, depth(&path), path);
            if kept.len() < most {
                kept.push(key);
            } else if kept.peek().is_some_and(|deepest| key < *deepest) {
                kept.pop();
                kept.push(key);
            }
        }
    };
    walk(root, false, &mut kept);
    let later = std::mem::take(
        &mut *hidden_folders
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()),
    );
    for folder in later {
        walk(&folder, true, &mut kept);
    }
    kept.into_sorted_vec()
        .into_iter()
        .map(|(_, _, path)| path)
        .collect()
}

fn depth(path: &str) -> usize {
    path.matches('/').count()
}

/// A folder listing prepared for ranking. Each entry stores a lowercase
/// path and the start of the file name to avoid recomputing them on each
/// keystroke.
#[derive(Debug, Default)]
pub struct Files {
    listed: Vec<Listed>,
}

#[derive(Debug)]
struct Listed {
    path: String,
    /// The path lowercased, for a path all ASCII (its bytes stay where
    /// they were).
    lower: Option<Box<str>>,
    /// Where the file's own name starts.
    name_start: usize,
}

impl Files {
    pub fn new(paths: Vec<String>) -> Self {
        let listed = paths
            .into_iter()
            .map(|path| Listed {
                lower: path.is_ascii().then(|| path.to_ascii_lowercase().into()),
                name_start: path.rfind('/').map_or(0, |slash| slash + 1),
                path,
            })
            .collect();
        Self { listed }
    }

    pub fn len(&self) -> usize {
        self.listed.len()
    }

    pub fn is_empty(&self) -> bool {
        self.listed.is_empty()
    }

    /// Counts files named `name`.
    pub fn named(&self, name: &str) -> usize {
        self.listed
            .iter()
            .filter(|listed| &listed.path[listed.name_start..] == name)
            .count()
    }
}

/// The best matches and the indices of all matching files. A longer query
/// searches only those indices.
#[derive(Debug, Default)]
pub struct Ranking {
    pub ranked: Vec<Ranked>,
    pub matched: Vec<u32>,
}

/// Lowercases `words` for ranking.
pub fn lowercase(words: &str) -> String {
    words.trim().chars().flat_map(char::to_lowercase).collect()
}

/// A file that matches what was typed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ranked {
    pub path: String,
    /// The bytes of `path` that match the typed characters.
    pub positions: Vec<usize>,
    /// Whether the match is strong. The characters are consecutive or
    /// each starts a word.
    pub strong: bool,
}

/// Returns up to `limit` files that contain the characters of `query` in
/// order, ignoring case. Matches in the file name, at word boundaries, and
/// in consecutive positions rank highest. An empty query returns the
/// first files (the shallowest). When `among` is supplied, searches only
/// the matches for the earlier query that this one extends.
pub fn rank(files: &Files, among: Option<&[u32]>, query: &str, limit: usize) -> Ranking {
    let query = lowercase(query);
    if query.is_empty() {
        return Ranking {
            ranked: files
                .listed
                .iter()
                .take(limit)
                .map(|listed| Ranked {
                    path: listed.path.clone(),
                    positions: Vec::new(),
                    strong: false,
                })
                .collect(),
            matched: Vec::new(),
        };
    }
    let query: Vec<char> = query.chars().collect();
    let all = 0..files.listed.len() as u32;
    let indices: Box<dyn Iterator<Item = u32>> = match among {
        Some(among) => Box::new(among.iter().copied()),
        None => Box::new(all),
    };
    // Only the files we display need match positions.
    let mut matched = Vec::new();
    let mut scored: Vec<(i64, u32)> = indices
        .filter_map(|index| {
            let listed = files.listed.get(index as usize)?;
            let (score, _) = score(listed, &query, None)?;
            matched.push(index);
            Some((score, index))
        })
        .collect();
    // Sort by descending score, then path length, then name to keep the
    // order predictable.
    let path = |index: u32| files.listed[index as usize].path.as_str();
    let order = |a: &(i64, u32), b: &(i64, u32)| {
        b.0.cmp(&a.0)
            .then_with(|| path(a.1).len().cmp(&path(b.1).len()))
            .then_with(|| path(a.1).cmp(path(b.1)))
    };
    // Only the best `limit` are put in order.
    if scored.len() > limit && limit > 0 {
        scored.select_nth_unstable_by(limit - 1, order);
        scored.truncate(limit);
    }
    scored.sort_by(order);
    let ranked = scored
        .into_iter()
        .take(limit)
        .map(|(_, index)| {
            let listed = &files.listed[index as usize];
            let mut positions = Vec::with_capacity(query.len());
            let strong =
                score(listed, &query, Some(&mut positions)).is_some_and(|(_, strong)| strong);
            Ranked {
                path: listed.path.clone(),
                positions,
                strong,
            }
        })
        .collect();
    Ranking { ranked, matched }
}

/// How a file's characters matched a query.
#[derive(Default)]
struct Scan {
    count: i64,
    word_starts: i64,
    in_a_row: i64,
    first: Option<usize>,
}

/// Scores a match for the lowercase `query`. Returns `None` unless all
/// characters appear in order. A strong match has consecutive characters
/// or a word start at every match. Records the matching offsets in
/// `positions` if supplied.
fn score(
    listed: &Listed,
    query: &[char],
    mut positions: Option<&mut Vec<usize>>,
) -> Option<(i64, bool)> {
    let name_start = listed.name_start;
    // In the file's own name first, else anywhere in the path.
    let (scan, in_name) = match scan(listed, query, name_start, positions.as_deref_mut()) {
        Some(scan) => (scan, true),
        None => {
            if let Some(positions) = positions.as_deref_mut() {
                positions.clear();
            }
            (scan(listed, query, 0, positions)?, false)
        }
    };
    let mut score = scan.count + 10 * scan.word_starts + 5 * scan.in_a_row;
    // Give initials extra weight when every character starts a word ("pm"
    // for parser/mod).
    if scan.count > 1 && scan.word_starts == scan.count {
        score += 15;
    }
    if in_name {
        score += 10;
        if scan.first == Some(name_start) {
            score += 10;
        }
    }
    score -= (listed.path.len() / 16) as i64;
    let strong = scan.in_a_row + 1 == scan.count || scan.word_starts == scan.count;
    Some((score, strong))
}

/// Finds the earliest match for `query` in the file path starting at byte
/// `from`. Returns `None` unless every character matches in order.
fn scan(
    listed: &Listed,
    query: &[char],
    from: usize,
    mut positions: Option<&mut Vec<usize>>,
) -> Option<Scan> {
    let path = listed.path.as_str();
    let bytes = path.as_bytes();
    let mut scan = Scan::default();
    let mut previous: Option<usize> = None;
    let mut note = |at: usize, scan: &mut Scan| {
        scan.count += 1;
        scan.first.get_or_insert(at);
        let word_start = at == 0
            || matches!(bytes.get(at - 1), Some(b'/' | b'_' | b'-' | b'.' | b' '))
            || (bytes[at].is_ascii_uppercase() && bytes[at - 1].is_ascii_lowercase());
        if word_start {
            scan.word_starts += 1;
        }
        let next_to_previous = previous.is_some_and(|previous| {
            at == previous + path[previous..].chars().next().map_or(1, char::len_utf8)
        });
        if next_to_previous {
            scan.in_a_row += 1;
        }
        previous = Some(at);
        if let Some(positions) = positions.as_deref_mut() {
            positions.push(at);
        }
    };
    // Most paths and queries are ASCII. Compare lowercase bytes without
    // allocating.
    if let Some(lower) = &listed.lower
        && query.iter().all(char::is_ascii)
    {
        let mut wanted = query.iter().map(|character| *character as u8).peekable();
        for (at, byte) in lower.as_bytes()[from..].iter().enumerate() {
            match wanted.peek() {
                Some(next) if next == byte => {
                    note(from + at, &mut scan);
                    wanted.next();
                }
                Some(_) => {}
                None => break,
            }
        }
        return wanted.peek().is_none().then_some(scan);
    }
    let mut wanted = query.iter().peekable();
    for (at, character) in path[from..].char_indices() {
        let Some(next) = wanted.peek() else {
            break;
        };
        if character.to_lowercase().eq(std::iter::once(**next)) {
            note(from + at, &mut scan);
            wanted.next();
        }
    }
    wanted.peek().is_none().then_some(scan)
}

/// Returns the range from the @ to `caret` in `text` and the text typed
/// after the @. A mention must start the text or follow a space, opening
/// bracket, or opening quote. The text after the @ must contain no spaces.
pub fn typed(text: &str, caret: usize) -> Option<(std::ops::Range<usize>, &str)> {
    let before = text.get(..caret)?;
    let at = before.rfind('@')?;
    let typed = &before[at + 1..];
    if typed.chars().any(char::is_whitespace) {
        return None;
    }
    let starts_word = before[..at].chars().next_back().is_none_or(|previous| {
        previous.is_whitespace()
            || matches!(previous, '(' | '[' | '{' | '"' | '\'' | '`' | '“' | '‘')
    });
    starts_word.then_some((at..caret, typed))
}

#[cfg(test)]
mod tests {
    use super::{Files, list, rank, typed};

    fn files(paths: &[&str]) -> Files {
        Files::new(paths.iter().map(|path| path.to_string()).collect())
    }

    fn ranked(files: &Files, query: &str, limit: usize) -> Vec<super::Ranked> {
        rank(files, None, query, limit).ranked
    }

    #[test]
    fn the_folder_lists_what_git_would_see() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        std::fs::create_dir_all(root.join("src/deep")).unwrap();
        std::fs::create_dir_all(root.join("target/debug")).unwrap();
        std::fs::create_dir_all(root.join(".git")).unwrap();
        for file in [
            "Cargo.toml",
            "src/main.rs",
            "src/deep/parse.rs",
            "target/debug/app",
            ".gitignore",
            ".git/HEAD",
            "notes.log",
        ] {
            std::fs::write(root.join(file), "x").unwrap();
        }
        std::fs::write(root.join(".gitignore"), "target/\n*.log\n").unwrap();
        assert_eq!(
            list(root),
            [
                ".gitignore",
                "Cargo.toml",
                "src/main.rs",
                "src/deep/parse.rs"
            ]
        );
    }

    /// Keep the shallowest files if the list fills up. Files in hidden
    /// folders come last.
    #[test]
    fn a_large_folder_keeps_its_shallowest_files() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        for data in ["aaa_data", "bbb_data", "ccc_data"] {
            let deep = root.join(data).join("x/y");
            std::fs::create_dir_all(&deep).unwrap();
            for n in 0..30 {
                std::fs::write(deep.join(format!("{n}.csv")), "x").unwrap();
            }
        }
        std::fs::create_dir_all(root.join(".cache/pip")).unwrap();
        std::fs::create_dir_all(root.join("src")).unwrap();
        for file in [
            "README.md",
            "Cargo.toml",
            "src/main.rs",
            ".cache/pip/a",
            ".env",
        ] {
            std::fs::write(root.join(file), "x").unwrap();
        }
        let listed = super::list_within(root, 6, 10_000);
        assert_eq!(listed.len(), 6);
        for shallow in [".env", "Cargo.toml", "README.md", "src/main.rs"] {
            assert!(
                listed.contains(&shallow.to_string()),
                "{shallow} in {listed:?}"
            );
        }
        assert!(!listed.contains(&".cache/pip/a".to_string()));
        // With space left, include files from hidden folders last.
        let all = super::list_within(root, 1000, 10_000);
        assert_eq!(all.last().map(String::as_str), Some(".cache/pip/a"));
    }

    #[test]
    fn names_rank_above_folders_and_word_starts_above_the_rest() {
        let files = files(&[
            "src/main.rs",
            "src/parser/mod.rs",
            "src/parse.rs",
            "docs/compare.md",
            "tests/parse_tests.rs",
        ]);
        let found: Vec<String> = ranked(&files, "parse", 10)
            .into_iter()
            .map(|ranked| ranked.path)
            .collect();
        assert_eq!(found[0], "src/parse.rs");
        assert_eq!(found[1], "tests/parse_tests.rs");
        assert!(found.contains(&"src/parser/mod.rs".to_string()));
        assert!(!found.contains(&"src/main.rs".to_string()));
        let initials = ranked(&files, "PM", 10);
        assert_eq!(initials[0].path, "src/parser/mod.rs");
        assert_eq!(ranked(&files, "", 2).len(), 2);
        assert_eq!(ranked(&files, "src/pa", 10)[0].path, "src/parse.rs");
    }

    /// Typing on ranks only the files the shorter words matched, and
    /// finds what a full ranking would.
    #[test]
    fn longer_words_rank_among_what_the_shorter_ones_matched() {
        let paths: Vec<String> = (0..2000)
            .map(|n| format!("crates/part_{n}/src/module_{}.rs", n % 37))
            .chain(["src/parser/mod.rs".to_string(), "README.md".to_string()])
            .collect();
        let files = Files::new(paths);
        let first = rank(&files, None, "pa", 50);
        assert!(first.matched.len() < files.len());
        for longer in ["par", "pars", "parse", "parser/m"] {
            let narrowed = rank(&files, Some(&first.matched), longer, 50);
            let full = rank(&files, None, longer, 50);
            assert_eq!(narrowed.ranked, full.ranked, "{longer}");
            assert_eq!(narrowed.matched, full.matched, "{longer}");
        }
    }

    #[test]
    fn a_mention_is_an_at_starting_a_word() {
        assert_eq!(typed("see @src/ma", 11), Some((4..11, "src/ma")));
        assert_eq!(typed("@", 1), Some((0..1, "")));
        assert_eq!(typed("mail me@home", 12), None);
        assert_eq!(typed("@src/main.rs and", 16), None);
        assert_eq!(typed("see @src", 3), None);
        assert_eq!(typed("(@src", 5), Some((1..5, "src")));
        assert_eq!(typed("“@doc", 7), Some((3..7, "doc")));
    }
}
