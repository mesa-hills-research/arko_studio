//! Compares the Arko Studio window with golden images in
//! `tests/screenshots`. `mhr-gpui-screenshot` renders headlessly with Mesa's
//! software Vulkan driver using Work Sans and JetBrains Mono. On a mismatch
//! the test writes the actual image and a diff to
//! `tests/screenshots/failures`. Set `UPDATE_GOLDENS=1` to replace the
//! goldens.
#![cfg(target_os = "linux")]

use std::sync::Arc;
use std::time::SystemTime;

use arko_studio::backend::{Backend as _, FakeBackend, SessionEntry, SessionId};
use arko_studio::prefs::{self, Motion, Prefs, ThemeMode};
use arko_studio::settings_page::{
    ACCOUNTS_PAGE, ADVANCED_PAGE, APPEARANCE_PAGE, EXTENSIONS_PAGE, INPUT_PAGE, NOTIFICATIONS_PAGE,
    PROFILES_PAGE, SESSIONS_PAGE, WEB_PAGE_PAGE,
};
use arko_studio::{Startup, assets::Assets, fonts, workspace};
use gpui_kit::{px, size};
use gpui_screenshot::{Goldens, Screenshot, ScreenshotApp, Tolerance};

/// Mesa and LLVM releases round antialiased edges a level or two apart, so
/// each channel of each pixel may differ from its golden by up to 2.
fn goldens() -> Goldens {
    gpui_screenshot::goldens!().tolerance(Tolerance::channel(2))
}

/// A window as it opens, on a new session, `width` logical pixels wide, with
/// the sample sessions in the sidebar.
fn new_window(mode: ThemeMode, width: f32) -> Screenshot {
    new_window_themed(mode, width, None)
}

fn new_window_themed(mode: ThemeMode, width: f32, theme: Option<&str>) -> Screenshot {
    let mut app = ScreenshotApp::with_assets(Assets).unwrap();
    let mut settings = Prefs::default();
    settings.appearance.theme_mode = mode;
    if let Some(theme) = theme {
        settings.appearance.light_theme = theme.into();
        settings.appearance.dark_theme = theme.into();
    }
    // The harness draws animations at their end, and so does the app then.
    settings.appearance.motion = Motion::Off;
    let backend = Arc::new(FakeBackend::sample("/arko", SystemTime::now()));
    let startup = Startup::for_tests(backend)
        .with_prefs(settings)
        .with_fonts(fonts::bundled());
    app.update(|cx| {
        arko_studio::init(startup, cx);
        for family in [prefs::DEFAULT_UI_FONT, prefs::DEFAULT_CODE_FONT] {
            assert!(fonts::is_available(family, cx), "{family} isn't loaded");
        }
    });
    let window = app
        .open_window_with(size(px(width), px(800.)), 1., |options, cx| {
            workspace::open_window(options, cx).map(|(window, _)| window)
        })
        .unwrap();
    app.capture(window).unwrap()
}

/// An empty agent session with a long draft folder and Change visible.
fn draft_folder_window(mode: ThemeMode, width: f32) -> Screenshot {
    let mut app = ScreenshotApp::with_assets(Assets).unwrap();
    let mut settings = Prefs::default();
    settings.appearance.theme_mode = mode;
    settings.appearance.motion = Motion::Off;
    let backend = Arc::new(FakeBackend::sample("/arko", SystemTime::now()));
    let startup = Startup::for_tests(backend)
        .with_prefs(settings)
        .with_fonts(fonts::bundled());
    app.update(|cx| arko_studio::init(startup, cx));
    let mut opened = None;
    let window = app
        .open_window_with(size(px(width), px(720.)), 1., |options, cx| {
            workspace::open_window(options, cx).map(|(window, workspace)| {
                opened = Some(workspace);
                window
            })
        })
        .unwrap();
    let workspace = opened.unwrap();
    app.update_window(window, |_, _, cx| {
        let view = workspace.read(cx).session_view().clone();
        view.update(cx, |view, cx| {
            view.set_draft_folder(
                "/home/ada/Desktop/design-systems/prototypes/studio-app/send-lag/probe/work".into(),
                cx,
            );
        });
    })
    .unwrap();
    app.capture(window).unwrap()
}

#[test]
fn draft_folder_narrow_light() {
    goldens().assert(
        "draft-folder-narrow-light",
        &draft_folder_window(ThemeMode::Light, 700.),
    );
}

#[test]
fn draft_folder_narrow_dark() {
    goldens().assert(
        "draft-folder-narrow-dark",
        &draft_folder_window(ThemeMode::Dark, 700.),
    );
}

/// A window `width` logical pixels wide on a session with a long title, in
/// a folder with a long name, that had workers (so both layout buttons
/// show). The folder's name gives way first, then the title.
fn long_title(mode: ThemeMode, width: f32) -> Screenshot {
    let mut app = ScreenshotApp::with_assets(Assets).unwrap();
    let mut settings = Prefs::default();
    settings.appearance.theme_mode = mode;
    settings.appearance.motion = Motion::Off;
    let mut sessions = FakeBackend::sample("/arko", SystemTime::now())
        .sessions()
        .unwrap();
    let id = SessionId("20261016-091300-e1e1".into());
    sessions.push(SessionEntry {
        id: id.clone(),
        title: "A long session title that should stay readable".into(),
        workspace: Some("/home/ada/src/a-project-folder-with-a-very-long-descriptive-name".into()),
        had_workers: true,
        ..sessions[0].clone()
    });
    let backend =
        FakeBackend::new("/arko", sessions).with_default_model(Some("claude-opus-5-5".into()));
    let startup = Startup::for_tests(Arc::new(backend))
        .with_prefs(settings)
        .with_fonts(fonts::bundled());
    app.update(|cx| arko_studio::init(startup, cx));
    let mut opened = None;
    let window = app
        .open_window_with(size(px(width), px(400.)), 1., |options, cx| {
            workspace::open_window(options, cx).map(|(window, workspace)| {
                opened = Some(workspace);
                window
            })
        })
        .unwrap();
    let workspace = opened.unwrap();
    app.update_window(window, |_, window, cx| {
        workspace.update(cx, |workspace, cx| workspace.open_session(id, window, cx));
    })
    .unwrap();
    app.run_until_parked();
    app.capture(window).unwrap()
}

#[test]
fn long_title_light() {
    goldens().assert("long-title-light", &long_title(ThemeMode::Light, 600.));
}
#[test]
fn long_title_dark() {
    goldens().assert("long-title-dark", &long_title(ThemeMode::Dark, 600.));
}
#[test]
fn minimum_title_light() {
    goldens().assert("minimum-title-light", &long_title(ThemeMode::Light, 400.));
}
#[test]
fn minimum_title_dark() {
    goldens().assert("minimum-title-dark", &long_title(ThemeMode::Dark, 400.));
}

#[test]
fn wide_light() {
    goldens().assert("wide-light", &new_window(ThemeMode::Light, 1300.));
}

#[test]
fn wide_dark() {
    goldens().assert("wide-dark", &new_window(ThemeMode::Dark, 1300.));
}

#[test]
fn half_light() {
    goldens().assert("half-light", &new_window(ThemeMode::Light, 900.));
}

#[test]
fn half_dark() {
    goldens().assert("half-dark", &new_window(ThemeMode::Dark, 900.));
}

#[test]
fn narrow_light() {
    goldens().assert("narrow-light", &new_window(ThemeMode::Light, 600.));
}

#[test]
fn narrow_dark() {
    goldens().assert("narrow-dark", &new_window(ThemeMode::Dark, 600.));
}

fn folder_menu_window(mode: ThemeMode) -> Screenshot {
    use arko_studio::sidebar::Row;
    use gpui_kit::test::TestWindowExt as _;

    let mut app = ScreenshotApp::with_assets(Assets).unwrap();
    let mut settings = Prefs::default();
    settings.appearance.theme_mode = mode;
    settings.appearance.motion = Motion::Off;
    let backend = Arc::new(FakeBackend::sample("/arko", SystemTime::now()));
    app.update(|cx| {
        arko_studio::init(
            Startup::for_tests(backend)
                .with_prefs(settings)
                .with_fonts(fonts::bundled()),
            cx,
        );
    });
    let mut opened = None;
    let window = app
        .open_window_with(size(px(900.), px(600.)), 1., |options, cx| {
            workspace::open_window(options, cx).map(|(window, workspace)| {
                opened = Some(workspace);
                window
            })
        })
        .unwrap();
    app.run_until_parked();
    app.update_window(window, |_, window, cx| {
        let row = opened
            .unwrap()
            .read(cx)
            .sidebar()
            .read(cx)
            .rows()
            .iter()
            .position(|row| matches!(row, Row::Group { title, .. } if title == "arko"))
            .unwrap();
        window.render_frame(cx);
        window.right_click(("row", row), cx);
    })
    .unwrap();
    app.capture(window).unwrap()
}

#[test]
fn folder_menu_light() {
    goldens().assert("folder-menu-light", &folder_menu_window(ThemeMode::Light));
}

#[test]
fn folder_menu_dark() {
    goldens().assert("folder-menu-dark", &folder_menu_window(ThemeMode::Dark));
}

/// Renders Settings page `page` at window width `width` with the sample
/// sessions and accounts.
fn settings_window(mode: ThemeMode, width: f32, page: usize) -> Screenshot {
    settings_window_on(
        FakeBackend::sample("/arko", SystemTime::now()),
        mode,
        width,
        page,
    )
}

/// Settings' page `page` as [`settings_window`], on `backend`.
fn settings_window_on(
    backend: FakeBackend,
    mode: ThemeMode,
    width: f32,
    page: usize,
) -> Screenshot {
    settings_window_with(backend, mode, width, page, |_, _| {})
}

/// Settings' page `page` as [`settings_window`], on `backend`, once
/// `change` has acted on the window.
fn settings_window_with(
    backend: FakeBackend,
    mode: ThemeMode,
    width: f32,
    page: usize,
    change: impl FnOnce(&mut ScreenshotApp, gpui_kit::AnyWindowHandle),
) -> Screenshot {
    let mut app = ScreenshotApp::with_assets(Assets).unwrap();
    let mut settings = Prefs::default();
    settings.appearance.theme_mode = mode;
    settings.appearance.motion = Motion::Off;
    let startup = Startup::for_tests(Arc::new(backend))
        .with_prefs(settings)
        .with_fonts(fonts::bundled());
    app.update(|cx| arko_studio::init(startup, cx));
    let opened = std::cell::RefCell::new(None);
    let window = app
        .open_window_with(size(px(width), px(1200.)), 1., |options, cx| {
            workspace::open_window(options, cx).map(|(window, workspace)| {
                opened.replace(Some(workspace));
                window
            })
        })
        .unwrap();
    let workspace = opened.take().unwrap();
    app.update_window(window, |_, window, cx| {
        window.dispatch_action(Box::new(arko_studio::menus::OpenSettings), cx)
    })
    .unwrap();
    app.run_until_parked();
    app.update(|cx| {
        let settings = workspace.read(cx).settings().unwrap().clone();
        settings.update(cx, |settings, cx| settings.show_page(page, cx));
    });
    change(&mut app, window);
    app.capture(window).unwrap()
}

#[test]
fn settings_appearance_light() {
    goldens().assert(
        "settings-appearance-light",
        &settings_window(ThemeMode::Light, 1300., APPEARANCE_PAGE),
    );
}

#[test]
fn settings_appearance_dark() {
    goldens().assert(
        "settings-appearance-dark",
        &settings_window(ThemeMode::Dark, 1300., APPEARANCE_PAGE),
    );
}

#[test]
fn settings_input_light() {
    goldens().assert(
        "settings-input-light",
        &settings_window(ThemeMode::Light, 1300., INPUT_PAGE),
    );
}

#[test]
fn settings_input_dark() {
    goldens().assert(
        "settings-input-dark",
        &settings_window(ThemeMode::Dark, 1300., INPUT_PAGE),
    );
}

/// Send key moves below the title when it no longer fits beside it.
#[test]
fn settings_input_medium_light() {
    goldens().assert(
        "settings-input-medium-light",
        &settings_window(ThemeMode::Light, 980., INPUT_PAGE),
    );
}

#[test]
fn settings_input_medium_dark() {
    goldens().assert(
        "settings-input-medium-dark",
        &settings_window(ThemeMode::Dark, 980., INPUT_PAGE),
    );
}

#[test]
fn settings_accounts_light() {
    goldens().assert(
        "settings-accounts-light",
        &settings_window(ThemeMode::Light, 1300., ACCOUNTS_PAGE),
    );
}

#[test]
fn settings_accounts_dark() {
    goldens().assert(
        "settings-accounts-dark",
        &settings_window(ThemeMode::Dark, 1300., ACCOUNTS_PAGE),
    );
}

/// Shows Models & accounts with zero data retention enabled. This also
/// enables No data collection and prevents turning it off.
fn settings_accounts_zdr(mode: ThemeMode) -> Screenshot {
    let mut routing = arko_studio::backend::OpenRouterSettings::default();
    routing.set_zdr(true);
    settings_window_on(
        FakeBackend::sample("/arko", SystemTime::now()).with_openrouter(routing),
        mode,
        1300.,
        ACCOUNTS_PAGE,
    )
}

#[test]
fn settings_accounts_zdr_light() {
    goldens().assert(
        "settings-accounts-zdr-light",
        &settings_accounts_zdr(ThemeMode::Light),
    );
}

#[test]
fn settings_accounts_zdr_dark() {
    goldens().assert(
        "settings-accounts-zdr-dark",
        &settings_accounts_zdr(ThemeMode::Dark),
    );
}

#[test]
fn settings_sessions_light() {
    goldens().assert(
        "settings-sessions-light",
        &settings_window(ThemeMode::Light, 1300., SESSIONS_PAGE),
    );
}

#[test]
fn settings_sessions_dark() {
    goldens().assert(
        "settings-sessions-dark",
        &settings_window(ThemeMode::Dark, 1300., SESSIONS_PAGE),
    );
}

/// Settings › Sessions with the Models for workers menu open. A choice whose
/// label leaves something out says it under the label.
fn settings_sessions_models_menu(mode: ThemeMode) -> Screenshot {
    use gpui_kit::test::TestWindowExt as _;

    settings_window_with(
        FakeBackend::sample("/arko", SystemTime::now()),
        mode,
        1300.,
        SESSIONS_PAGE,
        |app, window| {
            app.update_window(window, |_, window, cx| {
                window.render_frame(cx);
                window.within("group-0").within("item-2").click("btn", cx);
            })
            .unwrap();
            app.run_until_parked();
            app.update_window(window, |_, window, cx| {
                window.render_frame(cx);
                let menu = window.within("popup-menu");
                assert!(menu.try_find(("menu-note", 0usize)).is_none());
                assert!(menu.try_find(("menu-note", 1usize)).is_some());
                assert!(menu.try_find(("menu-note", 2usize)).is_some());
            })
            .unwrap();
        },
    )
}

#[test]
fn settings_sessions_models_menu_light() {
    goldens().assert(
        "settings-sessions-models-menu-light",
        &settings_sessions_models_menu(ThemeMode::Light),
    );
}

#[test]
fn settings_sessions_models_menu_dark() {
    goldens().assert(
        "settings-sessions-models-menu-dark",
        &settings_sessions_models_menu(ThemeMode::Dark),
    );
}

/// Settings › Sessions with "lots" typed as the handover size. The error is
/// in a bubble over the rows below.
fn settings_sessions_refused(mode: ThemeMode) -> Screenshot {
    use gpui_kit::test::TestWindowExt as _;

    settings_window_with(
        FakeBackend::sample("/arko", SystemTime::now()),
        mode,
        1300.,
        SESSIONS_PAGE,
        |app, window| {
            app.update_window(window, |_, window, cx| {
                window.render_frame(cx);
                window.click("handover-at", cx);
                window.input("lots", cx);
            })
            .unwrap();
            app.advance_clock(std::time::Duration::from_millis(700));
            app.run_until_parked();
        },
    )
}

#[test]
fn settings_sessions_refused_light() {
    goldens().assert(
        "settings-sessions-refused-light",
        &settings_sessions_refused(ThemeMode::Light),
    );
}

#[test]
fn settings_sessions_refused_dark() {
    goldens().assert(
        "settings-sessions-refused-dark",
        &settings_sessions_refused(ThemeMode::Dark),
    );
}

#[test]
fn settings_notifications_light() {
    goldens().assert(
        "settings-notifications-light",
        &settings_window(ThemeMode::Light, 1300., NOTIFICATIONS_PAGE),
    );
}

#[test]
fn settings_notifications_dark() {
    goldens().assert(
        "settings-notifications-dark",
        &settings_window(ThemeMode::Dark, 1300., NOTIFICATIONS_PAGE),
    );
}

#[test]
fn settings_web_page_light() {
    goldens().assert(
        "settings-web-page-light",
        &settings_window(ThemeMode::Light, 1300., WEB_PAGE_PAGE),
    );
}

#[test]
fn settings_web_page_dark() {
    goldens().assert(
        "settings-web-page-dark",
        &settings_window(ThemeMode::Dark, 1300., WEB_PAGE_PAGE),
    );
}

#[test]
fn settings_extensions_light() {
    goldens().assert(
        "settings-extensions-light",
        &settings_window(ThemeMode::Light, 1300., EXTENSIONS_PAGE),
    );
}

#[test]
fn settings_extensions_dark() {
    goldens().assert(
        "settings-extensions-dark",
        &settings_window(ThemeMode::Dark, 1300., EXTENSIONS_PAGE),
    );
}

/// Shows the confirmation prompt for turning off "Ask before adding MCP
/// servers" in Settings › Extensions.
fn settings_approvals_window(mode: ThemeMode) -> Screenshot {
    use gpui_kit::test::TestWindowExt as _;
    settings_window_with(
        FakeBackend::sample("/arko", SystemTime::now()),
        mode,
        1300.,
        EXTENSIONS_PAGE,
        |app, window| {
            app.run_until_parked();
            app.update_window(window, |_, window, cx| {
                window.click("ask-before-adding-mcp", cx)
            })
            .unwrap();
            app.run_until_parked();
        },
    )
}

#[test]
fn settings_approvals_light() {
    goldens().assert(
        "settings-approvals-light",
        &settings_approvals_window(ThemeMode::Light),
    );
}

#[test]
fn settings_approvals_dark() {
    goldens().assert(
        "settings-approvals-dark",
        &settings_approvals_window(ThemeMode::Dark),
    );
}

/// Shows Settings › Extensions scrolled to the skills. Remove appears for
/// each server and skill added by an agent. One server applies to all
/// projects. The other server and the skill apply to this project. The list
/// also includes a skill for haiku and another for the main agent only.
fn settings_added_window(mode: ThemeMode) -> Screenshot {
    use arko_studio::backend::extensions::Extensions;
    use gpui_kit::test::TestWindowExt as _;
    let backend = FakeBackend::sample("/arko", SystemTime::now()).with_extensions(
        Extensions::sample_added(std::path::Path::new("/home/ada"), "/arko".as_ref()),
    );
    settings_window_with(backend, mode, 1300., EXTENSIONS_PAGE, |app, window| {
        app.run_until_parked();
        // (Scrolled with the pointer on a switch that scrolls away, so it
        // rests on no button.)
        app.update_window(window, |_, window, cx| {
            window.scroll(
                "ask-before-adding-mcp",
                gpui_kit::ScrollDelta::Pixels(gpui_kit::point(px(0.), px(-526.))),
                cx,
            )
        })
        .unwrap();
        app.run_until_parked();
    })
}

/// Shows the built-in skills at the bottom of Settings › Extensions. The
/// sample always loads `prose`, overrides `ponytail` with skills from
/// folders, and lists `arko-taste`.
fn settings_built_in_window(mode: ThemeMode) -> Screenshot {
    use gpui_kit::test::TestWindowExt as _;
    settings_window_with(
        FakeBackend::sample("/arko", SystemTime::now()),
        mode,
        1300.,
        EXTENSIONS_PAGE,
        |app, window| {
            app.run_until_parked();
            app.update_window(window, |_, window, cx| {
                window.scroll(
                    "ask-before-adding-mcp",
                    gpui_kit::ScrollDelta::Pixels(gpui_kit::point(px(0.), px(-2000.))),
                    cx,
                )
            })
            .unwrap();
            app.run_until_parked();
        },
    )
}

#[test]
fn settings_extensions_built_in_light() {
    goldens().assert(
        "settings-extensions-built-in-light",
        &settings_built_in_window(ThemeMode::Light),
    );
}

#[test]
fn settings_extensions_built_in_dark() {
    goldens().assert(
        "settings-extensions-built-in-dark",
        &settings_built_in_window(ThemeMode::Dark),
    );
}

#[test]
fn settings_extensions_added_light() {
    goldens().assert(
        "settings-extensions-added-light",
        &settings_added_window(ThemeMode::Light),
    );
}

#[test]
fn settings_extensions_added_dark() {
    goldens().assert(
        "settings-extensions-added-dark",
        &settings_added_window(ThemeMode::Dark),
    );
}

#[test]
fn settings_advanced_light() {
    goldens().assert(
        "settings-advanced-light",
        &settings_window(ThemeMode::Light, 1300., ADVANCED_PAGE),
    );
}

#[test]
fn settings_advanced_dark() {
    goldens().assert(
        "settings-advanced-dark",
        &settings_window(ThemeMode::Dark, 1300., ADVANCED_PAGE),
    );
}

/// Shows Settings › Sessions in a window tall enough for the session names
/// group. A model names sessions using the sample accounts with `ways`
/// enabled.
fn settings_names_window(mode: ThemeMode, ways: &[arko_studio::backend::Way]) -> Screenshot {
    use arko_studio::backend::Way;
    let backend = FakeBackend::sample("/arko", SystemTime::now()).with_session_names(
        ways,
        &[(Way::ClaudeKey, "No key"), (Way::OpenAiKey, "No key")],
    );
    let mut app = ScreenshotApp::with_assets(Assets).unwrap();
    let mut settings = Prefs::default();
    settings.appearance.theme_mode = mode;
    settings.appearance.motion = Motion::Off;
    let startup = Startup::for_tests(Arc::new(backend))
        .with_prefs(settings)
        .with_fonts(fonts::bundled());
    app.update(|cx| arko_studio::init(startup, cx));
    let opened = std::cell::RefCell::new(None);
    let window = app
        .open_window_with(size(px(1300.), px(2700.)), 1., |options, cx| {
            workspace::open_window(options, cx).map(|(window, workspace)| {
                opened.replace(Some(workspace));
                window
            })
        })
        .unwrap();
    let workspace = opened.take().unwrap();
    app.update_window(window, |_, window, cx| {
        window.dispatch_action(Box::new(arko_studio::menus::OpenSettings), cx)
    })
    .unwrap();
    app.run_until_parked();
    app.update(|cx| {
        let settings = workspace.read(cx).settings().unwrap().clone();
        settings.update(cx, |settings, cx| settings.show_page(SESSIONS_PAGE, cx));
    });
    app.run_until_parked();
    app.capture(window).unwrap()
}

/// Shows the naming options in order with checkboxes, arrows, and notices
/// about missing keys. Both goldens include Tools and require code mode.
#[cfg(feature = "code-mode")]
#[test]
fn settings_sessions_names_light() {
    use arko_studio::backend::Way;
    goldens().assert(
        "settings-sessions-names-light",
        &settings_names_window(ThemeMode::Light, &[Way::ChatGptPlan, Way::ClaudePlan]),
    );
}

#[cfg(feature = "code-mode")]
#[test]
fn settings_sessions_names_dark() {
    use arko_studio::backend::Way;
    goldens().assert(
        "settings-sessions-names-dark",
        &settings_names_window(ThemeMode::Dark, &[Way::ChatGptPlan, Way::ClaudePlan]),
    );
}

/// Under 480 px, each setting's control goes under its title.
#[test]
fn settings_sessions_narrow_light() {
    goldens().assert(
        "settings-sessions-narrow-light",
        &settings_window(ThemeMode::Light, 460., SESSIONS_PAGE),
    );
}

#[test]
fn settings_sessions_narrow_dark() {
    goldens().assert(
        "settings-sessions-narrow-dark",
        &settings_window(ThemeMode::Dark, 460., SESSIONS_PAGE),
    );
}

/// The profiles Settings lists in the screenshots, over Arko's folder `/arko`.
fn profiles_sample() -> arko_studio::backend::profiles::Profiles {
    arko_studio::backend::profiles::Profiles::sample(std::path::Path::new("/arko"))
}

fn profiles_backend(profiles: arko_studio::backend::profiles::Profiles) -> FakeBackend {
    FakeBackend::sample("/arko", SystemTime::now()).with_profiles(profiles)
}

/// Worker profiles with the editor open on the profile at `row`, or on a
/// new one.
fn profile_editor(
    backend: FakeBackend,
    mode: ThemeMode,
    width: f32,
    row: Option<usize>,
) -> Screenshot {
    use gpui_kit::test::TestWindowExt as _;
    settings_window_with(backend, mode, width, PROFILES_PAGE, |app, window| {
        app.run_until_parked();
        app.update_window(window, |_, window, cx| match row {
            Some(row) => window.click(("edit-profile", row), cx),
            None => window.click("add-profile", cx),
        })
        .unwrap();
        app.run_until_parked();
    })
}

fn profiles_page(backend: FakeBackend, mode: ThemeMode, width: f32) -> Screenshot {
    settings_window_with(backend, mode, width, PROFILES_PAGE, |app, _| {
        app.run_until_parked()
    })
}

#[test]
fn settings_profiles_empty_light() {
    goldens().assert(
        "settings-profiles-empty-light",
        &profiles_page(
            profiles_backend(Default::default()),
            ThemeMode::Light,
            1300.,
        ),
    );
}

#[test]
fn settings_profiles_empty_dark() {
    goldens().assert(
        "settings-profiles-empty-dark",
        &profiles_page(profiles_backend(Default::default()), ThemeMode::Dark, 1300.),
    );
}

#[test]
fn settings_profiles_light() {
    goldens().assert(
        "settings-profiles-light",
        &profiles_page(profiles_backend(profiles_sample()), ThemeMode::Light, 1300.),
    );
}

#[test]
fn settings_profiles_dark() {
    goldens().assert(
        "settings-profiles-dark",
        &profiles_page(profiles_backend(profiles_sample()), ThemeMode::Dark, 1300.),
    );
}

#[test]
fn settings_profiles_narrow_light() {
    goldens().assert(
        "settings-profiles-narrow-light",
        &profiles_page(profiles_backend(profiles_sample()), ThemeMode::Light, 460.),
    );
}

#[test]
fn settings_profiles_narrow_dark() {
    goldens().assert(
        "settings-profiles-narrow-dark",
        &profiles_page(profiles_backend(profiles_sample()), ThemeMode::Dark, 460.),
    );
}

#[test]
fn settings_profile_editor_light() {
    goldens().assert(
        "settings-profile-editor-light",
        &profile_editor(
            profiles_backend(profiles_sample()),
            ThemeMode::Light,
            1300.,
            Some(0),
        ),
    );
}

#[test]
fn settings_profile_editor_dark() {
    goldens().assert(
        "settings-profile-editor-dark",
        &profile_editor(
            profiles_backend(profiles_sample()),
            ThemeMode::Dark,
            1300.,
            Some(0),
        ),
    );
}

#[test]
fn settings_profile_editor_narrow_light() {
    goldens().assert(
        "settings-profile-editor-narrow-light",
        &profile_editor(
            profiles_backend(profiles_sample()),
            ThemeMode::Light,
            460.,
            Some(0),
        ),
    );
}

#[test]
fn settings_profile_editor_narrow_dark() {
    goldens().assert(
        "settings-profile-editor-narrow-dark",
        &profile_editor(
            profiles_backend(profiles_sample()),
            ThemeMode::Dark,
            460.,
            Some(0),
        ),
    );
}

/// The models of the profile screenshots. Claude needs a key, OpenAI doesn't.
fn profile_models() -> arko_studio::backend::ModelChoices {
    use arko::OpenAiAuth::ApiKey;
    use arko_studio::backend::{ModelChoice, ModelChoices, ModelGroup};
    let group = |name: &str, short, needs: Option<&str>, way, models: &[(&str, &str)]| ModelGroup {
        name: name.into(),
        needs: needs.map(str::to_string),
        models: models
            .iter()
            .map(|(name, alias)| ModelChoice {
                name: (*name).into(),
                alias: (*alias).into(),
                billing: None,
            })
            .collect(),
        openai_auth: way,
        way: Some(short),
    };
    ModelChoices {
        groups: vec![
            group(
                "Anthropic · API",
                "Anthropic API",
                Some("ANTHROPIC_API_KEY"),
                None,
                &[("claude-opus-5-5", "opus"), ("claude-haiku-5-5", "haiku")],
            ),
            group(
                "OpenAI · API",
                "OpenAI API",
                None,
                Some(ApiKey),
                &[("gpt-6.1-sol", "sol")],
            ),
        ],
        openai_auth: Some(ApiKey),
        ..ModelChoices::default()
    }
}

/// Adds read-only project and repository profiles to the user's profiles.
fn profiles_with_project() -> arko_studio::backend::profiles::Profiles {
    use arko::profiles::Profile;
    use arko_studio::backend::profiles::{Entry, List, Project, Unreadable};
    let mut lint = Profile::new("lint", "Runs the linter and reports what it finds");
    lint.model = Some("haiku".into());
    let mut docs = Profile::new("docs-writer", "Writes the changelog entry for a change");
    docs.model = Some("sol".into());
    docs.effort = Some(arko::Effort::Medium);
    // The project's lint is in the older .agents/profiles.
    let entry = |profile: Profile, older: bool| Entry {
        file: format!(
            "/home/ada/src/arko/{}/{}.md",
            if older {
                ".agents/profiles"
            } else {
                ".arko/profiles"
            },
            profile.name
        )
        .into(),
        note: profile.model_problem(),
        profile,
        older,
    };
    let mut profiles = profiles_sample();
    profiles.projects.push(Project {
        folder: "/home/ada/src/arko".into(),
        older_folder: true,
        list: List {
            entries: vec![entry(docs, false), entry(lint, true)],
            unreadable: vec![Unreadable {
                file: "/home/ada/src/arko/.agents/profiles/torn.md".into(),
                reason: "it has no description".into(),
            }],
        },
    });
    let mut triage = Profile::new("triage", "Sorts new issues by area");
    triage.model = Some("haiku".into());
    profiles.repositories.push(Project {
        folder: "/home/ada/src/mesa".into(),
        older_folder: false,
        list: List {
            entries: vec![Entry {
                file: "/home/ada/src/mesa/.arko/profiles/triage.md".into(),
                note: triage.model_problem(),
                profile: triage,
                older: false,
            }],
            unreadable: Vec::new(),
        },
    });
    profiles
}

#[test]
fn settings_profiles_needing_a_key_light() {
    goldens().assert(
        "settings-profiles-key-light",
        &profile_editor(
            profiles_backend(profiles_sample()).with_models(profile_models()),
            ThemeMode::Light,
            1300.,
            Some(1),
        ),
    );
}

#[test]
fn settings_profiles_needing_a_key_dark() {
    goldens().assert(
        "settings-profiles-key-dark",
        &profile_editor(
            profiles_backend(profiles_sample()).with_models(profile_models()),
            ThemeMode::Dark,
            1300.,
            Some(1),
        ),
    );
}

#[test]
fn settings_profiles_project_light() {
    goldens().assert(
        "settings-profiles-project-light",
        &profiles_page(
            profiles_backend(profiles_with_project()).with_models(profile_models()),
            ThemeMode::Light,
            1300.,
        ),
    );
}

#[test]
fn settings_profiles_project_dark() {
    goldens().assert(
        "settings-profiles-project-dark",
        &profiles_page(
            profiles_backend(profiles_with_project()).with_models(profile_models()),
            ThemeMode::Dark,
            1300.,
        ),
    );
}

/// The app's icon, the image the transcript's tool call shows.
const PNG: &[u8] = include_bytes!(
    "../packaging/linux/icons/hicolor/256x256/apps/com.mesahillsresearch.ArkoStudio.png"
);

/// The transcript's feed, fed as a session feeds it.
mod feed {
    use std::collections::HashMap;

    use arko::images::ImageRef;
    use arko::remote::{CallStatus, Delivery, Feed, Kind, Level, Source, WorkerChange};
    use arko_agents::AgentEvent;
    use arko_workflows::WorkflowEvent;
    use serde_json::Value;
    use uuid::Uuid;

    fn event(event: AgentEvent) -> WorkflowEvent {
        WorkflowEvent {
            timestamp: chrono::Utc::now(),
            workflow_run_id: Uuid::nil(),
            agent_name: "main".into(),
            agent_run_id: Uuid::nil(),
            event,
        }
    }

    fn say(feed: &Feed, text: &str) {
        feed.event(
            &event(AgentEvent::AssistantResponseChunk(text.into())),
            None,
        );
    }

    fn call(feed: &Feed, tool: &str, parameters: &[(&str, Value)]) -> Uuid {
        let id = Uuid::new_v4();
        let parameters: HashMap<String, Value> = parameters
            .iter()
            .map(|(key, value)| (key.to_string(), value.clone()))
            .collect();
        feed.event(
            &event(AgentEvent::ToolCallFormatted {
                tool_call_id: id,
                tool_name: tool.into(),
                parameters,
            }),
            None,
        );
        id
    }

    fn result(feed: &Feed, id: Uuid, tool: &str, output: &str) {
        feed.event(
            &event(AgentEvent::ToolResult {
                tool_call_id: id,
                tool_name: tool.into(),
                output: output.into(),
                receipt: None,
            }),
            None,
        );
    }

    const ANSWER: &str = "The parser now reads its input as it arrives. Each chunk goes \
through `Parser::feed`, and a finished block is never parsed again.

## What changed

- `Parser::feed` takes a chunk and returns the blocks it completed.
- The open block keeps its state between chunks.

```rust
pub fn feed(&mut self, chunk: &str) -> Vec<Block> {
    self.pending.push_str(chunk);
    let mut done = Vec::new();
    while let Some(end) = self.block_end() {
        let text: String = self.pending.drain(..end).collect();
        done.push(Block::parse(&text));
    }
    done
}
```

The new test streams a document one byte at a time and compares the blocks with a \
parse of the whole text.";

