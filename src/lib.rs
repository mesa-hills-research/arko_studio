//! Arko Studio is a desktop app for the Arko agent built with GPUI and
//! GPUI Kit.
//!
//! The interface calls Arko's engine through [`backend::Backend`]. Each
//! open session runs on the engine's threads ([`live`]). The binary
//! (`src/main.rs`) sets up logging, loads [`Startup`], and opens the first
//! window after [`init`].

pub mod about;
pub mod appearance;
pub mod approvals;
pub mod assets;
pub mod backend;
mod bundled_themes;
pub mod cache_reminders;
pub mod cache_timer;
pub mod chrome;
pub mod commands;
pub mod composer;
pub mod context_ring;
pub mod devices;
pub mod dictation;
pub mod drafts;
pub mod editing;
pub mod export;
pub mod figures;
pub mod fonts;
pub mod history;
pub mod layout;
pub mod live;
mod loaded;
pub mod mentions;
pub mod menus;
pub mod model_select;
pub mod notifications;
pub mod notifications_panel;
pub mod notify;
pub mod openrouter;
pub mod palette;
pub mod paths;
pub mod prefs;
pub mod prompts;
pub mod questions;
pub mod quit;
mod segmented;
pub mod session_info;
pub mod session_view;
pub mod settings_page;
pub mod shortcuts;
pub mod sidebar;
pub mod spinner;
pub mod status_bar;
pub mod theme_picker;
pub mod title_bar;
pub mod transcript;
pub mod web_page;
pub mod workers;
pub mod workers_panel;
pub mod workspace;
pub mod writing;

#[cfg(test)]
mod approvals_tests;
#[cfg(test)]
mod composer_tests;
#[cfg(test)]
mod devices_tests;
#[cfg(test)]
mod dictation_tests;
#[cfg(test)]
mod engine_tests;
#[cfg(test)]
mod key_tests;
#[cfg(test)]
mod questions_tests;
#[cfg(test)]
mod sharing_tests;
#[cfg(test)]
mod sidebar_tests;
#[cfg(test)]
mod status_tests;
#[cfg(test)]
mod testing;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tls_tests;

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::thread::JoinHandle;

use gpui_kit::component::ThemeConfig;
use gpui_kit::component::input::{ContextMenuStyle, set_app_smooth_caret};
use gpui_kit::{App, QuitMode};

use crate::appearance::ThemesFolder;
use crate::backend::{ArkoBackend, Backend, SharedBackend};
use crate::prefs::{Prefs, PrefsStore};

/// The name people see in menus, window titles, and the About dialog.
pub const APP_NAME: &str = "Arko Studio";

/// The reverse-DNS app ID. Linux uses it for `app_id` and the desktop
/// file name. It's also the Windows `AppUserModelID` and the macOS bundle
/// ID when the app is bundled.
pub const APP_ID: &str = "com.mesahillsresearch.ArkoStudio";

pub const COPYRIGHT: &str = "Copyright © 2026 Luke Erickson";

/// The backend, preferences, drafts, themes, and fonts loaded before the
/// first window opens.
pub struct Startup {
    prefs: PrefsStore,
    themes: Themes,
    bundled_fonts: Vec<Cow<'static, [u8]>>,
    added_fonts: Vec<Cow<'static, [u8]>>,
    backend: Arc<dyn Backend>,
    /// The user's home folder.
    home: Option<PathBuf>,
    /// Where release builds write their log.
    logs: Option<PathBuf>,
    /// The user theme folder watched while the app runs.
    themes_folder: Option<ThemesFolder>,
    drafts: BTreeMap<String, String>,
    /// The notifications of earlier runs, and the sessions with news.
    notifications: notifications::Saved,
    /// The Arko data folder for drafts, notification history, input
    /// history, and vocabulary learned by the writing tools. Tests use
    /// `None` for in-memory storage.
    arko: Option<PathBuf>,
}

enum Themes {
    Ready(Vec<ThemeConfig>),
    /// Parsed on a thread of their own while GPUI starts.
    Loading(JoinHandle<Vec<ThemeConfig>>),
}

impl Startup {
    /// Reads the Arko data folder. A separate thread parses the bundled
    /// themes. [`init`] waits for it to finish.
    pub fn load() -> Self {
        let arko = paths::arko_folder().unwrap_or_else(|| PathBuf::from("arko"));
        let prefs = PrefsStore::load(&paths::prefs_file(&arko));
        let themes = std::thread::Builder::new()
            .name("themes".into())
            .spawn(appearance::parse_bundled)
            .map(Themes::Loading)
            .unwrap_or_else(|_| Themes::Ready(appearance::parse_bundled()));
        let added_fonts = fonts::added(&paths::fonts_folder(&arko));
        Self {
            prefs,
            themes,
            bundled_fonts: fonts::bundled(),
            added_fonts,
            backend: Arc::new(ArkoBackend::new(&arko)),
            home: session_view::home_from_env(),
            logs: paths::logs_folder(),
            themes_folder: Some(ThemesFolder::Watch(paths::themes_folder(&arko))),
            drafts: drafts::load(&drafts::file(&arko)),
            notifications: notifications::load(&notifications::file(&arko)),
            arko: Some(arko),
        }
    }

