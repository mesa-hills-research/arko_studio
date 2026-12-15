//! Drafts preserve unsent messages when users switch sessions. Typing
//! updates the draft in memory. After a pause, a background thread saves
//! text to `<arko folder>/studio-drafts.json` so it survives restarts.
//! Images stay in memory only until Studio quits.
//!
//! Every window showing a session shares its draft. A window saves the
//! text it displays ([`save`]). Restoring text updates the draft and
//! every window showing that session. A window can't erase text it never
//! received.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui_kit::{App, AppContext as _, BorrowAppContext as _, Global, Task};
use serde::{Deserialize, Serialize};

use crate::composer::{Attached, Outgoing};

/// How long typing pauses before the drafts are written.
pub const SAVE_DELAY: Duration = Duration::from_secs(1);

/// The draft key for a new session without an ID.
pub const NEW_SESSION: &str = "new";

/// Returns the drafts file path in the Arko data folder.
pub fn file(arko: &Path) -> PathBuf {
    arko.join("studio-drafts.json")
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct DraftsFile {
    /// Draft text by session ID or [`NEW_SESSION`].
    drafts: BTreeMap<String, String>,
}

/// A callback that saves the composer's contents as a draft.
type Keeper = Box<dyn Fn(&mut App)>;

/// Every unsent draft.
pub struct Drafts {
    /// Each draft's text for saving to disk.
    drafts: BTreeMap<String, String>,
    /// Each draft's images. They stay in memory only.
    images: BTreeMap<String, Vec<Attached>>,
    /// The last draft each session sent or deleted. Keep it in memory to
    /// prevent a window still showing the draft from restoring it.
    taken: BTreeMap<String, Outgoing>,
    path: Option<PathBuf>,
    changed: bool,
    saving: Option<Task<()>>,
    /// Callbacks that collect drafts before the final save at quit. Each
    /// skips its composer if it's gone.
    keepers: Vec<Keeper>,
}

impl Global for Drafts {}

/// Reads drafts from `path` before startup. Returns an empty collection
/// if none can be read.
pub fn load(path: &Path) -> BTreeMap<String, String> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str::<DraftsFile>(&text).ok())
        .map(|file| file.drafts)
        .unwrap_or_default()
}

/// Stores `drafts` and saves changes to `path`. With no path, keeps the
/// drafts in memory only.
pub fn init(drafts: BTreeMap<String, String>, path: Option<PathBuf>, cx: &mut App) {
    cx.set_global(Drafts {
        drafts,
        images: BTreeMap::new(),
        taken: BTreeMap::new(),
        path,
        changed: false,
        saving: None,
        keepers: Vec::new(),
    });
    cx.on_app_quit(|cx| {
        // Collect recent keystrokes even if the user hasn't paused long
        // enough for the composer to save.
        let keepers = std::mem::take(&mut cx.global_mut::<Drafts>().keepers);
        for keep in &keepers {
            keep(cx);
        }
        let unsaved = unsaved(cx);
        async move {
            if let Some((path, drafts)) = unsaved
                && let Err(error) = write(&path, drafts)
            {
                tracing::error!("couldn't save {} ({error})", path.display());
            }
        }
    })
    .detach();
}

/// Registers `keep` to save a composer's contents in the drafts before
/// the app quits.
pub fn keep_at_quit(keep: impl Fn(&mut App) + 'static, cx: &mut App) {
    cx.global_mut::<Drafts>().keepers.push(Box::new(keep));
}

/// Returns the draft the composer restores for `key` (a session ID or
/// [`NEW_SESSION`]).
pub fn get(key: &str, cx: &App) -> Option<Outgoing> {
    let drafts = cx.global::<Drafts>();
    let text = drafts.drafts.get(key);
    let images = drafts.images.get(key);
    if text.is_none() && images.is_none() {
        return None;
    }
    Some(Outgoing {
        text: text.cloned().unwrap_or_default(),
        images: images.cloned().unwrap_or_default(),
    })
}

