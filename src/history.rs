//! Studio and the terminal app share `history.txt` in the Arko data
//! folder. Messages are stored oldest first. Pressing ↑ in the composer
//! recalls messages sent from either app. Reads and writes run in the
//! background and writes run one at a time.

use std::path::PathBuf;

use gpui_kit::{App, AppContext as _, BorrowAppContext as _, Global};
use tokio::sync::mpsc;

/// The maximum number of messages kept by both Studio and the terminal
/// app.
pub const HISTORY_SIZE: usize = 1000;

/// The last history read from disk plus messages sent since then.
pub struct InputHistory {
    entries: Vec<String>,
    /// To the task that adds entries to the file.
    writer: Option<mpsc::UnboundedSender<String>>,
}

impl Global for InputHistory {}

impl InputHistory {
    /// Returns messages in chronological order.
    pub fn entries(cx: &App) -> &[String] {
        &cx.global::<Self>().entries
    }

    /// Drops the oldest beyond [`HISTORY_SIZE`].
    fn trim(&mut self) {
        let excess = self.entries.len().saturating_sub(HISTORY_SIZE);
        self.entries.drain(..excess);
    }
}

/// Reads the history from Arko's data folder `root` on a background
/// thread. Tests can pass `None` to keep it in memory.
pub fn init(root: Option<PathBuf>, cx: &mut App) {
    let path = root.as_deref().map(arko::history::path_in);
    let writer = path.clone().map(|path| {
        let (writer, mut entries) = mpsc::unbounded_channel::<String>();
        cx.background_spawn(async move {
            while let Some(entry) = entries.recv().await {
                // Read again in case the terminal app added entries.
                arko::history::History::load(Some(path.clone())).add(&entry);
            }
        })
        .detach();
        writer
    });
    cx.set_global(InputHistory {
        entries: Vec::new(),
        writer,
    });
    if let Some(path) = path {
        let reading = cx.background_spawn(async move {
            arko::history::History::load(Some(path)).entries().to_vec()
        });
        cx.spawn(async move |cx| {
            let read = reading.await;
            cx.update(|cx| {
                cx.update_global::<InputHistory, _>(|history, _| {
                    // What was sent while it was read comes after.
                    let sent = std::mem::take(&mut history.entries);
                    history.entries = read;
                    history.entries.extend(sent);
                    history.trim();
                })
            });
        })
        .detach();
    }
}

/// Adds `entry` unless it repeats the last message. Writes to the file in
/// the background as the terminal app does.
pub fn add(entry: &str, cx: &mut App) {
    if entry.trim().is_empty()
        || InputHistory::entries(cx)
            .last()
            .is_some_and(|last| last == entry)
    {
        return;
    }
    cx.update_global::<InputHistory, _>(|history, _| {
        history.entries.push(entry.to_string());
        history.trim();
        if let Some(writer) = &history.writer {
            let _ = writer.send(entry.to_string());
        }
    });
}

#[cfg(test)]
mod tests {
    use super::{HISTORY_SIZE, InputHistory, add, init};

    #[gpui_kit::test]
    fn the_history_keeps_the_latest_messages(cx: &mut gpui_kit::TestAppContext) {
        cx.update(|cx| init(None, cx));
        for index in 0..=HISTORY_SIZE {
            cx.update(|cx| add(&format!("Message {index}"), cx));
        }
        cx.read(|cx| {
            let entries = InputHistory::entries(cx);
            assert_eq!(entries.len(), HISTORY_SIZE);
            assert_eq!(entries[0], "Message 1");
        });
    }
}