    /// Builds a file read, a message to a worker, and a two-line command
    /// with their results available in the details.
    pub fn call_contents() -> Feed {
        let feed = Feed::new("main");
        feed.user("Plan the tokenizer's tests.", Source::App, Delivery::Turn);
        feed.turn_started();
        let read = call(
            &feed,
            "read_file",
            &[("path", "src/parse.rs".into()), ("start_line", 9.into())],
        );
        result(
            &feed,
            read,
            "read_file",
            "9 | pub fn parse(text: &str) -> Vec<Block> {\n10 |     let mut parser = Parser::new();\n11 |     parser.feed(text)\n12 | }\n",
        );
        let message = call(
            &feed,
            "message_agent",
            &[
                ("to", "r1".into()),
                (
                    "message",
                    "Use plan B for the tokenizer, and keep the old tests.".into(),
                ),
            ],
        );
        result(&feed, message, "message_agent", "Sent to r1.");
        let command = call(
            &feed,
            "shell",
            &[("command", "cd parse\ncargo test tokenizer".into())],
        );
        result(
            &feed,
            command,
            "shell",
            "exit code 0, 1.2 s\nrunning 4 tests\ntest result: ok. 4 passed; 0 failed",
        );
        feed
    }

    /// A finished call of each kind the content model has, as a session
    /// shows them.
    pub fn call_kinds() -> Feed {
        let feed = Feed::new("main");
        feed.user(
            "Make the tokenizer take its input in chunks, then have r1 review it.",
            Source::App,
            Delivery::Turn,
        );
        feed.turn_started();
        let read = call(
            &feed,
            "read_file",
            &[
                ("path", "src/tokenizer.rs".into()),
                ("start_line", 12.into()),
            ],
        );
        result(
            &feed,
            read,
            "read_file",
            "12 | pub fn tokens(text: &str) -> Vec<Token> {\n13 |     let mut out = Vec::new();\n14 |     for word in text.split_whitespace() {\n15 |         out.push(Token::new(word));\n16 |     }\n17 |     out\n18 | }\n",
        );
        let search = call(
            &feed,
            "index_search",
            &[
                (
                    "query",
                    "where the tokenizer keeps a partial token between two chunks of input, and where it hands it back".into(),
                ),
                ("index", "parser".into()),
                ("mode", "semantic".into()),
            ],
        );
        result(
            &feed,
            search,
            "index_search",
            "3 results from parser (code, semantic):\nsrc/tokenizer.rs:12-18 · fn tokens\n    pub fn tokens(text: &str) -> Vec<Token> {\nsrc/parse.rs:40-58 · impl Parser › fn feed\nsrc/lib.rs:1-12 · mod tokenizer\n",
        );
        let list = call(&feed, "list_files", &[("directory", "src".into())]);
        result(
            &feed,
            list,
            "list_files",
            "lib.rs\nparse.rs\ntokenizer.rs\n",
        );
        let edit = call(
            &feed,
            "edit_file",
            &[
                ("path", "src/tokenizer.rs".into()),
                (
                    "old_string",
                    "pub fn tokens(text: &str) -> Vec<Token> {\n".into(),
                ),
                (
                    "new_string",
                    "pub fn feed(&mut self, chunk: &str) -> Vec<Token> {\n".into(),
                ),
            ],
        );
        result(
            &feed,
            edit,
            "edit_file",
            "Edited src/tokenizer.rs at lines 12-12",
        );
        let write = call(
            &feed,
            "write_file",
            &[
                ("path", "src/tokenizer_tests.rs".into()),
                (
                    "content",
                    "use super::*;\n\n#[test]\nfn a_token_split_across_chunks_comes_whole() {\n    let mut tokenizer = Tokenizer::default();\n    assert!(tokenizer.feed(\"str\").is_empty());\n    assert_eq!(tokenizer.feed(\"eam \"), [Token::new(\"stream\")]);\n}\n".into(),
                ),
            ],
        );
        result(
            &feed,
            write,
            "write_file",
            "Wrote 8 lines to src/tokenizer_tests.rs",
        );
        let build = call(
            &feed,
            "shell",
            &[("command", "cargo build -p parse".into())],
        );
        result(&feed, build, "shell", "exit code 0, 4.2 s\n(no output)");
        let status = call(&feed, "shell", &[("command", "git status --short".into())]);
        result(
            &feed,
            status,
            "shell",
            "exit code 0, 0.1 s\n M src/tokenizer.rs\n?? src/tokenizer_tests.rs",
        );
        let two = call(
            &feed,
            "shell",
            &[("command", "cd parse\ncargo test tokenizer".into())],
        );
        result(
            &feed,
            two,
            "shell",
            "exit code 0, 1.2 s\nrunning 4 tests\ntest result: ok. 4 passed; 0 failed",
        );
        let failing = call(
            &feed,
            "shell",
            &[("command", "cargo clippy -p parse".into())],
        );
        result(
            &feed,
            failing,
            "shell",
            "exit code 101, 3.1 s\nerror: unused variable: `rest`\n  --> src/tokenizer.rs:20:13\n\nerror: could not compile `parse` (lib) due to 1 previous error",
        );
        let missing = call(&feed, "read_file", &[("path", "src/stream.rs".into())]);
        feed.event(
            &event(AgentEvent::ErrorEncountered {
                error_message: "Tool 'read_file' execution failed: src/stream.rs doesn't exist. The tokenizer is in src/tokenizer.rs and the parser in src/parse.rs.".into(),
                requires_approval_to_retry: false,
                tool_call_id: Some(missing),
                error_kind: None,
            }),
            None,
        );
        let message = call(
            &feed,
            "message_agent",
            &[
                ("to", "r1".into()),
                (
                    "message",
                    "Review the chunked tokenizer in src/tokenizer.rs and its test. Say if a token split across three chunks comes out whole.".into(),
                ),
            ],
        );
        result(&feed, message, "message_agent", "Sent to r1.");
        let wait = call(&feed, "wait_for_agents", &[("runs", "r1".into())]);
        result(
            &feed,
            wait,
            "wait_for_agents",
            "[mail 1] r1 (agent `worker`) finished. Its report:\nThe tokenizer keeps the partial token between chunks, and the test covers two chunks. A third is handled the same way. Nothing blocks a merge.\n[end of mail 1]",
        );
        let note = call(
            &feed,
            "keep_note",
            &[(
                "text",
                "The tokenizer takes chunks now. Its tests are in src/tokenizer_tests.rs.".into(),
            )],
        );
        result(&feed, note, "keep_note", "Kept note 3.");
        let skill = call(&feed, "load_skill", &[("name", "root-cause".into())]);
        result(
            &feed,
            skill,
            "load_skill",
            "--- BEGIN SKILL: root-cause ---\n# Root cause\n\nFix a bug where it starts, not where it shows.\n\n1. Reproduce it with a failing test.\n2. Find the first wrong value, and why it's wrong.\n--- END SKILL: root-cause ---\n",
        );
        let issue = call(
            &feed,
            "mcp__github__create_issue",
            // (One argument, since Arko lists several in no set order.)
            &[(
                "title",
                "Tokenizer drops a token split across chunks".into(),
            )],
        );
        result(
            &feed,
            issue,
            "mcp__github__create_issue",
            "Created #412 https://github.com/example/parser/issues/412",
        );
        {
            use arko::remote::{JobKind, JobStart, MAIN_AGENT};
            let job = Uuid::new_v4();
            let started = chrono::Utc::now().timestamp_millis() - 60_000;
            let id = call(
                &feed,
                "monitor_start",
                &[
                    ("command", "npm run dev".into()),
                    ("pattern", "error|warn".into()),
                ],
            );
            feed.job_started(
                JobStart::new(job, MAIN_AGENT, JobKind::Monitor, "npm run dev")
                    .made_by(id)
                    .started(started)
                    .monitoring("lines that match error|warn", started + 30 * 60_000),
            );
            result(
                &feed,
                id,
                "monitor_start",
                &format!("Monitor {job} started. It watches `npm run dev`."),
            );
        }
        let options = call(&feed, "worker_options", &[]);
        result(
            &feed,
            options,
            "worker_options",
            "Prefer the models on your plans.\nProfiles:\n- reviewer: opus, high effort\n- builder: sonnet",
        );
        feed
    }

    /// Builds chains of 2, 3, and 5 commands. The examples include a
    /// pipeline, a long command, and a heredoc.
    pub fn chains() -> Feed {
        let feed = Feed::new("main");
        feed.user("Test the tokenizer.", Source::App, Delivery::Turn);
        feed.turn_started();
        let ran = |command: &str, output: &str| {
            let id = call(&feed, "shell", &[("command", command.into())]);
            result(&feed, id, "shell", output);
        };
        ran(
            "cd parse\ncargo test tokenizer",
            "exit code 0, 1.2 s\nrunning 4 tests\ntest result: ok. 4 passed; 0 failed",
        );
        ran(
            "cd parse\ncargo test tokenizer 2>&1 | tail -2\ngit status --short",
            "exit code 0, 1.3 s\ntest tokenizer::a_token_split_across_chunks_comes_whole ... ok\ntest result: ok. 4 passed; 0 failed\n M src/tokenizer.rs",
        );
        ran(
            "cd ~/src/parser && git pull --rebase\ncargo fmt --check; cargo test --workspace --no-fail-fast -- --test-threads=4 2>&1 | grep -E '^(test result|failures|error)'\ngit status --short",
            "exit code 0, 9.8 s\nAlready up to date.\ntest result: ok. 41 passed; 0 failed\n M src/tokenizer.rs",
        );
        ran(
            "RUSTFLAGS=\"-C target-cpu=native\" cargo run --release -p parse --bin bench -- --input tests/fixtures/large-document.md --iterations 200 --warmup 20 --output target/bench/large-document.json --format json --compare target/bench/baseline.json",
            "exit code 0, 41.0 s\nlarge-document.md: 3.1 ms a parse, 2% faster than the baseline",
        );
        ran(
            "cat > src/tokenizer_tests.rs <<'EOF'\nuse super::*;\n\n#[test]\nfn a_token_split_across_chunks_comes_whole() {\n    let mut tokenizer = Tokenizer::default();\n    assert!(tokenizer.feed(\"str\").is_empty());\n}\nEOF\ncargo test tokenizer",
            "exit code 0, 1.1 s\nrunning 5 tests\ntest result: ok. 5 passed; 0 failed",
        );
        feed
    }

    /// A reply still streaming, with a note the user typed meanwhile that
    /// the agent hasn't read yet.
    pub fn note_mid_reply() -> Feed {
        let feed = Feed::new("main");
        feed.user(
            "Make the parser streaming, and add a test that feeds it a byte at a time.",
            Source::App,
            Delivery::Turn,
        );
        feed.turn_started();
        say(
            &feed,
            "The parser now reads its input as it arrives. Each chunk go",
        );
        feed.note(
            "Keep `parse` as a wrapper for now.",
            Source::App,
            1,
            Vec::new(),
        );
        say(
            &feed,
            "es through `Parser::feed`, and a finished block is never parsed again.",
        );
        feed
    }

    /// Shows failures of a nested worker and a worker started by the main
    /// agent.
    pub fn nested_failures() -> Feed {
        let feed = Feed::new("main");
        feed.user(
            "Review the parser and count the tokens it makes.",
            Source::App,
            Delivery::Turn,
        );
        feed.turn_started();
        feed.worker("r1", "Review the parser", WorkerChange::Started);
        feed.worker_under("r2", "r1");
        feed.worker("r2", "Count the tokens", WorkerChange::Started);
        let mut info = arko::remote::WorkerInfo::new();
        info.depth = 2;
        feed.worker_info("r2", info);
        feed.worker("r3", "Profile the renderer", WorkerChange::Started);
        for id in ["r2", "r3"] {
            let error = "the model gave no reply in 60 s";
            feed.worker(id, "", WorkerChange::Failed { error });
        }
        feed
    }

    /// Builds four background jobs. One is running, one finished, one
    /// stopped, and one failed. A separate running command can move to the
    /// background. Returns the feed and that command's item ID. The rows use
    /// `now` as the display time.
    pub fn background_jobs(now: i64) -> (Feed, u64) {
        use arko::remote::{JobKind, JobStart, JobState, MAIN_AGENT};

        let feed = Feed::new("main");
        feed.user(
            "Index the workspace, then build it.",
            Source::App,
            Delivery::Turn,
        );
        feed.turn_started();
        let moved = |tool: &str, parameters: &[(&str, Value)], started: i64| {
            let job = Uuid::new_v4();
            let id = call(&feed, tool, parameters);
            result(
                &feed,
                id,
                tool,
                &format!(
                    "in the background as job {job}, 95.3 s\nThe user moved this call to the background."
                ),
            );
            feed.job_started(
                JobStart::new(job, MAIN_AGENT, JobKind::Call, tool)
                    .made_by(id)
                    .started(started),
            );
            job
        };
        let minutes = |n: i64| now - n * 60_000 - 5_000;
        let finished = moved("index_create", &[("path", "docs".into())], minutes(4));
        feed.job_ended(finished, JobState::Finished, None);
        let stopped = moved(
            "mcp__github__search_code",
            &[("q", "parser".into())],
            minutes(2),
        );
        feed.job_ended(stopped, JobState::Stopped, None);
        let failed = moved("mcp__slow__lookup", &[("word", "mesa".into())], minutes(1));
        feed.job_ended(
            failed,
            JobState::Failed,
            Some("the server went away".into()),
        );
        moved("index_create", &[("path", ".".into())], minutes(3));
        call(
            &feed,
            "shell",
            &[("command", "cargo build --release".into())],
        );
        let running = feed.subscribe().0.items.last().unwrap().id;
        (feed, running)
    }

    /// Builds four monitor calls. One has sent three alerts and is still
    /// running. The others expired, stopped, or had a command fail. The rows
    /// use `now` as the display time 8 minutes and 10 seconds after the
    /// running monitor started.
    pub fn monitors(now: i64) -> Feed {
        use arko::remote::{JobKind, JobStart, JobState, MAIN_AGENT};

        let feed = Feed::new("main");
        feed.user(
            "Run the dev server and the tests, and tell me when something breaks.",
            Source::App,
            Delivery::Turn,
        );
        // The feed times their ends by its own clock, so the ended ones
        // started 30 minutes before it.
        let ago = chrono::Utc::now().timestamp_millis() - 30 * 60_000 - 5_000;
        let monitor = |command: &str, pattern: &str, started: i64| {
            let job = Uuid::new_v4();
            let id = call(
                &feed,
                "monitor_start",
                &[("command", command.into()), ("pattern", pattern.into())],
            );
            feed.job_started(
                JobStart::new(job, MAIN_AGENT, JobKind::Monitor, command)
                    .made_by(id)
                    .started(started)
                    .monitoring(format!("lines that match {pattern}"), started + 30 * 60_000),
            );
            result(
                &feed,
                id,
                "monitor_start",
                &format!("Monitor {job} started. It watches `{command}`."),
            );
            job
        };
        let expired = monitor("cargo watch -x test", "FAILED", ago);
        feed.job_changed(expired, 4, ago + 30 * 60_000);
        feed.job_ended(expired, JobState::Expired, None);
        let stopped = monitor("tail -F logs/app.log", "panic", ago);
        feed.job_ended(stopped, JobState::Stopped, None);
        let failed = monitor("npm run e2e -- --watch", "fail", ago);
        feed.job_changed(failed, 1, ago + 30 * 60_000);
        feed.job_ended(failed, JobState::Failed, Some("exit 1".into()));
        let started = now - 8 * 60_000 - 10_000;
        let running = monitor("npm run dev", "error|warn", started);
        feed.job_changed(running, 3, started + 30 * 60_000);
        feed
    }

    /// Builds six consecutive calls with four completed reads, a running
    /// monitor, and a running command that can move to the background.
    /// Returns the feed and the command's item ID. The rows use `now` as the
    /// display time.
    pub fn many_calls(now: i64) -> (Feed, u64) {
        use arko::remote::{JobKind, JobStart, MAIN_AGENT};

        let feed = Feed::new("main");
        feed.user(
            "Find where the parser reads its input, watch the dev server and build it.",
            Source::App,
            Delivery::Turn,
        );
        feed.turn_started();
        for path in ["src/parse.rs", "src/block.rs", "src/input.rs", "src/lib.rs"] {
            let read = call(&feed, "read_file", &[("path", path.into())]);
            result(&feed, read, "read_file", "1 | pub struct Parser {\n2 | }\n");
        }
        let (started, job) = (now - 8 * 60_000 - 10_000, Uuid::new_v4());
        let id = call(
            &feed,
            "monitor_start",
            &[
                ("command", "npm run dev".into()),
                ("pattern", "error".into()),
            ],
        );
        feed.job_started(
            JobStart::new(job, MAIN_AGENT, JobKind::Monitor, "npm run dev")
                .made_by(id)
                .started(started)
                .monitoring("lines that match error", started + 30 * 60_000),
        );
        result(
            &feed,
            id,
            "monitor_start",
            &format!("Monitor {job} started. It watches `npm run dev`."),
        );
        call(
            &feed,
            "shell",
            &[("command", "cargo build --release".into())],
        );
        let running = feed.subscribe().0.items.last().unwrap().id;
        (feed, running)
    }

    /// A turn whose agent waits on the model after a call's result.
    pub fn working_after_a_call() -> Feed {
        let feed = Feed::new("main");
        feed.user(
            "Make the parser streaming, and add a test that feeds it a byte at a time.",
            Source::App,
            Delivery::Turn,
        );
        feed.turn_started();
        let read = call(
            &feed,
            "read_file",
            &[
                ("path", "src/parse.rs".into()),
                ("start_line", 1.into()),
                ("end_line", 120.into()),
            ],
        );
        result(&feed, read, "read_file", "1 | pub struct Parser {\n2 | }\n");
        feed
    }

    /// Builds a turn with a completed command, an unread note, and a running
    /// command. When the second command finishes, it joins the first
    /// command's Quiet row.
    pub fn command_waits() -> Feed {
        let feed = Feed::new("main");
        feed.user("Find where the parser starts.", Source::App, Delivery::Turn);
        feed.turn_started();
        let ls = call(&feed, "shell", &[("command", "ls src".into())]);
        result(&feed, ls, "shell", "exit code 0, 0.1 s\nmain.rs\nparse.rs");
        feed.note("Skip the tests folder.", Source::App, 1, Vec::new());
        call(&feed, "shell", &[("command", "rg -n parse src".into())]);
        feed
    }

    /// Builds a turn that uses “parser” in the thinking and reply across
    /// Markdown elements with different text colours.
    pub fn markdown() -> Feed {
        let feed = Feed::new("main");
        feed.user("How does the parser stream?", Source::App, Delivery::Turn);
        feed.turn_started();
        feed.event(
            &event(AgentEvent::ReasoningChunk(
                "The parser keeps the open block, and `Parser::feed` returns the rest.\n\nThe reply says so."
                    .into(),
            )),
            None,
        );
        let reply = "The parser now streams, as [the parser notes](https://example.com/parser) \
                     and `Parser::feed` say.\n\n\
                     > The old parser read the whole text first.\n\n\
                     | Step | What the parser does |\n| --- | --- |\n\
                     | feed | It keeps the parser's open block. |\n\n\
                     ```rust\nlet mut parser = Parser::new();\nparser.feed(chunk);\n```\n";
        say(&feed, reply);
        feed.reply(reply);
        feed.turn_ended("9 s · $0.031 · context 12k", None);
        feed
    }

    /// A step of a worker's, as its own feed lane has it.
    fn worker_event(feed: &Feed, worker: &str, event: AgentEvent) {
        let mut event = self::event(event);
        event.agent_name = "worker".into();
        feed.event(&event, Some(worker));
    }

    /// The ID of the background job the session below starts.
    pub const DESIGN_JOB: &str = "12345678-1111-2222-3333-444455556666";

    /// Replays the sample session through step `until` (1 to 33). The agent
    /// clears a build, starts background tests, and reads three files with
    /// thoughts between reads. After a long thought, the agent edits a file,
    /// asks a worker, runs a failing test and a passing test, and replies.
    pub fn design(until: usize) -> Feed {
        use arko::remote::{JobKind, JobStart, JobState, WorkerChange};

        let feed = Feed::new("main");
        let think = |text: &str| feed.event(&event(AgentEvent::ReasoningChunk(text.into())), None);
        let run = |tool: &str, parameters: &[(&str, Value)], output: &str| {
            let id = call(&feed, tool, parameters);
            result(&feed, id, tool, output);
        };
        let job: Uuid = DESIGN_JOB.parse().unwrap();
        for step in 1..=until {
            match step {
                1 => {
                    feed.user(
                        "Fix the stale cache test, check the neighbouring code, and ask a worker to check the fixture.",
                        Source::App,
                        Delivery::Turn,
                    );
                    feed.turn_started();
                }
                2 => think("I’ll clear the scratch build first."),
                3 => run(
                    "shell",
                    &[("command", "rm -rf target/x".into())],
                    "exit code 0, 0.1 s\n(no output)",
                ),
                4 => {
                    let id = call(
                        &feed,
                        "terminal_start",
                        &[
                            ("command", "cargo-locked test cache".into()),
                            ("terminal", false.into()),
                        ],
                    );
                    feed.job_started(
                        JobStart::new(job, "main", JobKind::Command, "cargo-locked test cache")
                            .made_by(id),
                    );
                    result(
                        &feed,
                        id,
                        "terminal_start",
                        &format!("{{\"job_id\":\"{job}\",\"state\":\"running\"}}"),
                    );
                }
                5 => think("The cache"),
                6 => think(
                    " test is running in the background. I can record the expected result while it runs.",
                ),
                7 | 17 => run(
                    "keep_note",
                    &[
                        (
                            "text",
                            if step == 7 {
                                "The cache fixture must expire before its value is read."
                            } else {
                                "The comparison now expires the value at its deadline."
                            }
                            .into(),
                        ),
                        ("replaces", 1.into()),
                    ],
                    "Changed note 1.",
                ),
                8 | 18 => {
                    let branch = if step == 8 {
                        "cache-check"
                    } else {
                        "fixture-check"
                    };
                    run(
                        "shell",
                        &[(
                            "command",
                            format!("git worktree add ../{branch} -b {branch}").into(),
                        )],
                        &format!(
                            "exit code 0, 0.1 s\nPreparing worktree (new branch '{branch}')\nHEAD is now at abc1234 Keep cached values until expiry"
                        ),
                    );
                }
                9 => run(
                    "read_file",
                    &[("path", "src/cache.rs".into())],
                    "1 | pub fn fresh(now: u64, expires: u64) -> bool {\n2 |     now <= expires\n3 | }",
                ),
                10 => think("The boundary is inclusive."),
                11 => run(
                    "read_file",
                    &[("path", "src/cache_tests.rs".into())],
                    "1 | #[test]\n2 | fn expires_at_the_deadline() {\n3 |     assert!(!fresh(10, 10));\n4 | }",
                ),
                12 => think("The test expects expiry at the deadline."),
                13 => run(
                    "read_file",
                    &[("path", "src/clock.rs".into())],
                    "1 | pub fn now() -> u64 {\n2 |     CLOCK.load(Ordering::Relaxed)\n3 | }",
                ),
                14 => think(
                    "The clock and the cache use the same units, so this looks like a boundary error rather than a timing problem. I should change the comparison and leave the clock alone.\n\nThe test already names the exact deadline. Keeping that test small makes the intended behaviour easier to read. A second check just before the deadline will show that the cache still returns a value while it is fresh.\n\nI’ll make the comparison strict, ask a worker to check the fixture, and then read the result of the background run. If it fails for another reason, I’ll inspect that output before changing anything else.",
                ),
                15 => run(
                    "edit_file",
                    &[
                        ("path", "src/cache.rs".into()),
                        ("old_string", "now <= expires".into()),
                        ("new_string", "now < expires".into()),
                    ],
                    "Edited src/cache.rs at line 2:\n1 | pub fn fresh(now: u64, expires: u64) -> bool {\n2 |     now < expires\n3 | }",
                ),
                16 => think("Now check the fixture independently."),
                19 => feed.worker(
                    "r3",
                    "Check that the cache fixture uses the same deadline as the test.",
                    WorkerChange::Started,
                ),
                20 => worker_event(
                    &feed,
                    "r3",
                    AgentEvent::ReasoningChunk(
                        "I’ll compare the fixture with the deadline assertion.".into(),
                    ),
                ),
                21 => {
                    let id = Uuid::new_v4();
                    let parameters: HashMap<String, Value> =
                        [("path".to_string(), "tests/fixtures/cache.json".into())].into();
                    worker_event(
                        &feed,
                        "r3",
                        AgentEvent::ToolCallFormatted {
                            tool_call_id: id,
                            tool_name: "read_file".into(),
                            parameters,
                        },
                    );
                    worker_event(
                        &feed,
                        "r3",
                        AgentEvent::ToolResult {
                            tool_call_id: id,
                            tool_name: "read_file".into(),
                            output: "1 | {\n2 |   \"now\": 10,\n3 |   \"expires\": 10\n4 | }"
                                .into(),
                            receipt: None,
                        },
                    );
                }
                22 => worker_event(
                    &feed,
                    "r3",
                    AgentEvent::ReasoningChunk(
                        "Both values are 10, exactly the boundary in the test.".into(),
                    ),
                ),
                23 => worker_event(
                    &feed,
                    "r3",
                    AgentEvent::AssistantResponseChunk(
                        "The fixture and assertion both use the deadline 10.".into(),
                    ),
                ),
                24 => feed.worker(
                    "r3",
                    "",
                    WorkerChange::Finished {
                        report: "The fixture and assertion both use the deadline 10.",
                    },
                ),
                25 => run(
                    "shell",
                    &[("command", "cargo-locked test cache -- --excat".into())],
                    "exit code 101, 1.0 s\nerror: Unrecognized option: 'excat'",
                ),
                26 => think("I misspelled the exact-test option."),
                27 => think(" I should use the full test path instead of changing the test."),
                28 => run(
                    "shell",
                    &[(
                        "command",
                        "cargo-locked test cache_tests::expires_at_the_deadline -- --exact".into(),
                    )],
                    "exit code 0, 0.2 s\nrunning 1 test\ntest cache_tests::expires_at_the_deadline ... ok\ntest result: ok. 1 passed; 0 failed",
                ),
                29 => think("The focused check passes."),
                30 => feed.job_ended(job, JobState::Finished, None),
                31 => think(
                    " The worker agrees with the fixture, and the background run has finished. The reply can explain the boundary change in one sentence.",
                ),
                32 => say(
                    &feed,
                    "Changed the cache to expire at its deadline. The focused test passes, and the fixture uses the same deadline.",
                ),
                _ => {
                    feed.reply(
                        "Changed the cache to expire at its deadline. The focused test passes, and the fixture uses the same deadline.",
                    );
                    feed.turn_ended("48 s · $0.212", None);
                }
            }
        }
        feed
    }

    /// A finished turn with each kind of row, and a second one running with
    /// an image a tool returned.
    pub fn representative() -> Feed {
        let feed = Feed::new("main");
        feed.user(
            "Make the parser streaming, and add a test that feeds it a byte at a time.",
            Source::App,
            Delivery::Turn,
        );
        feed.turn_started();
        feed.event(
            &event(AgentEvent::ReasoningChunk(
                "The parser takes a whole string today.".into(),
            )),
            None,
        );
        let read = call(
            &feed,
            "read_file",
            &[
                ("path", "src/parse.rs".into()),
                ("start_line", 1.into()),
                ("end_line", 120.into()),
            ],
        );
        result(&feed, read, "read_file", "1 | pub struct Parser {\n2 | }\n");
        let edit = call(
            &feed,
            "edit_file",
            &[
                ("path", "src/parse.rs".into()),
                (
                    "old_string",
                    "pub fn parse(text: &str) -> Vec<Block> {\n".into(),
                ),
                (
                    "new_string",
                    "pub fn feed(&mut self, chunk: &str) -> Vec<Block> {\n".into(),
                ),
            ],
        );
        result(
            &feed,
            edit,
            "edit_file",
            "Edited src/parse.rs at lines 40-40",
        );
        let test = call(&feed, "shell", &[("command", "cargo test -p parse".into())]);
        result(
            &feed,
            test,
            "shell",
            "exit code 101, 3.1 s\nrunning 12 tests\ntest streams_a_byte_at_a_time ... FAILED\n\
             test result: FAILED. 11 passed; 1 failed",
        );
        let again = call(&feed, "shell", &[("command", "cargo test -p parse".into())]);
        result(
            &feed,
            again,
            "shell",
            "exit code 0, 2.9 s\nrunning 12 tests\ntest result: ok. 12 passed; 0 failed",
        );
        say(&feed, ANSWER);
        feed.reply(ANSWER);
        feed.turn_ended("48 s · $0.212 (session $1.04) · context 61k", None);

        feed.user("Now fuzz it.", Source::App, Delivery::Turn);
        feed.turn_started();
        feed.worker(
            "r1",
            "Write a fuzz target for the parser",
            WorkerChange::Started,
        );
        feed.notice(Level::Warn, "rate limited, retrying in 4 s (attempt 1)");
        // A file read that showed an image (as a resumed session has it).
        let mut read = arko::remote::Item::new(Kind::Call, "read assets/icon.png");
        read.id = 1;
        read.tool = Some("read_file".into());
        read.status = Some(CallStatus::Ok);
        read.images = vec![ImageRef {
            id: 1,
            mime: "image/png".into(),
            label: "assets/icon.png".into(),
            bytes: super::PNG.len(),
        }];
        feed.restore(vec![read]);
        call(
            &feed,
            "shell",
            &[(
                "command",
                "cargo fuzz run parser -- -max_total_time=60".into(),
            )],
        );
        feed
    }
}

/// Shows an unread note with an outline and muted text below a streaming
/// reply.
fn pending_note_window(mode: ThemeMode) -> Screenshot {
    use arko_studio::transcript::{AgentFilter, TranscriptView};
    use gpui_kit::AppContext as _;

    let mut app = ScreenshotApp::with_assets(Assets).unwrap();
    let mut settings = Prefs::default();
    settings.appearance.theme_mode = mode;
    settings.appearance.motion = Motion::Off;
    let backend = Arc::new(FakeBackend::sample("/arko", SystemTime::now()));
    let startup = Startup::for_tests(backend)
        .with_prefs(settings)
        .with_fonts(fonts::bundled());
    app.update(|cx| arko_studio::init(startup, cx));
    let feed = feed::note_mid_reply();
    let window = app
        .open_window_with(size(px(900.), px(300.)), 1., |options, cx| {
            gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| TranscriptView::new(&feed, AgentFilter::Main, window, cx))
            })
            .map(|(window, _)| window)
        })
        .unwrap();
    app.capture(window).unwrap()
}

#[test]
fn transcript_pending_note_light() {
    goldens().assert(
        "transcript-pending-note-light",
        &pending_note_window(ThemeMode::Light),
    );
}

#[test]
fn transcript_pending_note_dark() {
    goldens().assert(
        "transcript-pending-note-dark",
        &pending_note_window(ThemeMode::Dark),
    );
}

/// The failures of a worker's worker and of a worker of the main agent in the
/// main transcript, the first naming the worker that started it.
fn nested_failures_window(mode: ThemeMode) -> Screenshot {
    use arko_studio::transcript::{AgentFilter, TranscriptView};
    use gpui_kit::AppContext as _;

    let mut app = ScreenshotApp::with_assets(Assets).unwrap();
    let mut settings = Prefs::default();
    settings.appearance.theme_mode = mode;
    settings.appearance.motion = Motion::Off;
    let backend = Arc::new(FakeBackend::sample("/arko", SystemTime::now()));
    let startup = Startup::for_tests(backend)
        .with_prefs(settings)
        .with_fonts(fonts::bundled());
    app.update(|cx| arko_studio::init(startup, cx));
    let feed = feed::nested_failures();
    let window = app
        .open_window_with(size(px(640.), px(240.)), 1., |options, cx| {
            gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| {
                    let mut view = TranscriptView::new(&feed, AgentFilter::Main, window, cx);
                    // The cards show what the workers did, as they were left.
                    view.set_clock(|| WORKERS_NOW, cx);
                    view
                })
            })
            .map(|(window, _)| window)
        })
        .unwrap();
    app.capture(window).unwrap()
}

#[test]
fn transcript_nested_failures_light() {
    goldens().assert(
        "transcript-nested-failures-light",
        &nested_failures_window(ThemeMode::Light),
    );
}

#[test]
fn transcript_nested_failures_dark() {
    goldens().assert(
        "transcript-nested-failures-dark",
        &nested_failures_window(ThemeMode::Dark),
    );
}

/// Shows outcomes of completed background jobs, Stop for a running job, and
/// Move to background for a running command.
fn background_window(mode: ThemeMode) -> Screenshot {
    use arko_studio::transcript::{AgentFilter, TranscriptView};
    use gpui_kit::AppContext as _;

    let mut app = ScreenshotApp::with_assets(Assets).unwrap();
    let mut settings = Prefs::default();
    settings.appearance.theme_mode = mode;
    settings.appearance.motion = Motion::Off;
    let backend = Arc::new(FakeBackend::sample("/arko", SystemTime::now()));
    let startup = Startup::for_tests(backend)
        .with_prefs(settings)
        .with_fonts(fonts::bundled());
    app.update(|cx| arko_studio::init(startup, cx));
    let now = chrono::Utc::now().timestamp_millis();
    let (feed, running) = feed::background_jobs(now);
    // The command started 12 s ago.
    let shown_at = now + 12_000;
    let window = app
        .open_window_with(size(px(900.), px(260.)), 1., |options, cx| {
            gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| {
                    let mut view = TranscriptView::new(&feed, AgentFilter::Main, window, cx);
                    view.set_clock(move || shown_at, cx);
                    view.set_movable(&[running], cx);
                    view
                })
            })
            .map(|(window, _)| window)
        })
        .unwrap();
    app.capture(window).unwrap()
}

#[test]
fn transcript_background_light() {
    goldens().assert(
        "transcript-background-light",
        &background_window(ThemeMode::Light),
    );
}