/// Stores `draft` under `key`. Saves text on disk when configured and
/// keeps images in memory. Removes a draft with neither text nor images.
pub fn set(key: &str, draft: &Outgoing, cx: &mut App) {
    let text = &draft.text;
    let drafts = cx.global::<Drafts>();
    let same = match drafts.drafts.get(key) {
        Some(kept) => kept == text,
        None => text.trim().is_empty(),
    };
    let images = (!draft.images.is_empty()).then(|| draft.images.clone());
    cx.update_global::<Drafts, _>(|drafts, _| match images {
        Some(images) => {
            drafts.images.insert(key.to_string(), images);
        }
        None => {
            drafts.images.remove(key);
        }
    });
    if same {
        return;
    }
    cx.update_global::<Drafts, _>(|drafts, _| {
        if text.trim().is_empty() {
            drafts.drafts.remove(key);
        } else {
            drafts.drafts.insert(key.to_string(), text.to_string());
        }
        drafts.changed = true;
    });
    schedule_save(cx);
}

/// Saves the window's current `draft` under `key`. `kept` holds the last
/// draft the window loaded, saved, or received back. `sent` holds what a
/// send just took from the window.
///
/// Changed text replaces the stored draft. If the text hasn't changed,
/// the window saves it only when the stored draft is empty and a send or
/// deletion didn't remove that same content.
///
/// An empty draft replaces the stored one only if it matches what the
/// window held or just sent. This prevents a window from erasing another
/// window's text that it never received. If two windows contain different
/// edits, the last to type wins. Another window can still show the text
/// after a resend.
pub fn save(key: &str, draft: &Outgoing, kept: &Outgoing, sent: Option<&Outgoing>, cx: &mut App) {
    let stored = get(key, cx).unwrap_or_default();
    let keeps = if is_empty(draft) {
        same(&stored, kept) || sent.is_some_and(|sent| same(&stored, sent))
    } else if same(draft, kept) {
        let taken = cx.global::<Drafts>().taken.get(key);
        is_empty(&stored) && !taken.is_some_and(|taken| same(taken, draft))
    } else {
        true
    };
    if !keeps {
        return;
    }
    if is_empty(draft) && !is_empty(&stored) {
        cx.global_mut::<Drafts>()
            .taken
            .insert(key.to_string(), stored);
    }
    set(key, draft, cx);
}

/// Restores `back` after a failed send by appending it to the draft for
/// `key` ([`with_back`]).
pub fn give_back(key: &str, back: &Outgoing, cx: &mut App) {
    cx.global_mut::<Drafts>().taken.remove(key);
    let draft = with_back(get(key, cx).unwrap_or_default(), back);
    set(key, &draft, cx);
}

/// Appends the text from `back` to `draft` unless it's already present.
/// Adds any missing images from `back`.
pub fn with_back(mut draft: Outgoing, back: &Outgoing) -> Outgoing {
    // Words joined before are one of the draft's parts between blank lines.
    let parts = format!("\n\n{}\n\n", draft.text.trim());
    if !parts.contains(&format!("\n\n{}\n\n", back.text.trim())) {
        draft.text = joined(&draft.text, &back.text);
    }
    for image in &back.images {
        if !draft.images.iter().any(|kept| kept.is(image)) {
            draft.images.push(image.clone());
        }
    }
    draft
}

/// Checks whether `a` and `b` contain the same text and images.
pub fn same(a: &Outgoing, b: &Outgoing) -> bool {
    a.text == b.text
        && a.images.len() == b.images.len()
        && a.images.iter().zip(&b.images).all(|(a, b)| a.is(b))
}

/// Returns whether `draft` has neither text nor images.
fn is_empty(draft: &Outgoing) -> bool {
    draft.text.trim().is_empty() && draft.images.is_empty()
}

