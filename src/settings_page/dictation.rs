//! Settings › Input controls what dictation removes from English speech.
//! Studio and the terminal share `dictation.json` in Arko's folder. Each
//! recording reads the setting at startup. The app queues writes off the UI
//! thread. The page shows the pending choice until the queue drains, then
//! shows the level on disk and any error from the last save.

use arko::dictation::settings::{self, Cleanup, Settings};
use gpui_kit::component::setting::{SettingGroup, SettingItem};
use gpui_kit::component::{ActiveTheme as _, h_flex};
use gpui_kit::*;

use super::SettingsPage;
use super::menu::{self, Choice};
use crate::backend::{SharedBackend, observe_saves, save_state, write_latest};
use crate::workers::curly;

/// The description below the setting name.
const DESCRIPTION: &str = "Light removes um, uh and stutters from English. Medium and Full also remove repeats and false starts, and insert words after a pause. Full removes the most.";

/// The cleanup level and pending writes for the group.
pub(super) struct CleanupSetting {
    /// The level as last read or chosen.
    level: Cleanup,
    /// Whether the displayed choice is still being saved.
    saving: bool,
    /// Why the last save failed.
    error: Option<SharedString>,
    /// The initial file read. Choosing a level supersedes it.
    reading: Option<Task<()>>,
}

impl Default for CleanupSetting {
    fn default() -> Self {
        Self {
            level: Cleanup::Off,
            saving: false,
            error: None,
            reading: None,
        }
    }
}

/// Returns the menu label for a cleanup level.
fn label(level: Cleanup) -> &'static str {
    match level {
        Cleanup::Off => "Off",
        Cleanup::Light => "Light",
        Cleanup::Medium => "Medium",
        Cleanup::Full => "Full",
    }
}

impl SettingsPage {
    /// Subscribes to saves of the cleanup setting.
    pub(super) fn observe_cleanup(cx: &mut Context<Self>) -> Subscription {
        observe_saves::<Cleanup, _>(cx, |page, cx| page.follow_cleanup_saves(cx))
    }

    /// Shows the pending choice until all saves finish, then displays the
    /// saved level and any error from the last save.
    fn follow_cleanup_saves(&mut self, cx: &mut Context<Self>) {
        let state = save_state::<Cleanup>(cx);
        match state.pending {
            Some(level) => {
                self.cleanup.reading = None;
                self.cleanup.level = level;
                self.cleanup.saving = true;
                self.cleanup.error = None;
            }
            None if self.cleanup.saving => self.read_cleanup(cx),
            None => {}
        }
        cx.notify();
    }

    /// Reads the setting from Arko's folder in the background or uses the
    /// pending choice. Includes any error from the last save.
    pub(super) fn read_cleanup(&mut self, cx: &mut Context<Self>) {
        let state = save_state::<Cleanup>(cx);
        self.cleanup.error = state.error.as_deref().map(|why| curly(why).into());
        if let Some(level) = state.pending {
            self.cleanup.level = level;
            self.cleanup.saving = true;
            return;
        }
        self.cleanup.saving = false;
        let backend = cx.global::<SharedBackend>().clone();
        let read =
            cx.background_spawn(async move { Settings::load(backend.data_root()).cleanup() });
        self.cleanup.reading = Some(cx.spawn(async move |this, cx| {
            let level = read.await;
            this.update(cx, |this, cx| {
                this.cleanup.level = level;
                cx.notify();
            })
            .ok();
        }));
    }

    /// Sets what dictation takes out of English speech.
    pub fn set_cleanup(&mut self, level: Cleanup, cx: &mut Context<Self>) {
        self.cleanup.reading = None;
        self.cleanup.level = level;
        self.cleanup.saving = true;
        self.cleanup.error = None;
        write_latest(
            level,
            |backend, level| {
                settings::set_cleanup(backend.data_root(), level)
                    .map_err(|error| format!("Couldn’t save the dictation settings ({error})."))
            },
            |_| {},
            cx,
        );
        cx.notify();
    }

    /// Returns the displayed level (tests).
    #[cfg(test)]
    pub fn cleanup(&self) -> Cleanup {
        self.cleanup.level
    }