#[test]
fn transcript_background_dark() {
    goldens().assert(
        "transcript-background-dark",
        &background_window(ThemeMode::Dark),
    );
}

/// Shows the outcomes of three monitors and a running monitor with its
/// alerts, end time, and Stop button.
fn monitors_window(mode: ThemeMode) -> Screenshot {
    use arko_studio::transcript::{AgentFilter, TranscriptView};
    use gpui_kit::AppContext as _;

    let mut app = ScreenshotApp::with_assets(Assets).unwrap();
    let mut settings = Prefs::default();
    settings.appearance.theme_mode = mode;
    settings.appearance.motion = Motion::Off;
    let backend = Arc::new(FakeBackend::sample("/arko", SystemTime::now()));
    let startup = Startup::for_tests(backend)
        .with_prefs(settings)
        .with_fonts(fonts::bundled());
    app.update(|cx| arko_studio::init(startup, cx));
    let now = chrono::Utc::now().timestamp_millis();
    let feed = feed::monitors(now);
    let window = app
        .open_window_with(size(px(900.), px(260.)), 1., |options, cx| {
            gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| {
                    let mut view = TranscriptView::new(&feed, AgentFilter::Main, window, cx);
                    view.set_clock(move || now, cx);
                    view
                })
            })
            .map(|(window, _)| window)
        })
        .unwrap();
    app.capture(window).unwrap()
}

#[test]
fn transcript_monitors_light() {
    goldens().assert(
        "transcript-monitors-light",
        &monitors_window(ThemeMode::Light),
    );
}

#[test]
fn transcript_monitors_dark() {
    goldens().assert(
        "transcript-monitors-dark",
        &monitors_window(ThemeMode::Dark),
    );
}

/// Shows six calls in collapsed Quiet rows. The reads share a row. The
/// running monitor has a row with Stop and the running command has one with
/// Move to background.
fn group_window(mode: ThemeMode) -> Screenshot {
    use arko_studio::transcript::{AgentFilter, TranscriptView};
    use gpui_kit::AppContext as _;

    let mut app = ScreenshotApp::with_assets(Assets).unwrap();
    let mut settings = Prefs::default();
    settings.appearance.theme_mode = mode;
    settings.appearance.motion = Motion::Off;
    settings.view = prefs::TranscriptView::Quiet;
    let backend = Arc::new(FakeBackend::sample("/arko", SystemTime::now()));
    let startup = Startup::for_tests(backend)
        .with_prefs(settings)
        .with_fonts(fonts::bundled());
    app.update(|cx| arko_studio::init(startup, cx));
    let now = chrono::Utc::now().timestamp_millis();
    let (feed, running) = feed::many_calls(now);
    // The command started 12 s ago.
    let shown_at = now + 12_000;
    let window = app
        .open_window_with(size(px(520.), px(220.)), 1., |options, cx| {
            gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| {
                    let mut view = TranscriptView::new(&feed, AgentFilter::Main, window, cx);
                    view.set_clock(move || shown_at, cx);
                    view.set_movable(&[running], cx);
                    view
                })
            })
            .map(|(window, _)| window)
        })
        .unwrap();
    app.capture(window).unwrap()
}

#[test]
fn transcript_group_light() {
    goldens().assert("transcript-group-light", &group_window(ThemeMode::Light));
}

#[test]
fn transcript_group_dark() {
    goldens().assert("transcript-group-dark", &group_window(ThemeMode::Dark));
}

/// "Working…" below a call's result, while the agent waits on the model.
fn working_window(mode: ThemeMode) -> Screenshot {
    use arko_studio::transcript::{AgentFilter, TranscriptView};
    use gpui_kit::AppContext as _;

    let mut app = ScreenshotApp::with_assets(Assets).unwrap();
    let mut settings = Prefs::default();
    settings.appearance.theme_mode = mode;
    settings.appearance.motion = Motion::Off;
    let backend = Arc::new(FakeBackend::sample("/arko", SystemTime::now()));
    let startup = Startup::for_tests(backend)
        .with_prefs(settings)
        .with_fonts(fonts::bundled());
    app.update(|cx| arko_studio::init(startup, cx));
    let feed = feed::working_after_a_call();
    let window = app
        .open_window_with(size(px(900.), px(220.)), 1., |options, cx| {
            gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| TranscriptView::new(&feed, AgentFilter::Main, window, cx))
            })
            .map(|(window, _)| window)
        })
        .unwrap();
    app.capture(window).unwrap()
}

#[test]
fn transcript_working_light() {
    goldens().assert(
        "transcript-working-light",
        &working_window(ThemeMode::Light),
    );
}

#[test]
fn transcript_working_dark() {
    goldens().assert("transcript-working-dark", &working_window(ThemeMode::Dark));
}

/// Quiet while a command waits to join the row of commands before it,
/// showing nowhere yet, so "Working…" stands at the end, below the note
/// the agent hasn't read.
fn command_waits_window(mode: ThemeMode) -> Screenshot {
    use arko_studio::transcript::{AgentFilter, TranscriptView};
    use gpui_kit::AppContext as _;

    let mut app = ScreenshotApp::with_assets(Assets).unwrap();
    let mut settings = Prefs::default();
    settings.appearance.theme_mode = mode;
    settings.appearance.motion = Motion::Off;
    settings.view = prefs::TranscriptView::Quiet;
    let backend = Arc::new(FakeBackend::sample("/arko", SystemTime::now()));
    let startup = Startup::for_tests(backend)
        .with_prefs(settings)
        .with_fonts(fonts::bundled());
    app.update(|cx| arko_studio::init(startup, cx));
    let feed = feed::command_waits();
    let window = app
        .open_window_with(size(px(900.), px(280.)), 1., |options, cx| {
            gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| TranscriptView::new(&feed, AgentFilter::Main, window, cx))
            })
            .map(|(window, _)| window)
        })
        .unwrap();
    app.capture(window).unwrap()
}

#[test]
fn transcript_command_waits_light() {
    goldens().assert(
        "transcript-command-waits-light",
        &command_waits_window(ThemeMode::Light),
    );
}

#[test]
fn transcript_command_waits_dark() {
    goldens().assert(
        "transcript-command-waits-dark",
        &command_waits_window(ThemeMode::Dark),
    );
}

/// Renders [`feed::design`] at `step` in `view` in a window 900 pixels wide
/// by `height`. The `open` list identifies Quiet rows and counts by the
/// first call's line. It identifies individual calls and thoughts by their
/// own lines.
fn design_window(
    mode: ThemeMode,
    view: prefs::TranscriptView,
    step: usize,
    height: f32,
    open: &[(&str, &str)],
) -> Screenshot {
    use arko_studio::transcript::{AgentFilter, TranscriptView};
    use gpui_kit::AppContext as _;

    let mut app = ScreenshotApp::with_assets(Assets).unwrap();
    let mut settings = Prefs::default();
    settings.appearance.theme_mode = mode;
    settings.appearance.motion = Motion::Off;
    settings.view = view;
    let backend = Arc::new(FakeBackend::sample("/arko", SystemTime::now()));
    let startup = Startup::for_tests(backend)
        .with_prefs(settings)
        .with_fonts(fonts::bundled());
    app.update(|cx| arko_studio::init(startup, cx));
    let feed = feed::design(step);
    let items = feed.subscribe().0.items;
    let find = |line: &str| {
        items
            .iter()
            .find(|item| item.text.starts_with(line))
            .map(|item| item.id)
            .unwrap_or_else(|| panic!("no item {line}"))
    };
    let open: Vec<(&str, u64)> = open
        .iter()
        .map(|(what, line)| (*what, find(line)))
        .collect();
    // The worker ran 2 s.
    let now = chrono::Utc::now().timestamp_millis() + 2_000;
    let mut opened = None;
    let window = app
        .open_window_with(size(px(900.), px(height)), 1., |options, cx| {
            gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| {
                    let mut view = TranscriptView::new(&feed, AgentFilter::Main, window, cx);
                    view.set_clock(move || now, cx);
                    view
                })
            })
            .map(|(window, view)| {
                opened = Some(view);
                window
            })
        })
        .unwrap();
    let view = opened.unwrap();
    app.run_until_parked();
    app.update_window(window, |_, _, cx| {
        view.update(cx, |view, cx| {
            for (what, id) in open {
                match what {
                    "row" => view.set_row_open(id, true, cx),
                    "count" => view.set_count_open(id, true, cx),
                    _ => view.set_expanded(id, true, cx),
                }
            }
        })
    })
    .unwrap();
    app.capture(window).unwrap()
}

/// A screenshot case for [`design_window`] with a name, view, step, window
/// height, and list of items to open.
type DesignState = (
    &'static str,
    prefs::TranscriptView,
    usize,
    f32,
    &'static [(&'static str, &'static str)],
);

/// Captures each view in light and dark themes. Quiet shows closed rows, an
/// expanded read group with two calls open, and a thought streaming below
/// the read group. Other cases show Full and Messages with the turn count
/// closed or open in Messages.
#[test]
fn transcript_design() {
    use prefs::TranscriptView::{Full, Messages, Quiet};
    let states: [DesignState; 6] = [
        ("quiet-closed", Quiet, 33, 820., &[]),
        (
            "quiet-open",
            Quiet,
            33,
            1100.,
            &[
                ("row", "read src/cache.rs"),
                ("call", "read src/cache.rs"),
                ("call", "read src/cache_tests.rs"),
            ],
        ),
        (
            "live",
            Quiet,
            12,
            520.,
            &[("row", "read src/cache.rs"), ("call", "read src/cache.rs")],
        ),
        ("full", Full, 33, 820., &[]),
        ("messages", Messages, 33, 420., &[]),
        (
            "messages-open",
            Messages,
            33,
            820.,
            &[("count", "$ rm -rf")],
        ),
    ];
    for (name, view, step, height, open) in states {
        for (mode, scheme) in [(ThemeMode::Light, "light"), (ThemeMode::Dark, "dark")] {
            goldens().assert(
                &format!("transcript-design-{name}-{scheme}"),
                &design_window(mode, view, step, height, open),
            );
        }
    }
}

/// Shows the sample transcript at window width `width` with details open for
/// the edit and failed test. A fixed clock keeps elapsed times constant.
fn transcript_window(mode: ThemeMode, width: f32) -> Screenshot {
    transcript_window_of(mode, width, feed::representative(), |item| {
        item.tool.as_deref() == Some("edit_file")
            || item
                .outcome
                .as_deref()
                .is_some_and(|o| o.starts_with("exit"))
    })
}

/// Shows the transcript for `feed` at window width `width` with details
/// expanded for items in `open`. A fixed clock keeps elapsed times constant.
fn transcript_window_of(
    mode: ThemeMode,
    width: f32,
    feed: arko::remote::Feed,
    open: impl Fn(&arko::remote::Item) -> bool,
) -> Screenshot {
    use arko_studio::transcript::{AgentFilter, TranscriptView};
    use gpui_kit::AppContext as _;

    let mut app = ScreenshotApp::with_assets(Assets).unwrap();
    let mut settings = Prefs::default();
    settings.appearance.theme_mode = mode;
    settings.appearance.motion = Motion::Off;
    let backend = Arc::new(FakeBackend::sample("/arko", SystemTime::now()));
    let startup = Startup::for_tests(backend)
        .with_prefs(settings)
        .with_fonts(fonts::bundled());
    app.update(|cx| arko_studio::init(startup, cx));
    let items = feed.subscribe().0.items;
    let open: Vec<u64> = items
        .iter()
        .filter(|item| open(item))
        .map(|item| item.id)
        .collect();
    // The call and worker should both show 12 s.
    let now = chrono::Utc::now().timestamp_millis() + 12_000;
    let window = app
        .open_window_with(size(px(width), px(1500.)), 1., |options, cx| {
            gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| {
                    let mut view = TranscriptView::new(&feed, AgentFilter::Main, window, cx);
                    view.set_clock(move || now, cx);
                    view.set_image_lookup(|_| Some((PNG.into(), "image/png".into())), cx);
                    for item in open {
                        view.set_expanded(item, true, cx);
                    }
                    view
                })
            })
            .map(|(window, _)| window)
        })
        .unwrap();
    app.capture(window).unwrap()
}

/// Every call of `feed` opened, in a window `width` by `height` at `scale`.
fn calls_window(
    mode: ThemeMode,
    width: f32,
    height: f32,
    scale: f32,
    feed: arko::remote::Feed,
) -> Screenshot {
    calls_window_finding(mode, width, height, scale, feed, None)
}

/// [`calls_window`], finding `find` if it's given.
fn calls_window_finding(
    mode: ThemeMode,
    width: f32,
    height: f32,
    scale: f32,
    feed: arko::remote::Feed,
    find: Option<&str>,
) -> Screenshot {
    use arko_studio::transcript::{AgentFilter, TranscriptView};
    use gpui_kit::AppContext as _;

    let mut app = ScreenshotApp::with_assets(Assets).unwrap();
    let mut settings = Prefs::default();
    settings.appearance.theme_mode = mode;
    settings.appearance.motion = Motion::Off;
    let backend = Arc::new(FakeBackend::sample("/arko", SystemTime::now()));
    let startup = Startup::for_tests(backend)
        .with_prefs(settings)
        .with_fonts(fonts::bundled());
    app.update(|cx| arko_studio::init(startup, cx));
    let open: Vec<u64> = feed
        .subscribe()
        .0
        .items
        .iter()
        .filter(|item| item.kind == arko::remote::Kind::Call)
        .map(|item| item.id)
        .collect();
    let now = chrono::Utc::now().timestamp_millis() + 12_000;
    let mut opened = None;
    let window = app
        .open_window_with(size(px(width), px(height)), scale, |options, cx| {
            gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| {
                    let mut view = TranscriptView::new(&feed, AgentFilter::Main, window, cx);
                    view.set_clock(move || now, cx);
                    for item in open {
                        view.set_expanded(item, true, cx);
                    }
                    view
                })
            })
            .map(|(window, view)| {
                opened = Some(view);
                window
            })
        })
        .unwrap();
    if let (Some(find), Some(view)) = (find, opened) {
        app.run_until_parked();
        app.update_window(window, |_, _, cx| {
            view.update(cx, |view, cx| view.find(find, cx))
        })
        .unwrap();
    }
    app.capture(window).unwrap()
}

/// Shows one expanded call of each kind. Find highlights matches in line
/// numbers and file text.
#[test]
fn transcript_call_kinds() {
    for (mode, scheme) in [(ThemeMode::Light, "light"), (ThemeMode::Dark, "dark")] {
        for (width, height, name) in [(1000., 2300., "wide"), (600., 2900., "narrow")] {
            goldens().assert(
                &format!("transcript-call-kinds-{name}-{scheme}"),
                &calls_window(mode, width, height, 1., feed::call_kinds()),
            );
        }
    }
    goldens().assert(
        "transcript-call-kinds-find-light",
        &calls_window_finding(
            ThemeMode::Light,
            1000.,
            2300.,
            1.,
            feed::call_kinds(),
            Some("token"),
        ),
    );
}

/// Shows each command in a chain on a separate row with a timeline between
/// rows. At double size, the line aligns with the stem of the `$`.
#[test]
fn transcript_chains() {
    for (mode, scheme) in [(ThemeMode::Light, "light"), (ThemeMode::Dark, "dark")] {
        for (width, height, name) in [(1000., 1300., "wide"), (600., 1700., "narrow")] {
            goldens().assert(
                &format!("transcript-chains-{name}-{scheme}"),
                &calls_window(mode, width, height, 1., feed::chains()),
            );
        }
    }
    goldens().assert(
        "transcript-chains-2x-light",
        &calls_window(ThemeMode::Light, 600., 700., 2., feed::chains()),
    );
    // A find marks its matches in each command of a chain.
    goldens().assert(
        "transcript-chains-find-light",
        &calls_window_finding(
            ThemeMode::Light,
            1000.,
            1300.,
            1.,
            feed::chains(),
            Some("test"),
        ),
    );
}

/// Shows the results of a read, a message to a worker, and a two-line
/// command in expanded rows.
fn call_contents_window(mode: ThemeMode) -> Screenshot {
    transcript_window_of(mode, 1000., feed::call_contents(), |item| {
        item.kind == arko::remote::Kind::Call
    })
}

#[test]
fn transcript_call_contents_light() {
    goldens().assert(
        "transcript-call-contents-light",
        &call_contents_window(ThemeMode::Light),
    );
}

#[test]
fn transcript_call_contents_dark() {
    goldens().assert(
        "transcript-call-contents-dark",
        &call_contents_window(ThemeMode::Dark),
    );
}

#[test]
fn transcript_wide_light() {
    goldens().assert(
        "transcript-wide-light",
        &transcript_window(ThemeMode::Light, 1300.),
    );
}

#[test]
fn transcript_wide_dark() {
    goldens().assert(
        "transcript-wide-dark",
        &transcript_window(ThemeMode::Dark, 1300.),
    );
}

#[test]
fn transcript_narrow_light() {
    goldens().assert(
        "transcript-narrow-light",
        &transcript_window(ThemeMode::Light, 600.),
    );
}

#[test]
fn transcript_narrow_dark() {
    goldens().assert(
        "transcript-narrow-dark",
        &transcript_window(ThemeMode::Dark, 600.),
    );
}

/// A session opened again on a turn that ended, in a window `width` wide,
/// drawn once. The turn ended with a reply, or without one, stopped.
fn ended_turn_app(
    mode: ThemeMode,
    width: f32,
    reply: Option<&str>,
) -> (ScreenshotApp, gpui_kit::AnyWindowHandle) {
    use arko::remote::{Delivery, Feed, Item, Kind, Level, Source};
    use arko_studio::transcript::{AgentFilter, TranscriptView};
    use gpui_kit::AppContext as _;

    let mut app = ScreenshotApp::with_assets(Assets).unwrap();
    let mut settings = Prefs::default();
    settings.appearance.theme_mode = mode;
    settings.appearance.motion = Motion::Off;
    let backend = Arc::new(FakeBackend::sample("/arko", SystemTime::now()));
    let startup = Startup::for_tests(backend)
        .with_prefs(settings)
        .with_fonts(fonts::bundled());
    app.update(|cx| arko_studio::init(startup, cx));
    let mut message = Item::new(Kind::User, "Name a fruit that keeps well.");
    message.message_index = Some(0);
    message.source = Some(Source::App);
    message.delivery = Some(Delivery::Turn);
    let ending = if let Some(reply) = reply {
        Item::new(Kind::Reply, reply)
    } else {
        Item::new(Kind::Notice, "Stopped.").level(Level::Warn)
    };
    let footer = Item::new(Kind::Turn, "6 s · $0.004 (session $0.01) · context 3k");
    let items = [message, ending, footer]
        .into_iter()
        .zip(1..)
        .map(|(mut item, id)| {
            item.id = id;
            item.turn = Some(1);
            item
        })
        .collect();
    let feed = Feed::new("main");
    feed.restore(items);
    let window = app
        .open_window_with(size(px(width), px(300.)), 1., |options, cx| {
            gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| TranscriptView::new(&feed, AgentFilter::Main, window, cx))
            })
            .map(|(window, _)| window)
        })
        .unwrap();
    app.run_until_parked();
    let _ = app.capture(window).unwrap();
    (app, window)
}

/// Reopens a session in a window of width `width` after a reply or a stop
/// before the reply. The row name and entry in `hovered` determine the
/// pointer position.
fn ended_turn_window(
    mode: ThemeMode,
    width: f32,
    replied: bool,
    hovered: (&'static str, u64),
) -> Screenshot {
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{Modifiers, MouseMoveEvent, PlatformInput, point};

    let reply = replied.then_some("An apple. Kept cool and dry, it lasts for months.");
    let (mut app, window) = ended_turn_app(mode, width, reply);
    // The pointer at the row's left, in the window's margin, away from its
    // buttons.
    app.update_window(window, |_, window, cx| {
        let row = window.find(hovered).bounds();
        let position = point(row.left() + px(4.), row.bottom() - px(4.));
        window.dispatch_event(
            PlatformInput::MouseMove(MouseMoveEvent {
                position,
                pressed_button: None,
                modifiers: Modifiers::default(),
            }),
            cx,
        );
    })
    .unwrap();
    app.capture(window).unwrap()
}

/// The menu of the latest reply's "more" button, open.
fn reply_menu_window(mode: ThemeMode, width: f32) -> Screenshot {
    use gpui_kit::test::TestWindowExt as _;

    let (mut app, window) = ended_turn_app(
        mode,
        width,
        Some("An apple. Kept cool and dry, it lasts for months."),
    );
    app.update_window(window, |_, window, cx| {
        window.click(("reply-menu", 2u64), cx)
    })
    .unwrap();
    app.run_until_parked();
    app.capture(window).unwrap()
}

/// A reply ending in a code block, with its actions under the pointer.
fn code_actions_window(mode: ThemeMode) -> Screenshot {
    use gpui_kit::test::TestWindowExt as _;

    let (mut app, window) = ended_turn_app(
        mode,
        900.,
        Some("Keep apples cool and dry.\n\n```rust\nlet fruit = \"apple\";\nstore(fruit);\n```"),
    );
    app.update_window(window, |_, window, cx| {
        window.hover(("copy-reply", 2u64), cx);
    })
    .unwrap();
    app.capture(window).unwrap()
}

#[test]
fn transcript_code_actions_light() {
    goldens().assert(
        "transcript-code-actions-light",
        &code_actions_window(ThemeMode::Light),
    );
}

#[test]
fn transcript_code_actions_dark() {
    goldens().assert(
        "transcript-code-actions-dark",
        &code_actions_window(ThemeMode::Dark),
    );
}

/// The latest reply, under the pointer, has Regenerate alone at the right
/// end of its actions.
#[test]
fn transcript_regenerate_light() {
    goldens().assert(
        "transcript-regenerate-light",
        &ended_turn_window(ThemeMode::Light, 1300., true, ("actions", 2)),
    );
}

#[test]
fn transcript_regenerate_dark() {
    goldens().assert(
        "transcript-regenerate-dark",
        &ended_turn_window(ThemeMode::Dark, 1300., true, ("actions", 2)),
    );
}

#[test]
fn transcript_regenerate_narrow_light() {
    goldens().assert(
        "transcript-regenerate-narrow-light",
        &ended_turn_window(ThemeMode::Light, 460., true, ("actions", 2)),
    );
}

#[test]
fn transcript_regenerate_narrow_dark() {
    goldens().assert(
        "transcript-regenerate-narrow-dark",
        &ended_turn_window(ThemeMode::Dark, 460., true, ("actions", 2)),
    );
}

/// Shows View source in the latest reply's "more" menu.
#[test]
fn transcript_reply_menu_light() {
    goldens().assert(
        "transcript-reply-menu-light",
        &reply_menu_window(ThemeMode::Light, 1300.),
    );
}

#[test]
fn transcript_reply_menu_dark() {
    goldens().assert(
        "transcript-reply-menu-dark",
        &reply_menu_window(ThemeMode::Dark, 1300.),
    );
}

/// Shows Regenerate at the right edge of the hovered footer for a turn that
/// stopped without a reply.
#[test]
fn transcript_stopped_light() {
    goldens().assert(
        "transcript-stopped-light",
        &ended_turn_window(ThemeMode::Light, 1300., false, ("turn", 3)),
    );
}

#[test]
fn transcript_stopped_dark() {
    goldens().assert(
        "transcript-stopped-dark",
        &ended_turn_window(ThemeMode::Dark, 1300., false, ("turn", 3)),
    );
}

#[test]
fn transcript_stopped_narrow_light() {
    goldens().assert(
        "transcript-stopped-narrow-light",
        &ended_turn_window(ThemeMode::Light, 460., false, ("turn", 3)),
    );
}

#[test]
fn transcript_stopped_narrow_dark() {
    goldens().assert(
        "transcript-stopped-narrow-dark",
        &ended_turn_window(ThemeMode::Dark, 460., false, ("turn", 3)),
    );
}

/// Shows Edit, Branch, and Copy in a right-aligned row below the user
/// message under the pointer.
#[test]
fn transcript_message_actions_light() {
    goldens().assert(
        "transcript-message-actions-light",
        &ended_turn_window(ThemeMode::Light, 1300., true, ("user", 1)),
    );
}

#[test]
fn transcript_message_actions_dark() {
    goldens().assert(
        "transcript-message-actions-dark",
        &ended_turn_window(ThemeMode::Dark, 1300., true, ("user", 1)),
    );
}

#[test]
fn transcript_message_actions_narrow_light() {
    goldens().assert(
        "transcript-message-actions-narrow-light",
        &ended_turn_window(ThemeMode::Light, 460., true, ("user", 1)),
    );
}

#[test]
fn transcript_message_actions_narrow_dark() {
    goldens().assert(
        "transcript-message-actions-narrow-dark",
        &ended_turn_window(ThemeMode::Dark, 460., true, ("user", 1)),
    );
}

/// Shows Find in the sample transcript. All matches are marked, the current
/// match has a stronger highlight, and one row has a focus ring.
fn transcript_find_window(mode: ThemeMode) -> Screenshot {
    use arko_studio::transcript::{AgentFilter, TranscriptView};
    use gpui_kit::AppContext as _;
    use gpui_kit::test::TestWindowExt as _;

    let mut app = ScreenshotApp::with_assets(Assets).unwrap();
    let mut settings = Prefs::default();
    settings.appearance.theme_mode = mode;
    settings.appearance.motion = Motion::Off;
    let backend = Arc::new(FakeBackend::sample("/arko", SystemTime::now()));
    let startup = Startup::for_tests(backend)
        .with_prefs(settings)
        .with_fonts(fonts::bundled());
    app.update(|cx| arko_studio::init(startup, cx));
    let feed = feed::representative();
    let now = chrono::Utc::now().timestamp_millis() + 12_000;
    let mut opened = None;
    let window = app
        .open_window_with(size(px(1300.), px(1500.)), 1., |options, cx| {
            gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| {
                    let mut view = TranscriptView::new(&feed, AgentFilter::Main, window, cx);
                    view.set_clock(move || now, cx);
                    view.set_image_lookup(|_| Some((PNG.into(), "image/png".into())), cx);
                    view
                })
            })
            .map(|(window, view)| {
                opened = Some(view);
                window
            })
        })
        .unwrap();
    let view = opened.unwrap();
    app.run_until_parked();
    app.update_window(window, |_, window, cx| {
        view.update(cx, |view, cx| {
            view.find("parse", cx);
            view.focus_rows(window, cx);
        });
        // Keyboard navigation shows the focus ring.
        window.press("up", cx);
    })
    .unwrap();
    app.capture(window).unwrap()
}

#[test]
fn transcript_find_light() {
    goldens().assert(
        "transcript-find-light",
        &transcript_find_window(ThemeMode::Light),
    );
}

#[test]
fn transcript_find_dark() {
    goldens().assert(
        "transcript-find-dark",
        &transcript_find_window(ThemeMode::Dark),
    );
}

/// Shows Markdown matches with thinking expanded. The theme's muted text,
/// links, table headings, and code have poor contrast against the highlight.
/// Each match uses a more legible shade of the original text colour.
fn transcript_find_markdown_window(mode: ThemeMode) -> Screenshot {
    use arko_studio::transcript::{AgentFilter, TranscriptView};
    use gpui_kit::AppContext as _;

    let mut app = ScreenshotApp::with_assets(Assets).unwrap();
    let mut settings = Prefs::default();
    settings.appearance.theme_mode = mode;
    settings.appearance.light_theme = "Ayu Light".into();
    settings.appearance.dark_theme = "Ayu Dark".into();
    settings.appearance.expand_thinking = true;
    settings.appearance.motion = Motion::Off;
    let backend = Arc::new(FakeBackend::sample("/arko", SystemTime::now()));
    let startup = Startup::for_tests(backend)
        .with_prefs(settings)
        .with_fonts(fonts::bundled());
    app.update(|cx| arko_studio::init(startup, cx));
    let feed = feed::markdown();
    let mut opened = None;
    let window = app
        .open_window_with(size(px(900.), px(560.)), 1., |options, cx| {
            gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| TranscriptView::new(&feed, AgentFilter::Main, window, cx))
            })
            .map(|(window, view)| {
                opened = Some(view);
                window
            })
        })
        .unwrap();
    let view = opened.unwrap();
    app.run_until_parked();
    app.update_window(window, |_, _, cx| {
        view.update(cx, |view, cx| {
            view.find("parser", cx);
        });
    })
    .unwrap();
    app.capture(window).unwrap()
}

#[test]
fn transcript_find_markdown_light() {
    goldens().assert(
        "transcript-find-markdown-light",
        &transcript_find_markdown_window(ThemeMode::Light),
    );
}

#[test]
fn transcript_find_markdown_dark() {
    goldens().assert(
        "transcript-find-markdown-dark",
        &transcript_find_markdown_window(ThemeMode::Dark),
    );
}

/// An image's thumbnail shows the keyboard's ring when Tab reaches it, and
/// none when a press of the mouse gives it the focus.
#[test]
fn a_thumbnail_is_ringed_from_the_keyboard_alone() {
    use arko::images::ImageRef;
    use arko::remote::{CallStatus, Feed, Item, Kind};
    use arko_studio::transcript::{AgentFilter, TranscriptView};
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{
        AppContext as _, Focusable as _, InputEvent as _, Modifiers, MouseButton, MouseDownEvent,
        MouseMoveEvent,
    };

    let mut app = ScreenshotApp::with_assets(Assets).unwrap();
    let mut settings = Prefs::default();
    settings.appearance.motion = Motion::Off;
    let backend = Arc::new(FakeBackend::sample("/arko", SystemTime::now()));
    let startup = Startup::for_tests(backend)
        .with_prefs(settings)
        .with_fonts(fonts::bundled());
    app.update(|cx| arko_studio::init(startup, cx));
    let feed = Feed::new("main");
    let mut read = Item::new(Kind::Call, "read assets/icon.png");
    read.id = 1;
    read.tool = Some("read_file".into());
    read.status = Some(CallStatus::Ok);
    read.images = vec![ImageRef {
        id: 1,
        mime: "image/png".into(),
        label: "assets/icon.png".into(),
        bytes: PNG.len(),
    }];
    feed.restore(vec![read]);
    let mut opened = None;
    let window = app
        .open_window_with(size(px(600.), px(300.)), 1., |options, cx| {
            gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| {
                    let mut view = TranscriptView::new(&feed, AgentFilter::Main, window, cx);
                    view.set_image_lookup(|_| Some((PNG.into(), "image/png".into())), cx);
                    view
                })
            })
            .map(|(window, view)| {
                opened = Some(view);
                window
            })
        })
        .unwrap();
    let view = opened.unwrap();
    let tile = ("image", 1u64);
    // The thumbnail's pixels, and whether it has the focus.
    let thumbnail = |app: &mut ScreenshotApp| {
        let image = app.capture(window).unwrap().image;
        app.update_window(window, |_, window, _| {
            let found = window.find(tile);
            let bounds = found.bounds();
            let (x, y) = (u32::from(bounds.origin.x), u32::from(bounds.origin.y));
            let (width, height) = (u32::from(bounds.size.width), u32::from(bounds.size.height));
            let pixels: Vec<[u8; 4]> = (y..y + height)
                .flat_map(|y| (x..x + width).map(move |x| (x, y)))
                .map(|(x, y)| image.get_pixel(x, y).0)
                .collect();
            (pixels, found.focused())
        })
        .unwrap()
    };
    let differing = |a: &[[u8; 4]], b: &[[u8; 4]]| a.iter().zip(b).filter(|(a, b)| a != b).count();
    let focus_transcript = |app: &mut ScreenshotApp| {
        app.update_window(window, |_, window, cx| {
            view.read(cx).focus_handle(cx).focus(window, cx)
        })
        .unwrap();
    };
    // The pointer rests on the thumbnail in every capture, so only the
    // focus differs between them.
    let mouse = |app: &mut ScreenshotApp, down: bool| {
        app.update_window(window, |_, window, cx| {
            let position = window.find(tile).bounds().center();
            let event = if down {
                MouseDownEvent {
                    button: MouseButton::Left,
                    position,
                    modifiers: Modifiers::default(),
                    click_count: 1,
                    first_mouse: false,
                }
                .to_platform_input()
            } else {
                MouseMoveEvent {
                    position,
                    pressed_button: None,
                    modifiers: Modifiers::default(),
                }
                .to_platform_input()
            };
            window.dispatch_event(event, cx);
        })
        .unwrap();
    };

    let press = |app: &mut ScreenshotApp, key: &str| {
        app.update_window(window, |_, window, cx| window.press(key, cx))
            .unwrap();
    };

    mouse(&mut app, false);
    let (plain, focused) = thumbnail(&mut app);
    assert_eq!(focused, Some(false));

    // Tab reaches it past the call's own button, and shows the ring that
    // Shift+Tab takes away again.
    focus_transcript(&mut app);
    let mut keyed = None;
    for _ in 0..4 {
        press(&mut app, "tab");
        let (pixels, focused) = thumbnail(&mut app);
        if focused == Some(true) {
            keyed = Some(pixels);
            break;
        }
    }
    let keyed = keyed.expect("Tab reaches the thumbnail");
    press(&mut app, "shift-tab");
    let (left, focused) = thumbnail(&mut app);
    assert_eq!(focused, Some(false));
    assert!(differing(&keyed, &left) > 0, "the keyboard rings it");

    focus_transcript(&mut app);
    mouse(&mut app, false);
    mouse(&mut app, true);
    let (pressed, focused) = thumbnail(&mut app);
    assert_eq!(focused, Some(true), "the press gives it the focus");
    assert_eq!(
        differing(&plain, &pressed),
        0,
        "a press leaves it as it was"
    );
}