    /// Creates a test configuration with `backend`, bundled themes, and no
    /// fonts of its own. Uses the default preferences with motion
    /// disabled and keeps them in memory. The home folder is `/home/ada`
    /// so tests see the same paths on every machine.
    pub fn for_tests(backend: Arc<dyn Backend>) -> Self {
        // Animations play in real time. With motion off they go straight to
        // their end, so a test clicks where the last frame drew a dialog.
        let mut prefs = Prefs::default();
        prefs.appearance.motion = prefs::Motion::Off;
        Self {
            prefs: PrefsStore::new(prefs, None),
            themes: Themes::Ready(appearance::parse_bundled()),
            bundled_fonts: Vec::new(),
            added_fonts: Vec::new(),
            backend,
            home: Some(PathBuf::from("/home/ada")),
            logs: Some(PathBuf::from("/home/ada/.local/state").join(APP_ID)),
            themes_folder: None,
            drafts: BTreeMap::new(),
            notifications: notifications::Saved::default(),
            arko: None,
        }
    }

    /// Registers additional fonts alongside the bundled ones. Screenshot
    /// tests load the interface fonts this way.
    pub fn with_fonts(mut self, fonts: Vec<Cow<'static, [u8]>>) -> Self {
        self.bundled_fonts.extend(fonts);
        self
    }

    /// Reads the user's themes from `folder` once.
    pub fn with_themes_folder(mut self, folder: PathBuf) -> Self {
        self.themes_folder = Some(ThemesFolder::ReadOnce(folder));
        self
    }

    /// Starts from `prefs` instead.
    pub fn with_prefs(mut self, prefs: Prefs) -> Self {
        self.prefs = PrefsStore::new(prefs, None);
        self
    }

    /// Starts with these drafts (tests).
    pub fn with_drafts(mut self, drafts: BTreeMap<String, String>) -> Self {
        self.drafts = drafts;
        self
    }

    /// Starts with these notifications in the history (tests and
    /// screenshots).
    pub fn with_notifications(mut self, entries: Vec<notifications::Entry>) -> Self {
        self.notifications.entries = entries;
        self
    }

    /// Marks the given session IDs as having news at startup (tests and
    /// screenshots).
    pub fn with_news(mut self, sessions: &[&str]) -> Self {
        self.notifications.news = sessions
            .iter()
            .map(|session| (session.to_string(), 0))
            .collect();
        self
    }
}

/// Keeps every text field's caret in step with Smooth typing.
fn follow_smooth_typing(cx: &mut App) {
    set_app_smooth_caret(prefs::get(cx).input.smooth_typing, cx);
}

/// Initializes the app before its first window opens.
pub fn init(startup: Startup, cx: &mut App) {
    use gpui_kit::AppContext as _;
    gpui_kit::init(cx);
    // Use the kit's themed context menu for every text field on all
    // platforms to match the rest of the app.
    ContextMenuStyle::set_app_default(ContextMenuStyle::Drawn, cx);
    composer::init(cx);
    session_view::init(cx);
    transcript::init(cx);
    cx.set_app_identity(APP_ID, APP_NAME);
    // Windows and Linux quit with the last window. On macOS the app keeps
    // running until Quit.
    cx.set_quit_mode(QuitMode::Default);
    fonts::init(startup.bundled_fonts, startup.added_fonts, cx);
    prefs::init(startup.prefs, cx);
    follow_smooth_typing(cx);
    cx.observe_global::<PrefsStore>(follow_smooth_typing)
        .detach();
    cx.set_global(SharedBackend(startup.backend));
    dictation::init(cx.global::<SharedBackend>().data_root().to_path_buf(), cx);
    backend::follow_prefs(cx);
    cx.set_global(session_view::HomeFolder(startup.home));
    cx.set_global(paths::LogsFolder(startup.logs));
    live::init(cx);
    // The model can finish naming a closed session. Quitting the app ends
    // the request and the Claude Code process it started.
    cx.on_app_quit(|cx| {
        let root = cx.global::<SharedBackend>().data_root().to_path_buf();
        cx.background_spawn(async move { arko::session_names::stop_in(&root) })
    })
    .detach();
    writing::init(startup.arko.as_deref(), cx);
    history::init(startup.arko.clone(), cx);
    drafts::init(
        startup.drafts,
        startup.arko.as_deref().map(drafts::file),
        cx,
    );
    notifications::init(
        startup.notifications,
        startup.arko.as_deref().map(notifications::file),
        cx,
    );
    let themes = match startup.themes {
        Themes::Ready(themes) => themes,
        Themes::Loading(thread) => thread
            .join()
            .unwrap_or_else(|_| appearance::parse_bundled()),
    };
    appearance::init(themes, startup.themes_folder, cx);
    // Before any title bar builds its menu bar.
    menus::init(cx);
}
