//! Settings › Sessions › Prompt cache sets how many hours to keep the cache
//! warm after the last message and how much to spend on refreshes. The
//! setting applies to all sessions and defaults to off. The terminal and web
//! page can also change it in Arko's folder.
//!
//! Only Studio writes the setting for its sessions. The app queues writes
//! off the UI thread and completes them even after Settings closes. After
//! each successful save, every open session reloads and applies the setting
//! without writing it back. The page shows the pending choice until the
//! queue drains, then shows the value on disk and any error from the last
//! save.

use arko::keep_warm::{self, Limits, SETTING_DOLLARS, SETTING_HOURS};
use gpui_kit::component::setting::{SettingField, SettingGroup, SettingItem};
use gpui_kit::component::{ActiveTheme as _, h_flex};
use gpui_kit::*;

use super::SessionsPage;
use crate::backend::{SharedBackend, begin_read, observe_saves, save_state, write_latest};
use crate::live::LiveSessions;
use crate::workers::curly;

/// The keep-warm setting and pending writes.
#[derive(Default)]
pub(super) struct KeepWarm {
    /// The last setting read or chosen. `None` means off.
    setting: Option<Limits>,
    /// Whether the displayed choice is still being saved.
    saving: bool,
    /// Why the last save failed.
    error: Option<SharedString>,
    /// The initial file read. Choosing a value supersedes it.
    reading: Option<Task<()>>,
}

/// Reloads and applies the setting in every open session without saving it.
fn reload_sessions(cx: &mut App) {
    for session in LiveSessions::all(cx) {
        session
            .read(cx)
            .request(|reply| arko::Request::ReloadKeepWarmSetting { reply }, cx)
            .detach();
    }
}

/// Formats the hours for the menu ("Off", "1 hour", "15 hours").
fn hours_label(hours: u32) -> SharedString {
    match hours {
        0 => "Off".into(),
        hours => crate::figures::plural(hours, "hour", "hours").into(),
    }
}

/// Formats the spending limit for the menu ("None", "$5.00").
fn dollars_label(dollars: f64) -> SharedString {
    if dollars > 0.0 {
        format!("${dollars:.2}").into()
    } else {
        "None".into()
    }
}

/// Sets `hours` without changing the spending limit. Zero turns keep-warm
/// off and clears the hours and the spending limit.
pub fn with_hours(setting: Option<Limits>, hours: u32) -> Option<Limits> {
    (hours > 0).then(|| {
        let mut limits = Limits::default();
        limits.idle_hours = Some(hours);
        limits.dollars = setting.and_then(|setting| setting.dollars);
        limits
    })
}

/// Sets `dollars` without changing the hours. Zero clears the spending
/// limit. Keep-warm must be on to set a limit.
pub fn with_dollars(setting: Option<Limits>, dollars: f64) -> Option<Limits> {
    setting.map(|mut limits| {
        limits.dollars = (dollars > 0.0).then_some(dollars);
        limits
    })
}

/// Returns the same steps as Arko's terminal settings. Includes `current`
/// even if a command set a value outside those steps.
fn steps<T: PartialEq + Copy>(steps: &[T], current: T) -> Vec<T> {
    let mut steps = steps.to_vec();
    if !steps.contains(&current) {
        steps.push(current);
    }
    steps
}

impl SessionsPage {
    /// Subscribes to saves of the keep-warm setting.
    pub(super) fn observe_keep_warm(cx: &mut Context<Self>) -> Subscription {
        observe_saves::<Option<Limits>, _>(cx, |page, cx| page.follow_keep_warm_saves(cx))
    }

    /// Shows the pending choice until all saves finish, then displays the
    /// value on disk and any error from the last save.
    fn follow_keep_warm_saves(&mut self, cx: &mut Context<Self>) {
        let state = save_state::<Option<Limits>>(cx);
        match state.pending {
            Some(setting) => {
                self.keep_warm.reading = None;
                self.keep_warm.setting = setting;
                self.keep_warm.saving = true;
                self.keep_warm.error = None;
            }
            None if self.keep_warm.saving => self.read_keep_warm(cx),
            None => {}
        }
        cx.notify();
    }