/// The composer of an agent's new session, with the files an "@" mentions
/// listed above it.
fn mention_window(mode: ThemeMode) -> Screenshot {
    use gpui_kit::test::TestWindowExt as _;

    // Use a fixed folder name because it appears in the window.
    let root = std::env::temp_dir().join("arko-mention-list");
    let _ = std::fs::remove_dir_all(&root);
    for dir in ["src/parser", "docs"] {
        std::fs::create_dir_all(root.join(dir)).unwrap();
    }
    for file in [
        "README.md",
        "src/parse.rs",
        "src/parser/mod.rs",
        "src/main.rs",
        "docs/parsing.md",
    ] {
        std::fs::write(root.join(file), "").unwrap();
    }
    let mut app = ScreenshotApp::with_assets(Assets).unwrap();
    let mut settings = Prefs::default();
    settings.appearance.theme_mode = mode;
    settings.appearance.motion = Motion::Off;
    let backend = Arc::new(FakeBackend::sample("/arko", SystemTime::now()));
    let startup = Startup::for_tests(backend)
        .with_prefs(settings)
        .with_fonts(fonts::bundled());
    app.update(|cx| arko_studio::init(startup, cx));
    let mut opened = None;
    let window = app
        .open_window_with(size(px(900.), px(600.)), 1., |options, cx| {
            workspace::open_window(options, cx).map(|(window, workspace)| {
                opened = Some(workspace);
                window
            })
        })
        .unwrap();
    let workspace = opened.unwrap();
    app.update_window(window, |_, window, cx| {
        let view = workspace.read(cx).session_view().clone();
        view.update(cx, |view, cx| {
            view.set_draft_folder(root.clone(), cx);
            view.focus_composer(window, cx);
        });
        window.input("Look at the @pars", cx);
    })
    .unwrap();
    // The folder is listed and ranked off the UI thread.
    app.run_until_parked();
    app.capture(window).unwrap()
}

#[test]
fn mention_list_light() {
    goldens().assert("mention-list-light", &mention_window(ThemeMode::Light));
}

#[test]
fn mention_list_dark() {
    goldens().assert("mention-list-dark", &mention_window(ThemeMode::Dark));
}

/// Shows two running workers (one for over an hour), a waiting worker, a
/// recently finished worker, and a recent failure. A worker that finished
/// much earlier appears in the collapsed "Finished" group.
fn workers_window(mode: ThemeMode) -> Screenshot {
    use arko::remote::{AgentStatus, WorkerState, WorkerSummary};
    use arko_studio::workers_panel::{PanelSource, WorkersPanel};
    use gpui_kit::AppContext as _;

    let mut app = ScreenshotApp::with_assets(Assets).unwrap();
    let mut settings = Prefs::default();
    settings.appearance.theme_mode = mode;
    settings.appearance.motion = Motion::Off;
    let backend = Arc::new(FakeBackend::sample("/arko", SystemTime::now()));
    let startup = Startup::for_tests(backend)
        .with_prefs(settings)
        .with_fonts(fonts::bundled());
    app.update(|cx| arko_studio::init(startup, cx));
    const NOW: i64 = 1_760_000_000_000;
    const MINUTE: i64 = 60_000;
    let worker = |id: &str, title: &str, state, calls, started, ended, last: Option<&str>| {
        let mut summary = WorkerSummary::new(id);
        summary.title = title.into();
        summary.state = state;
        summary.tool_calls = calls;
        summary.started_at = started;
        summary.ended_at = ended;
        summary.ran_ms = started.zip(ended).map_or(0, |(s, e)| (e - s).max(0) as u64);
        summary.running_since = started.filter(|_| state == WorkerState::Running);
        summary.last = last.map(Into::into);
        summary
    };
    let mut finished = worker(
        "r4",
        "Update the changelog",
        WorkerState::Finished,
        7,
        Some(NOW - 6 * MINUTE),
        Some(NOW - 2 * MINUTE),
        None,
    );
    finished.report = Some("Wrote the changelog for 0.4.".into());
    let workers = vec![
        worker(
            "r1",
            "Fix the flaky parser test",
            WorkerState::Running,
            18,
            Some(NOW - 4 * MINUTE - 12_000),
            None,
            Some("$ cargo test -p parse"),
        ),
        worker(
            "r2",
            "Profile the renderer under load",
            WorkerState::Running,
            142,
            Some(NOW - 65 * MINUTE),
            None,
            Some("read src/render/scene.rs:120-180"),
        ),
        worker(
            "r3",
            "Write the migration guide",
            WorkerState::Queued,
            0,
            None,
            None,
            None,
        ),
        finished,
        worker(
            "r5",
            "Bisect the slowdown",
            WorkerState::Failed,
            3,
            Some(NOW - 3 * MINUTE),
            Some(NOW - MINUTE),
            Some("the model failed: overloaded"),
        ),
        worker(
            "r6",
            "Rename the config keys",
            WorkerState::Finished,
            11,
            Some(NOW - 40 * MINUTE),
            Some(NOW - 20 * MINUTE),
            None,
        ),
    ];
    let agent = |id: &str, tokens, window| AgentStatus {
        id: id.into(),
        context_tokens: Some(tokens),
        context_window: Some(window),
        handover_at: None,
        compacts: false,
    };
    let source = PanelSource {
        workers,
        agents: vec![
            agent("r1", 88_000, 200_000),
            agent("r2", 152_000, 1_000_000),
        ],
        feed: None,
        images: None,
        movable: Vec::new(),
        usual: arko_studio::workers::Usual::default(),
        billed_per_token: Default::default(),
        key: None,
    };
    let window = app
        .open_window_with(size(px(352.), px(420.)), 1., |options, cx| {
            gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| {
                    let mut panel = WorkersPanel::new(window, cx);
                    panel.set_source(source, cx);
                    panel.set_clock(|| NOW, cx);
                    panel
                })
            })
            .map(|(window, _)| window)
        })
        .unwrap();
    app.capture(window).unwrap()
}

#[test]
fn workers_light() {
    goldens().assert("workers-light", &workers_window(ThemeMode::Light));
}

#[test]
fn workers_dark() {
    goldens().assert("workers-dark", &workers_window(ThemeMode::Dark));
}

/// The workers panel with workers narrowed to some skills and MCP servers
/// beside one that has what the main agent has.
fn workers_narrowed_window(mode: ThemeMode) -> Screenshot {
    use arko::remote::{WorkerState, WorkerSummary};
    use arko_studio::workers_panel::{PanelSource, WorkersPanel};
    use gpui_kit::AppContext as _;

    let mut app = ScreenshotApp::with_assets(Assets).unwrap();
    let mut settings = Prefs::default();
    settings.appearance.theme_mode = mode;
    settings.appearance.motion = Motion::Off;
    let backend = Arc::new(FakeBackend::sample("/arko", SystemTime::now()));
    let startup = Startup::for_tests(backend)
        .with_prefs(settings)
        .with_fonts(fonts::bundled());
    app.update(|cx| arko_studio::init(startup, cx));
    const MINUTE: i64 = 60_000;
    let names = |names: &[&str]| Some(names.iter().map(|name| name.to_string()).collect());
    let worker = |id: &str, title: &str, calls, last: &str| {
        let mut summary = WorkerSummary::new(id);
        summary.title = title.into();
        summary.state = WorkerState::Running;
        summary.tool_calls = calls;
        summary.started_at = Some(WORKERS_NOW - 3 * MINUTE);
        summary.running_since = summary.started_at;
        summary.last = Some(last.into());
        summary.model = Some("cc:claude-sonnet-5-5".into());
        summary.effort = Some("xhigh".into());
        summary
    };
    let mut light = worker("r1", "Write the release notes", 9, "read CHANGELOG.md");
    light.profile = Some("impl-light".into());
    light.skills = names(&["ponytail", "release-notes"]);
    light.mcp = Some(Vec::new());
    let mut triage = worker(
        "r2",
        "Triage the crash reports",
        14,
        "mcp sentry list_issues",
    );
    triage.skills = Some(Vec::new());
    triage.mcp = names(&["sentry"]);
    let full = worker(
        "r3",
        "Fix the flaky parser test",
        21,
        "$ cargo test -p parse",
    );
    let source = PanelSource {
        workers: vec![light, triage, full],
        agents: Vec::new(),
        feed: None,
        images: None,
        movable: Vec::new(),
        usual: arko_studio::workers::Usual::default(),
        billed_per_token: Default::default(),
        key: None,
    };
    let window = app
        .open_window_with(size(px(352.), px(300.)), 1., |options, cx| {
            gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| {
                    let mut panel = WorkersPanel::new(window, cx);
                    panel.set_source(source, cx);
                    panel.set_clock(|| WORKERS_NOW, cx);
                    panel
                })
            })
            .map(|(window, _)| window)
        })
        .unwrap();
    app.capture(window).unwrap()
}

#[test]
fn workers_narrowed_light() {
    goldens().assert(
        "workers-narrowed-light",
        &workers_narrowed_window(ThemeMode::Light),
    );
}

#[test]
fn workers_narrowed_dark() {
    goldens().assert(
        "workers-narrowed-dark",
        &workers_narrowed_window(ThemeMode::Dark),
    );
}

/// The clock of the workers' screenshots, in Unix milliseconds.
const WORKERS_NOW: i64 = 1_760_000_000_000;

/// Builds a three-level worker tree with one recent completion and a
/// separate completed family in the collapsed group. The session lists
/// workers in start order. The panel connects each child to its parent with
/// tree lines.
///
/// Each row shows cost and parent rows include family totals. The panel
/// names the model or profile when it differs from the default (Opus at
/// high effort). "API" indicates per-token billing.
fn workers_family_source() -> arko_studio::workers_panel::PanelSource {
    use arko::remote::{AgentStatus, WorkerState, WorkerSummary};
    use arko_studio::workers_panel::PanelSource;

    const MINUTE: i64 = 60_000;
    let worker = |id: &str, parent: Option<&str>, title: &str, state, started: i64, ended| {
        let mut summary = WorkerSummary::new(id);
        summary.title = title.into();
        summary.state = state;
        summary.parent = parent.map(str::to_string);
        // r7 is the one at the third level.
        summary.depth = match (parent, id) {
            (None, _) => 1,
            (Some(_), "r7") => 3,
            (Some(_), _) => 2,
        };
        summary.started_at = Some(WORKERS_NOW - started * MINUTE);
        summary.ended_at = ended;
        summary.ran_ms = ended.map_or(0, |ended| (ended - (WORKERS_NOW - started * MINUTE)) as u64);
        summary.running_since =
            (state == WorkerState::Running).then(|| WORKERS_NOW - started * MINUTE);
        summary
    };
    let mut parser = worker(
        "r1",
        None,
        "Split the parser into modules",
        WorkerState::Running,
        12,
        None,
    );
    parser.model = Some("claude-opus-5-5".into());
    parser.effort = Some("high".into());
    parser.cost_billed = 0.84;
    parser.cost_list = 0.84;
    parser.tool_calls = 31;
    parser.last = Some("edit src/parser/mod.rs".into());
    let mut renderer = worker(
        "r2",
        None,
        "Profile the renderer under load",
        WorkerState::Running,
        65,
        None,
    );
    renderer.model = Some("cc:claude-opus-5-5".into());
    renderer.effort = Some("xhigh".into());
    renderer.cost_list = 3.4;
    renderer.tool_calls = 142;
    renderer.last = Some("read src/render/scene.rs:120-180".into());
    let mut tests = worker(
        "r3",
        Some("r1"),
        "Fix the tokenizer tests",
        WorkerState::Running,
        4,
        None,
    );
    tests.model = Some("claude-haiku-5-5".into());
    tests.profile = Some("quick-reader".into());
    tests.cost_billed = 0.02;
    tests.cost_list = 0.02;
    tests.tool_calls = 9;
    tests.last = Some("$ cargo test -p parse".into());
    let mut keys = worker(
        "r4",
        Some("r1"),
        "Rename the config keys",
        WorkerState::Finished,
        6,
        Some(WORKERS_NOW - MINUTE),
    );
    keys.model = Some("claude-haiku-5-5".into());
    keys.profile = Some("quick-reader".into());
    keys.cost_billed = 0.01;
    keys.cost_list = 0.01;
    keys.tool_calls = 11;
    keys.report = Some("Renamed 14 keys and updated the docs.".into());
    let mut changelog = worker(
        "r5",
        None,
        "Update the changelog",
        WorkerState::Finished,
        50,
        Some(WORKERS_NOW - 30 * MINUTE),
    );
    changelog.model = Some("gpt-6.1-sol".into());
    changelog.profile = Some("3d-judge".into());
    changelog.cost_billed = 0.4;
    changelog.cost_list = 0.4;
    let mut notes = worker(
        "r6",
        Some("r5"),
        "Check the links",
        WorkerState::Finished,
        45,
        Some(WORKERS_NOW - 35 * MINUTE),
    );
    notes.model = Some("claude-haiku-5-5".into());
    let mut lexer = worker(
        "r7",
        Some("r3"),
        "Check the lexer edge cases",
        WorkerState::Running,
        2,
        None,
    );
    lexer.model = Some("claude-haiku-5-5".into());
    lexer.cost_billed = 0.03;
    lexer.cost_list = 0.03;
    lexer.tool_calls = 5;
    lexer.last = Some("read src/parser/lexer.rs:40-90".into());
    // What each worker that started others cost with them, as the session
    // adds it up. The others have their own.
    let families = [("r1", 0.9), ("r3", 0.05), ("r5", 0.4)];
    let mut all = vec![parser, renderer, tests, keys, changelog, notes, lexer];
    for worker in &mut all {
        let family = families.iter().find(|(id, _)| *id == worker.id);
        worker.family_cost_billed = family.map_or(worker.cost_billed, |(_, cost)| *cost);
        worker.family_cost_list = family.map_or(worker.cost_list, |(_, cost)| *cost);
    }
    let agent = |id: &str, tokens, window| AgentStatus {
        id: id.into(),
        context_tokens: Some(tokens),
        context_window: Some(window),
        handover_at: None,
        compacts: false,
    };
    // The session reaches OpenAI by the ChatGPT login, so only the workers
    // on the Anthropic API are billed per token.
    let session = arko::remote::Models {
        openai_auth: Some("ChatGPT login".into()),
        ..Default::default()
    };
    let billed_per_token = all
        .iter()
        .filter(|worker| arko_studio::workers::billed_per_token(worker, &session))
        .map(|worker| worker.id.clone())
        .collect();
    PanelSource {
        workers: all,
        agents: vec![
            agent("r1", 88_000, 200_000),
            agent("r2", 152_000, 1_000_000),
            agent("r3", 31_000, 200_000),
        ],
        feed: None,
        images: None,
        movable: Vec::new(),
        usual: arko_studio::workers::Usual {
            model: "claude-opus-5-5".into(),
            effort: "high".into(),
        },
        billed_per_token,
        key: None,
    }
}

/// The workers panel docked, over the family of workers.
fn workers_family_window(mode: ThemeMode) -> Screenshot {
    use arko_studio::workers_panel::WorkersPanel;
    use gpui_kit::AppContext as _;

    let mut app = ScreenshotApp::with_assets(Assets).unwrap();
    let mut settings = Prefs::default();
    settings.appearance.theme_mode = mode;
    settings.appearance.motion = Motion::Off;
    let backend = Arc::new(FakeBackend::sample("/arko", SystemTime::now()));
    let startup = Startup::for_tests(backend)
        .with_prefs(settings)
        .with_fonts(fonts::bundled());
    app.update(|cx| arko_studio::init(startup, cx));
    let source = workers_family_source();
    let window = app
        .open_window_with(size(px(352.), px(480.)), 1., |options, cx| {
            gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| {
                    let mut panel = WorkersPanel::new(window, cx);
                    panel.set_source(source, cx);
                    panel.set_clock(|| WORKERS_NOW, cx);
                    panel
                })
            })
            .map(|(window, _)| window)
        })
        .unwrap();
    app.capture(window).unwrap()
}

#[test]
fn workers_family_light() {
    goldens().assert(
        "workers-family-light",
        &workers_family_window(ThemeMode::Light),
    );
}

#[test]
fn workers_family_dark() {
    goldens().assert(
        "workers-family-dark",
        &workers_family_window(ThemeMode::Dark),
    );
}

/// The same workers in the panel as a sheet from the right, in a window
/// too narrow to dock it.
fn workers_sheet_window(mode: ThemeMode) -> Screenshot {
    workers_in_window(mode, size(px(640.), px(640.)))
}

/// The same workers in the panel docked beside the conversation, in a wide
/// window.
fn workers_docked_window(mode: ThemeMode) -> Screenshot {
    workers_in_window(mode, size(px(1300.), px(700.)))
}

/// The workers of the family in the panel of a window of `window_size`.
fn workers_in_window(mode: ThemeMode, window_size: gpui_kit::Size<gpui_kit::Pixels>) -> Screenshot {
    let mut app = ScreenshotApp::with_assets(Assets).unwrap();
    let mut settings = Prefs::default();
    settings.appearance.theme_mode = mode;
    settings.appearance.motion = Motion::Off;
    let backend = Arc::new(FakeBackend::sample("/arko", SystemTime::now()));
    let startup = Startup::for_tests(backend)
        .with_prefs(settings)
        .with_fonts(fonts::bundled());
    app.update(|cx| arko_studio::init(startup, cx));
    let opened = std::cell::RefCell::new(None);
    let window = app
        .open_window_with(window_size, 1., |options, cx| {
            workspace::open_window(options, cx).map(|(window, workspace)| {
                opened.replace(Some(workspace));
                window
            })
        })
        .unwrap();
    let workspace = opened.take().unwrap();
    app.update_window(window, |_, window, cx| {
        window.dispatch_action(Box::new(arko_studio::menus::ToggleWorkersPanel), cx)
    })
    .unwrap();
    app.run_until_parked();
    app.update(|cx| {
        let panel = workspace.read(cx).workers_panel().clone();
        panel.update(cx, |panel, cx| {
            panel.set_source(workers_family_source(), cx);
            panel.set_clock(|| WORKERS_NOW, cx);
        });
    });
    app.run_until_parked();
    app.capture(window).unwrap()
}

#[test]
fn workers_sheet_light() {
    goldens().assert(
        "workers-sheet-light",
        &workers_sheet_window(ThemeMode::Light),
    );
}

#[test]
fn workers_sheet_dark() {
    goldens().assert("workers-sheet-dark", &workers_sheet_window(ThemeMode::Dark));
}

#[test]
fn workers_docked_light() {
    goldens().assert(
        "workers-docked-light",
        &workers_docked_window(ThemeMode::Light),
    );
}

#[test]
fn workers_docked_dark() {
    goldens().assert(
        "workers-docked-dark",
        &workers_docked_window(ThemeMode::Dark),
    );
}

/// Shows a worker in the docked panel. The handover size appears on a
/// separate line below the facts as in Arko's worker list. With `narrowest`,
/// the panel uses its minimum width and the longer wording for Claude Code
/// compaction.
fn worker_view_window(mode: ThemeMode, narrowest: bool) -> Screenshot {
    use arko::remote::{Delivery, Feed, Source, WorkerChange};
    use arko_agents::AgentEvent;
    use arko_studio::workers::HandoverSize;
    use arko_studio::workers_panel::PanelSource;

    let mut app = ScreenshotApp::with_assets(Assets).unwrap();
    let mut settings = Prefs::default();
    settings.appearance.theme_mode = mode;
    settings.appearance.motion = Motion::Off;
    if narrowest {
        settings.workers_panel.width = 16.;
    }
    let backend = Arc::new(FakeBackend::sample("/arko", SystemTime::now()));
    let startup = Startup::for_tests(backend)
        .with_prefs(settings)
        .with_fonts(fonts::bundled());
    app.update(|cx| arko_studio::init(startup, cx));
    let feed = Feed::new("main");
    feed.user("Write the release notes.", Source::App, Delivery::Turn);
    feed.turn_started();
    feed.worker("r1", "Write the release notes", WorkerChange::Started);
    let step = |event: AgentEvent| {
        feed.event(
            &arko_workflows::WorkflowEvent {
                timestamp: chrono::Utc::now(),
                workflow_run_id: uuid::Uuid::nil(),
                agent_name: "worker".into(),
                agent_run_id: uuid::Uuid::nil(),
                event,
            },
            Some("r1"),
        )
    };
    let read = uuid::Uuid::new_v4();
    step(AgentEvent::ToolCallFormatted {
        tool_call_id: read,
        tool_name: "read_file".into(),
        parameters: [("path".to_string(), "CHANGELOG.md".into())].into(),
    });
    step(AgentEvent::ToolResult {
        tool_call_id: read,
        tool_name: "read_file".into(),
        output: "1 | # Changelog\n".into(),
        receipt: None,
    });
    let mut workers = feed.subscribe().0.workers;
    for worker in &mut workers {
        worker.started_at = Some(WORKERS_NOW - 3 * 60_000);
        worker.running_since = worker.started_at;
        worker.tool_calls = 1;
    }
    let opened = std::cell::RefCell::new(None);
    let window = app
        .open_window_with(size(px(1300.), px(500.)), 1., |options, cx| {
            workspace::open_window(options, cx).map(|(window, workspace)| {
                opened.replace(Some(workspace));
                window
            })
        })
        .unwrap();
    let workspace = opened.take().unwrap();
    app.update_window(window, |_, window, cx| {
        window.dispatch_action(Box::new(arko_studio::menus::ToggleWorkersPanel), cx)
    })
    .unwrap();
    app.run_until_parked();
    app.update_window(window, |_, window, cx| {
        let panel = workspace.read(cx).workers_panel().clone();
        panel.update(cx, |panel, cx| {
            panel.set_source(
                PanelSource {
                    workers,
                    feed: Some(feed.clone()),
                    ..PanelSource::default()
                },
                cx,
            );
            panel.set_clock(|| WORKERS_NOW, cx);
            let size = HandoverSize {
                at: if narrowest { 150_000 } else { 300_000 },
                compacts: narrowest,
            };
            panel.set_handover_sizes([("r1".to_string(), size)].into(), cx);
            panel.show_worker("r1".into(), window, cx);
        });
    })
    .unwrap();
    app.run_until_parked();
    app.capture(window).unwrap()
}

#[test]
fn worker_view_light() {
    goldens().assert(
        "worker-view-light",
        &worker_view_window(ThemeMode::Light, false),
    );
}

#[test]
fn worker_view_dark() {
    goldens().assert(
        "worker-view-dark",
        &worker_view_window(ThemeMode::Dark, false),
    );
}

#[test]
fn worker_view_narrowest_light() {
    goldens().assert(
        "worker-view-narrowest-light",
        &worker_view_window(ThemeMode::Light, true),
    );
}

#[test]
fn worker_view_narrowest_dark() {
    goldens().assert(
        "worker-view-narrowest-dark",
        &worker_view_window(ThemeMode::Dark, true),
    );
}

/// The dialog that asks before an edit in an agent session removes the
/// messages after the message, over a new window.
fn edit_dialog_window(mode: ThemeMode) -> Screenshot {
    let (mut app, window) = edit_dialog(mode, None);
    app.capture(window).unwrap()
}

fn edit_dialog(mode: ThemeMode, theme: Option<&str>) -> (ScreenshotApp, gpui_kit::AnyWindowHandle) {
    use arko_studio::editing::{self, Change};

    let mut app = ScreenshotApp::with_assets(Assets).unwrap();
    let mut settings = Prefs::default();
    settings.appearance.theme_mode = mode;
    settings.appearance.motion = Motion::Off;
    let backend = Arc::new(FakeBackend::sample("/arko", SystemTime::now()));
    let startup = Startup::for_tests(backend)
        .with_prefs(settings)
        .with_fonts(fonts::bundled());
    app.update(|cx| arko_studio::init(startup, cx));
    let window = app
        .open_window_with(size(px(900.), px(560.)), 1., |options, cx| {
            workspace::open_window(options, cx).map(|(window, _)| window)
        })
        .unwrap();
    app.update_window(window, |_, window, cx| {
        if let Some(name) = theme {
            arko_studio::appearance::preview(Some(name), cx);
        }
        editing::confirm(Change::Edit, 3, true, window, cx, |_, _, _| {})
    })
    .unwrap();
    (app, window)
}

const DEPTH_THEMES: [(ThemeMode, &str, &str, &str); 4] = [
    (ThemeMode::Light, "Relief Light", "relief", "light"),
    (ThemeMode::Dark, "Relief Dark", "relief", "dark"),
    (ThemeMode::Light, "Connected Light", "connected", "light"),
    (ThemeMode::Dark, "Connected Dark", "connected", "dark"),
];

fn assert_connected_edge(image: &image::RgbaImage, left: u32, y: u32, name: &str) {
    let pixel = |x| gpui_kit::rgba(u32::from_be_bytes(image.get_pixel(x, y).0)).into();
    let edge = pixel(left);
    let contrast = gpui_kit::component::contrast_ratio(edge, pixel(left - 1));
    assert!(contrast >= 3., "{name} edge contrast {contrast}");
    assert_ne!(edge, pixel(left + 1), "{name} edge wider than one pixel");
}

#[test]
fn relief_controls() {
    use gpui_kit::test::TestWindowExt as _;
    for (mode, name, prefix, suffix) in DEPTH_THEMES {
        goldens().assert(
            &format!("{prefix}-window-{suffix}"),
            &new_window_themed(mode, 900., Some(name)),
        );
        let (mut app, window) = edit_dialog(mode, Some(name));
        goldens().assert(
            &format!("{prefix}-dialog-{suffix}"),
            &app.capture(window).unwrap(),
        );
        let mut join = None;
        let settings = settings_window_with(
            FakeBackend::sample("/arko", SystemTime::now()),
            mode,
            1300.,
            INPUT_PAGE,
            |app, window| {
                app.update(|cx| arko_studio::appearance::preview(Some(name), cx));
                app.run_until_parked();
                app.update_window(window, |_, window, cx| {
                    window.within("group-0").within("item-0").click("btn", cx);
                })
                .unwrap();
                app.run_until_parked();
                app.update_window(window, |_, window, cx| {
                    window.within("popup-menu").hover(1usize, cx);
                    if prefix == "connected" {
                        let trigger = window
                            .within("group-0")
                            .within("item-0")
                            .find("btn")
                            .bounds();
                        let menu = window.find("popup-menu").bounds();
                        assert_eq!(menu.top_right(), trigger.bottom_right());
                        assert!(menu.size.width >= trigger.size.width);
                        join = Some(trigger);
                    }
                })
                .unwrap();
            },
        );
        if let Some(trigger) = join {
            let image = &settings.image;
            let x = u32::from(trigger.center().x);
            let y = u32::from(trigger.bottom());
            let fill = image.get_pixel(x, y - 3);
            for row in y - 2..=y + 2 {
                assert_eq!(image.get_pixel(x, row), fill, "{name} dropdown join");
            }
            let left = u32::from(trigger.left());
            let outline = image.get_pixel(left, y - 4);
            assert_connected_edge(image, left, y - 4, name);
            assert_ne!(outline, fill);
            assert_eq!(image.get_pixel(left, y + 4), outline);
        }
        goldens().assert(&format!("{prefix}-input-{suffix}"), &settings);
        goldens().assert(
            &format!("{prefix}-models-{suffix}"),
            &model_popover_themed(mode, None, Some(name)),
        );
    }
}

#[test]
fn relief_press_changes_the_face_without_moving_the_button() {
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{InputEvent as _, MouseButton, MouseDownEvent};

    for (mode, name, prefix, _) in DEPTH_THEMES {
        for id in ["edit-confirm", "edit-branch", "edit-cancel"] {
            let (mut app, window) = edit_dialog(mode, Some(name));
            let bounds = app
                .update_window(window, |_, window, cx| {
                    window.render_frame(cx);
                    let bounds = window.find(id).bounds();
                    window.hover(id, cx);
                    assert_eq!(window.find(id).bounds(), bounds);
                    bounds
                })
                .unwrap();
            let hover = app.capture(window).unwrap().image;
            app.update_window(window, |_, window, cx| {
                let down = MouseDownEvent {
                    button: MouseButton::Left,
                    position: bounds.center(),
                    modifiers: Default::default(),
                    click_count: 1,
                    first_mouse: false,
                };
                window.dispatch_event(down.to_platform_input(), cx);
                window.render_frame(cx);
                assert_eq!(window.find(id).bounds(), bounds);
            })
            .unwrap();
            let pressed = app.capture(window).unwrap().image;
            if prefix == "connected" && id == "edit-branch" {
                for image in [&hover, &pressed] {
                    assert_connected_edge(
                        image,
                        bounds.left().into(),
                        bounds.center().y.into(),
                        name,
                    );
                }
            }
            let strip = |image: &image::RgbaImage| {
                let x = u32::from(bounds.center().x);
                (u32::from(bounds.top())..u32::from(bounds.bottom()))
                    .map(|y| *image.get_pixel(x, y))
                    .collect::<Vec<_>>()
            };
            assert_ne!(strip(&pressed), strip(&hover), "{name} {id}");
        }
    }
}

#[test]
fn edit_dialog_light() {
    goldens().assert("edit-dialog-light", &edit_dialog_window(ThemeMode::Light));
}

#[test]
fn edit_dialog_dark() {
    goldens().assert("edit-dialog-dark", &edit_dialog_window(ThemeMode::Dark));
}

/// The dialog that asks before a message continues a worker whose prompt
/// cache expired two hours ago, over a new window.
fn continue_worker_window(mode: ThemeMode) -> Screenshot {
    let mut app = ScreenshotApp::with_assets(Assets).unwrap();
    let mut settings = Prefs::default();
    settings.appearance.theme_mode = mode;
    settings.appearance.motion = Motion::Off;
    let backend = Arc::new(FakeBackend::sample("/arko", SystemTime::now()));
    let startup = Startup::for_tests(backend)
        .with_prefs(settings)
        .with_fonts(fonts::bundled());
    app.update(|cx| arko_studio::init(startup, cx));
    let window = app
        .open_window_with(size(px(900.), px(560.)), 1., |options, cx| {
            workspace::open_window(options, cx).map(|(window, _)| window)
        })
        .unwrap();
    let cache = arko::worker_cache::WorkerCache {
        worker: "r3".into(),
        expires_at: chrono::Utc::now() - chrono::Duration::minutes(121),
        cost: arko::details::SwitchCost {
            tokens: 340_000,
            dollars: Some(1.36),
            plan: None,
        },
    };
    let warning = cache.warning(chrono::Utc::now());
    app.update_window(window, |_, window, cx| {
        arko_studio::prompts::confirm_continue("r3", &warning, window, cx, |_, _| {})
    })
    .unwrap();
    app.capture(window).unwrap()
}

#[test]
fn continue_worker_light() {
    goldens().assert(
        "continue-worker-light",
        &continue_worker_window(ThemeMode::Light),
    );
}

#[test]
fn continue_worker_dark() {
    goldens().assert(
        "continue-worker-dark",
        &continue_worker_window(ThemeMode::Dark),
    );
}

/// About Arko Studio over a window `width` × `height` logical pixels, with
/// the built-in fonts, so all three credits show. `scroll` turns the mouse
/// wheel that many pixels down over the dialog.
fn about_window(mode: ThemeMode, width: f32, height: f32, scroll: f32) -> Screenshot {
    use gpui_kit::{InputEvent as _, ScrollDelta, ScrollWheelEvent, point};

    let mut app = ScreenshotApp::with_assets(Assets).unwrap();
    let mut settings = Prefs::default();
    settings.appearance.theme_mode = mode;
    settings.appearance.motion = Motion::Off;
    let backend = Arc::new(FakeBackend::sample("/arko", SystemTime::now()));
    let startup = Startup::for_tests(backend)
        .with_prefs(settings)
        .with_fonts(fonts::bundled());
    app.update(|cx| arko_studio::init(startup, cx));
    let window = app
        .open_window_with(size(px(width), px(height)), 1., |options, cx| {
            workspace::open_window(options, cx).map(|(window, _)| window)
        })
        .unwrap();
    app.update_window(window, |_, window, cx| arko_studio::about::open(window, cx))
        .unwrap();
    if scroll > 0. {
        // A frame first, so the wheel finds the dialog's body.
        app.capture(window).unwrap();
        app.update_window(window, |_, window, cx| {
            window.dispatch_event(
                ScrollWheelEvent {
                    position: point(px(width / 2.), px(height / 2.)),
                    delta: ScrollDelta::Pixels(point(px(0.), px(-scroll))),
                    ..Default::default()
                }
                .to_platform_input(),
                cx,
            );
        })
        .unwrap();
        app.run_until_parked();
    }
    app.capture(window).unwrap()
}

#[test]
fn about_light() {
    goldens().assert(
        "about-light",
        &about_window(ThemeMode::Light, 900., 560., 0.),
    );
}

#[test]
fn about_dark() {
    goldens().assert("about-dark", &about_window(ThemeMode::Dark, 900., 560., 0.));
}

/// At the window's smallest size the dialog narrows with it, and the
/// credits wrap inside its padding.
#[test]
fn about_narrow_light() {
    goldens().assert(
        "about-narrow-light",
        &about_window(ThemeMode::Light, 400., 300., 0.),
    );
}

#[test]
fn about_narrow_dark() {
    goldens().assert(
        "about-narrow-dark",
        &about_window(ThemeMode::Dark, 400., 300., 0.),
    );
}

/// The dialog's body scrolls to the rest of the credits and the links when
/// the window is too short for it.
#[test]
fn about_narrow_scrolled_light() {
    goldens().assert(
        "about-narrow-scrolled-light",
        &about_window(ThemeMode::Light, 400., 300., 400.),
    );
}

#[test]
fn about_narrow_scrolled_dark() {
    goldens().assert(
        "about-narrow-scrolled-dark",
        &about_window(ThemeMode::Dark, 400., 300., 400.),
    );
}

/// The status bar's figures, at a fixed moment.
mod status {
    use std::time::Duration;

    use arko::remote::{
        Activity, CostPart, LastRequest, Link, LinkKind, Page, PlanStatus, PlanWindow, Reading,
    };

    /// The moment the bars are drawn at, in Unix milliseconds.
    pub const NOW: i64 = 1_800_000_000_000;

    fn lan(url: &str, interface: &str) -> Link {
        Link {
            url: url.into(),
            interface: Some(interface.into()),
            kind: LinkKind::Lan,
            loopback: false,
        }
    }

