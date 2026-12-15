//! Main window options, placement, and the shared check before closing.

use gpui_kit::component::TitleBar;
use gpui_kit::*;

use crate::prefs::{self, WindowPlacement};

/// Returns the installed 128 px icon for X11. GPUI accepts one image and
/// the window manager scales it. GPUI doesn't set a window icon on
/// Wayland, so the compositor uses the desktop entry identified by
/// `app_id`. Windows reads the icon from the executable (`build.rs`) and
/// macOS from the app bundle.
#[cfg(target_os = "linux")]
fn window_icon() -> Option<std::sync::Arc<image::RgbaImage>> {
    use std::sync::{Arc, OnceLock};

    static ICON: OnceLock<Option<Arc<image::RgbaImage>>> = OnceLock::new();
    ICON.get_or_init(|| {
        let png = include_bytes!(
            "../packaging/linux/icons/hicolor/128x128/apps/com.mesahillsresearch.ArkoStudio.png"
        );
        image::load_from_memory_with_format(png, image::ImageFormat::Png)
            .ok()
            .map(|icon| Arc::new(icon.to_rgba8()))
    })
    .clone()
}

/// The size a first window opens at, centred.
const FIRST_SIZE: (f32, f32) = (1100., 720.);
/// How far a new window sits from the last one, so both stay visible.
const CASCADE: f32 = 28.;

/// Returns options for the main window. The app draws a transparent title
/// bar and handles dragging as GPUI Kit's `TitleBar` expects. The macOS
/// traffic lights sit at (9, 9).
pub fn window_options(cx: &App) -> WindowOptions {
    WindowOptions {
        titlebar: Some(TitlebarOptions {
            // The taskbar, Window menu, and window switchers show this title.
            // The window itself hides it.
            title: Some(crate::APP_NAME.into()),
            ..TitleBar::title_bar_options()
        }),
        window_bounds: Some(initial_bounds(cx)),
        // 500 px or less keeps Windows 11 snap layouts working.
        window_min_size: Some(size(px(400.), px(300.))),
        // The app draws its own frame on every Linux compositor as well as
        // on macOS and Windows. `TitleBar::window_options()` leaves this
        // unset, so KDE, Sway, and X11 would show a system title bar above
        // the app's.
        window_decorations: Some(WindowDecorations::Client),
        // Matches packaging/linux/<APP_ID>.desktop, for the icon and window grouping.
        app_id: Some(crate::APP_ID.into()),
        // A binary run from the build folder has no desktop entry to take the
        // icon from, so X11 gets it with the window.
        #[cfg(target_os = "linux")]
        icon: window_icon(),
        ..TitleBar::window_options()
    }
}

/// Returns the initial window bounds. Centers the first window and
/// otherwise uses the last placement. Offsets it down and to the right
/// when another window is open.
fn initial_bounds(cx: &App) -> WindowBounds {
    let Some(placement) = prefs::get(cx).window else {
        return WindowBounds::centered(size(px(FIRST_SIZE.0), px(FIRST_SIZE.1)), cx);
    };
    let offset = if cx.windows().is_empty() { 0. } else { CASCADE };
    let bounds = Bounds::new(
        point(px(placement.x + offset), px(placement.y + offset)),
        size(px(placement.width), px(placement.height)),
    );
    // A window whose spot is on no display any more (a monitor was
    // unplugged) opens centred instead.
    let visible = cx.displays().iter().any(|display| {
        display.bounds().intersects(&Bounds::new(
            bounds.origin,
            size(
                px(placement.width.min(100.)),
                px(placement.height.min(100.)),
            ),
        ))
    });
    if !visible {
        return WindowBounds::centered(bounds.size, cx);
    }
    if placement.maximized && offset == 0. {
        WindowBounds::Maximized(bounds)
    } else {
        WindowBounds::Windowed(bounds)
    }
}

/// Saves the position and size of `window` for the next window.
pub fn remember_placement(window: &Window, cx: &mut App) {
    let (bounds, maximized) = match window.window_bounds() {
        WindowBounds::Windowed(bounds) => (bounds, false),
        WindowBounds::Maximized(bounds) => (bounds, true),
        // Full screen keeps the placement it had before.
        WindowBounds::Fullscreen(_) => return,
    };
    let placement = WindowPlacement {
        x: f32::from(bounds.origin.x),
        y: f32::from(bounds.origin.y),
        width: f32::from(bounds.size.width),
        height: f32::from(bounds.size.height),
        maximized,
    };
    prefs::update(cx, |prefs| prefs.window = Some(placement));
}

/// Checks whether a window can close. The macOS and Windows close
/// buttons, Alt+F4, the Linux compositor and title bar, Close window, and
/// Quit all use this check.
///
/// Closing the last window on Windows or Linux quits the app. Studio asks
/// about work still in progress and closes the sessions before quitting.
/// On macOS the app and sessions keep running.
pub fn can_close(window: &mut Window, cx: &mut App) -> bool {
    let last = cx.windows().len() <= 1;
    if last && !cfg!(target_os = "macos") && crate::quit::any_running(cx) {
        crate::quit::quit(window, cx);
        return false;
    }
    true
}

/// Closes `window` if `can_close` returns true. Calling
/// `window.remove_window()` directly bypasses the check.
pub fn close_window(window: &mut Window, cx: &mut App) {
    if can_close(window, cx) {
        window.remove_window();
    }
}

/// Quits once every window agrees to close.
///
/// Quitting from the macOS Dock or at logout skips the check. Anything that
/// has to survive that is saved in `cx.on_app_quit`.
pub fn quit(cx: &mut App) {
    // Deferred, so the window that sent Quit is free to answer too.
    cx.defer(|cx| {
        // Close sessions first. Ask about work in progress in one window.
        // On macOS the app can run without a window, so open one if
        // needed.
        if crate::quit::any_running(cx)
            && let Some(window) = cx
                .active_window()
                .or_else(|| cx.windows().first().copied())
                .or_else(|| crate::workspace::open_with(None, cx))
        {
            window
                .update(cx, |_, window, cx| crate::quit::quit(window, cx))
                .ok();
            return;
        }
        let all_agree = cx.windows().into_iter().all(|window| {
            window
                .update(cx, |_, window, cx| can_close(window, cx))
                .unwrap_or(true)
        });
        if all_agree {
            cx.quit();
        }
    });
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::SystemTime;

    use gpui_kit::TestAppContext;

    use crate::Startup;
    use crate::backend::FakeBackend;

    /// A binary run from the build folder has no desktop entry, so on Linux
    /// the window brings the icon itself. The other systems take it from
    /// the executable or the app bundle.
    #[gpui_kit::test]
    fn a_window_brings_the_apps_icon_on_linux(cx: &mut TestAppContext) {
        let backend = Arc::new(FakeBackend::sample("/arko", SystemTime::now()));
        cx.update(|cx| crate::init(Startup::for_tests(backend), cx));
        let icon = cx.read(|cx| super::window_options(cx).icon);
        if !cfg!(target_os = "linux") {
            assert!(icon.is_none());
            return;
        }
        let icon = icon.expect("the window has an icon");
        assert_eq!((icon.width(), icon.height()), (128, 128));
        assert!(
            icon.pixels().any(|pixel| pixel.0[3] == 255),
            "the icon has opaque pixels"
        );
        let again = cx.read(|cx| super::window_options(cx).icon).unwrap();
        assert!(Arc::ptr_eq(&icon, &again), "decoded once, not per window");
    }
}
