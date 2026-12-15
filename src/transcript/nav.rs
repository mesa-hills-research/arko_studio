//! Up and Down move focus between transcript rows. The focused row shows its
//! hover actions and Tab moves to them. Enter opens or closes call details,
//! a thought, a Quiet row, a turn's call count, a long code block, or a
//! worker card. Esc returns focus to the composer. Page Up, Page Down, Home,
//! and End still scroll the list.

use arko::remote::Kind;
use gpui_kit::component::text::TextBlockContent;
use gpui_kit::*;

use super::model::RowKey;
use super::{AgentFilter, TranscriptEvent, TranscriptView};

actions!(
    transcript,
    [
        /// The row above.
        SelectPrevious,
        /// The row below.
        SelectNext,
        /// Opens or closes the focused row.
        ToggleRow,
        /// Back to the composer.
        Leave,
        /// The keyboard goes to the transcript's rows (or back to the
        /// composer).
        FocusTranscript,
    ]
);

/// The maximum number of text characters in a row label.
const LABEL_CHARS: usize = 120;

/// Returns the first nonblank line of `text` with up to [`LABEL_CHARS`]
/// characters before any ellipsis.
fn first_line(text: &str) -> String {
    let line = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default();
    match line.char_indices().nth(LABEL_CHARS) {
        Some((end, _)) => format!("{}…", &line[..end]),
        None => line.to_string(),
    }
}

impl TranscriptView {
    /// Returns the accessible label for row `key`. It includes the author or
    /// row type and the start of the text.
    pub(super) fn row_label(&self, key: RowKey) -> SharedString {
        if let RowKey::Working(id) = key {
            return self
                .working_words(id)
                .trim_end_matches('…')
                .to_string()
                .into();
        }
        let Some(item) = self.model.entry(key.entry()).map(|entry| &entry.item) else {
            return SharedString::default();
        };
        let label = match key {
            RowKey::User(_) if item.pending => {
                format!("You, pending, {}", first_line(&item.text))
            }
            RowKey::User(_) => format!("You, {}", first_line(&item.text)),
            RowKey::Block { id, block, .. } => {
                let text = self
                    .ui
                    .get(&id)
                    .and_then(|ui| ui.doc.as_ref())
                    .and_then(|doc| doc.text.get(doc.blocks.get(block)?.range.clone()?))
                    .map(first_line)
                    .unwrap_or_default();
                match (item.kind, block) {
                    (Kind::Thinking, _) => format!("Thought, {text}"),
                    (_, 0) => match super::model::to_you(self.model.filter(), item) {
                        Some(to_you) => format!("{to_you}, {text}"),
                        None => format!("Arko, {text}"),
                    },
                    _ => text,
                }
            }
            RowKey::Thinking(_) => format!("Thought, {}", first_line(&item.text)),
            RowKey::Call(_) => match item.status {
                Some(arko::remote::CallStatus::Failed) => {
                    format!("{}, failed", first_line(&item.text))
                }
                _ => first_line(&item.text),
            },
            RowKey::Group(first) => {
                let Some(row) = self.quiet.get(&first) else {
                    return SharedString::default();
                };
                match row.words.failed {
                    true => format!("{}, failed", row.words.said()),
                    false => row.words.said(),
                }
            }
            RowKey::Count(first) => {
                let calls = self.counts.get(&first).map_or(0, |count| count.calls);
                crate::figures::plural(calls, "tool call", "tool calls")
            }
            RowKey::Actions(_) => "Actions".to_string(),
            RowKey::Refresh(_) => super::row::CACHE_REFRESHED.to_string(),
            RowKey::Worker(_) => {
                let worker = item.worker.as_deref().unwrap_or_default();
                let setup = self
                    .model
                    .worker(worker)
                    .and_then(|summary| crate::workers::card_setup(summary, &self.usual));
                match setup {
                    Some(setup) => {
                        format!("Worker {worker}, {}, {setup}", first_line(&item.text))
                    }
                    None => format!("Worker {worker}, {}", first_line(&item.text)),
                }
            }
            // A worker's notice says whose it is, as the row does.
            RowKey::Notice(_) if !item.is_main() => {
                format!("{}, {}", self.agent_label(item), first_line(&item.text))
            }
            RowKey::Separator(_) | RowKey::Notice(_) | RowKey::Output(_) | RowKey::Turn(_) => {
                first_line(&item.text)
            }
            RowKey::Question(_) => crate::questions::card_label(
                &item.text,
                item.questions.as_deref().unwrap_or_default(),
            ),
            RowKey::Working(_) => "Working".to_string(),
        };
        label.into()
    }