    /// Returns the displayed error from the last save (tests).
    #[cfg(test)]
    pub fn cleanup_error(&self) -> Option<SharedString> {
        self.cleanup.error.clone()
    }

    pub(super) fn cleanup_group(&self, this: &Entity<Self>) -> SettingGroup {
        let shown = (self.cleanup.level.name(), self.cleanup.error.as_deref());
        let (get, set, dirty, reset) = (this.clone(), this.clone(), this.clone(), this.clone());
        let mut items = vec![
            SettingItem::new(
                "Cleanup",
                menu::menu(
                    Cleanup::ALL
                        .into_iter()
                        .map(|level| Choice::new(level.name(), label(level)))
                        .collect(),
                    move |cx| get.read(cx).cleanup.level.name(),
                    move |name, cx| {
                        if let Some(level) = Cleanup::named(name) {
                            set.update(cx, |page, cx| page.set_cleanup(level, cx));
                        }
                    },
                )
                .on_reset(
                    move |cx| dirty.read(cx).cleanup.level != Cleanup::Off,
                    move |_, cx| reset.update(cx, |page, cx| page.set_cleanup(Cleanup::Off, cx)),
                ),
            )
            .description(DESCRIPTION)
            .keywords(["dictation", "speech", "voice", "fillers", "um"]),
        ];
        if let Some(error) = self.cleanup.error.clone() {
            items.push(SettingItem::render(move |_, _, cx| {
                h_flex()
                    .id("cleanup-error")
                    .test_support()
                    .text_sm()
                    .text_color(cx.theme().danger)
                    .child(error.clone())
            }));
        }
        SettingGroup::new()
            .title("Dictation")
            .key(super::group_key("Dictation", &shown))
            .items(items)
    }
}

#[cfg(test)]
mod tests {
    use arko::dictation::settings::{Cleanup, FILE};

    use crate::backend::FakeBackend;
    use crate::settings_page::INPUT_PAGE;
    use crate::settings_page::interaction::{settings_window, start_on};

    /// Checks that the page reads and writes the level in `dictation.json`
    /// without changing other settings.
    #[gpui_kit::test]
    fn the_cleanup_is_read_and_saved_in_arkos_folder(cx: &mut gpui_kit::TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join(FILE);
        std::fs::write(&file, r#"{"model": "parakeet", "cleanup": "light"}"#).unwrap();
        start_on(
            cx,
            FakeBackend::empty(temp.path()),
            crate::prefs::Prefs::default(),
        );
        let (_, _, settings) = settings_window(cx, INPUT_PAGE, 4000.);
        cx.run_until_parked();
        assert_eq!(cx.read(|cx| settings.read(cx).cleanup()), Cleanup::Light);
        settings.update(cx, |page, cx| page.set_cleanup(Cleanup::Full, cx));
        cx.run_until_parked();
        let saved: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(
            saved,
            serde_json::json!({"model": "parakeet", "cleanup": "full"})
        );
        assert_eq!(cx.read(|cx| settings.read(cx).cleanup()), Cleanup::Full);
        assert_eq!(cx.read(|cx| settings.read(cx).cleanup_error()), None);
    }

    /// Checks that invalid JSON stays untouched. The page shows the fallback
    /// level (no cleanup) and explains why the save failed.
    #[gpui_kit::test]
    fn a_file_that_isnt_json_is_left_alone(cx: &mut gpui_kit::TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join(FILE);
        std::fs::write(&file, "{\"model\": ").unwrap();
        start_on(
            cx,
            FakeBackend::empty(temp.path()),
            crate::prefs::Prefs::default(),
        );
        let (_, _, settings) = settings_window(cx, INPUT_PAGE, 4000.);
        cx.run_until_parked();
        settings.update(cx, |page, cx| page.set_cleanup(Cleanup::Full, cx));
        cx.run_until_parked();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "{\"model\": ");
        assert_eq!(
            cx.read(|cx| settings.read(cx).cleanup_error()).as_deref(),
            Some("Couldn’t save the dictation settings (dictation.json isn’t a JSON object).")
        );
        assert_eq!(cx.read(|cx| settings.read(cx).cleanup()), Cleanup::Off);
    }
}