    /// A page shared on every interface.
    pub fn page() -> Page {
        Page {
            addr: "0.0.0.0:8765".parse().unwrap(),
            links: vec![
                lan(
                    "http://192.168.1.20:8765/#key=Xq3v9TzK1bR7mWc2LpYd8sNf",
                    "wlan0",
                ),
                Link {
                    url: "http://100.101.7.12:8765/#key=Xq3v9TzK1bR7mWc2LpYd8sNf".into(),
                    interface: Some("tailscale0".into()),
                    kind: LinkKind::Tailscale,
                    loopback: false,
                },
                Link {
                    url: "http://127.0.0.1:8765/#key=Xq3v9TzK1bR7mWc2LpYd8sNf".into(),
                    interface: None,
                    kind: LinkKind::Loopback,
                    loopback: true,
                },
            ],
            note: None,
        }
    }

    /// Builds an active session with two workers, outside access, and the
    /// web page enabled. The reading includes cost and 142k context tokens.
    /// The plan is near its 5-hour limit.
    pub fn busy() -> Reading {
        let mut reading = Reading {
            cost: 1.2,
            context_tokens: Some(142_318),
            context_window: Some(1_000_000),
            workers_running: vec![("r1".into(), None), ("r2".into(), None)],
            page: Some(page()),
            plans: vec![PlanStatus {
                plan: "Claude plan".into(),
                windows: vec![
                    PlanWindow {
                        label: "5 h".into(),
                        used_percent: 84.,
                        resets_at: None,
                    },
                    PlanWindow {
                        label: "7 d".into(),
                        used_percent: 41.,
                        resets_at: None,
                    },
                ],
                credits: None,
                set_aside: 0,
                extra_usage: None,
                text: String::new(),
            }],
            last_request: Some(LastRequest {
                at: NOW,
                model: "claude-opus-5-5".into(),
                sizes: Some(Default::default()),
                bytes_per_token: 4.,
            }),
            ..Reading::default()
        };
        reading.settings.outside = true;
        reading.settings.handover_at = 950_000;
        reading.costs.main = CostPart {
            billed: 1.0,
            list_price: 1.0,
            input_tokens: 420_000,
            output_tokens: 18_000,
            calls: 14,
        };
        reading.costs.workers = CostPart {
            billed: 0.2,
            list_price: 0.2,
            input_tokens: 90_000,
            output_tokens: 4_000,
            calls: 6,
        };
        if let Some(sizes) = reading
            .last_request
            .as_mut()
            .and_then(|request| request.sizes.as_mut())
        {
            sizes.system_prompt = 30_000;
            sizes.tool_definitions = 42_000;
            sizes.user_text = 60_000;
            sizes.assistant_text = 120_000;
            sizes.tool_calls = 40_000;
            sizes.tool_results = 270_000;
            sizes.image_tokens = 3_000;
        }
        reading.cache.read = Some(140_100);
        reading.cache.written = Some(2_218);
        reading
    }

    /// A turn running for 1:23.
    pub fn working() -> Activity {
        Activity {
            working: true,
            since: Some(NOW - 83_000),
            ..Activity::default()
        }
    }

    /// Builds an idle session on a plan. The context is near the handover
    /// size and the 5-minute cache is in its last minute.
    pub fn idle() -> Reading {
        let mut reading = Reading {
            api_price: Some(3.4),
            context_tokens: Some(871_204),
            context_window: Some(1_000_000),
            ..Reading::default()
        };
        reading.settings.handover_at = 950_000;
        reading.costs.main = CostPart {
            billed: 0.,
            list_price: 3.4,
            input_tokens: 2_400_000,
            output_tokens: 31_000,
            calls: 22,
        };
        // 42 seconds left, as Arko counts it, 30 seconds before the
        // lifetime ends.
        reading.cache.lifetime = Some(Duration::from_secs(300));
        reading.cache.refreshed_at = Some(NOW - 228_000);
        reading.cache.tokens = Some(871_204);
        reading.cache.on_plan = Some("your Claude plan");
        reading
    }
}

/// A status bar alone in a window `width` wide.
fn status_window(
    mode: ThemeMode,
    width: f32,
    reading: arko::remote::Reading,
    activity: arko::remote::Activity,
) -> Screenshot {
    use arko_studio::layout::{NARROW_BELOW, WidthClass};
    use arko_studio::status_bar::StatusBar;
    use gpui_kit::AppContext as _;

    let mut app = ScreenshotApp::with_assets(Assets).unwrap();
    let mut settings = Prefs::default();
    settings.appearance.theme_mode = mode;
    settings.appearance.motion = Motion::Off;
    let backend = Arc::new(FakeBackend::sample("/arko", SystemTime::now()));
    let startup = Startup::for_tests(backend)
        .with_prefs(settings)
        .with_fonts(fonts::bundled());
    app.update(|cx| arko_studio::init(startup, cx));
    let window = app
        .open_window_with(size(px(width), px(28.)), 1., |options, cx| {
            gpui_kit::open_window(options, cx, |_, cx| {
                cx.new(|cx| {
                    let mut bar =
                        StatusBar::fixed(reading, activity, std::rc::Rc::new(|| status::NOW));
                    if width < NARROW_BELOW {
                        bar.set_width(WidthClass::Narrow, cx);
                    }
                    bar
                })
            })
            .map(|(window, _)| window)
        })
        .unwrap();
    app.capture(window).unwrap()
}

#[test]
fn status_busy_light() {
    goldens().assert(
        "status-busy-light",
        &status_window(ThemeMode::Light, 1300., status::busy(), status::working()),
    );
}

#[test]
fn status_busy_dark() {
    goldens().assert(
        "status-busy-dark",
        &status_window(ThemeMode::Dark, 1300., status::busy(), status::working()),
    );
}

#[test]
fn status_idle_light() {
    goldens().assert(
        "status-idle-light",
        &status_window(ThemeMode::Light, 1300., status::idle(), Default::default()),
    );
}

#[test]
fn status_idle_dark() {
    goldens().assert(
        "status-idle-dark",
        &status_window(ThemeMode::Dark, 1300., status::idle(), Default::default()),
    );
}

#[test]
fn status_narrow_light() {
    goldens().assert(
        "status-narrow-light",
        &status_window(ThemeMode::Light, 600., status::busy(), status::working()),
    );
}

#[test]
fn status_narrow_dark() {
    goldens().assert(
        "status-narrow-dark",
        &status_window(ThemeMode::Dark, 600., status::busy(), status::working()),
    );
}

/// The context, cost, and web page popovers side by side in the status bar.
struct StatusPopovers {
    reading: Arc<arko::remote::Reading>,
}

impl gpui_kit::Render for StatusPopovers {
    fn render(
        &mut self,
        _: &mut gpui_kit::Window,
        cx: &mut gpui_kit::Context<Self>,
    ) -> impl gpui_kit::IntoElement {
        use arko::details::{CostReport, CostShare};
        use arko_studio::context_ring::ContextDetails;
        use arko_studio::status_bar::CostDetails;
        use arko_studio::web_page::WebPagePanel;
        use gpui_kit::component::{ActiveTheme as _, h_flex};
        use gpui_kit::{IntoElement as _, ParentElement as _, Styled as _, div};

        let theme = cx.theme();
        let card = |content: gpui_kit::AnyElement| {
            div()
                .p_3()
                .bg(theme.popover)
                .text_color(theme.popover_foreground)
                .border_1()
                .border_color(theme.border)
                .rounded(theme.radius_lg)
                .child(content)
        };
        let share = |billed: f64, input: usize, output: usize| CostShare {
            billed,
            api: billed,
            input,
            output,
            plan: None,
        };
        let cost = CostReport {
            main: share(1.0, 420_000, 18_000),
            main_parts: vec![share(1.0, 420_000, 18_000)],
            workers: share(0.2, 90_000, 4_000),
            worker_parts: vec![share(0.2, 90_000, 4_000)],
            plans: Vec::new(),
            embeddings: Some((120_000, 0.01)),
        };
        h_flex()
            .size_full()
            .items_start()
            .gap_4()
            .p_4()
            .bg(theme.background)
            .text_color(theme.foreground)
            .font_family(theme.font_family.clone())
            .child(card(
                ContextDetails::new(&self.reading, status::NOW).into_any_element(),
            ))
            .child(card(CostDetails::new(Some(cost)).into_any_element()))
            .child(card(
                WebPagePanel::new(&status::page())
                    .explained()
                    .into_any_element(),
            ))
    }
}

fn status_popovers(mode: ThemeMode) -> Screenshot {
    use gpui_kit::AppContext as _;

    let mut app = ScreenshotApp::with_assets(Assets).unwrap();
    let mut settings = Prefs::default();
    settings.appearance.theme_mode = mode;
    settings.appearance.motion = Motion::Off;
    let backend = Arc::new(FakeBackend::sample("/arko", SystemTime::now()));
    let startup = Startup::for_tests(backend)
        .with_prefs(settings)
        .with_fonts(fonts::bundled());
    app.update(|cx| arko_studio::init(startup, cx));
    let reading = Arc::new(status::busy());
    let window = app
        .open_window_with(size(px(1100.), px(640.)), 1., |options, cx| {
            gpui_kit::open_window(options, cx, |_, cx| cx.new(|_| StatusPopovers { reading }))
                .map(|(window, _)| window)
        })
        .unwrap();
    app.capture(window).unwrap()
}

#[test]
fn status_popovers_light() {
    goldens().assert("status-popovers-light", &status_popovers(ThemeMode::Light));
}

#[test]
fn status_popovers_dark() {
    goldens().assert("status-popovers-dark", &status_popovers(ThemeMode::Dark));
}

/// Shows the cost popover after the main agent switches from the Claude plan
/// to the ChatGPT plan. Some workers use the ChatGPT plan and others pay
/// per token.
struct CostParts;

impl gpui_kit::Render for CostParts {
    fn render(
        &mut self,
        _: &mut gpui_kit::Window,
        cx: &mut gpui_kit::Context<Self>,
    ) -> impl gpui_kit::IntoElement {
        use arko::details::{CostReport, CostShare};
        use arko_studio::status_bar::CostDetails;
        use gpui_kit::component::ActiveTheme as _;
        use gpui_kit::{IntoElement as _, ParentElement as _, Styled as _, div};

        let theme = cx.theme();
        let share = |billed: f64, api: f64, input: usize, output: usize, plan| CostShare {
            billed,
            api,
            input,
            output,
            plan,
        };
        let main_parts = vec![
            share(0.0, 3.0, 420_000, 18_000, Some("Claude plan")),
            share(0.0, 1.2, 90_000, 6_000, Some("ChatGPT plan")),
        ];
        let worker_parts = vec![
            share(0.0, 0.3, 30_000, 2_000, Some("ChatGPT plan")),
            share(0.2, 0.2, 90_000, 4_000, None),
        ];
        let cost = CostReport {
            main: CostShare::sum(&main_parts),
            main_parts,
            workers: CostShare::sum(&worker_parts),
            worker_parts,
            plans: Vec::new(),
            embeddings: None,
        };
        div()
            .size_full()
            .p_4()
            .bg(theme.background)
            .text_color(theme.foreground)
            .font_family(theme.font_family.clone())
            .child(
                div()
                    .p_3()
                    .bg(theme.popover)
                    .text_color(theme.popover_foreground)
                    .border_1()
                    .border_color(theme.border)
                    .rounded(theme.radius_lg)
                    .child(CostDetails::new(Some(cost)).into_any_element()),
            )
    }
}

fn cost_parts(mode: ThemeMode) -> Screenshot {
    use gpui_kit::AppContext as _;

    let mut app = ScreenshotApp::with_assets(Assets).unwrap();
    let mut settings = Prefs::default();
    settings.appearance.theme_mode = mode;
    settings.appearance.motion = Motion::Off;
    let backend = Arc::new(FakeBackend::sample("/arko", SystemTime::now()));
    let startup = Startup::for_tests(backend)
        .with_prefs(settings)
        .with_fonts(fonts::bundled());
    app.update(|cx| arko_studio::init(startup, cx));
    let window = app
        .open_window_with(size(px(420.), px(306.)), 1., |options, cx| {
            gpui_kit::open_window(options, cx, |_, cx| cx.new(|_| CostParts))
                .map(|(window, _)| window)
        })
        .unwrap();
    app.capture(window).unwrap()
}

#[test]
fn cost_parts_light() {
    goldens().assert("cost-parts-light", &cost_parts(ThemeMode::Light));
}

#[test]
fn cost_parts_dark() {
    goldens().assert("cost-parts-dark", &cost_parts(ThemeMode::Dark));
}

/// The last cache reminder, at 0:42 before the cache lapses, over an empty
/// window.
fn cache_reminder(mode: ThemeMode) -> Screenshot {
    use arko_studio::cache_reminders::{Countdown, ReminderClock, last_reminder};
    use arko_studio::notify::SessionLink;
    use gpui_kit::AppContext as _;
    use gpui_kit::component::WindowExt as _;

    let mut app = ScreenshotApp::with_assets(Assets).unwrap();
    let mut settings = Prefs::default();
    settings.appearance.theme_mode = mode;
    settings.appearance.motion = Motion::Off;
    let backend = Arc::new(FakeBackend::sample("/arko", SystemTime::now()));
    let startup = Startup::for_tests(backend)
        .with_prefs(settings)
        .with_fonts(fonts::bundled());
    app.update(|cx| {
        arko_studio::init(startup, cx);
        cx.set_global(ReminderClock(std::rc::Rc::new(|| status::NOW)));
    });
    let window = app
        .open_window_with(size(px(560.), px(240.)), 1., |options, cx| {
            gpui_kit::open_window(options, cx, |_, cx| cx.new(|_| gpui_kit::Empty))
                .map(|(window, _)| window)
        })
        .unwrap();
    app.update(|cx| {
        window
            .update(cx, |_, window, cx| {
                let countdown = cx.new(|cx| {
                    Countdown::new(
                        SessionLink::new(
                            1,
                            "Split the engine out of main.rs",
                            std::rc::Rc::new(|_, _| {}),
                        ),
                        "Refresh ≈ $0.04 · Letting it expire re-caches ≈ $0.90".into(),
                        status::NOW + 42_000,
                        cx,
                    )
                });
                window.push_notification(last_reminder(1, countdown, |_, _| {}), cx);
            })
            .unwrap();
    });
    app.capture(window).unwrap()
}

#[test]
fn cache_reminder_light() {
    goldens().assert("cache-reminder-light", &cache_reminder(ThemeMode::Light));
}

#[test]
fn cache_reminder_dark() {
    goldens().assert("cache-reminder-dark", &cache_reminder(ThemeMode::Dark));
}

/// The first cache reminder, or (`long`) a question's card whose session's
/// title is too long for it, each with the title as a link.
fn notification_card(mode: ThemeMode, long: bool) -> Screenshot {
    use arko_studio::cache_reminders::first_reminder;
    use arko_studio::notify::{SessionLink, card};
    use gpui_kit::AppContext as _;
    use gpui_kit::component::WindowExt as _;
    use gpui_kit::component::notification::Notification;

    let mut app = ScreenshotApp::with_assets(Assets).unwrap();
    let mut settings = Prefs::default();
    settings.appearance.theme_mode = mode;
    settings.appearance.motion = Motion::Off;
    let backend = Arc::new(FakeBackend::sample("/arko", SystemTime::now()));
    let startup = Startup::for_tests(backend)
        .with_prefs(settings)
        .with_fonts(fonts::bundled());
    app.update(|cx| arko_studio::init(startup, cx));
    let window = app
        .open_window_with(size(px(560.), px(200.)), 1., |options, cx| {
            gpui_kit::open_window(options, cx, |_, cx| cx.new(|_| gpui_kit::Empty))
                .map(|(window, _)| window)
        })
        .unwrap();
    app.update(|cx| {
        window
            .update(cx, |_, window, cx| {
                let opens: arko_studio::notify::Opens = std::rc::Rc::new(|_, _| {});
                let note = if long {
                    let link = SessionLink::new(
                        2,
                        "A session whose title runs on and on, well past the width of a card",
                        opens,
                    );
                    Notification::new()
                        .id1::<u8>(gpui_kit::ElementId::Integer(2))
                        .content(move |_, _, cx| card(&link, "Arko asks “Tabs or spaces?”", cx))
                } else {
                    let link = SessionLink::new(1, "Split the engine out of main.rs", opens);
                    first_reminder(
                        1,
                        link,
                        "The prompt cache expires in 5 minutes".into(),
                        "Letting it expire re-caches ≈ $0.90".into(),
                    )
                };
                window.push_notification(note, cx);
            })
            .unwrap();
    });
    app.capture(window).unwrap()
}

#[test]
fn notification_card_light() {
    goldens().assert(
        "notification-card-light",
        &notification_card(ThemeMode::Light, false),
    );
}

#[test]
fn notification_card_dark() {
    goldens().assert(
        "notification-card-dark",
        &notification_card(ThemeMode::Dark, false),
    );
}

#[test]
fn notification_card_long_title_light() {
    goldens().assert(
        "notification-card-long-title-light",
        &notification_card(ThemeMode::Light, true),
    );
}

#[test]
fn notification_card_long_title_dark() {
    goldens().assert(
        "notification-card-long-title-dark",
        &notification_card(ThemeMode::Dark, true),
    );
}

/// The clock of the notification screenshots, in Unix milliseconds.
const NOTIFICATIONS_NOW: i64 = 1_760_000_000_000;

/// Builds four notifications including two unread ones. All are under an
/// hour old because older notifications display a time of day that depends
/// on the time zone.
fn notification_entries() -> Vec<arko_studio::notifications::Entry> {
    use arko_studio::notifications::Entry;
    const MINUTE: i64 = 60_000;
    let entry = |id: u64, title: &str, message: &str, ago: i64, read: bool| Entry {
        id,
        session: Some(format!("20261016-0912{id:02}-a1b2")),
        title: title.into(),
        message: message.into(),
        at: NOTIFICATIONS_NOW - ago,
        read,
    };
    vec![
        entry(
            1,
            "Naming a desktop app",
            "Arko finished its turn.",
            41 * MINUTE,
            true,
        ),
        entry(
            2,
            "Golden screenshots on Linux",
            "The prompt cache expires in a minute\nRefresh ≈ $0.04 · Letting it expire re-caches ≈ $0.90",
            14 * MINUTE,
            true,
        ),
        entry(
            3,
            "Variable fonts and the wght axis",
            "Arko asks “Tabs or spaces?”",
            3 * MINUTE,
            false,
        ),
        entry(
            4,
            "Split the engine out of main.rs",
            "Arko finished its turn.",
            12_000,
            false,
        ),
    ]
}

/// Opens the notifications panel with history `entries` in a window `width`
/// logical pixels wide. The clock is fixed at [`NOTIFICATIONS_NOW`].
fn notifications_window(
    mode: ThemeMode,
    width: f32,
    entries: Vec<arko_studio::notifications::Entry>,
) -> Screenshot {
    notifications_window_on(mode, width, entries, None, false, None)
}

fn notifications_window_on(
    mode: ThemeMode,
    width: f32,
    entries: Vec<arko_studio::notifications::Entry>,
    session: Option<SessionId>,
    all: bool,
    theme: Option<&str>,
) -> Screenshot {
    use arko_studio::cache_reminders::ReminderClock;
    use gpui_kit::test::TestWindowExt as _;

    let mut app = ScreenshotApp::with_assets(Assets).unwrap();
    let mut settings = Prefs::default();
    settings.appearance.theme_mode = mode;
    settings.appearance.motion = Motion::Off;
    let backend = Arc::new(FakeBackend::sample("/arko", SystemTime::now()));
    if let Some(theme) = theme {
        settings.appearance.light_theme = theme.into();
        settings.appearance.dark_theme = theme.into();
    }
    let startup = Startup::for_tests(backend)
        .with_prefs(settings)
        .with_notifications(entries)
        .with_fonts(fonts::bundled());
    app.update(|cx| {
        arko_studio::init(startup, cx);
        cx.set_global(ReminderClock(std::rc::Rc::new(|| NOTIFICATIONS_NOW)));
    });
    let mut opened = None;
    let window = app
        .open_window_with(size(px(width), px(800.)), 1., |options, cx| {
            workspace::open_window(options, cx).map(|(window, workspace)| {
                opened = Some(workspace);
                window
            })
        })
        .unwrap();
    app.run_until_parked();
    let workspace = opened.unwrap();
    if let Some(session) = session {
        app.update_window(window, |_, window, cx| {
            workspace.update(cx, |workspace, cx| {
                workspace.open_session(session.clone(), window, cx)
            });
        })
        .unwrap();
        app.run_until_parked();
        app.update(|cx| {
            arko_studio::notifications::record(
                Some(&session),
                "Split the engine out of main.rs",
                "Arko finished its turn.",
                false,
                cx,
            );
        });
    }
    app.update_window(window, |_, window, cx| {
        window.dispatch_action(Box::new(arko_studio::menus::ToggleNotifications), cx)
    })
    .unwrap();
    app.run_until_parked();
    if all {
        app.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.click(("notifications-scope", 1_usize), cx);
        })
        .unwrap();
        app.run_until_parked();
    }
    app.capture(window).unwrap()
}

/// Chat | Agent switched to Chat and back with the pointer still over it.
/// Chat goes plain at once, as it looks before the pointer came near.
#[test]
fn mode_switch_under_the_pointer() {
    use gpui_kit::test::TestWindowExt as _;

    for mode in [ThemeMode::Light, ThemeMode::Dark] {
        let mut app = ScreenshotApp::with_assets(Assets).unwrap();
        let mut settings = Prefs::default();
        settings.appearance.theme_mode = mode;
        settings.appearance.motion = Motion::Off;
        let backend = Arc::new(FakeBackend::sample("/arko", SystemTime::now()));
        let startup = Startup::for_tests(backend)
            .with_prefs(settings)
            .with_fonts(fonts::bundled());
        app.update(|cx| arko_studio::init(startup, cx));
        let window = app
            .open_window_with(size(px(1100.), px(800.)), 1., |options, cx| {
                workspace::open_window(options, cx).map(|(window, _)| window)
            })
            .unwrap();
        let rest = app.capture(window).unwrap().image;
        let mut chat = None;
        for id in ["empty-mode-chat", "empty-mode-agent"] {
            app.update_window(window, |_, window, cx| {
                chat = Some(window.find("empty-mode-chat").bounds());
                window.click(id, cx);
            })
            .unwrap();
        }
        let image = app.capture(window).unwrap().image;
        let chat = chat.unwrap();
        let (x, y) = (u32::from(chat.left()), u32::from(chat.top()));
        let (width, height) = (u32::from(chat.size.width), u32::from(chat.size.height));
        let changed = (y..y + height)
            .flat_map(|y| (x..x + width).map(move |x| (x, y)))
            .filter(|&(x, y)| image.get_pixel(x, y) != rest.get_pixel(x, y))
            .count();
        assert_eq!(changed, 0, "{mode:?}");
    }
}

#[test]
fn segmented_selectors_across_themes() {
    for (theme, mode, name) in [
        (
            "macOS Classic Light",
            ThemeMode::Light,
            "macos-classic-light",
        ),
        ("macOS Classic Dark", ThemeMode::Dark, "macos-classic-dark"),
        ("Beacon Light", ThemeMode::Light, "beacon-light"),
        ("Tokyo Night", ThemeMode::Dark, "tokyo-night"),
    ] {
        goldens().assert(
            &format!("segmented-{name}-chat-agent"),
            &new_window_themed(mode, 1100., Some(theme)),
        );
        for shown in [false, true] {
            let session = shown.then(|| SessionId("20261016-091200-a1b2".into()));
            let state = if shown { "session" } else { "no-session" };
            goldens().assert(
                &format!("segmented-{name}-notifications-{state}"),
                &notifications_window_on(
                    mode,
                    1300.,
                    notification_entries(),
                    session,
                    false,
                    Some(theme),
                ),
            );
        }
    }
}

#[test]
fn notifications_light() {
    goldens().assert(
        "notifications-light",
        &notifications_window(ThemeMode::Light, 1300., notification_entries()),
    );
}

#[test]
fn notifications_dark() {
    goldens().assert(
        "notifications-dark",
        &notifications_window(ThemeMode::Dark, 1300., notification_entries()),
    );
}

#[test]
fn notifications_empty_light() {
    goldens().assert(
        "notifications-empty-light",
        &notifications_window(ThemeMode::Light, 1300., Vec::new()),
    );
}

#[test]
fn notifications_empty_dark() {
    goldens().assert(
        "notifications-empty-dark",
        &notifications_window(ThemeMode::Dark, 1300., Vec::new()),
    );
}

#[test]
fn notifications_sheet_light() {
    goldens().assert(
        "notifications-sheet-light",
        &notifications_window(ThemeMode::Light, 640., notification_entries()),
    );
}

#[test]
fn notifications_sheet_dark() {
    goldens().assert(
        "notifications-sheet-dark",
        &notifications_window(ThemeMode::Dark, 640., notification_entries()),
    );
}

fn notifications_session(mode: ThemeMode, all: bool) -> Screenshot {
    let session = SessionId("20261016-091200-a1b2".into());
    let mut entries = notification_entries();
    entries[0].session = Some(session.0.clone());
    entries[3].session = Some(session.0.clone());
    notifications_window_on(mode, 1300., entries, Some(session), all, None)
}

#[test]
fn notifications_session_light() {
    goldens().assert(
        "notifications-session-light",
        &notifications_session(ThemeMode::Light, false),
    );
}

#[test]
fn notifications_session_dark() {
    goldens().assert(
        "notifications-session-dark",
        &notifications_session(ThemeMode::Dark, false),
    );
}

#[test]
fn notifications_all_light() {
    goldens().assert(
        "notifications-all-light",
        &notifications_session(ThemeMode::Light, true),
    );
}

#[test]
fn notifications_all_dark() {
    goldens().assert(
        "notifications-all-dark",
        &notifications_session(ThemeMode::Dark, true),
    );
}

/// Shows sidebar indicators at `width` rem. One session with news is
/// working. Another has news, a question, and an approval request. A chat
/// and a session in a collapsed folder also have news. Another entry has no
/// indicator.
fn sidebar_marks(mode: ThemeMode, width: f32) -> Screenshot {
    use arko_studio::live::{Indicator, LiveSessions};

    let mut app = ScreenshotApp::with_assets(Assets).unwrap();
    let mut settings = Prefs::default();
    settings.appearance.theme_mode = mode;
    settings.appearance.motion = Motion::Off;
    settings.sidebar.width = width;
    settings.sidebar.collapsed = vec!["/home/ada/src/gpui_kit".into()];
    let backend = Arc::new(FakeBackend::sample("/arko", SystemTime::now()));
    let startup = Startup::for_tests(backend)
        .with_prefs(settings)
        .with_news(&[
            "20261016-091200-a1b2",
            "20261015-171000-c3d4",
            "20261016-080000-a7b8",
            "20261014-110500-e5f6",
        ])
        .with_fonts(fonts::bundled());
    app.update(|cx| {
        arko_studio::init(startup, cx);
        let mark = |id: &str, indicator: Indicator, cx: &mut gpui_kit::App| {
            LiveSessions::set_indicator(&SessionId(id.into()), indicator, cx)
        };
        let marks = Indicator::default();
        mark(
            "20261016-091200-a1b2",
            Indicator {
                working: true,
                ..marks
            },
            cx,
        );
        mark(
            "20261015-171000-c3d4",
            Indicator {
                question: true,
                approval: true,
                ..marks
            },
            cx,
        );
    });
    let window = app
        .open_window_with(size(px(1300.), px(560.)), 1., |options, cx| {
            workspace::open_window(options, cx).map(|(window, _)| window)
        })
        .unwrap();
    app.run_until_parked();
    app.capture(window).unwrap()
}

#[test]
fn sidebar_marks_light() {
    goldens().assert("sidebar-marks-light", &sidebar_marks(ThemeMode::Light, 16.));
}

#[test]
fn sidebar_marks_dark() {
    goldens().assert("sidebar-marks-dark", &sidebar_marks(ThemeMode::Dark, 16.));
}

#[test]
fn sidebar_marks_narrow_light() {
    goldens().assert(
        "sidebar-marks-narrow-light",
        &sidebar_marks(ThemeMode::Light, 13.),
    );
}

#[test]
fn sidebar_marks_narrow_dark() {
    goldens().assert(
        "sidebar-marks-narrow-dark",
        &sidebar_marks(ThemeMode::Dark, 13.),
    );
}

/// Lists two conversations under one session. Only the first names its model
/// (GPT-6.1 Sol). The second uses Opus 5.5, the default for new
/// conversations.
fn sidebar_conversations(mode: ThemeMode) -> Screenshot {
    use gpui_kit::test::TestWindowExt as _;
    let mut app = ScreenshotApp::with_assets(Assets).unwrap();
    let mut settings = Prefs::default();
    settings.appearance.theme_mode = mode;
    settings.appearance.motion = Motion::Off;
    let backend = Arc::new(FakeBackend::sample("/arko", SystemTime::now()));
    let startup = Startup::for_tests(backend)
        .with_prefs(settings)
        .with_fonts(fonts::bundled());
    app.update(|cx| arko_studio::init(startup, cx));
    let window = app
        .open_window_with(size(px(900.), px(420.)), 1., |options, cx| {
            workspace::open_window(options, cx).map(|(window, _)| window)
        })
        .unwrap();
    app.run_until_parked();
    // "Fix the handover size for workers", the sixth row.
    app.update_window(window, |_, window, cx| {
        window.click(("conversations", 5usize), cx)
    })
    .unwrap();
    app.run_until_parked();
    app.capture(window).unwrap()
}

#[test]
fn sidebar_conversations_light() {
    goldens().assert(
        "sidebar-conversations-light",
        &sidebar_conversations(ThemeMode::Light),
    );
}

#[test]
fn sidebar_conversations_dark() {
    goldens().assert(
        "sidebar-conversations-dark",
        &sidebar_conversations(ThemeMode::Dark),
    );
}

/// A session's info, as its popover shows it.
struct InfoCard {
    info: gpui_kit::Entity<arko_studio::session_info::SessionInfo>,
}

impl gpui_kit::Render for InfoCard {
    fn render(
        &mut self,
        _: &mut gpui_kit::Window,
        cx: &mut gpui_kit::Context<Self>,
    ) -> impl gpui_kit::IntoElement {
        use gpui_kit::component::ActiveTheme as _;
        use gpui_kit::{ParentElement as _, Styled as _, div};

        let theme = cx.theme();
        div()
            .size_full()
            .p_4()
            .bg(theme.background)
            .text_color(theme.foreground)
            .font_family(theme.font_family.clone())
            .child(
                div()
                    .p_3()
                    .bg(theme.popover)
                    .text_color(theme.popover_foreground)
                    .border_1()
                    .border_color(theme.border)
                    .rounded(theme.radius_lg)
                    .child(self.info.clone()),
            )
    }
}

/// Shows status and details for the sample session.
fn info_sample() -> (
    arko_studio::session_info::Preview,
    arko_studio::session_info::Facts,
) {
    use arko::details::{
        HandoverFacts, IndexEmbeddings, IndexFacts, IndexKind, IndexWatch, McpFacts,
        McpServerFacts, ModelFacts, SessionFacts, SkillFacts, SkillsFacts, WorkersFacts,
    };
    use arko::kept_notes::{Audience, Note};
    use arko_studio::backend::Mode;
    use arko_studio::session_info::{Facts, Preview};
    use std::path::PathBuf;

    let mut reading = arko::remote::Reading {
        context_window: Some(1_000_000),
        ..Default::default()
    };
    reading.settings.outside = true;
    reading.settings.handover_at = 950_000;
    reading.settings.workers_handover_at = 200_000;
    reading.settings.background_after = 600;
    // Auto, with an hour's prompt cache.
    reading.settings.monitor_wakes_within = Some(3_240);
    reading.settings.text_replies = true;
    reading.settings.tools = Some(arko::remote::ToolsStatus {
        session: arko::code_mode::Tools::Both,
        current: Some(arko::code_mode::Tools::Both),
        about: "Adds run_code for calling tools from JavaScript. A change rereads the conversation without the prompt cache.".into(),
        ..Default::default()
    });
    reading.settings.worker_project_instructions = true;
    reading.settings.message_copies = true;
    reading.models.started = true;
    reading.models.has_workers = true;
    let preview = Preview {
        title: "Split the engine out of main.rs".into(),
        mode: Mode::Agent,
        workspace: Some(PathBuf::from("/home/ada/src/arko")),
        id: "20261016-091200-a1b2".into(),
        dir: Some(PathBuf::from(
            "/home/ada/.local/share/arko/sessions/20261016-091200-a1b2",
        )),
        reading: Arc::new(reading),
    };
    let model = |shown: &str| ModelFacts {
        model: "claude-opus-5-5".into(),
        shown: shown.into(),
        effort: arko::Effort::High,
        fast: false,
        cache_1h: false,
    };
    let facts = Facts {
        session: SessionFacts {
            id: preview.id.clone(),
            dir: preview.dir.clone().unwrap(),
            workspace: PathBuf::from("/home/ada/src/arko"),
            title: Some(preview.title.clone()),
            created: chrono::DateTime::from_timestamp(1_800_000_000, 0).unwrap(),
            main: model("claude-opus-5-5 (high effort) on the Anthropic API"),
            workers: Some(WorkersFacts {
                model: model("claude-sonnet-5-5 (high effort) on the Anthropic API"),
                max_running: None,
            }),
            // New workers on the workers' model go by a size set for it.
            handover: HandoverFacts {
                main_at: 950_000,
                main_compacts: false,
                workers_at: 300_000,
                workers_compact: false,
                workers_model_size: Some("sonnet".into()),
            },
            text_replies: true,
            cc_compact: false,
            project_files: arko::ProjectFiles::One,
            project_workers: Some(true),
            outside: true,
            background_after: 600,
            show_thinking: false,
            hide_thinking: false,
        },
        mcp: McpFacts {
            servers: vec![
                McpServerFacts {
                    name: "files".into(),
                    shown: "files-server".into(),
                    file: PathBuf::from("/home/ada/src/arko/.mcp.json"),
                    tools: Ok(vec!["read".into(), "write".into(), "list".into()]),
                    state: arko::details::McpState::Running,
                    ..McpServerFacts::default()
                },
                McpServerFacts {
                    name: "browser".into(),
                    shown: "browser-server".into(),
                    file: PathBuf::from("/home/ada/src/arko/.mcp.json"),
                    tools: Err("its program wasn't found".into()),
                    state: arko::details::McpState::Failed("its program wasn't found".into()),
                    ..McpServerFacts::default()
                },
            ],
            ..McpFacts::default()
        },
        skills: Ok(SkillsFacts {
            skills: [
                (
                    "release-notes",
                    "Write the release notes of a version from its commits.",
                    Some("/home/ada/src/arko/.agents/skills/release-notes"),
                ),
                (
                    "docs-style",
                    "Rules for the project docs.",
                    Some("/home/ada/.claude/skills/docs-style"),
                ),
                (
                    "prose",
                    "How to write anything someone reads, from UI text, errors, help and messages between agents to a project's README, docs, commit messages and comments in code.",
                    None,
                ),
            ]
            .into_iter()
            .map(|(name, description, path)| SkillFacts {
                name: name.into(),
                description: description.into(),
                // (The built-in one, prose.)
                always: path.is_none(),
                builtin: path.is_none(),
                replaces_builtin: None,
                path: path.map(PathBuf::from),
                models: Vec::new(),
                workers: true,
                added: None,
            })
            .collect(),
            folders: Vec::new(),
            own_folder: PathBuf::new(),
            builtin_off: vec!["arko-taste".into()],
        }),
        indexes: [
            ("arko", IndexKind::Code, "voyage-code-4", IndexWatch::Here),
            ("docs", IndexKind::Docs, "voyage-4", IndexWatch::Off),
        ]
        .into_iter()
        .map(|(name, kind, model, watch)| {
            let root = PathBuf::from("/home/ada/src/arko").join(name);
            let mut index = IndexFacts::new(name, kind, root);
            index.watch = watch;
            index.embeddings = Some(IndexEmbeddings::new(model));
            index
        })
        .collect(),
        notes: Ok([
            (
                "Tear the build box down when the last build is done.",
                Audience::Lead,
            ),
            ("Run the tests with --locked.", Audience::AllWorkers),
            (
                "Leave src/engine.rs alone.",
                Audience::Workers(vec!["r1".into(), "r2".into()]),
            ),
        ]
        .into_iter()
        .zip(1..)
        .map(|((text, audience), id)| Note {
            id,
            text: text.into(),
            audience,
            created: chrono::DateTime::UNIX_EPOCH,
        })
        .collect()),
    };
    (preview, facts)
}