    /// Returns whether assistive technology should announce row `key` as a
    /// new log entry. It announces "Working…" once at the start of a turn
    /// after the user's message or answer or before any output. Announcing
    /// later waits for the model would repeat it after every call result.
    pub(super) fn row_announced(&self, key: RowKey) -> bool {
        let RowKey::Working(after) = key else {
            return true;
        };
        after == 0
            || self.model.entry(after).is_some_and(|entry| {
                matches!(
                    entry.item.kind,
                    Kind::User | Kind::Question | Kind::Conversation | Kind::Turn
                )
            })
    }

    /// Returns whether an expandable row is open.
    pub(super) fn row_expanded(&self, row: super::model::Row) -> Option<bool> {
        let expanded = |id: u64| self.ui.get(&id).and_then(|ui| ui.expanded);
        let inner = row.rail != super::model::Rail::No;
        match row.key {
            RowKey::Call(id) if self.call_opens(id, inner) => Some(expanded(id).unwrap_or(false)),
            // (A thought shows as its line while it's closed.)
            RowKey::Thinking(id) if self.thought_opens(id, inner) => Some(false),
            RowKey::Group(first) if self.group_opens(first) => Some(self.group_open(first)),
            // An open thought's text closes to its line.
            RowKey::Block { id, .. }
                if self
                    .model
                    .entry(id)
                    .is_some_and(|entry| entry.item.kind == Kind::Thinking) =>
            {
                Some(true)
            }
            RowKey::Count(first) => Some(self.counts_open.contains(&first)),
            _ => None,
        }
    }

    /// Returns the index of the row with keyboard focus.
    pub(super) fn cursor_index(&self) -> Option<usize> {
        let cursor = self.cursor?;
        self.rows.iter().position(|row| row.key == cursor)
    }

    /// Returns whether the transcript has focus and the cursor is on row
    /// `key`.
    pub(super) fn is_cursor(&self, key: RowKey, window: &Window, cx: &App) -> bool {
        self.cursor == Some(key) && self.focus_handle.contains_focused(window, cx)
    }

    /// Focuses row `ix` and scrolls it into view to show its hover actions.
    fn move_to(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.rows.get(ix) else {
            return;
        };
        let key = row.key;
        self.cursor = Some(key);
        // ("Working…" stands for no entry, so no actions show.)
        self.hovered = (!matches!(key, RowKey::Working(_))).then(|| key.entry());
        self.list.reveal(ix);
        // Arrows from a toggle or an action inside move the rows' focus.
        if !self.focus_handle.is_focused(window) {
            self.focus_handle.focus(window, cx);
        }
        cx.notify();
    }

    /// Restores focus to the previous row if it's fully visible. Otherwise
    /// focuses the last row on screen or the last row in the list if none
    /// are visible.
    pub fn focus_rows(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ix = self
            .cursor_index()
            .filter(|ix| self.list.shows_whole(*ix))
            .or_else(|| self.list.on_screen().last().copied())
            .or_else(|| self.rows.len().checked_sub(1));
        match ix {
            Some(ix) => self.move_to(ix, window, cx),
            None => self.focus_handle.focus(window, cx),
        }
    }

    /// Moves focus up one row on Up. If the focused row is off screen,
    /// selects the last visible row.
    fn select_previous(&mut self, _: &SelectPrevious, window: &mut Window, cx: &mut Context<Self>) {
        let ix = match self.cursor_index() {
            Some(ix) if self.list.on_screen().contains(&ix) => ix.saturating_sub(1),
            _ => match self.list.on_screen().last() {
                Some(last) => *last,
                None => self.rows.len().saturating_sub(1),
            },
        };
        self.move_to(ix, window, cx);
    }