/// Appends `more` to `text` with a blank line between them if both
/// contain words.
fn joined(text: &str, more: &str) -> String {
    match (text.trim().is_empty(), more.trim().is_empty()) {
        (true, _) => more.to_string(),
        (false, true) => text.to_string(),
        (false, false) => format!("{}\n\n{more}", text.trim_end()),
    }
}

/// Saves `text` as the draft for `key` without images.
pub fn set_text(key: &str, text: &str, cx: &mut App) {
    set(
        key,
        &Outgoing {
            text: text.to_string(),
            images: Vec::new(),
        },
        cx,
    );
}

/// Returns the path and drafts to write if they've changed since the last
/// save.
fn unsaved(cx: &App) -> Option<(PathBuf, BTreeMap<String, String>)> {
    let drafts = cx.global::<Drafts>();
    let path = drafts.path.clone()?;
    drafts.changed.then(|| (path, drafts.drafts.clone()))
}

fn write(path: &Path, drafts: BTreeMap<String, String>) -> std::io::Result<()> {
    let text = serde_json::to_string_pretty(&DraftsFile { drafts })?;
    crate::prefs::write_atomically(path, &text)
}

fn schedule_save(cx: &mut App) {
    if cx.global::<Drafts>().path.is_none() {
        return;
    }
    // Replacing the waiting task postpones the save until typing pauses.
    let task = cx.spawn(async move |cx| {
        cx.background_executor().timer(SAVE_DELAY).await;
        let Some((path, drafts)) = cx.update(|cx| {
            let unsaved = unsaved(cx);
            cx.global_mut::<Drafts>().changed = false;
            unsaved
        }) else {
            return;
        };
        // Written as JSON off the UI thread.
        let written = cx
            .background_spawn({
                let path = path.clone();
                async move { write(&path, drafts) }
            })
            .await;
        if let Err(error) = written {
            tracing::error!("couldn't save {} ({error})", path.display());
            cx.update(|cx| cx.global_mut::<Drafts>().changed = true);
        }
    });
    cx.global_mut::<Drafts>().saving = Some(task);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui_kit::test]
    async fn drafts_are_saved_once_after_a_pause(cx: &mut gpui_kit::TestAppContext) {
        let folder = tempfile::tempdir().unwrap();
        let path = file(folder.path());
        cx.update(|cx| init(BTreeMap::new(), Some(path.clone()), cx));
        cx.update(|cx| set_text("s1", "Count the", cx));
        cx.update(|cx| set_text("s1", "Count the pears", cx));
        cx.run_until_parked();
        assert!(!path.exists(), "written before the pause");
        cx.executor().advance_clock(SAVE_DELAY);
        cx.run_until_parked();
        assert_eq!(
            load(&path).get("s1").map(String::as_str),
            Some("Count the pears")
        );
        // An emptied draft is forgotten.
        cx.update(|cx| set_text("s1", "  ", cx));
        cx.executor().advance_clock(SAVE_DELAY);
        cx.run_until_parked();
        assert!(load(&path).is_empty());
        assert!(cx.read(|cx| get("s1", cx)).is_none());
    }

    fn text(text: &str) -> Outgoing {
        Outgoing {
            text: text.into(),
            images: Vec::new(),
        }
    }

    /// Keep the last edit from any window. A window without edits may
    /// fill an empty draft unless a send or delete removed that same
    /// text. A window can clear a draft only if it held the draft or sent
    /// it.
    #[gpui_kit::test]
    fn a_window_keeps_its_words_and_empties_only_its_own(cx: &mut gpui_kit::TestAppContext) {
        cx.update(|cx| init(BTreeMap::new(), None, cx));
        let stored =
            |cx: &mut gpui_kit::TestAppContext| cx.read(|cx| get("s1", cx)).map(|draft| draft.text);
        let keep =
            |cx: &mut gpui_kit::TestAppContext, draft: &str, kept: &str, sent: Option<&str>| {
                let sent = sent.map(text);
                cx.update(|cx| save("s1", &text(draft), &text(kept), sent.as_ref(), cx));
                stored(cx)
            };
        assert_eq!(
            keep(cx, "Count the pears", "", None).as_deref(),
            Some("Count the pears")
        );
        assert_eq!(keep(cx, "Hello", "", None).as_deref(), Some("Hello"));
        // A window that never had this text can leave it alone or send
        // different text.
        assert_eq!(keep(cx, "", "", None).as_deref(), Some("Hello"));
        assert_eq!(keep(cx, "", "", Some("Go on.")).as_deref(), Some("Hello"));
        // The window that held the draft can clear it by sending it.
        assert_eq!(keep(cx, "", "Hello", Some("Hello")), None);
        // Another window can restore a draft it still displays unless the
        // draft has already been sent.
        let pears = Some("Count the pears");
        assert_eq!(
            keep(cx, "Count the pears", "Count the pears", None).as_deref(),
            pears
        );
        assert_eq!(keep(cx, "", "Count the pears", pears), None);
        assert_eq!(keep(cx, "Count the pears", "Count the pears", None), None);
        // Restoring a refused message twice adds only one copy.
        cx.update(|cx| give_back("s1", &text("Go on."), cx));
        cx.update(|cx| give_back("s1", &text("Go on."), cx));
        assert_eq!(stored(cx).as_deref(), Some("Go on."));
        let both = Some("Count the pears\n\nGo on.");
        assert_eq!(
            keep(cx, "Count the pears\n\nGo on.", "Go on.", None).as_deref(),
            both
        );
        // A window showing an unchanged part of the draft preserves the
        // rest.
        assert_eq!(keep(cx, "Go on.", "Go on.", None).as_deref(), both);
        // Other windows still showing the old text can't undo an edit or
        // deletion.
        assert_eq!(keep(cx, "Go on", "Go on.", None).as_deref(), Some("Go on"));
        assert_eq!(keep(cx, "", "Go on", None), None);
        assert_eq!(keep(cx, "Go on", "Go on", None), None);
        // A window with stale text must also preserve newer edits.
        assert_eq!(keep(cx, "Stop.", "", None).as_deref(), Some("Stop."));
        assert_eq!(keep(cx, "Go on", "Go on", None).as_deref(), Some("Stop."));
    }

    /// Append returned words to the existing draft only once.
    #[test]
    fn words_given_back_join_a_draft_once() {
        let back = text("Go on.");
        let with = |draft: &str| with_back(text(draft), &back).text;
        assert_eq!(with(""), "Go on.");
        assert_eq!(with("Count the pears"), "Count the pears\n\nGo on.");
        assert_eq!(
            with("Count the pears\n\nGo on."),
            "Count the pears\n\nGo on."
        );
        assert_eq!(with("Go on. Then stop."), "Go on. Then stop.\n\nGo on.");
    }

    /// Keep draft images in memory alongside the text. Retain image-only
    /// drafts too, but write no images to disk.
    #[gpui_kit::test]
    async fn a_drafts_images_are_kept_in_memory_only(cx: &mut gpui_kit::TestAppContext) {
        let folder = tempfile::tempdir().unwrap();
        let path = file(folder.path());
        cx.update(|cx| init(BTreeMap::new(), Some(path.clone()), cx));
        let image = Attached::new(
            gpui_kit::ImageFormat::Png,
            crate::testing::PNG.to_vec(),
            Some("shot.png".into()),
        );
        let draft = Outgoing {
            text: String::new(),
            images: vec![image.clone()],
        };
        cx.update(|cx| set("s1", &draft, cx));
        cx.executor().advance_clock(SAVE_DELAY);
        cx.run_until_parked();
        let kept = cx.read(|cx| get("s1", cx)).unwrap();
        assert!(kept.text.is_empty());
        assert!(kept.images.len() == 1 && kept.images[0].is(&image));
        assert!(load(&path).is_empty());
        // Emptied, it's forgotten.
        cx.update(|cx| set("s1", &Outgoing::default(), cx));
        assert!(cx.read(|cx| get("s1", cx)).is_none());
    }
}