/// The info of `preview` and `facts` in a window `height` pixels tall.
fn info_window(
    mode: ThemeMode,
    preview: arko_studio::session_info::Preview,
    facts: arko_studio::session_info::Facts,
    height: f32,
) -> (ScreenshotApp, gpui_kit::AnyWindowHandle) {
    info_window_at(mode, preview, facts, 560., height)
}

/// The info of `preview` and `facts` in a window `width` by `height`
/// pixels.
fn info_window_at(
    mode: ThemeMode,
    preview: arko_studio::session_info::Preview,
    facts: arko_studio::session_info::Facts,
    width: f32,
    height: f32,
) -> (ScreenshotApp, gpui_kit::AnyWindowHandle) {
    let (app, window, _) = info_window_with(mode, preview, facts, width, height);
    (app, window)
}

/// The info of `preview` and `facts` as [`info_window_at`] shows it, and the
/// info itself.
fn info_window_with(
    mode: ThemeMode,
    preview: arko_studio::session_info::Preview,
    facts: arko_studio::session_info::Facts,
    width: f32,
    height: f32,
) -> (
    ScreenshotApp,
    gpui_kit::AnyWindowHandle,
    gpui_kit::Entity<arko_studio::session_info::SessionInfo>,
) {
    use arko_studio::session_info::SessionInfo;
    use gpui_kit::AppContext as _;

    let mut app = ScreenshotApp::with_assets(Assets).unwrap();
    let mut settings = Prefs::default();
    settings.appearance.theme_mode = mode;
    settings.appearance.motion = Motion::Off;
    let backend = Arc::new(FakeBackend::sample("/arko", SystemTime::now()));
    let startup = Startup::for_tests(backend)
        .with_prefs(settings)
        .with_fonts(fonts::bundled());
    app.update(|cx| arko_studio::init(startup, cx));
    let made = std::cell::RefCell::new(None);
    let window = app
        .open_window_with(size(px(width), px(height)), 1., |options, cx| {
            gpui_kit::open_window(options, cx, |window, cx| {
                let info = cx.new(|cx| {
                    let mut info = SessionInfo::new(window, cx);
                    info.set_preview(preview, facts, window, cx);
                    info
                });
                made.replace(Some(info.clone()));
                cx.new(|_| InfoCard { info })
            })
            .map(|(window, _)| window)
        })
        .unwrap();
    let info = made.take().unwrap();
    (app, window, info)
}

fn session_info(mode: ThemeMode) -> Screenshot {
    let (preview, facts) = info_sample();
    let (mut app, window) = info_window(mode, preview, facts, 1800.);
    app.capture(window).unwrap()
}

/// Shows a GPT-6.2 Astra session using the ChatGPT login with the context
/// window raised to 500k. Setting `menu` opens the size menu.
fn session_info_context_window(mode: ThemeMode, menu: bool) -> Screenshot {
    use gpui_kit::test::TestWindowExt as _;

    let (mut preview, mut facts) = info_sample();
    let reading = Arc::make_mut(&mut preview.reading);
    reading.context_window = Some(500_000);
    reading.settings.handover_at = 428_000;
    reading.settings.chatgpt_window = Some(arko::remote::WindowSetting {
        model: "gpt-6.2-astra".into(),
        tokens: 500_000,
        default: 272_000,
        max: 872_000,
    });
    facts.session.main.shown = "gpt-6.2-astra (high effort) on the ChatGPT login".into();
    if let Some(workers) = facts.session.workers.as_mut() {
        workers.model.shown = "gpt-6-luna (medium effort) on the ChatGPT login".into();
    }
    facts.session.handover.main_at = 428_000;
    facts.session.handover.workers_at = 200_000;
    facts.session.handover.workers_model_size = None;
    let height = if menu { 660. } else { 560. };
    let (mut app, window) = info_window(mode, preview, facts, height);
    if menu {
        app.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.click("context-window", cx);
        })
        .unwrap();
    }
    app.capture(window).unwrap()
}

#[test]
fn session_info_context_window_light() {
    goldens().assert(
        "session-info-context-window-light",
        &session_info_context_window(ThemeMode::Light, false),
    );
}

#[test]
fn session_info_context_window_dark() {
    goldens().assert(
        "session-info-context-window-dark",
        &session_info_context_window(ThemeMode::Dark, false),
    );
}

#[test]
fn session_info_context_window_menu_light() {
    goldens().assert(
        "session-info-context-window-menu-light",
        &session_info_context_window(ThemeMode::Light, true),
    );
}

#[test]
fn session_info_context_window_menu_dark() {
    goldens().assert(
        "session-info-context-window-menu-dark",
        &session_info_context_window(ThemeMode::Dark, true),
    );
}

#[test]
fn session_info_light() {
    goldens().assert("session-info-light", &session_info(ThemeMode::Light));
}

#[test]
fn session_info_dark() {
    goldens().assert("session-info-dark", &session_info(ThemeMode::Dark));
}

/// The open session's name being edited in the sidebar. The field alone shows
/// focus, and the row keeps its selected look without a ring of its own.
fn renaming(mode: ThemeMode) -> Screenshot {
    use arko_studio::backend::SessionId;
    use arko_studio::menus;
    use gpui_kit::test::TestWindowExt as _;

    let mut app = ScreenshotApp::with_assets(Assets).unwrap();
    let mut settings = Prefs::default();
    settings.appearance.theme_mode = mode;
    settings.appearance.motion = Motion::Off;
    let backend = Arc::new(FakeBackend::sample("/arko", SystemTime::now()));
    let startup = Startup::for_tests(backend)
        .with_prefs(settings)
        .with_fonts(fonts::bundled());
    app.update(|cx| arko_studio::init(startup, cx));
    let mut workspace = None;
    let window = app
        .open_window_with(size(px(900.), px(360.)), 1., |options, cx| {
            workspace::open_window(options, cx).map(|(window, opened)| {
                workspace = Some(opened);
                window
            })
        })
        .unwrap();
    let workspace = workspace.unwrap();
    app.update_window(window, |_, window, cx| {
        window.activate_window();
        let fonts = SessionId("20261016-080000-a7b8".into());
        workspace.update(cx, |workspace, cx| {
            workspace.open_session(fonts, window, cx)
        });
    })
    .unwrap();
    app.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.dispatch_action(Box::new(menus::FocusSessionFilter), cx);
    })
    .unwrap();
    for key in ["down", "f2"] {
        app.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.press(key, cx);
        })
        .unwrap();
    }
    app.capture(window).unwrap()
}

#[test]
fn renaming_light() {
    goldens().assert("renaming-light", &renaming(ThemeMode::Light));
}

#[test]
fn renaming_dark() {
    goldens().assert("renaming-dark", &renaming(ThemeMode::Dark));
}

/// Arko's model list for the session `status`, as `/model` offers it.
/// `claude_code` says whether Claude Code is installed and signed in, which
/// Arko would otherwise ask this computer.
fn arko_menu(status: &arko::remote::Models, claude_code: bool) -> Vec<arko::models::ModelGroup> {
    arko::models::menu(status, |name| {
        if name.starts_with("cc:") {
            (!claude_code).then(|| "Claude Code installed".to_string())
        } else {
            arko::models::needs(status, name)
        }
    })
}

/// Shows a new session's model list with Arko's models. Both OpenAI ways
/// come first, followed by OpenRouter with a settings button and its recent
/// models. The ways without a credential are dimmed at the end.
fn model_popover(mode: ThemeMode) -> Screenshot {
    use arko_studio::backend::ModelChoices;
    use gpui_kit::test::TestWindowExt as _;
    let mut app = ScreenshotApp::with_assets(Assets).unwrap();
    let mut settings = Prefs::default();
    settings.appearance.theme_mode = mode;
    settings.appearance.motion = Motion::Off;
    let status = arko::remote::Models {
        openai_auth: Some(arko::OpenAiAuth::ChatGpt.describe().into()),
        reachable: ["chatgpt", "openai", "openrouter"].map(String::from).into(),
        recent: ["openrouter:moonshotai/kimi-k3", "openrouter:z-ai/glm-5"]
            .map(String::from)
            .into(),
        ..Default::default()
    };
    let backend = FakeBackend::sample("/arko", SystemTime::now()).with_models(ModelChoices::from(
        arko::models::NewSessionModels {
            groups: arko_menu(&status, false),
            openai_auth: Some(arko::OpenAiAuth::ChatGpt),
            main: Some("gpt-6.2-sol".into()),
            worker: None,
            note: None,
        },
    ));
    let startup = Startup::for_tests(Arc::new(backend))
        .with_prefs(settings)
        .with_fonts(fonts::bundled());
    app.update(|cx| arko_studio::init(startup, cx));
    let window = app
        .open_window_with(size(px(1300.), px(800.)), 1., |options, cx| {
            workspace::open_window(options, cx).map(|(window, _)| window)
        })
        .unwrap();
    app.run_until_parked();
    app.update_window(window, |_, window, cx| window.click("mode-model", cx))
        .unwrap();
    app.run_until_parked();
    app.capture(window).unwrap()
}

#[test]
fn model_popover_light() {
    goldens().assert("model-popover-light", &model_popover(ThemeMode::Light));
}

#[test]
fn model_popover_dark() {
    goldens().assert("model-popover-dark", &model_popover(ThemeMode::Dark));
}

/// Opens the main agent's model list after a conversation starts on Opus 5.5
/// through Claude Code. Changing the main model starts a new conversation.
/// One click switches to the list for new workers. With `pick`, shows the
/// confirmation dialog for that row.
fn model_popover_started(mode: ThemeMode, pick: Option<&'static str>) -> Screenshot {
    model_popover_themed(mode, pick, None)
}

/// [`model_popover_started`], previewing the theme `theme` with a row
/// hovered when one is given.
fn model_popover_themed(
    mode: ThemeMode,
    pick: Option<&'static str>,
    theme: Option<&str>,
) -> Screenshot {
    use arko_studio::backend::ModelChoices;
    use gpui_kit::test::TestWindowExt as _;
    let mut app = ScreenshotApp::with_assets(Assets).unwrap();
    let mut settings = Prefs::default();
    settings.appearance.theme_mode = mode;
    settings.appearance.motion = Motion::Off;
    // Arko's models. The themed pickers have only Claude Code, so the
    // Anthropic API follows dimmed.
    let status = arko::remote::Models {
        main: "cc:claude-opus-5-5".into(),
        main_effort: "high".into(),
        conversation: "cc:claude-opus-5-5".into(),
        conversation_effort: "high".into(),
        workers: "cc:claude-sonnet-5-5".into(),
        workers_effort: "high".into(),
        started: true,
        has_workers: true,
        openai_auth: Some(arko::OpenAiAuth::ChatGpt.describe().into()),
        reachable: match theme {
            Some(_) => Vec::new(),
            None => vec!["chatgpt".into()],
        },
        ..Default::default()
    };
    let backend = FakeBackend::sample("/arko", SystemTime::now())
        .with_session_models(ModelChoices::from_arko(arko_menu(&status, true), &status));
    let startup = Startup::for_tests(Arc::new(backend))
        .with_prefs(settings)
        .with_fonts(fonts::bundled());
    app.update(|cx| arko_studio::init(startup, cx));
    let mut opened = None;
    let window = app
        .open_window_with(size(px(1300.), px(800.)), 1., |options, cx| {
            workspace::open_window(options, cx).map(|(window, workspace)| {
                opened = Some(workspace);
                window
            })
        })
        .unwrap();
    let workspace = opened.unwrap();
    app.update_window(window, |_, window, cx| {
        let id = SessionId("20261016-091200-a1b2".into());
        workspace.update(cx, |workspace, cx| workspace.open_session(id, window, cx));
    })
    .unwrap();
    app.run_until_parked();
    app.update_window(window, |_, _, cx| {
        let session = workspace.read(cx).live_session().unwrap().clone();
        session.update(cx, |session, cx| session.show_models(status, cx));
    })
    .unwrap();
    app.run_until_parked();
    app.update_window(window, |_, window, cx| window.click("mode-model", cx))
        .unwrap();
    app.run_until_parked();
    let mut join = None;
    if let Some(name) = theme {
        use arko_studio::sidebar::Row;
        use gpui_kit::component::{ActiveTheme as _, ControlStyle};
        app.update(|cx| arko_studio::appearance::preview(Some(name), cx));
        app.run_until_parked();
        app.update_window(window, |_, window, cx| {
            window.hover("model-0-1", cx);
            if cx.theme().control_style() == ControlStyle::Connected {
                let ix = workspace.read(cx).sidebar().read(cx).rows().iter()
                    .position(|row| matches!(row, Row::Session { id, .. } if id.0 == "20261016-091200-a1b2"))
                    .unwrap();
                let row = window.find(("row", ix)).bounds();
                join = Some((window.find("main").bounds().left(), row));
            }
        })
        .unwrap();
    }
    if let Some(pick) = pick {
        app.update_window(window, |_, window, cx| window.click(pick, cx))
            .unwrap();
        app.run_until_parked();
    }
    let shot = app.capture(window).unwrap();
    if let Some((edge, row)) = join {
        let x = u32::from(edge);
        let y = u32::from(row.center().y);
        let pane = shot.image.get_pixel(x + 1, y);
        for column in x - 3..=x {
            assert_eq!(shot.image.get_pixel(column, y), pane, "sidebar join");
        }
        assert_ne!(shot.image.get_pixel(x - 1, u32::from(row.top()) - 2), pane);
    }
    shot
}

#[test]
fn model_popover_started_light() {
    goldens().assert(
        "model-popover-started-light",
        &model_popover_started(ThemeMode::Light, None),
    );
}

#[test]
fn model_popover_started_dark() {
    goldens().assert(
        "model-popover-started-dark",
        &model_popover_started(ThemeMode::Dark, None),
    );
}

/// Shows the composer while the old model writes its handover report. The
/// typed message waits, the strip above explains why, and the button shows
/// Stop.
fn composer_reporting(mode: ThemeMode) -> Screenshot {
    use gpui_kit::test::TestWindowExt as _;
    let mut app = ScreenshotApp::with_assets(Assets).unwrap();
    let mut settings = Prefs::default();
    settings.appearance.theme_mode = mode;
    settings.appearance.motion = Motion::Off;
    let backend = Arc::new(FakeBackend::sample("/arko", SystemTime::now()));
    let startup = Startup::for_tests(backend)
        .with_prefs(settings)
        .with_fonts(fonts::bundled());
    app.update(|cx| arko_studio::init(startup, cx));
    let mut opened = None;
    let window = app
        .open_window_with(size(px(900.), px(300.)), 1., |options, cx| {
            workspace::open_window(options, cx).map(|(window, workspace)| {
                opened = Some(workspace);
                window
            })
        })
        .unwrap();
    let workspace = opened.unwrap();
    app.update_window(window, |_, window, cx| {
        let id = SessionId("20261016-091200-a1b2".into());
        workspace.update(cx, |workspace, cx| workspace.open_session(id, window, cx));
    })
    .unwrap();
    app.run_until_parked();
    app.update_window(window, |_, window, cx| {
        let session = workspace.read(cx).live_session().unwrap().clone();
        session.update(cx, |session, cx| {
            session.show_activity(
                arko::remote::Activity {
                    working: true,
                    reporting: true,
                    ..Default::default()
                },
                cx,
            )
        });
        let view = workspace.read(cx).session_view().clone();
        view.update(cx, |view, cx| view.focus_composer(window, cx));
        window.input("Then run the tests on Windows too.", cx);
    })
    .unwrap();
    app.run_until_parked();
    app.capture(window).unwrap()
}

#[test]
fn composer_reporting_light() {
    goldens().assert(
        "composer-reporting-light",
        &composer_reporting(ThemeMode::Light),
    );
}

#[test]
fn composer_reporting_dark() {
    goldens().assert(
        "composer-reporting-dark",
        &composer_reporting(ThemeMode::Dark),
    );
}

/// Creates a dictation service with the model downloaded. It saves each
/// dictation sink so the test can supply speech.
struct HeardService(std::rc::Rc<std::cell::RefCell<Vec<arko::dictation::Sink>>>);

struct Heard;

impl arko_studio::dictation::Opened for Heard {
    fn push(&self, _: &[f32], _: u32) {}
    fn finish(&mut self) {}
}

impl arko_studio::dictation::Service for HeardService {
    fn open(
        &self,
        _: arko::dictation::DictationOptions,
        sink: arko::dictation::Sink,
        _: Option<&arko_studio::live::Link>,
    ) -> Result<Box<dyn arko_studio::dictation::Opened>, arko::dictation::DictationError> {
        self.0.borrow_mut().push(sink);
        Ok(Box::new(Heard))
    }

    fn downloads_without_asking(&self) -> bool {
        false
    }
}

/// A microphone whose audio the test gives.
#[derive(Clone, Default)]
struct GivenMicrophone(
    std::rc::Rc<std::cell::RefCell<Option<gpui_kit::component::speech::AudioSink>>>,
);

impl gpui_kit::component::speech::AudioInput for GivenMicrophone {
    fn start(
        &self,
        _: gpui_kit::component::speech::AudioFormat,
        sink: gpui_kit::component::speech::AudioSink,
        _: &mut gpui_kit::App,
    ) -> Result<gpui_kit::Subscription, gpui_kit::component::speech::SpeechError> {
        *self.0.borrow_mut() = Some(sink);
        Ok(gpui_kit::Subscription::new(|| {}))
    }
}

/// Shows dictation in progress. Confirmed words follow the existing text.
/// Tentative words appear muted and underlined after the caret. The waveform
/// and stop button are visible.
fn composer_listening(mode: ThemeMode) -> Screenshot {
    use arko::dictation::{DictationEvent, DictationUpdate};
    use gpui_kit::test::TestWindowExt as _;
    let mut app = ScreenshotApp::with_assets(Assets).unwrap();
    let mut settings = Prefs::default();
    settings.appearance.theme_mode = mode;
    settings.appearance.motion = Motion::Off;
    let backend = Arc::new(FakeBackend::sample("/arko", SystemTime::now()));
    let startup = Startup::for_tests(backend)
        .with_prefs(settings)
        .with_fonts(fonts::bundled());
    let sinks = std::rc::Rc::default();
    let microphone = GivenMicrophone::default();
    app.update(|cx| {
        arko_studio::init(startup, cx);
        cx.set_global(arko_studio::dictation::Speech {
            service: std::rc::Rc::new(HeardService(std::rc::Rc::clone(&sinks))),
            input: Some(std::rc::Rc::new(microphone.clone())),
        });
    });
    let mut opened = None;
    let window = app
        .open_window_with(size(px(900.), px(300.)), 1., |options, cx| {
            workspace::open_window(options, cx).map(|(window, workspace)| {
                opened = Some(workspace);
                window
            })
        })
        .unwrap();
    let workspace = opened.unwrap();
    app.update_window(window, |_, window, cx| {
        let view = workspace.read(cx).session_view().clone();
        view.update(cx, |view, cx| view.focus_composer(window, cx));
        window.input("Fix the flaky test.", cx);
        let composer = view.read(cx).composer().clone();
        let dictation = composer.read(cx).dictation().clone();
        dictation.update(cx, |dictation, cx| dictation.start(cx));
    })
    .unwrap();
    app.run_until_parked();
    let speak = |event| {
        (sinks.borrow_mut()[0])(DictationUpdate { id: 1, event });
    };
    speak(DictationEvent::Listening);
    speak(DictationEvent::Text {
        settled: "Then run it on Windows".into(),
        tentative: " and on mac".into(),
    });
    app.run_until_parked();
    // Syllables and pauses, 80 ms a level at 48 kHz.
    app.update(|cx| {
        let audio = microphone.0.borrow().clone().unwrap();
        for loudness in [
            0.01, 0.4, 0.15, 0.6, 0.05, 0.002, 0.3, 0.7, 0.2, 0.03, 0.002, 0.002, 0.25, 0.5, 0.1,
            0.45, 0.02, 0.002, 0.35, 0.6, 0.15, 0.04, 0.3, 0.12,
        ] {
            let samples = (0..3_840)
                .map(|n| ((n as f32 * 0.07).sin() * loudness * f32::from(i16::MAX)) as i16)
                .collect();
            audio.push(samples, cx);
        }
    });
    app.run_until_parked();
    app.capture(window).unwrap()
}

#[test]
fn composer_listening_light() {
    goldens().assert(
        "composer-listening-light",
        &composer_listening(ThemeMode::Light),
    );
}

#[test]
fn composer_listening_dark() {
    goldens().assert(
        "composer-listening-dark",
        &composer_listening(ThemeMode::Dark),
    );
}

/// Creates a dictation service that downloads the missing model without
/// prompting and saves the download sink for the test.
struct DownloadingService(std::rc::Rc<std::cell::RefCell<Vec<arko::dictation::Sink>>>);

impl arko_studio::dictation::Service for DownloadingService {
    fn open(
        &self,
        options: arko::dictation::DictationOptions,
        sink: arko::dictation::Sink,
        _: Option<&arko_studio::live::Link>,
    ) -> Result<Box<dyn arko_studio::dictation::Opened>, arko::dictation::DictationError> {
        if !options.download {
            return Err(arko::dictation::DictationError::NeedsDownload(
                arko::dictation::Download {
                    speech: Some(&arko::dictation::models::GRANITE),
                    cleanup: None,
                },
            ));
        }
        self.0.borrow_mut().push(sink);
        Ok(Box::new(Heard))
    }

    fn downloads_without_asking(&self) -> bool {
        true
    }
}

/// Shows the composer during speech model download or preparation at `step`.
/// The shimmer is partway across when motion is enabled.
fn composer_preparing(
    mode: ThemeMode,
    step: arko::dictation::Preparing,
    motion: bool,
) -> Screenshot {
    use arko::dictation::{DictationEvent, DictationUpdate};
    use gpui_kit::test::TestWindowExt as _;
    let mut app = ScreenshotApp::with_assets(Assets).unwrap();
    let mut settings = Prefs::default();
    settings.appearance.theme_mode = mode;
    settings.appearance.motion = Motion::Off;
    let backend = Arc::new(FakeBackend::sample("/arko", SystemTime::now()));
    let startup = Startup::for_tests(backend)
        .with_prefs(settings)
        .with_fonts(fonts::bundled());
    let sinks = std::rc::Rc::default();
    app.update(|cx| {
        arko_studio::init(startup, cx);
        cx.set_global(arko_studio::dictation::Speech {
            service: std::rc::Rc::new(DownloadingService(std::rc::Rc::clone(&sinks))),
            input: Some(std::rc::Rc::new(GivenMicrophone::default())),
        });
    });
    let mut opened = None;
    let window = app
        .open_window_with(size(px(900.), px(300.)), 1., |options, cx| {
            workspace::open_window(options, cx).map(|(window, workspace)| {
                opened = Some(workspace);
                window
            })
        })
        .unwrap();
    let workspace = opened.unwrap();
    app.update_window(window, |_, window, cx| {
        let view = workspace.read(cx).session_view().clone();
        view.update(cx, |view, cx| view.focus_composer(window, cx));
        window.input("Fix the flaky test.", cx);
        let composer = view.read(cx).composer().clone();
        let dictation = composer.read(cx).dictation().clone();
        dictation.update(cx, |dictation, cx| dictation.start(cx));
    })
    .unwrap();
    app.run_until_parked();
    // Motion comes on after the draft was typed, so the text is whole.
    app.update(|cx| cx.set_reduce_motion(!motion));
    (sinks.borrow_mut()[0])(DictationUpdate {
        id: 1,
        event: DictationEvent::Preparing(step),
    });
    app.run_until_parked();
    app.capture(window).unwrap();
    app.background_executor()
        .advance_clock(std::time::Duration::from_millis(700));
    app.capture(window).unwrap()
}

fn downloading() -> arko::dictation::Preparing {
    arko::dictation::Preparing::Downloading {
        model: arko::dictation::ModelKind::Speech,
        done: 412_000_000,
        total: arko::dictation::models::GRANITE.download_bytes(),
    }
}

#[test]
fn composer_downloading_light() {
    goldens().assert(
        "composer-downloading-light",
        &composer_preparing(ThemeMode::Light, downloading(), false),
    );
}

#[test]
fn composer_downloading_dark() {
    goldens().assert(
        "composer-downloading-dark",
        &composer_preparing(ThemeMode::Dark, downloading(), false),
    );
}

#[test]
fn composer_preparing_light() {
    goldens().assert(
        "composer-preparing-light",
        &composer_preparing(ThemeMode::Light, arko::dictation::Preparing::Packing, true),
    );
}

#[test]
fn composer_preparing_dark() {
    goldens().assert(
        "composer-preparing-dark",
        &composer_preparing(ThemeMode::Dark, arko::dictation::Preparing::Packing, true),
    );
}

#[test]
fn composer_preparing_reduced_motion_light() {
    goldens().assert(
        "composer-preparing-reduced-motion-light",
        &composer_preparing(ThemeMode::Light, arko::dictation::Preparing::Packing, false),
    );
}

#[test]
fn composer_preparing_reduced_motion_dark() {
    goldens().assert(
        "composer-preparing-reduced-motion-dark",
        &composer_preparing(ThemeMode::Dark, arko::dictation::Preparing::Packing, false),
    );
}

#[test]
fn model_switch_light() {
    goldens().assert(
        "model-switch-light",
        &model_popover_started(ThemeMode::Light, Some("model-1-0")),
    );
}

#[test]
fn model_switch_dark() {
    goldens().assert(
        "model-switch-dark",
        &model_popover_started(ThemeMode::Dark, Some("model-1-0")),
    );
}

/// Builds a single-choice question with a default, a multiple-choice
/// question, and a question without choices.
fn questions_sample() -> Vec<arko::questions::AgentQuestion> {
    [
        serde_json::json!({
            "id": "q1", "question": "Tabs or spaces for the new files?",
            "choices": ["Tabs", "Spaces"], "default": "Spaces", "state": "open", "item": 7,
            "number": 1
        }),
        serde_json::json!({
            "id": "q2", "question": "Which tests should I run before I push?",
            "choices": ["Unit", "Integration", "Screenshots"], "multiple": true, "state": "open",
            "item": 7, "number": 2
        }),
        serde_json::json!({
            "id": "q3", "question": "Which branch should the change go to?",
            "default": "main", "state": "open", "item": 7, "number": 3
        }),
    ]
    .into_iter()
    .map(|json| serde_json::from_value(json).unwrap())
    .collect()
}

/// A sample session asking the questions above, with `typed` in the
/// composer as they come (the chip), or nothing (the panel opens), and with
/// them `attached` to the composer.
fn questions_window(mode: ThemeMode, typed: Option<&str>, attached: bool) -> Screenshot {
    asking_window(mode, questions_sample(), typed, attached)
}

/// A sample session asking `questions`, as [`questions_window`] says.
fn asking_window(
    mode: ThemeMode,
    questions: Vec<arko::questions::AgentQuestion>,
    typed: Option<&str>,
    attached: bool,
) -> Screenshot {
    let mut settings = Prefs::default();
    settings.appearance.theme_mode = mode;
    asking_window_with(settings, questions, typed, attached, |_, _| {})
}

/// A sample session asking `questions` with `settings`, as
/// [`questions_window`] says, once `change` has acted on the window.
fn asking_window_with(
    mut settings: Prefs,
    questions: Vec<arko::questions::AgentQuestion>,
    typed: Option<&str>,
    attached: bool,
    change: impl FnOnce(&mut ScreenshotApp, gpui_kit::AnyWindowHandle),
) -> Screenshot {
    use gpui_kit::test::TestWindowExt as _;

    let mut app = ScreenshotApp::with_assets(Assets).unwrap();
    settings.appearance.motion = Motion::Off;
    let backend = Arc::new(FakeBackend::sample("/arko", SystemTime::now()));
    let startup = Startup::for_tests(backend)
        .with_prefs(settings)
        .with_fonts(fonts::bundled());
    app.update(|cx| arko_studio::init(startup, cx));
    let mut opened = None;
    let window = app
        .open_window_with(size(px(900.), px(800.)), 1., |options, cx| {
            workspace::open_window(options, cx).map(|(window, workspace)| {
                opened = Some(workspace);
                window
            })
        })
        .unwrap();
    let workspace = opened.unwrap();
    app.update_window(window, |_, window, cx| {
        let id = SessionId("20261016-091200-a1b2".into());
        workspace.update(cx, |workspace, cx| workspace.open_session(id, window, cx));
    })
    .unwrap();
    app.run_until_parked();
    if let Some(typed) = typed {
        app.update_window(window, |_, window, cx| {
            let view = workspace.read(cx).session_view().clone();
            view.update(cx, |view, cx| view.focus_composer(window, cx));
            window.input(typed, cx);
        })
        .unwrap();
        app.run_until_parked();
    }
    app.update_window(window, |_, _, cx| {
        let session = workspace.read(cx).live_session().unwrap().clone();
        session.update(cx, |session, cx| {
            session.show_questions(questions, cx);
            if attached {
                session.attach_questions(cx);
            }
        });
    })
    .unwrap();
    app.run_until_parked();
    change(&mut app, window);
    app.run_until_parked();
    app.capture(window).unwrap()
}

/// Shows the selected answers outlined in the text colour.
fn questions_chosen_window(mode: ThemeMode) -> Screenshot {
    let mut settings = Prefs::default();
    settings.appearance.theme_mode = mode;
    asking_window_with(settings, questions_sample(), None, false, choose_sample)
}

/// Selects Spaces, the Unit and Screenshots tests, and "You decide" for the
/// branch in `window`'s answer panel.
fn choose_sample(app: &mut ScreenshotApp, window: gpui_kit::AnyWindowHandle) {
    use gpui_kit::test::TestWindowExt as _;

    let part = |name: &str, id: &str, n: usize| -> gpui_kit::ElementId {
        (gpui_kit::SharedString::from(format!("{name}-{id}")), n).into()
    };
    app.update_window(window, |_, window, cx| {
        window.click(part("answer-choice", "q1", 1), cx);
        window.click(part("answer-choice", "q2", 0), cx);
        window.click(part("answer-choice", "q2", 2), cx);
        window.click(part("answer-you-decide", "q3", 0), cx);
    })
    .unwrap();
}

#[test]
fn questions_chosen_light() {
    goldens().assert(
        "questions-chosen-light",
        &questions_chosen_window(ThemeMode::Light),
    );
}

#[test]
fn questions_chosen_dark() {
    goldens().assert(
        "questions-chosen-dark",
        &questions_chosen_window(ThemeMode::Dark),
    );
}

/// Shows the answer panel above the approval tray. Both take space from the
/// transcript in the column above the composer.
fn questions_over_tray_window(mode: ThemeMode) -> Screenshot {
    let mut settings = Prefs::default();
    settings.appearance.theme_mode = mode;
    asking_window_with(settings, questions_sample(), None, false, |app, window| {
        let requests: Vec<_> = approval_requests()
            .into_iter()
            .filter(|request| ["a1", "a2"].contains(&request.id.as_str()))
            .collect();
        let _ = window;
        app.update(|cx| {
            let session = arko_studio::live::LiveSessions::all(cx)
                .into_iter()
                .next()
                .unwrap();
            session.update(cx, |session, cx| session.show_approvals(requests, cx));
        });
    })
}

#[test]
fn questions_over_tray_light() {
    goldens().assert(
        "questions-over-tray-light",
        &questions_over_tray_window(ThemeMode::Light),
    );
}

#[test]
fn questions_over_tray_dark() {
    goldens().assert(
        "questions-over-tray-dark",
        &questions_over_tray_window(ThemeMode::Dark),
    );
}

#[test]
fn questions_panel_light() {
    goldens().assert(
        "questions-panel-light",
        &questions_window(ThemeMode::Light, None, false),
    );
}

#[test]
fn questions_panel_dark() {
    goldens().assert(
        "questions-panel-dark",
        &questions_window(ThemeMode::Dark, None, false),
    );
}