    /// Reads the setting from Arko's folder in the background or uses the
    /// pending choice. Includes any error from the last save.
    pub(super) fn read_keep_warm(&mut self, cx: &mut Context<Self>) {
        let state = save_state::<Option<Limits>>(cx);
        self.keep_warm.error = state.error.as_deref().map(|why| curly(why).into());
        if let Some(setting) = state.pending {
            self.keep_warm.setting = setting;
            self.keep_warm.saving = true;
            return;
        }
        self.keep_warm.saving = false;
        let began = begin_read::<Option<Limits>>(cx);
        let backend = cx.global::<SharedBackend>().clone();
        let read = cx.background_spawn(async move { keep_warm::load(backend.data_root()) });
        self.keep_warm.reading = Some(cx.spawn(async move |this, cx| {
            let setting = read.await;
            this.update(cx, |this, cx| {
                if began.is_current(cx) {
                    this.keep_warm.setting = setting;
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    /// Applies `setting` to all sessions or turns keep-warm off.
    pub fn set_keep_warm(&mut self, setting: Option<Limits>, cx: &mut Context<Self>) {
        self.keep_warm.reading = None;
        self.keep_warm.setting = setting;
        self.keep_warm.saving = true;
        self.keep_warm.error = None;
        write_latest(
            setting,
            |backend, setting| keep_warm::save(backend.data_root(), setting),
            reload_sessions,
            cx,
        );
        cx.notify();
    }

    /// Returns the displayed setting (tests).
    #[cfg(test)]
    pub fn keep_warm_setting(&self) -> Option<Limits> {
        self.keep_warm.setting
    }

    /// Returns the displayed error from the last save (tests).
    #[cfg(test)]
    pub fn keep_warm_error(&self) -> Option<SharedString> {
        self.keep_warm.error.clone()
    }

    pub(super) fn keep_warm_group(&self, this: &Entity<Self>) -> SettingGroup {
        let setting = self.keep_warm.setting;
        let shown = (
            setting.and_then(|setting| setting.idle_hours),
            setting.and_then(|setting| setting.dollars),
            self.keep_warm.error.as_deref(),
        );
        let hours = setting.and_then(|setting| setting.idle_hours).unwrap_or(0);
        let (get, set) = (this.clone(), this.clone());
        let mut items = vec![
            SettingItem::new(
                keep_warm::NAME,
                SettingField::dropdown(
                    steps(&SETTING_HOURS, hours)
                        .into_iter()
                        .map(|hours| (hours.to_string().into(), hours_label(hours)))
                        .collect(),
                    move |cx: &App| {
                        let setting = get.read(cx).keep_warm.setting;
                        let hours = setting.and_then(|setting| setting.idle_hours);
                        hours.unwrap_or(0).to_string().into()
                    },
                    move |value: SharedString, cx: &mut App| {
                        if let Ok(hours) = value.parse() {
                            set.update(cx, |page, cx| {
                                page.set_keep_warm(with_hours(page.keep_warm.setting, hours), cx)
                            });
                        }
                    },
                )
                .default_value("0"),
            )
            .description(keep_warm::setting_sentence(setting).replace('\'', "’"))
            .keywords(["prompt cache", "keep-warm", "refresh", "idle", "hours"]),
        ];
        if let Some(limits) = setting {
            let dollars = limits.dollars.unwrap_or(0.0);
            let (get, set) = (this.clone(), this.clone());
            items.push(
                SettingItem::new(
                    "Keep-warm limit",
                    SettingField::dropdown(
                        steps(&SETTING_DOLLARS, dollars)
                            .into_iter()
                            .map(|dollars| (dollars.to_string().into(), dollars_label(dollars)))
                            .collect(),
                        move |cx: &App| {
                            let setting = get.read(cx).keep_warm.setting;
                            let dollars = setting.and_then(|setting| setting.dollars);
                            dollars.unwrap_or(0.0).to_string().into()
                        },
                        move |value: SharedString, cx: &mut App| {
                            if let Ok(dollars) = value.parse() {
                                set.update(cx, |page, cx| {
                                    page.set_keep_warm(
                                        with_dollars(page.keep_warm.setting, dollars),
                                        cx,
                                    )
                                });
                            }
                        },
                    )
                    .default_value("0"),
                )
                .description(if limits.dollars.is_some() {
                    "Keep-warm stops before a session’s refreshes cost more at API prices, estimated on a plan."
                } else {
                    "Only the hours stop keep-warm."
                })
                .keywords(["prompt cache", "keep-warm", "dollars", "budget", "plan"]),
            );
        }
        if let Some(error) = self.keep_warm.error.clone() {
            items.push(SettingItem::render(move |_, _, cx| {
                h_flex()
                    .id("keep-warm-error")
                    .test_support()
                    .text_sm()
                    .text_color(cx.theme().danger)
                    .child(error.clone())
            }));
        }
        SettingGroup::new()
            .title("Prompt cache")
            .key(super::super::group_key("Prompt cache", &shown))
            .items(items)
    }
}

#[cfg(test)]
mod tests {
    use super::{hours_label, steps, with_dollars, with_hours};

    #[test]
    fn the_menu_counts_hours_one_or_many() {
        assert_eq!(hours_label(0), "Off");
        assert_eq!(hours_label(1), "1 hour");
        assert_eq!(hours_label(2), "2 hours");
    }

    /// Checks that changing hours preserves the spending limit and Off
    /// clears both. A spending limit requires hours and None clears the
    /// limit.
    #[test]
    fn hours_and_dollars_change_one_at_a_time() {
        let on = with_hours(None, 15).unwrap();
        assert_eq!((on.idle_hours, on.dollars), (Some(15), None));
        let limited = with_dollars(Some(on), 5.0).unwrap();
        assert_eq!((limited.idle_hours, limited.dollars), (Some(15), Some(5.0)));
        let longer = with_hours(Some(limited), 24).unwrap();
        assert_eq!((longer.idle_hours, longer.dollars), (Some(24), Some(5.0)));
        assert_eq!(with_hours(Some(longer), 0), None);
        assert_eq!(with_dollars(None, 5.0), None);
        assert_eq!(with_dollars(Some(longer), 0.0).unwrap().dollars, None);
        // A value a command set shows among the steps.
        assert_eq!(steps(&[0, 1, 8], 3), vec![0, 1, 8, 3]);
        assert_eq!(steps(&[0, 1, 8], 8), vec![0, 1, 8]);
    }

    /// Checks that the page loads the setting from Arko's folder. Only the
    /// app saves changes there. Open sessions then reload the file without
    /// writing it back.
    #[gpui_kit::test]
    fn a_choice_is_saved_once_and_open_sessions_reload_it(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::AppContext as _;

        use crate::backend::FakeBackend;
        use crate::live::{LiveSession, LiveSessions};
        use crate::settings_page::SESSIONS_PAGE;
        use crate::settings_page::interaction::{settings_window, start_on};

        let temp = tempfile::tempdir().unwrap();
        arko::keep_warm::save(temp.path(), with_dollars(with_hours(None, 15), 5.0)).unwrap();
        start_on(
            cx,
            FakeBackend::empty(temp.path()),
            crate::prefs::Prefs::default(),
        );
        let (_, _, settings) = settings_window(cx, SESSIONS_PAGE, 4000.);
        let page = cx.read(|cx| settings.read(cx).sessions().clone());
        cx.run_until_parked();
        let shown = cx.read(|cx| page.read(cx).keep_warm_setting()).unwrap();
        assert_eq!((shown.idle_hours, shown.dollars), (Some(15), Some(5.0)));

        let session = cx.new(|cx| LiveSession::for_tests("s1", cx));
        cx.update(|cx| LiveSessions::add_for_tests(session.clone(), cx));
        page.update(cx, |page, cx| {
            page.set_keep_warm(with_hours(page.keep_warm_setting(), 8), cx)
        });
        cx.run_until_parked();
        let saved = arko::keep_warm::load(temp.path()).unwrap();
        assert_eq!((saved.idle_hours, saved.dollars), (Some(8), Some(5.0)));
        let requests = session.update(cx, |session, _| session.take_requests());
        assert!(
            matches!(
                requests.as_slice(),
                [arko::Request::ReloadKeepWarmSetting { .. }]
            ),
            "{requests:?}"
        );
        assert!(
            cx.read(|cx| session.read(cx).queued().is_empty()),
            "no command"
        );

        page.update(cx, |page, cx| page.set_keep_warm(None, cx));
        cx.run_until_parked();
        assert_eq!(arko::keep_warm::load(temp.path()), None);
        assert_eq!(cx.read(|cx| page.read(cx).keep_warm_setting()), None);
    }

    /// Checks that reopening Settings during a save still shows the result.
    /// If the save fails, the page shows the error and the value on disk.
    #[gpui_kit::test]
    fn settings_opened_during_a_save_hears_that_it_failed(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::AppContext as _;
        use gpui_kit::test::TestWindowExt as _;

        use crate::backend::FakeBackend;
        use crate::settings_page::SESSIONS_PAGE;
        use crate::settings_page::interaction::{settings_window, start_on};

        let temp = tempfile::tempdir().unwrap();
        // A folder where the file goes, so the save fails.
        std::fs::create_dir(temp.path().join("keep-warm.json")).unwrap();
        start_on(
            cx,
            FakeBackend::empty(temp.path()),
            crate::prefs::Prefs::default(),
        );
        let (window, workspace, settings) = settings_window(cx, SESSIONS_PAGE, 4000.);
        let page = cx.read(|cx| settings.read(cx).sessions().clone());
        cx.run_until_parked();
        cx.update_window(window, |_, window, cx| {
            page.update(cx, |page, cx| page.set_keep_warm(with_hours(None, 12), cx));
            window.press("escape", cx);
        })
        .unwrap();
        drop((page, settings));
        cx.update_window(window, |_, window, cx| window.press("secondary-,", cx))
            .unwrap();
        let reopened = cx.read(|cx| workspace.read(cx).settings().unwrap().clone());
        let page = cx.read(|cx| reopened.read(cx).sessions().clone());
        let shown = cx.read(|cx| page.read(cx).keep_warm_setting());
        assert_eq!(shown.and_then(|setting| setting.idle_hours), Some(12));
        cx.run_until_parked();
        assert_eq!(arko::keep_warm::load(temp.path()), None);
        let error = cx.read(|cx| page.read(cx).keep_warm_error());
        assert!(
            error.is_some_and(|why| why.starts_with("Couldn’t save the keep-warm setting")),
            "the reopened page says the save failed"
        );
        assert_eq!(cx.read(|cx| page.read(cx).keep_warm_setting()), None);
    }

    /// Checks that open sessions pick up a successful save even if the next
    /// save fails. The page shows the saved value and the later error.
    #[gpui_kit::test]
    fn a_save_that_went_through_reaches_the_sessions_before_a_later_failure(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use gpui_kit::AppContext as _;

        use crate::backend::FakeBackend;
        use crate::live::{LiveSession, LiveSessions};
        use crate::settings_page::SESSIONS_PAGE;
        use crate::settings_page::interaction::{settings_window, start_on};

        let temp = tempfile::tempdir().unwrap();
        start_on(
            cx,
            FakeBackend::empty(temp.path()),
            crate::prefs::Prefs::default(),
        );
        let (_, _, settings) = settings_window(cx, SESSIONS_PAGE, 4000.);
        let page = cx.read(|cx| settings.read(cx).sessions().clone());
        cx.run_until_parked();
        let session = cx.new(|cx| LiveSession::for_tests("s1", cx));
        cx.update(|cx| LiveSessions::add_for_tests(session.clone(), cx));
        page.update(cx, |page, cx| {
            page.set_keep_warm(with_hours(None, 1), cx);
            crate::backend::write_latest::<Option<arko::keep_warm::Limits>>(
                with_hours(None, 12),
                |_, _| Err("The disk is full".into()),
                |_| {},
                cx,
            );
        });
        cx.run_until_parked();
        assert_eq!(
            arko::keep_warm::load(temp.path()).and_then(|setting| setting.idle_hours),
            Some(1)
        );
        let requests = session.update(cx, |session, _| session.take_requests());
        assert!(
            matches!(
                requests.as_slice(),
                [arko::Request::ReloadKeepWarmSetting { .. }]
            ),
            "{requests:?}"
        );
        let shown = cx.read(|cx| page.read(cx).keep_warm_setting());
        assert_eq!(shown.and_then(|setting| setting.idle_hours), Some(1));
        let error = cx.read(|cx| page.read(cx).keep_warm_error());
        assert_eq!(error.as_deref(), Some("The disk is full"));
    }

    /// Checks that the last choice is saved even if Settings closes during
    /// the write.
    #[gpui_kit::test]
    fn the_last_choice_is_written_after_settings_closes(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::AppContext as _;
        use gpui_kit::test::TestWindowExt as _;

        use crate::backend::FakeBackend;
        use crate::settings_page::SESSIONS_PAGE;
        use crate::settings_page::interaction::{settings_window, start_on};

        let temp = tempfile::tempdir().unwrap();
        start_on(
            cx,
            FakeBackend::empty(temp.path()),
            crate::prefs::Prefs::default(),
        );
        let (window, workspace, settings) = settings_window(cx, SESSIONS_PAGE, 4000.);
        let page = cx.read(|cx| settings.read(cx).sessions().clone());
        cx.run_until_parked();
        cx.update_window(window, |_, window, cx| {
            page.update(cx, |page, cx| {
                page.set_keep_warm(with_hours(None, 1), cx);
                page.set_keep_warm(with_hours(None, 12), cx);
            });
            window.press("escape", cx);
        })
        .unwrap();
        assert!(
            cx.read(|cx| workspace.read(cx).settings().is_none()),
            "closed"
        );
        drop((page, settings));
        // Opened again before the save ends, Settings shows what's saving.
        cx.update_window(window, |_, window, cx| window.press("secondary-,", cx))
            .unwrap();
        let reopened = cx.read(|cx| workspace.read(cx).settings().unwrap().clone());
        let page = cx.read(|cx| reopened.read(cx).sessions().clone());
        let shown = cx.read(|cx| page.read(cx).keep_warm_setting());
        assert_eq!(shown.and_then(|setting| setting.idle_hours), Some(12));
        cx.run_until_parked();
        let saved = arko::keep_warm::load(temp.path()).unwrap();
        assert_eq!(saved.idle_hours, Some(12));
    }
}