    /// Moves focus down one row on Down. If the focused row is off screen,
    /// selects the first visible row.
    fn select_next(&mut self, _: &SelectNext, window: &mut Window, cx: &mut Context<Self>) {
        let last = self.rows.len().saturating_sub(1);
        let ix = match self.cursor_index() {
            Some(ix) if self.list.on_screen().contains(&ix) => (ix + 1).min(last),
            _ => self.list.on_screen().first().copied().unwrap_or(0),
        };
        self.move_to(ix, window, cx);
    }

    /// Opens or closes the focused row on Enter. A focused toggle or action
    /// handles Enter itself as a click.
    fn toggle_row(&mut self, _: &ToggleRow, window: &mut Window, cx: &mut Context<Self>) {
        let Some(key) = self.cursor.filter(|_| self.focus_handle.is_focused(window)) else {
            cx.propagate();
            return;
        };
        let inner = self
            .rows
            .iter()
            .find(|row| row.key == key)
            .is_some_and(|row| row.rail != super::model::Rail::No);
        match key {
            RowKey::Thinking(id) if self.thought_opens(id, inner) => {
                self.toggle(id, cx);
                // The keyboard stays on the thought, on its text.
                self.cursor = self
                    .rows
                    .iter()
                    .find(|row| matches!(row.key, RowKey::Block { id: block, .. } if block == id))
                    .map(|row| row.key)
                    .or(self.cursor);
            }
            RowKey::Call(id) if self.call_opens(id, inner) => self.toggle(id, cx),
            RowKey::Group(first) if self.group_opens(first) => self.toggle_group(first, cx),
            RowKey::Count(first) => self.toggle_count(first, cx),
            // The line of a card with questions open opens the answer panel.
            RowKey::Question(id) => {
                let open = self
                    .model
                    .entry(id)
                    .and_then(|entry| entry.item.questions.as_ref())
                    .is_some_and(|questions| questions.iter().any(|q| q.state.is_open()));
                if open {
                    cx.emit(TranscriptEvent::OpenQuestions(id));
                }
            }
            RowKey::Worker(id) => {
                if let Some(worker) = self
                    .model
                    .entry(id)
                    .and_then(|entry| entry.item.worker.clone())
                {
                    self.open_worker(worker.into(), cx);
                }
            }
            RowKey::Block { id, block, .. } => {
                let thinking = self
                    .model
                    .entry(id)
                    .is_some_and(|entry| entry.item.kind == Kind::Thinking);
                let code = self
                    .ui
                    .get(&id)
                    .and_then(|ui| ui.doc.as_ref())
                    .and_then(|doc| doc.blocks.get(block))
                    .is_some_and(|row| matches!(row.content, TextBlockContent::CodeBlock(_)));
                if thinking {
                    // The thought closes to its line.
                    self.toggle(id, cx);
                    self.cursor = Some(RowKey::Thinking(id));
                } else if code {
                    self.toggle_code(id, block, cx);
                }
            }
            _ => {}
        }
    }

    /// Returns focus to the composer on Esc or to the worker list from a
    /// worker view.
    fn leave(&mut self, _: &Leave, _: &mut Window, cx: &mut Context<Self>) {
        // The actions the keyboard showed go, unless the pointer is there.
        if self.hovered_row.is_none() && self.hovered.take().is_some() {
            cx.notify();
        }
        if matches!(self.model.filter(), AgentFilter::Worker(_)) {
            cx.propagate();
            return;
        }
        cx.emit(TranscriptEvent::Leave);
    }

    /// Listens for keystrokes on transcript rows.
    pub(super) fn on_row_keys<E: InteractiveElement>(this: E, cx: &mut Context<Self>) -> E {
        this.on_action(cx.listener(Self::select_previous))
            .on_action(cx.listener(Self::select_next))
            .on_action(cx.listener(Self::toggle_row))
            .on_action(cx.listener(Self::leave))
    }
}

#[cfg(test)]
#[path = "nav_tests.rs"]
mod tests;