#[test]
fn questions_chip_light() {
    goldens().assert(
        "questions-chip-light",
        &questions_window(ThemeMode::Light, Some("About the split"), false),
    );
}

#[test]
fn questions_chip_dark() {
    goldens().assert(
        "questions-chip-dark",
        &questions_window(ThemeMode::Dark, Some("About the split"), false),
    );
}

#[test]
fn questions_replying_light() {
    goldens().assert(
        "questions-replying-light",
        &questions_window(ThemeMode::Light, Some("Spaces, all of them, main."), true),
    );
}

#[test]
fn questions_replying_dark() {
    goldens().assert(
        "questions-replying-dark",
        &questions_window(ThemeMode::Dark, Some("Spaces, all of them, main."), true),
    );
}

/// The SKILL.md of the skill release-notes, before its update.
fn release_notes_skill() -> String {
    [
        "---",
        "name: release-notes",
        "description: Writes release notes from the git log",
        "---",
        "",
        "# Release notes",
        "",
        "1. Run `scripts/log.sh` with the last tag.",
        "2. Group the commits by area.",
        "3. Write a sentence for each change a user notices.",
        "4. Leave out refactors and test-only commits.",
        "5. End with the contributors, by name.",
        "",
        "Keep each line short. Link the issues the commits name.",
    ]
    .join("\n")
}

/// Builds an update to the `release-notes` skill saved by an agent. The
/// update changes `SKILL.md` and a script, adds a checklist, and removes
/// notes.
fn skill_update_request() -> arko::approvals::ApprovalRequest {
    use arko::approvals::{
        Approval, ApprovalRequest, Scope, SkillApproval, SkillFile, SkillUpdate,
    };

    let skill = release_notes_skill()
        .replace(
            "refactors and test-only commits.",
            "refactors, test-only commits and version bumps.",
        )
        .replace(
            "by name.\n",
            "by name.\n6. Go through checklist.md before you post them.\n",
        );
    let diff = [
        "  2. Group the commits by area.",
        "  3. Write a sentence for each change a user notices.",
        "- 4. Leave out refactors and test-only commits.",
        "+ 4. Leave out refactors, test-only commits and version bumps.",
        "  5. End with the contributors, by name.",
        "+ 6. Go through checklist.md before you post them.",
        "",
        "  Keep each line short. Link the issues the commits name.",
    ]
    .join("\n");
    let file = |path: &str, text: &str| SkillFile {
        path: path.into(),
        bytes: text.len() as u64,
        text: Some(text.into()),
    };
    ApprovalRequest {
        id: "a5".into(),
        batch: 1,
        approval: Approval::Skill(SkillApproval {
            name: "release-notes".into(),
            scope: Scope::User,
            description: "Writes release notes from the git log".into(),
            workers: true,
            scripts: vec!["scripts/log.sh".into()],
            update: Some(SkillUpdate {
                saved: "26 Oct".into(),
                diff,
                added: vec!["checklist.md".into()],
                removed: vec!["notes.md".into()],
                changed: vec!["scripts/log.sh".into()],
            }),
            why: "The last notes listed a version bump.".into(),
            files: vec![
                file("SKILL.md", &skill),
                file(
                    "checklist.md",
                    "- Every change has its issue.\n- Names are spelt right.",
                ),
                file(
                    "scripts/log.sh",
                    "#!/bin/sh\ngit log --oneline --no-merges \"$1\"..HEAD",
                ),
            ],
            ..SkillApproval::default()
        }),
    }
}

/// Builds requests for a worker profile, a skill, an MCP server, a worker
/// billed per token, and a skill update. The skill includes a script and a
/// `SKILL.md` long enough to scroll. The worker's daily spend exceeds the
/// budget.
fn approval_requests() -> Vec<arko::approvals::ApprovalRequest> {
    let skill = release_notes_skill();
    let mut requests: Vec<arko::approvals::ApprovalRequest> = [
        serde_json::json!({
            "id": "a1", "batch": 1,
            "approval": {
                "kind": "profile", "name": "3d-judge", "model": "sol", "effort": "high",
                "scope": "every project", "folder": "Arko's profiles folder",
                "description": "Judges 3D results against a reference image",
                "instructions": "You judge 3D models against a reference image."
            }
        }),
        serde_json::json!({
            "id": "a2", "batch": 1,
            "approval": {
                "kind": "skill", "name": "release-notes", "scope": "user",
                "description": "Writes release notes from the git log",
                "source": {"from": "agent"}, "scripts": ["scripts/log.sh"],
                "why": "You asked for notes with each release.",
                "files": [
                    {"path": "SKILL.md", "bytes": skill.len(), "text": skill},
                    {"path": "scripts/log.sh", "bytes": 64,
                     "text": "#!/bin/sh\ngit log --oneline \"$1\"..HEAD"}
                ]
            }
        }),
        serde_json::json!({
            "id": "a3", "batch": 1,
            "approval": {
                "kind": "mcp_server", "name": "github", "scope": "project",
                "command": "npx -y @modelcontextprotocol/server-github",
                "env": [{"name": "GITHUB_TOKEN", "set": true}],
                "why": "Read the issues the commits name."
            }
        }),
        serde_json::json!({
            "id": "a4", "batch": 1,
            "approval": {
                "kind": "worker_billing", "model": "Opus 5.5", "input_price": 5.0,
                "output_price": 25.0, "spent": 10.4, "budget": 10.0,
                "task": "Review the release notes"
            }
        }),
    ]
    .into_iter()
    .map(|json| serde_json::from_value(json).unwrap())
    .collect();
    requests.push(skill_update_request());
    requests
}

/// A sample session whose approval tray holds the requests `ids` of
/// [`approval_requests`], once the elements `clicks` were clicked.
fn approvals_window(mode: ThemeMode, ids: &[&str], clicks: &[&str]) -> Screenshot {
    approvals_window_of(mode, 800., ids, clicks, &[])
}

/// [`approvals_window`] in a window `height` tall, with the `keys` pressed
/// after the clicks.
fn approvals_window_of(
    mode: ThemeMode,
    height: f32,
    ids: &[&str],
    clicks: &[&str],
    keys: &[&str],
) -> Screenshot {
    use gpui_kit::test::TestWindowExt as _;

    let mut app = ScreenshotApp::with_assets(Assets).unwrap();
    let mut settings = Prefs::default();
    settings.appearance.theme_mode = mode;
    settings.appearance.motion = Motion::Off;
    let backend = Arc::new(FakeBackend::sample("/arko", SystemTime::now()));
    let startup = Startup::for_tests(backend)
        .with_prefs(settings)
        .with_fonts(fonts::bundled());
    app.update(|cx| arko_studio::init(startup, cx));
    let mut opened = None;
    let window = app
        .open_window_with(size(px(900.), px(height)), 1., |options, cx| {
            workspace::open_window(options, cx).map(|(window, workspace)| {
                opened = Some(workspace);
                window
            })
        })
        .unwrap();
    let workspace = opened.unwrap();
    app.update_window(window, |_, window, cx| {
        let id = SessionId("20261016-091200-a1b2".into());
        workspace.update(cx, |workspace, cx| workspace.open_session(id, window, cx));
    })
    .unwrap();
    app.run_until_parked();
    let requests = approval_requests()
        .into_iter()
        .filter(|request| ids.contains(&request.id.as_str()))
        .collect();
    app.update_window(window, |_, _, cx| {
        let session = workspace.read(cx).live_session().unwrap().clone();
        session.update(cx, |session, cx| session.show_approvals(requests, cx));
    })
    .unwrap();
    app.run_until_parked();
    // Answers take the requests once they showed for half a second. A
    // whole second leaves the message box's caret where its blink began.
    app.update_window(window, |_, window, cx| window.render_frame(cx))
        .unwrap();
    app.advance_clock(std::time::Duration::from_secs(1));
    app.run_until_parked();
    for click in clicks {
        let id = gpui_kit::ElementId::from(gpui_kit::SharedString::from(click.to_string()));
        app.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.click(id, cx);
        })
        .unwrap();
        app.run_until_parked();
    }
    for key in keys {
        app.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.press(key, cx);
        })
        .unwrap();
        app.run_until_parked();
    }
    app.capture(window).unwrap()
}

/// Shows `count` pending web page requests from a phone and a laptop in a
/// card above the message box. The card has been visible long enough for
/// Allow and Deny to accept clicks.
fn devices_window(mode: ThemeMode, count: usize) -> Screenshot {
    devices_window_sized(mode, count, size(px(900.), px(800.)), 1.)
}

/// [`devices_window`] in a window of `window_size` at `zoom`.
fn devices_window_sized(
    mode: ThemeMode,
    count: usize,
    window_size: gpui_kit::Size<gpui_kit::Pixels>,
    zoom: f32,
) -> Screenshot {
    use gpui_kit::test::TestWindowExt as _;

    let mut app = ScreenshotApp::with_assets(Assets).unwrap();
    let mut settings = Prefs::default();
    settings.appearance.theme_mode = mode;
    settings.appearance.motion = Motion::Off;
    settings.appearance.zoom = zoom;
    let backend = Arc::new(FakeBackend::sample("/arko", SystemTime::now()));
    let startup = Startup::for_tests(backend)
        .with_prefs(settings)
        .with_fonts(fonts::bundled());
    app.update(|cx| arko_studio::init(startup, cx));
    let mut opened = None;
    let window = app
        .open_window_with(window_size, 1., |options, cx| {
            workspace::open_window(options, cx).map(|(window, workspace)| {
                opened = Some(workspace);
                window
            })
        })
        .unwrap();
    let workspace = opened.unwrap();
    app.update_window(window, |_, window, cx| {
        let id = SessionId("20261016-091200-a1b2".into());
        workspace.update(cx, |workspace, cx| workspace.open_session(id, window, cx));
    })
    .unwrap();
    app.run_until_parked();
    let requests = [
        ("Safari on iPhone", "192.168.1.23"),
        ("Firefox on Linux", "this computer"),
    ]
    .iter()
    .take(count)
    .enumerate()
    .map(|(n, (device, from))| arko::remote::DeviceRequest {
        id: n as u64 + 1,
        device: device.to_string(),
        from: from.to_string(),
    })
    .collect();
    app.update_window(window, |_, _, cx| {
        let session = workspace.read(cx).live_session().unwrap().clone();
        session.update(cx, |session, cx| session.show_devices(requests, cx));
    })
    .unwrap();
    app.run_until_parked();
    app.update_window(window, |_, window, cx| window.render_frame(cx))
        .unwrap();
    app.advance_clock(std::time::Duration::from_secs(1));
    app.run_until_parked();
    app.capture(window).unwrap()
}

/// Shows the Web page panel after a phone opens the session link. The
/// request replaces the QR code.
struct PanelWithDevice {
    session: gpui_kit::Entity<arko_studio::live::LiveSession>,
}

impl gpui_kit::Render for PanelWithDevice {
    fn render(
        &mut self,
        _: &mut gpui_kit::Window,
        cx: &mut gpui_kit::Context<Self>,
    ) -> impl gpui_kit::IntoElement {
        use arko_studio::web_page::WebPagePanel;
        use gpui_kit::component::ActiveTheme as _;
        use gpui_kit::{ParentElement as _, Styled as _, div};

        let theme = cx.theme();
        div()
            .size_full()
            .p_4()
            .bg(theme.background)
            .text_color(theme.foreground)
            .font_family(theme.font_family.clone())
            .child(
                div()
                    .p_3()
                    .bg(theme.popover)
                    .text_color(theme.popover_foreground)
                    .border_1()
                    .border_color(theme.border)
                    .rounded(theme.radius_lg)
                    .child(
                        WebPagePanel::new(&status::page())
                            .explained()
                            .session(&self.session),
                    ),
            )
    }
}

fn web_page_device(mode: ThemeMode) -> Screenshot {
    use gpui_kit::AppContext as _;

    let mut app = ScreenshotApp::with_assets(Assets).unwrap();
    let mut settings = Prefs::default();
    settings.appearance.theme_mode = mode;
    settings.appearance.motion = Motion::Off;
    let backend = Arc::new(FakeBackend::sample("/arko", SystemTime::now()));
    let startup = Startup::for_tests(backend)
        .with_prefs(settings)
        .with_fonts(fonts::bundled());
    app.update(|cx| arko_studio::init(startup, cx));
    let mut opened = None;
    let window = app
        .open_window_with(size(px(900.), px(800.)), 1., |options, cx| {
            workspace::open_window(options, cx).map(|(window, workspace)| {
                opened = Some(workspace);
                window
            })
        })
        .unwrap();
    let workspace = opened.unwrap();
    app.update_window(window, |_, window, cx| {
        let id = SessionId("20261016-091200-a1b2".into());
        workspace.update(cx, |workspace, cx| workspace.open_session(id, window, cx));
    })
    .unwrap();
    app.run_until_parked();
    let session = app
        .update_window(window, |_, _, cx| {
            let session = workspace.read(cx).live_session().unwrap().clone();
            let phone = arko::remote::DeviceRequest {
                id: 1,
                device: "Safari on iPhone".into(),
                from: "192.168.1.23".into(),
            };
            session.update(cx, |session, cx| session.show_devices(vec![phone], cx));
            session
        })
        .unwrap();
    let panel = app
        .open_window_with(size(px(420.), px(520.)), 1., |options, cx| {
            gpui_kit::open_window(options, cx, |_, cx| cx.new(|_| PanelWithDevice { session }))
                .map(|(window, _)| window)
        })
        .unwrap();
    app.advance_clock(std::time::Duration::from_secs(1));
    app.run_until_parked();
    app.capture(panel).unwrap()
}

#[test]
fn web_page_device_light() {
    goldens().assert("web-page-device-light", &web_page_device(ThemeMode::Light));
}

#[test]
fn web_page_device_dark() {
    goldens().assert("web-page-device-dark", &web_page_device(ThemeMode::Dark));
}

#[test]
fn devices_one_light() {
    goldens().assert("devices-one-light", &devices_window(ThemeMode::Light, 1));
}

#[test]
fn devices_one_dark() {
    goldens().assert("devices-one-dark", &devices_window(ThemeMode::Dark, 1));
}

/// Shows a window too short for the entire card. The device, request origin,
/// and buttons still fit together.
#[test]
fn devices_short_dark() {
    goldens().assert(
        "devices-short-dark",
        &devices_window_sized(ThemeMode::Dark, 1, size(px(400.), px(300.)), 1.),
    );
}

/// The same at twice the size.
#[test]
fn devices_short_zoomed_light() {
    goldens().assert(
        "devices-short-zoomed-light",
        &devices_window_sized(ThemeMode::Light, 1, size(px(400.), px(300.)), 2.),
    );
}

#[test]
fn devices_two_dark() {
    goldens().assert("devices-two-dark", &devices_window(ThemeMode::Dark, 2));
}

/// Shows a single request with Reject and Approve and their shortcuts.
fn approvals_one(mode: ThemeMode) -> Screenshot {
    approvals_window(mode, &["a1"], &[])
}

/// Shows three checked requests with the skill expanded. Its files appear as
/// chips and `SKILL.md` appears in a scrollable box.
fn approvals_three(mode: ThemeMode) -> Screenshot {
    approvals_window(mode, &["a1", "a2", "a3"], &["approval-row-a2"])
}

/// Shows three requests with the server unchecked. The expanded worker row
/// warns that daily spend exceeds the budget and shows its option enabled.
fn approvals_option(mode: ThemeMode) -> Screenshot {
    approvals_window(
        mode,
        &["a2", "a3", "a4"],
        &["approval-check-a3", "approval-row-a4", "approval-option-a4"],
    )
}

#[test]
fn approvals_one_light() {
    goldens().assert("approvals-one-light", &approvals_one(ThemeMode::Light));
}

#[test]
fn approvals_one_dark() {
    goldens().assert("approvals-one-dark", &approvals_one(ThemeMode::Dark));
}

#[test]
fn approvals_three_light() {
    goldens().assert("approvals-three-light", &approvals_three(ThemeMode::Light));
}

#[test]
fn approvals_three_dark() {
    goldens().assert("approvals-three-dark", &approvals_three(ThemeMode::Dark));
}

#[test]
fn approvals_option_light() {
    goldens().assert(
        "approvals-option-light",
        &approvals_option(ThemeMode::Light),
    );
}

#[test]
fn approvals_option_dark() {
    goldens().assert("approvals-option-dark", &approvals_option(ThemeMode::Dark));
}

/// Shows an expanded skill update. A summary and a box of changed lines in
/// `SKILL.md` appear above the files and the full `SKILL.md`.
fn approvals_update(mode: ThemeMode) -> Screenshot {
    approvals_window_of(mode, 1100., &["a5"], &["approval-row-a5"], &[])
}

#[test]
fn approvals_update_light() {
    goldens().assert(
        "approvals-update-light",
        &approvals_update(ThemeMode::Light),
    );
}

#[test]
fn approvals_update_dark() {
    goldens().assert("approvals-update-dark", &approvals_update(ThemeMode::Dark));
}

/// Opens the update with the keyboard and tabs to the box of changed lines.
/// A ring marks keyboard focus.
fn approvals_update_keyboard(mode: ThemeMode) -> Screenshot {
    approvals_window_of(mode, 1100., &["a5"], &[], &["alt-a", "right", "tab"])
}

#[test]
fn approvals_update_keyboard_light() {
    goldens().assert(
        "approvals-update-keyboard-light",
        &approvals_update_keyboard(ThemeMode::Light),
    );
}

#[test]
fn approvals_update_keyboard_dark() {
    goldens().assert(
        "approvals-update-keyboard-dark",
        &approvals_update_keyboard(ThemeMode::Dark),
    );
}

/// Shows a question card with a record of settled questions in each state.
/// The open question remains in the answer panel. A user bubble below the
/// card contains a choice and "You decide" with additional text for each. An
/// answer typed in the message box follows.
fn question_card_window(mode: ThemeMode) -> Screenshot {
    use arko::questions::{AskedQuestion, QuestionState};
    use arko::remote::{Delivery, Feed, Source};
    use arko_studio::transcript::{AgentFilter, TranscriptView};
    use gpui_kit::AppContext as _;

    let mut app = ScreenshotApp::with_assets(Assets).unwrap();
    let mut settings = Prefs::default();
    settings.appearance.theme_mode = mode;
    settings.appearance.motion = Motion::Off;
    let backend = Arc::new(FakeBackend::sample("/arko", SystemTime::now()));
    let startup = Startup::for_tests(backend)
        .with_prefs(settings)
        .with_fonts(fonts::bundled());
    app.update(|cx| arko_studio::init(startup, cx));
    let feed = Feed::new("main");
    feed.user("Tidy the parser module.", Source::App, Delivery::Turn);
    let asked: Vec<AskedQuestion> = [
        "Tabs or spaces for the new files?",
        "Push the branch now?",
        "Which branch should the change go to?",
        "Keep the old API for one more release?",
        "Rename the module to parse?",
        "Squash the commits before the merge?",
    ]
    .iter()
    .enumerate()
    .map(|(n, question)| AskedQuestion {
        id: format!("q{}", n + 1),
        question: arko_agents::questions::Question {
            question: question.to_string(),
            ..Default::default()
        },
    })
    .collect();
    feed.ask_questions(&asked, false);
    feed.set_question_state(
        "q1",
        QuestionState::Answered {
            answer: "Spaces, plus “two wide, as in the old files”".into(),
        },
    );
    feed.set_question_state("q2", QuestionState::AnsweredInMessage);
    feed.set_question_state(
        "q3",
        QuestionState::Closed {
            why: Some("Found it in the README".into()),
        },
    );
    feed.set_question_state("q4", QuestionState::Dismissed);
    feed.set_question_state(
        "q5",
        QuestionState::Answered {
            answer: "You decide, plus “keep a re-export under the old name”".into(),
        },
    );
    feed.user("Not yet, after the review.", Source::App, Delivery::Answer);
    let window = app
        .open_window_with(size(px(900.), px(700.)), 1., |options, cx| {
            gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| TranscriptView::new(&feed, AgentFilter::Main, window, cx))
            })
            .map(|(window, _)| window)
        })
        .unwrap();
    app.capture(window).unwrap()
}

#[test]
fn transcript_question_card_light() {
    goldens().assert(
        "transcript-question-card-light",
        &question_card_window(ThemeMode::Light),
    );
}

#[test]
fn transcript_question_card_dark() {
    goldens().assert(
        "transcript-question-card-dark",
        &question_card_window(ThemeMode::Dark),
    );
}

/// Shows expanded `run_code` rows with highlighted code, nested calls, and
/// results. Cases cover success with a long script, a failed call that
/// throws, a refused call after which the script continues, a stop during a
/// call, and a run still in progress.
mod code_runs {
    use super::*;
    use arko_agents::{AgentEvent, NestedCallOutcome};
    use arko_workflows::WorkflowEvent;
    use serde_json::{Value, json};
    use std::collections::HashMap;
    use uuid::Uuid;

    fn ev(event: AgentEvent) -> WorkflowEvent {
        WorkflowEvent {
            timestamp: chrono::Utc::now(),
            workflow_run_id: Uuid::nil(),
            agent_name: "main".into(),
            agent_run_id: Uuid::nil(),
            event,
        }
    }

    /// A call of the code, and how it ended (none while it runs).
    type Nested<'a> = (&'a str, Value, Option<(NestedCallOutcome, &'a str)>);

    fn params(value: Value) -> HashMap<String, Value> {
        value.as_object().unwrap().clone().into_iter().collect()
    }

    fn run(
        feed: &arko::remote::Feed,
        purpose: &str,
        code: &str,
        calls: &[Nested],
        result: Result<Option<&str>, &str>,
    ) -> Uuid {
        let id = Uuid::new_v4();
        feed.event(
            &ev(AgentEvent::ToolCallFormatted {
                tool_call_id: id,
                tool_name: "run_code".into(),
                parameters: params(json!({ "code": code, "purpose": purpose })),
            }),
            None,
        );
        for (tool, parameters, ended) in calls {
            let call = Uuid::new_v4();
            feed.event(
                &ev(AgentEvent::NestedToolCallStarted {
                    outer_tool_call_id: id,
                    tool_call_id: call,
                    tool_name: (*tool).into(),
                    parameters_bytes: parameters.to_string().len(),
                    parameters: params(parameters.clone()),
                }),
                None,
            );
            if let Some((outcome, output)) = ended {
                feed.event(
                    &ev(AgentEvent::NestedToolCallFinished {
                        outer_tool_call_id: id,
                        tool_call_id: call,
                        tool_name: (*tool).into(),
                        outcome: *outcome,
                        output: output.to_string(),
                        output_bytes: output.len(),
                    }),
                    None,
                );
            }
        }
        match result {
            Ok(Some(result)) => feed.event(
                &ev(AgentEvent::ToolResult {
                    tool_call_id: id,
                    tool_name: "run_code".into(),
                    output: result.into(),
                    receipt: None,
                }),
                None,
            ),
            Err(why) => feed.event(
                &ev(AgentEvent::ErrorEncountered {
                    error_message: why.into(),
                    requires_approval_to_retry: false,
                    tool_call_id: Some(id),
                    error_kind: None,
                }),
                None,
            ),
            Ok(None) => {}
        }
        id
    }

    fn feed() -> arko::remote::Feed {
        use arko::remote::{Delivery, Feed, Source};
        let feed = Feed::new("main");
        feed.user(
            "Count the TODO comments, rename the setting, clean up, build and test.",
            Source::App,
            Delivery::Turn,
        );
        feed.turn_started();
        let ok = |text: &'static str| Some((NestedCallOutcome::Finished, text));
        // The completed script exceeds the preview length.
        run(
            &feed,
            "count TODO comments per crate",
            "const crates = [\"arko_agents\", \"arko_ai\", \"arko_index\"];\nconst hits = [];\nfor (const name of crates) {\n  const listed = await tools.list_files({ directory: `crates/${name}/src` });\n  const paths = listed\n    .split(\"\\n\")\n    .map((line) => line.trim())\n    .filter((line) => line.endsWith(\".rs\"));\n  let count = 0;\n  for (const path of paths) {\n    const text = await tools.read_file({ path: `crates/${name}/src/${path}` });\n    count += (text.match(/TODO/g) ?? []).length;\n  }\n  if (count) {\n    hits.push(`${count} ${name}`);\n  }\n}\n// Most first.\nhits.sort((a, b) => parseInt(b) - parseInt(a));\nreturn hits.join(\"\\n\");",
            &[
                (
                    "list_files",
                    json!({"directory": "crates"}),
                    ok("crates/\n  arko_agents/\n  arko_ai/\n  arko_index/"),
                ),
                (
                    "read_file",
                    json!({"path": "crates/arko_agents/src/runtime/loop.rs"}),
                    ok("1 | // TODO\n2 | fn main() {}\n"),
                ),
                (
                    "read_file",
                    json!({"path": "crates/arko_ai/src/model.rs"}),
                    ok("1 | // TODO\n2 | fn main() {}\n"),
                ),
                (
                    "read_file",
                    json!({"path": "crates/arko_index/src/lib.rs"}),
                    ok("1 | // TODO\n2 | fn main() {}\n"),
                ),
            ],
            Ok(Some("31 arko_agents\n12 arko_ai\n4 arko_index")),
        );
        // A call of its code failed, and the code threw.
        run(
            &feed,
            "rename the setting in every crate",
            "for (const path of [\"crates/arko_ai/src/config.rs\", \"crates/arko_ui/src/config.rs\"]) {\n  const text = await tools.read_file({ path });\n  await tools.write_file({ path, content: text.replaceAll(\"keep_warm\", \"warm\") });\n}",
            &[
                (
                    "read_file",
                    json!({"path": "crates/arko_ai/src/config.rs"}),
                    ok("1 | keep_warm = true\n2 | \n"),
                ),
                (
                    "write_file",
                    json!({"path": "crates/arko_ai/src/config.rs", "content": "warm = true\n"}),
                    ok("Wrote 1 line."),
                ),
                (
                    "read_file",
                    json!({"path": "crates/arko_ui/src/config.rs"}),
                    Some((
                        NestedCallOutcome::Failed,
                        "No such file or directory (os error 2)",
                    )),
                ),
            ],
            Err(
                "The code threw on line 2, at a call of read_file that failed: No such file or directory (os error 2)\nBefore it ended, the code wrote 1 file.",
            ),
        );
        // A call of its code was refused, and the code went on.
        run(
            &feed,
            "clean the build folders",
            "for (const name of [\"target\", \"web/dist\"]) {\n  try {\n    await tools.shell({ command: `rm -rf ${name}` });\n  } catch (error) {\n    console.log(`${name}: ${error.message}`);\n  }\n}\nreturn \"Done.\";",
            &[
                (
                    "shell",
                    json!({"command": "rm -rf target"}),
                    Some((NestedCallOutcome::Refused, "The command guard refused it.")),
                ),
                (
                    "shell",
                    json!({"command": "rm -rf web/dist"}),
                    ok("exit code 0, 0.1 s\n"),
                ),
            ],
            Ok(Some(
                "target: refused (The command guard refused it.)\nDone.",
            )),
        );
        // A stop ended it while a call of its code ran.
        let stopped = run(
            &feed,
            "build each crate",
            "for (const name of [\"arko_ai\", \"arko_agents\"]) {\n  await tools.shell({ command: `cargo build -p ${name}` });\n}",
            &[
                (
                    "shell",
                    json!({"command": "cargo build -p arko_ai"}),
                    ok("exit code 0, 41.2 s\n"),
                ),
                (
                    "shell",
                    json!({"command": "cargo build -p arko_agents"}),
                    Some((NestedCallOutcome::Stopped, "")),
                ),
            ],
            Ok(None),
        );
        feed.event(
            &ev(AgentEvent::ToolRejected {
                tool_call_id: stopped,
                tool_name: "run_code".into(),
                reason: Some("The task was cancelled while this call was running, so the call was stopped before it finished.".into()),
            }),
            None,
        );
        // Still running a call.
        run(
            &feed,
            "run each crate's tests",
            "for (const name of [\"arko_ai\", \"arko_agents\", \"arko_index\"]) {\n  await tools.shell({ command: `cargo test -p ${name}` });\n}",
            &[
                (
                    "shell",
                    json!({"command": "cargo test -p arko_index"}),
                    ok("exit code 0, 2.0 s\ntest result: ok. 3 passed"),
                ),
                (
                    "shell",
                    json!({"command": "cargo test -p arko_agents"}),
                    ok("exit code 0, 9.0 s\ntest result: ok. 40 passed"),
                ),
                ("shell", json!({"command": "cargo test -p arko_ai"}), None),
            ],
            Ok(None),
        );
        feed
    }

    fn window(view: prefs::TranscriptView, mode: ThemeMode, width: f32, height: f32) -> Screenshot {
        use arko_studio::transcript::{AgentFilter, TranscriptView};
        use gpui_kit::AppContext as _;
        let mut app = ScreenshotApp::with_assets(Assets).unwrap();
        let mut settings = Prefs::default();
        settings.appearance.theme_mode = mode;
        settings.appearance.motion = Motion::Off;
        let quiet = view == prefs::TranscriptView::Quiet;
        settings.view = view;
        let backend = Arc::new(FakeBackend::sample("/arko", SystemTime::now()));
        let startup = Startup::for_tests(backend)
            .with_prefs(settings)
            .with_fonts(fonts::bundled());
        app.update(|cx| arko_studio::init(startup, cx));
        let feed = feed();
        let items = feed.subscribe().0.items;
        let calls: Vec<u64> = items
            .iter()
            .filter(|item| item.kind == arko::remote::Kind::Call)
            .map(|item| item.id)
            .collect();
        let now = chrono::Utc::now().timestamp_millis() + 12_000;
        let window = app
            .open_window_with(size(px(width), px(height)), 1., |options, cx| {
                gpui_kit::open_window(options, cx, |window, cx| {
                    cx.new(|cx| {
                        let mut view = TranscriptView::new(&feed, AgentFilter::Main, window, cx);
                        view.set_clock(move || now, cx);
                        for item in calls {
                            if quiet {
                                view.set_row_open(item, true, cx);
                            } else {
                                view.set_expanded(item, true, cx);
                            }
                        }
                        view
                    })
                })
                .map(|(window, _)| window)
            })
            .unwrap();
        app.capture(window).unwrap()
    }

    #[test]
    fn transcript_code_runs_full_light() {
        goldens().assert(
            "transcript-code-runs-full-light",
            &window(prefs::TranscriptView::Full, ThemeMode::Light, 900., 1800.),
        );
    }

    #[test]
    fn transcript_code_runs_full_dark() {
        goldens().assert(
            "transcript-code-runs-full-dark",
            &window(prefs::TranscriptView::Full, ThemeMode::Dark, 900., 1800.),
        );
    }

    #[test]
    fn transcript_code_runs_quiet_light() {
        goldens().assert(
            "transcript-code-runs-quiet-light",
            &window(prefs::TranscriptView::Quiet, ThemeMode::Light, 900., 1650.),
        );
    }

    #[test]
    fn transcript_code_runs_quiet_dark() {
        goldens().assert(
            "transcript-code-runs-quiet-dark",
            &window(prefs::TranscriptView::Quiet, ThemeMode::Dark, 900., 1650.),
        );
    }

    /// A code line and a failed call's line wrap.
    #[test]
    fn transcript_code_runs_narrow_light() {
        goldens().assert(
            "transcript-code-runs-narrow-light",
            &window(prefs::TranscriptView::Full, ThemeMode::Light, 520., 1980.),
        );
    }
}

/// Shows the first 40 lines of command output and the control for expanding
/// the rest. The expanded view ends with a collapse control. Continuation
/// lines keep their indentation.
mod unfolding {
    use super::*;
    use arko::remote::{Delivery, Feed, Source};
    use arko_agents::AgentEvent;
    use arko_workflows::WorkflowEvent;
    use std::collections::HashMap;
    use uuid::Uuid;

    fn ev(event: AgentEvent) -> WorkflowEvent {
        WorkflowEvent {
            timestamp: chrono::Utc::now(),
            workflow_run_id: Uuid::nil(),
            agent_name: "main".into(),
            agent_run_id: Uuid::nil(),
            event,
        }
    }

    fn feed() -> Feed {
        let feed = Feed::new("main");
        feed.user("Run the parser's tests.", Source::App, Delivery::Turn);
        feed.turn_started();
        let id = Uuid::new_v4();
        let parameters: HashMap<String, serde_json::Value> =
            [("command".to_string(), "cargo test -p parse".into())]
                .into_iter()
                .collect();
        feed.event(
            &ev(AgentEvent::ToolCallFormatted {
                tool_call_id: id,
                tool_name: "shell".into(),
                parameters,
            }),
            None,
        );
        let mut output = String::from("exit code 101, 4.2 s\nrunning 48 tests\n");
        for n in 1..=44 {
            output.push_str(&format!("test parser::blocks::case_{n:02} ... ok\n"));
        }
        output.push_str("test parser::streaming::keeps_the_block_open ... FAILED\n\nfailures:\n    parser::streaming::keeps_the_block_open: assertion `left == right` failed: the block closed before the text that streams in finished it, at chunk 3 of 7\n");
        feed.event(
            &ev(AgentEvent::ToolResult {
                tool_call_id: id,
                tool_name: "shell".into(),
                output,
                receipt: None,
            }),
            None,
        );
        feed
    }

    fn window(mode: ThemeMode, unfolded: bool, height: f32) -> Screenshot {
        use arko_studio::transcript::{AgentFilter, TranscriptView};
        use gpui_kit::AppContext as _;
        let mut app = ScreenshotApp::with_assets(Assets).unwrap();
        let mut settings = Prefs::default();
        settings.appearance.theme_mode = mode;
        settings.appearance.motion = Motion::Off;
        let backend = Arc::new(FakeBackend::sample("/arko", SystemTime::now()));
        let startup = Startup::for_tests(backend)
            .with_prefs(settings)
            .with_fonts(fonts::bundled());
        app.update(|cx| arko_studio::init(startup, cx));
        let feed = feed();
        let call = feed
            .subscribe()
            .0
            .items
            .iter()
            .find(|item| item.kind == arko::remote::Kind::Call)
            .map(|item| item.id)
            .unwrap();
        let mut view = None;
        let window = app
            .open_window_with(size(px(760.), px(height)), 1., |options, cx| {
                gpui_kit::open_window(options, cx, |window, cx| {
                    let made = cx.new(|cx| {
                        let mut view = TranscriptView::new(&feed, AgentFilter::Main, window, cx);
                        view.set_expanded(call, true, cx);
                        view
                    });
                    view = Some(made.clone());
                    made
                })
                .map(|(window, _)| window)
            })
            .unwrap();
        if unfolded {
            app.run_until_parked();
            app.update_window(window, |_, window, cx| window.draw(cx).clear(cx))
                .unwrap();
            let view = view.unwrap();
            app.update(|cx| view.update(cx, |view, cx| view.unfold_every_call(cx)));
        }
        app.capture(window).unwrap()
    }

    /// Shows a call expanded while following. Its output is taller than the
    /// screen, so the call line stops at the top with "↓ end" below. With
    /// `more`, a new reply arrives below the call and counts toward the
    /// marker.
    fn capped(mode: ThemeMode, more: bool) -> Screenshot {
        use arko_studio::transcript::{AgentFilter, TranscriptView};
        use gpui_kit::AppContext as _;
        let mut app = ScreenshotApp::with_assets(Assets).unwrap();
        let mut settings = Prefs::default();
        settings.appearance.theme_mode = mode;
        settings.appearance.motion = Motion::Off;
        let backend = Arc::new(FakeBackend::sample("/arko", SystemTime::now()));
        let startup = Startup::for_tests(backend)
            .with_prefs(settings)
            .with_fonts(fonts::bundled());
        app.update(|cx| arko_studio::init(startup, cx));
        let feed = feed();
        feed.reply("The parser's block closed early. Its test shows where.");
        let call = feed
            .subscribe()
            .0
            .items
            .iter()
            .find(|item| item.kind == arko::remote::Kind::Call)
            .map(|item| item.id)
            .unwrap();
        let mut view = None;
        let window = app
            .open_window_with(size(px(760.), px(560.)), 1., |options, cx| {
                gpui_kit::open_window(options, cx, |window, cx| {
                    let made =
                        cx.new(|cx| TranscriptView::new(&feed, AgentFilter::Main, window, cx));
                    view = Some(made.clone());
                    made
                })
                .map(|(window, _)| window)
            })
            .unwrap();
        for _ in 0..4 {
            app.run_until_parked();
            app.update_window(window, |_, window, cx| window.draw(cx).clear(cx))
                .unwrap();
        }
        let view = view.unwrap();
        app.update(|cx| view.update(cx, |view, cx| view.set_expanded(call, true, cx)));
        for _ in 0..4 {
            app.run_until_parked();
            app.update_window(window, |_, window, cx| window.draw(cx).clear(cx))
                .unwrap();
        }
        assert!(app.update(|cx| view.read(cx).is_capped()));
        if more {
            for _ in 0..4 {
                app.run_until_parked();
                app.update_window(window, |_, window, cx| window.draw(cx).clear(cx))
                    .unwrap();
            }
            feed.reply(
                "\n\nThe streaming test pushed seven chunks and the block closed at the third, \
                 so the closing fence must wait for the text that streams in.",
            );
        }
        app.capture(window).unwrap()
    }

    #[test]
    fn transcript_capped_light() {
        goldens().assert("transcript-capped-light", &capped(ThemeMode::Light, false));
    }

    #[test]
    fn transcript_capped_new_lines_light() {
        goldens().assert(
            "transcript-capped-new-lines-light",
            &capped(ThemeMode::Light, true),
        );
    }

    #[test]
    fn transcript_capped_new_lines_dark() {
        goldens().assert(
            "transcript-capped-new-lines-dark",
            &capped(ThemeMode::Dark, true),
        );
    }

    #[test]
    fn transcript_unfolding_folded_light() {
        goldens().assert(
            "transcript-unfolding-folded-light",
            &window(ThemeMode::Light, false, 1100.),
        );
    }

    #[test]
    fn transcript_unfolding_unfolded_light() {
        goldens().assert(
            "transcript-unfolding-unfolded-light",
            &window(ThemeMode::Light, true, 1300.),
        );
    }

    #[test]
    fn transcript_unfolding_unfolded_dark() {
        goldens().assert(
            "transcript-unfolding-unfolded-dark",
            &window(ThemeMode::Dark, true, 1300.),
        );
    }
}

/// Choosing a value or flipping a switch leaves everything where it was, the
/// control itself included. Each test sets every choice to each of its values
/// and flips every switch and toggle, on a Settings page or in Session info,
/// at widths from the narrowest window the app allows to a wide one. Every
/// element a test can find keeps its place and size, to the pixel, so each
/// row keeps its height and the rows below stay put.
mod shifts {
    use super::*;
    use std::collections::HashMap;

    use gpui_kit::base::test_support::{ElementSnapshot, find, snapshots};
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{
        AnyWindowHandle, Bounds, ElementId, InputEvent as _, MouseButton, MouseDownEvent,
        MouseMoveEvent, MouseUpEvent, Pixels,
    };

    /// Window widths from the narrowest the app allows to a wide one. They
    /// cover each layout of Settings: its menu of pages above the page, its
    /// list of pages beside rows that stack their controls, and rows with
    /// the control beside the title. Session info puts its labels above
    /// their values below 480 pixels.
    const WIDTHS: [f32; 11] = [
        400., 480., 560., 640., 720., 820., 900., 980., 1050., 1150., 1300.,
    ];

    /// Tall enough for the longest page, so that every row is drawn.
    const HEIGHT: f32 = 4000.;

    /// Where each element a test can find was drawn, by its path.
    type Places = HashMap<Vec<ElementId>, Bounds<Pixels>>;

    #[derive(Clone, Copy, PartialEq)]
    enum Kind {
        /// A switch, a checkbox or a toggle.
        Flip,
        /// A button with a menu of values.
        Menu,
    }

    struct Control {
        path: Vec<ElementId>,
        kind: Kind,
        role: Option<gpui_kit::Role>,
    }

    /// Names the element at `path` by its Settings group and row, if it has
    /// them, and its own ID.
    fn shown(path: &[ElementId]) -> String {
        let mut parts: Vec<String> = path
            .iter()
            .filter_map(|id| match id {
                ElementId::Name(name)
                    if name.starts_with("group-") || name.starts_with("item-") =>
                {
                    Some(name.to_string())
                }
                _ => None,
            })
            .collect();
        parts.extend(path.last().map(ToString::to_string));
        parts.join("/")
    }

    /// Draws `window` until what a frame's layout feeds back has settled.
    fn draw(app: &mut ScreenshotApp, window: AnyWindowHandle) {
        for _ in 0..2 {
            app.run_until_parked();
            app.update_window(window, |_, window, cx| window.render_frame(cx))
                .unwrap();
        }
        app.run_until_parked();
    }

    fn elements(app: &mut ScreenshotApp, window: AnyWindowHandle) -> Vec<ElementSnapshot> {
        app.update_window(window, |_, window, _| snapshots(window))
            .unwrap()
            .into_iter()
            .filter(ElementSnapshot::visible)
            .collect()
    }

    /// Returns the places of the elements drawn below `root`.
    fn places(app: &mut ScreenshotApp, window: AnyWindowHandle, root: &ElementId) -> Places {
        elements(app, window)
            .into_iter()
            .filter(|element| element.path().contains(root))
            .map(|element| (element.path().to_vec(), element.bounds()))
            .collect()
    }

    /// Clicks the middle of the element at `path`.
    fn click(app: &mut ScreenshotApp, window: AnyWindowHandle, path: &[ElementId]) {
        app.update_window(window, |_, window, cx| {
            let (id, scope) = path.split_last().unwrap();
            let target =
                find(window, scope, id).unwrap_or_else(|| panic!("{} isn't drawn", shown(path)));
            let position = target.bounds().center();
            let modifiers = Default::default();
            let button = MouseButton::Left;
            window.dispatch_event(
                MouseMoveEvent {
                    position,
                    pressed_button: None,
                    modifiers,
                }
                .to_platform_input(),
                cx,
            );
            window.render_frame(cx);
            window.dispatch_event(
                MouseDownEvent {
                    button,
                    position,
                    modifiers,
                    click_count: 1,
                    first_mouse: false,
                }
                .to_platform_input(),
                cx,
            );
            window.render_frame(cx);
            window.dispatch_event(
                MouseUpEvent {
                    button,
                    position,
                    modifiers,
                    click_count: 1,
                }
                .to_platform_input(),
                cx,
            );
        })
        .unwrap();
        draw(app, window);
    }

    /// The IDs of buttons that open a menu of values: GPUI Kit's and Studio's
    /// Settings menus, OpenRouter's, and Session info's context window.
    const MENUS: [&str; 5] = [
        "btn",
        "openrouter-region",
        "openrouter-sort",
        "openrouter-precision",
        "context-window",
    ];

    /// Returns the controls below `root`, top to bottom.
    fn controls(
        app: &mut ScreenshotApp,
        window: AnyWindowHandle,
        root: &ElementId,
    ) -> Vec<Control> {
        let menus = MENUS.map(|id| ElementId::Name(id.into()));
        let elements: Vec<ElementSnapshot> = elements(app, window)
            .into_iter()
            .filter(|element| element.path().contains(root) && element.disabled() != Some(true))
            .collect();
        let mut found: Vec<(Bounds<Pixels>, Control)> = elements
            .iter()
            .filter_map(|element| {
                let path = element.path().to_vec();
                let kind = if element.checked().is_some() {
                    Kind::Flip
                } else if path.last().is_some_and(|id| menus.contains(id)) {
                    Kind::Menu
                } else {
                    return None;
                };
                let role = element.role();
                Some((element.bounds(), Control { path, kind, role }))
            })
            .collect();
        found.sort_by(|(a, _), (b, _)| {
            (a.top(), a.left())
                .partial_cmp(&(b.top(), b.left()))
                .unwrap()
        });
        found.into_iter().map(|(_, control)| control).collect()
    }

    /// Returns whether the control at `path` is checked.
    fn checked(
        app: &mut ScreenshotApp,
        window: AnyWindowHandle,
        path: &[ElementId],
    ) -> Option<bool> {
        let (id, scope) = path.split_last().unwrap();
        app.update_window(window, |_, window, _| find(window, scope, id))
            .unwrap()
            .and_then(|element| element.checked())
    }

    /// Clicks the control at `path`, and OK in any dialog that asks before
    /// the change.
    fn flip(app: &mut ScreenshotApp, window: AnyWindowHandle, path: &[ElementId]) {
        click(app, window, path);
        let ok = ElementId::Name("ok".into());
        let dialog = ElementId::Name("dialog".into());
        let confirm = elements(app, window)
            .into_iter()
            .find(|element| element.path().last() == Some(&ok) && element.path().contains(&dialog));
        if let Some(confirm) = confirm {
            click(app, window, confirm.path());
        }
    }

    /// Returns the open menu's items, top to bottom, with their labels and
    /// whether each is the one chosen.
    fn menu_items(
        app: &mut ScreenshotApp,
        window: AnyWindowHandle,
    ) -> Vec<(Vec<ElementId>, String, bool)> {
        let popup = ElementId::Name("popup-menu".into());
        let mut items: Vec<ElementSnapshot> = elements(app, window)
            .into_iter()
            .filter(|element| {
                element.path().contains(&popup)
                    && matches!(element.path().last(), Some(ElementId::Integer(_)))
                    && element.disabled() != Some(true)
            })
            .collect();
        items.sort_by(|a, b| a.bounds().top().partial_cmp(&b.bounds().top()).unwrap());
        items
            .into_iter()
            .map(|item| {
                (
                    item.path().to_vec(),
                    item.label().unwrap_or_default().to_string(),
                    item.checked() == Some(true),
                )
            })
            .collect()
    }

    /// Closes an open menu without choosing.
    fn escape(app: &mut ScreenshotApp, window: AnyWindowHandle) {
        app.update_window(window, |_, window, cx| window.press("escape", cx))
            .unwrap();
        draw(app, window);
    }

    /// Says what moved or changed size, if anything did, of the elements
    /// drawn both `before` and after. One that goes, or a new one, moves
    /// nothing by itself, and what it would move is found.
    fn moved(before: &Places, after: &Places, change: &str) -> Option<String> {
        let mut moved: Vec<(&Vec<ElementId>, &Bounds<Pixels>)> = before
            .iter()
            .filter(|(path, bounds)| after.get(*path).is_some_and(|now| now != *bounds))
            .collect();
        moved.sort_by(|(_, a), (_, b)| a.top().partial_cmp(&b.top()).unwrap());
        let (path, bounds) = moved.first()?;
        let now = after[*path];
        let mut new: Vec<String> = after
            .keys()
            .filter(|path| !before.contains_key(*path))
            .map(|path| shown(path))
            .collect();
        new.sort();
        Some(format!(
            "{change} moves {} elements, first {} from {:?} to {:?}. New: {}",
            moved.len(),
            shown(path),
            bounds,
            now,
            new.join(", "),
        ))
    }

    /// What a pass over the controls found.
    #[derive(Default)]
    struct Pass {
        /// What moved, for each change.
        shifts: Vec<String>,
        /// The controls found.
        controls: Vec<Vec<ElementId>>,
        /// The controls that changed: a switch that flipped, or a menu with
        /// values. One that's dimmed changes nothing.
        changed: std::collections::HashSet<Vec<ElementId>>,
        /// The menus left alone because they offer a value in `skip`.
        skipped: std::collections::HashSet<Vec<ElementId>>,
        /// The toggles already chosen, which a click leaves chosen.
        chosen: std::collections::HashSet<Vec<ElementId>>,
    }

    /// Sets each control below `root` to each of its values in turn, and
    /// back. Menus offering a value in `skip` are left alone.
    fn shifts(app: &mut ScreenshotApp, window: AnyWindowHandle, root: &str, skip: &[&str]) -> Pass {
        let root = ElementId::Name(root.to_string().into());
        draw(app, window);
        let mut pass = Pass::default();
        for control in controls(app, window, &root) {
            pass.controls.push(control.path.clone());
            let before = places(app, window, &root);
            match control.kind {
                Kind::Flip => {
                    let was = checked(app, window, &control.path);
                    flip(app, window, &control.path);
                    if checked(app, window, &control.path) == was {
                        // A toggle already chosen stays chosen. Choosing
                        // the others of its group changes it. A switch or
                        // a checkbox that doesn't flip is a failure.
                        let toggle = !matches!(
                            control.role,
                            Some(gpui_kit::Role::Switch | gpui_kit::Role::CheckBox)
                        );
                        if was == Some(true) && toggle {
                            pass.chosen.insert(control.path.clone());
                        }
                        continue;
                    }
                    pass.changed.insert(control.path.clone());
                    let after = places(app, window, &root);
                    let change = format!("Flipping {}", shown(&control.path));
                    pass.shifts.extend(moved(&before, &after, &change));
                    flip(app, window, &control.path);
                }
                Kind::Menu => {
                    click(app, window, &control.path);
                    let items = menu_items(app, window);
                    let chosen = items.iter().position(|(_, _, checked)| *checked);
                    if items
                        .iter()
                        .any(|(_, label, _)| skip.contains(&label.as_str()))
                    {
                        pass.skipped.insert(control.path.clone());
                    }
                    if items.is_empty() || pass.skipped.contains(&control.path) {
                        escape(app, window);
                        continue;
                    }
                    pass.changed.insert(control.path.clone());
                    for ix in 0..items.len() {
                        if ix > 0 {
                            click(app, window, &control.path);
                        }
                        let (item, label, _) = menu_items(app, window).swap_remove(ix);
                        click(app, window, &item);
                        let after = places(app, window, &root);
                        let change = format!("Choosing “{label}” in {}", shown(&control.path));
                        pass.shifts.extend(moved(&before, &after, &change));
                    }
                    if let Some(chosen) = chosen {
                        click(app, window, &control.path);
                        let (item, _, _) = menu_items(app, window).swap_remove(chosen);
                        click(app, window, &item);
                    }
                }
            }
        }
        pass
    }

    /// Chooses `label` in the menu of the Settings row `item` of group
    /// `group`.
    fn choose(
        app: &mut ScreenshotApp,
        window: AnyWindowHandle,
        group: &str,
        item: &str,
        label: &str,
    ) {
        let (group, item) = (
            ElementId::Name(group.to_string().into()),
            ElementId::Name(item.to_string().into()),
        );
        let menu = ElementId::Name("btn".into());
        let button = elements(app, window)
            .into_iter()
            .find(|element| {
                let path = element.path();
                path.contains(&group) && path.contains(&item) && path.last() == Some(&menu)
            })
            .unwrap_or_else(|| panic!("no menu in {group}/{item}"));
        click(app, window, button.path());
        let (path, _, _) = menu_items(app, window)
            .into_iter()
            .find(|(_, shown, _)| shown == label)
            .unwrap_or_else(|| panic!("no “{label}” in {group}/{item}"));
        click(app, window, &path);
    }

    /// Turns on the Sessions rows that only apply to another's choice:
    /// keep-warm for an hour, for its limit, and a model naming sessions,
    /// for the ways it tries.
    fn turn_on_dependent_rows(app: &mut ScreenshotApp, window: AnyWindowHandle) {
        choose(app, window, "group-2", "item-0", "1 hour");
        choose(app, window, "group-3", "item-0", "A model");
    }

    /// Widths at which a page's controls are checked again after `prepare`.
    const PREPARED_WIDTHS: [f32; 3] = [400., 980., 1300.];

    /// Opens Settings at `page` in a new app, in a window `width` pixels
    /// wide, with Arko's folder in a temporary folder, where settings that
    /// Arko keeps there save.
    fn settings_page_at(
        page: usize,
        width: f32,
    ) -> (ScreenshotApp, AnyWindowHandle, tempfile::TempDir) {
        let mut app = ScreenshotApp::with_assets(Assets).unwrap();
        let mut settings = Prefs::default();
        settings.appearance.motion = Motion::Off;
        let arko = tempfile::tempdir().unwrap();
        let startup = Startup::for_tests(Arc::new(FakeBackend::sample(
            arko.path(),
            SystemTime::now(),
        )))
        .with_prefs(settings)
        .with_fonts(fonts::bundled());
        app.update(|cx| arko_studio::init(startup, cx));
        let opened = std::cell::RefCell::new(None);
        let window = app
            .open_window_with(size(px(width), px(HEIGHT)), 1., |options, cx| {
                workspace::open_window(options, cx).map(|(window, workspace)| {
                    opened.replace(Some(workspace));
                    window
                })
            })
            .unwrap();
        let workspace = opened.take().unwrap();
        app.update_window(window, |_, window, cx| {
            window.dispatch_action(Box::new(arko_studio::menus::OpenSettings), cx)
        })
        .unwrap();
        app.run_until_parked();
        app.update(|cx| {
            let settings = workspace.read(cx).settings().unwrap().clone();
            settings.update(cx, |settings, cx| settings.show_page(page, cx));
        });
        (app, window, arko)
    }

    /// Checks Settings page `page` at each width. Menus offering a value in
    /// `skip` are left alone. Where `prepare` is given, the controls are
    /// checked again after it at [`PREPARED_WIDTHS`], so that rows it turns
    /// on are checked too. Every control found must change in one pass or
    /// the other.
    fn settings_page_holds_still(
        page: usize,
        skip: &[&str],
        prepare: Option<fn(&mut ScreenshotApp, AnyWindowHandle)>,
    ) {
        let mut found = Vec::new();
        for width in WIDTHS {
            let (mut app, window, _arko) = settings_page_at(page, width);
            let mut pass = shifts(&mut app, window, "settings-page", skip);
            let again = prepare.filter(|_| PREPARED_WIDTHS.contains(&width));
            if let Some(prepare) = again {
                prepare(&mut app, window);
                let second = shifts(&mut app, window, "settings-page", skip);
                pass.shifts.extend(second.shifts);
                pass.changed.extend(second.changed);
            }
            if prepare.is_none() || again.is_some() {
                let unchanged: Vec<String> = pass
                    .controls
                    .iter()
                    .filter(|control| {
                        !pass.changed.contains(*control)
                            && !pass.skipped.contains(*control)
                            && !pass.chosen.contains(*control)
                    })
                    .map(|control| shown(control))
                    .collect();
                assert!(
                    unchanged.is_empty(),
                    "at {width} px these controls changed nothing: {unchanged:?}"
                );
            }
            assert!(!pass.changed.is_empty(), "nothing to set at {width} px");
            found.extend(
                pass.shifts
                    .into_iter()
                    .map(|shift| format!("At {width} px: {shift}")),
            );
        }
        assert!(found.is_empty(), "{}", found.join("\n"));
    }

    /// A preference set by name.
    type Setting = (String, fn(&mut Prefs));

    /// Sets the preferences in each of `groups` in turn, on Settings page
    /// `page` at each width, and checks that nothing moves from where the
    /// group's first setting left it. For pickers whose values come from a
    /// searchable list.
    fn preferences_hold_still(page: usize, groups: &[Vec<Setting>]) {
        let root = ElementId::Name("settings-page".into());
        let mut found = Vec::new();
        for width in WIDTHS {
            let (mut app, window, _arko) = settings_page_at(page, width);
            for group in groups {
                let mut before = None;
                for (name, set) in group {
                    app.update(|cx| prefs::update(cx, set));
                    draw(&mut app, window);
                    let after = places(&mut app, window, &root);
                    match &before {
                        None => before = Some(after),
                        Some(before) => found.extend(
                            moved(before, &after, name)
                                .map(|shift| format!("At {width} px: {shift}")),
                        ),
                    }
                }
            }
        }
        assert!(found.is_empty(), "{}", found.join("\n"));
    }

    #[test]
    fn appearance_holds_still() {
        // Zoom scales everything on purpose. Motion On plays animations,
        // which this test draws at their start.
        settings_page_holds_still(APPEARANCE_PAGE, &["100%", "On"], None);
    }

    /// The theme buttons keep their width whatever theme is chosen. Each
    /// mode's theme is chosen while the other mode shows, so the window
    /// keeps its colours.
    #[test]
    fn the_theme_pickers_hold_still() {
        fn light(prefs: &mut Prefs) {
            prefs.appearance.theme_mode = ThemeMode::Light;
        }
        fn dark(prefs: &mut Prefs) {
            prefs.appearance.theme_mode = ThemeMode::Dark;
        }
        macro_rules! themes {
            ($field:ident, $($name:literal),*) => {
                vec![$((
                    format!("Choosing {}", $name),
                    (|prefs: &mut Prefs| prefs.appearance.$field = $name.into()) as fn(&mut Prefs),
                )),*]
            };
        }
        let mut dark_themes = vec![("Light mode".to_string(), light as fn(&mut Prefs))];
        dark_themes.extend(themes!(
            dark_theme,
            "Ash",
            "Catppuccin Macchiato",
            "macOS Classic Dark"
        ));
        let mut light_themes = vec![("Dark mode".to_string(), dark as fn(&mut Prefs))];
        light_themes.extend(themes!(light_theme, "Gazette", "macOS Classic Light"));
        preferences_hold_still(APPEARANCE_PAGE, &[dark_themes, light_themes]);
    }

    #[test]
    fn input_holds_still() {
        settings_page_holds_still(INPUT_PAGE, &[], None);
    }

    #[test]
    fn accounts_hold_still() {
        settings_page_holds_still(ACCOUNTS_PAGE, &[], None);
    }

    /// The model buttons keep their width, and their rows their words,
    /// whatever model is chosen, one that can't be used included.
    #[test]
    fn the_model_pickers_hold_still() {
        macro_rules! models {
            ($field:ident, $($name:expr),*) => {
                vec![$((
                    format!("Choosing {:?}", $name),
                    (|prefs: &mut Prefs| prefs.new_sessions.$field = $name.map(String::from))
                        as fn(&mut Prefs),
                )),*]
            };
        }
        let main = models!(
            model,
            None::<&str>,
            Some("claude-opus-5-5"),
            Some("openrouter:moonshotai/kimi-k3"),
            Some("gpt-6.2-astra-pro-extra-long-model")
        );
        let workers = models!(
            worker_model,
            None::<&str>,
            Some("claude-opus-5-5"),
            Some("openrouter:moonshotai/kimi-k3"),
            Some("gpt-6.2-astra-pro-extra-long-model")
        );
        preferences_hold_still(ACCOUNTS_PAGE, &[main, workers]);
    }

    #[test]
    fn profiles_hold_still() {
        settings_page_holds_still(PROFILES_PAGE, &[], None);
    }

    #[test]
    fn sessions_hold_still() {
        settings_page_holds_still(SESSIONS_PAGE, &[], Some(turn_on_dependent_rows));
    }

    #[test]
    fn notifications_hold_still() {
        settings_page_holds_still(NOTIFICATIONS_PAGE, &[], None);
    }

    #[test]
    fn web_page_holds_still() {
        settings_page_holds_still(WEB_PAGE_PAGE, &[], None);
    }

    #[test]
    fn extensions_hold_still() {
        settings_page_holds_still(EXTENSIONS_PAGE, &[], None);
    }

    /// Types `text` into the Settings text field `field`, or empties it for
    /// "", and waits for the field to check it.
    fn type_into(app: &mut ScreenshotApp, window: AnyWindowHandle, field: &str, text: &str) {
        let name = ElementId::Name(field.to_string().into());
        let input = elements(app, window)
            .into_iter()
            .find(|element| {
                element.path().contains(&name)
                    && matches!(element.path().last(), Some(ElementId::NamedInteger(id, _)) if id == "input")
            })
            .unwrap_or_else(|| panic!("no input in {field}"));
        click(app, window, input.path());
        app.update_window(window, |_, window, cx| {
            if text.is_empty() {
                window.press("secondary-a", cx);
                window.press("backspace", cx);
            } else {
                window.input(text, cx);
            }
        })
        .unwrap();
        app.advance_clock(std::time::Duration::from_millis(700));
        draw(app, window);
    }

    /// A value a text field refuses shows its error in a bubble over the
    /// rows below, inside the window, so typing one, and fixing it, moves
    /// nothing.
    #[test]
    fn a_refused_value_moves_nothing() {
        let root = ElementId::Name("settings-page".into());
        let pages = [
            (
                SESSIONS_PAGE,
                &[
                    "handover-at",
                    "workers-handover-at",
                    "background-after",
                    "monitor-wakes",
                ][..],
            ),
            (WEB_PAGE_PAGE, &["web-page-address", "web-page-port"][..]),
        ];
        let mut found = Vec::new();
        for (page, fields) in pages {
            for width in PREPARED_WIDTHS {
                refused_values(page, fields, width, &root, &mut found);
            }
        }
        assert!(found.is_empty(), "{}", found.join("\n"));
    }

    /// Types a refused value into each of `fields` on Settings page `page`
    /// at `width`, and adds what moved to `found`.
    fn refused_values(
        page: usize,
        fields: &[&str],
        width: f32,
        root: &ElementId,
        found: &mut Vec<String>,
    ) {
        let (mut app, window, _arko) = settings_page_at(page, width);
        draw(&mut app, window);
        for &field in fields {
            let before = places(&mut app, window, root);
            type_into(&mut app, window, field, "lots");
            let error = gpui_kit::SharedString::from(format!("{field}-error"));
            let shown = app
                .update_window(window, |_, window, _| window.try_find(error))
                .unwrap()
                .unwrap_or_else(|| panic!("no error for {field} at {width} px"));
            let bounds = shown.bounds();
            assert!(
                bounds.left() >= px(0.) && bounds.right() <= px(width),
                "{field}'s error at {width} px leaves the window: {bounds:?}"
            );
            let after = places(&mut app, window, root);
            let change = format!("Typing “lots” in {field}");
            found.extend(
                moved(&before, &after, &change).map(|shift| format!("At {width} px: {shift}")),
            );
            type_into(&mut app, window, field, "");
        }
    }

    /// Session info, at the widths a window can give it.
    #[test]
    fn session_info_holds_still() {
        let mut found = Vec::new();
        for width in [400., 440., 480., 560.] {
            // Before the conversation starts, so the settings it fixes can
            // still change, on the ChatGPT login, so the context window
            // shows its menu.
            let (mut preview, facts) = info_sample();
            let reading = Arc::make_mut(&mut preview.reading);
            reading.models.started = false;
            reading.settings.chatgpt_window = Some(arko::remote::WindowSetting {
                model: "gpt-6.2-astra".into(),
                tokens: 272_000,
                default: 272_000,
                max: 872_000,
            });
            let (mut app, window) = info_window_at(ThemeMode::Light, preview, facts, width, 1800.);
            let pass = shifts(&mut app, window, "session-info", &[]);
            // Every control changes, but Tools, whose choice shows only once
            // the session's status says so. The status test sets those.
            let unchanged: Vec<String> = pass
                .controls
                .iter()
                .filter(|control| {
                    !pass.changed.contains(*control) && !pass.chosen.contains(*control)
                })
                .map(|control| shown(control))
                .filter(|control| !control.starts_with("tools-"))
                .collect();
            assert!(
                unchanged.is_empty(),
                "at {width} px these controls changed nothing: {unchanged:?}"
            );
            found.extend(
                pass.shifts
                    .into_iter()
                    .map(|shift| format!("At {width} px: {shift}")),
            );
        }
        assert!(found.is_empty(), "{}", found.join("\n"));
    }

    /// Session info keeps its layout whatever the session's status says of
    /// the settings it shows: each choice of tools, a change of tools that
    /// waits, each kind of Monitor wakes, keep-warm off, on, or waiting for
    /// a message, and each context window size. Each group of statuses is
    /// compared with its first.
    #[test]
    fn session_info_holds_still_as_its_status_changes() {
        use arko::code_mode::Tools;
        use arko::monitors::Wakes;
        use arko::remote::{Reading, ToolsStatus};

        let (preview, facts) = info_sample();
        let base: Reading = (*preview.reading).clone();
        // Arko's words on each choice, and on a change that waits.
        let sentence = |tools: Tools| match tools {
            Tools::Classic => "Calls tools one at a time.",
            Tools::Both => "Adds run_code for calling tools from JavaScript.",
            Tools::Code => "Uses run_code for files, the shell and search.",
        };
        let waits = [
            "The next message reads the whole conversation again without the prompt cache.",
            "The stopped turn keeps its tools. The switch applies on the turn after it.",
        ];
        let tools = |status: ToolsStatus| {
            let mut reading = base.clone();
            reading.settings.tools = Some(status);
            reading
        };
        let mut started = Vec::new();
        for current in Tools::ALL {
            let about = format!(
                "{} A change rereads the conversation without the prompt cache.",
                sentence(current)
            );
            started.push((
                format!("Tools {}", current.name()),
                tools(ToolsStatus {
                    session: current,
                    current: Some(current),
                    about,
                    ..ToolsStatus::default()
                }),
            ));
        }
        for pending in [Tools::Both, Tools::Code] {
            for wait in waits {
                let about = format!("{} Currently classic. {wait}", sentence(pending));
                started.push((
                    format!("Tools {} waiting", pending.name()),
                    tools(ToolsStatus {
                        session: Tools::Classic,
                        current: Some(Tools::Classic),
                        pending: Some(pending),
                        about,
                        ..ToolsStatus::default()
                    }),
                ));
            }
        }
        let new_only = Tools::ALL
            .into_iter()
            .map(|session| {
                let about = format!(
                    "{} This conversation keeps classic. Use /new to take the session's tools.",
                    sentence(session)
                );
                (
                    format!("Tools {} for new conversations", session.name()),
                    tools(ToolsStatus {
                        session,
                        current: Some(Tools::Classic),
                        new_only: true,
                        about,
                        ..ToolsStatus::default()
                    }),
                )
            })
            .collect();
        let wakes = [
            (Wakes::Auto, Some(3_240)),
            (Wakes::For(7_200), None),
            (Wakes::Always, None),
            (Wakes::Never, None),
        ]
        .into_iter()
        .map(|(wakes, within)| {
            let mut reading = base.clone();
            reading.settings.monitor_wakes = wakes;
            reading.settings.monitor_wakes_within = within;
            (format!("Monitor wakes {}", wakes.shown()), reading)
        })
        .collect();
        let keep_warm = [
            ("off", None),
            ("set here", Some((false, false))),
            ("from Settings", Some((true, false))),
            ("waiting", Some((false, true))),
        ]
        .into_iter()
        .map(|(name, state)| {
            let mut reading = base.clone();
            reading.cache.keep_warm = state.map(|(follows_setting, waits)| {
                let mut kept = arko::keep_warm::Status::default();
                kept.left = Some(3);
                kept.follows_setting = follows_setting;
                kept.waits = waits;
                kept
            });
            (format!("Keep warm {name}"), reading)
        })
        .collect();
        let window = [272_000, 500_000, 872_000]
            .into_iter()
            .map(|tokens| {
                let mut reading = base.clone();
                reading.settings.chatgpt_window = Some(arko::remote::WindowSetting {
                    model: "gpt-6.2-astra".into(),
                    tokens,
                    default: 272_000,
                    max: 872_000,
                });
                (format!("Context window {tokens}"), reading)
            })
            .collect();
        let groups: Vec<Vec<(String, Reading)>> = vec![started, new_only, wakes, keep_warm, window];
        let root = ElementId::Name("session-info".into());
        let mut found = Vec::new();
        for width in [400., 480., 560.] {
            let (mut app, window, info) = info_window_with(
                ThemeMode::Light,
                preview.clone(),
                facts.clone(),
                width,
                1800.,
            );
            for group in &groups {
                let mut before = None;
                for (name, reading) in group {
                    let shown = arko_studio::session_info::Preview {
                        reading: Arc::new(reading.clone()),
                        ..preview.clone()
                    };
                    app.update_window(window, |_, window, cx| {
                        info.update(cx, |info, cx| {
                            info.set_preview(shown, facts.clone(), window, cx)
                        })
                    })
                    .unwrap();
                    draw(&mut app, window);
                    let after = places(&mut app, window, &root);
                    match &before {
                        None => before = Some(after),
                        Some(before) => found.extend(
                            moved(before, &after, name)
                                .map(|shift| format!("At {width} px: {shift}")),
                        ),
                    }
                }
            }
        }
        assert!(found.is_empty(), "{}", found.join("\n"));
    }
}
