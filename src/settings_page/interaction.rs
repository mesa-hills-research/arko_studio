//! Tests Settings in the app's real window with clicks and keystrokes on
//! GPUI's test platform. The fake backend leaves Arko's folder untouched.

use std::sync::Arc;
use std::time::SystemTime;

use gpui_kit::component::WindowExt as _;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    AnyWindowHandle, AppContext as _, Bounds, Entity, Point, TestAppContext, WindowBounds,
    WindowOptions, px, size,
};

use super::{
    ACCOUNTS_PAGE, ADVANCED_PAGE, APPEARANCE_PAGE, EXTENSIONS_PAGE, INPUT_PAGE, NOTIFICATIONS_PAGE,
    SESSIONS_PAGE, SettingsPage, WEB_PAGE_PAGE,
};
use crate::Startup;
use crate::backend::account_words::LoginState;
use crate::backend::{Backend as _, FakeBackend, Mode, ModelChoice, ModelChoices, ModelGroup};
use crate::prefs;
use crate::tests::{act, open};
use crate::workspace::{self, Workspace};

/// Starts the app with sample sessions and `settings`. Dialogs open and
/// close without fading so clicks reach the visible dialog.
fn start_with(cx: &mut TestAppContext, settings: prefs::Prefs) -> Arc<FakeBackend> {
    start_on(
        cx,
        FakeBackend::sample("/arko", SystemTime::now()),
        settings,
    )
}

/// Starts the app as in [`start_with`] using `backend` and `settings`.
pub(super) fn start_on(
    cx: &mut TestAppContext,
    backend: FakeBackend,
    mut settings: prefs::Prefs,
) -> Arc<FakeBackend> {
    settings.appearance.motion = prefs::Motion::Off;
    let backend = Arc::new(backend);
    cx.update(|cx| crate::init(Startup::for_tests(backend.clone()).with_prefs(settings), cx));
    backend
}

/// Opens Settings at `page` in a window of the given `height`. Clicks can't
/// reach a dialog in a window much taller than the test screen.
pub(super) fn settings_window(
    cx: &mut TestAppContext,
    page: usize,
    height: f32,
) -> (AnyWindowHandle, Entity<Workspace>, Entity<SettingsPage>) {
    let (window, workspace) = cx.update(|cx| {
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds {
                origin: Point::default(),
                size: size(px(1300.), px(height)),
            })),
            ..Default::default()
        };
        workspace::open_window(options, cx).unwrap()
    });
    cx.run_until_parked();
    act(cx, window, |window, cx| window.press("secondary-,", cx));
    let settings = cx.read(|cx| workspace.read(cx).settings().unwrap().clone());
    cx.update(|cx| settings.update(cx, |settings, cx| settings.show_page(page, cx)));
    // The page reads the accounts on a background thread.
    act(cx, window, |_, _| {});
    (window, workspace, settings)
}

/// Checks that the composer starts a new session with the mode and model set
/// in Settings. The backend receives preference changes as they happen.
#[gpui_kit::test]
fn a_new_session_starts_as_settings_say(cx: &mut TestAppContext) {
    let mut settings = prefs::Prefs::default();
    settings.new_sessions.mode = prefs::NewSessionMode::Chat;
    settings.new_sessions.model = Some("claude-sonnet-5-5".into());
    let backend = start_with(cx, settings);
    let (_, workspace) = open(cx, 1300.);
    cx.read(|cx| {
        let view = workspace.read(cx).session_view().read(cx);
        assert_eq!(view.draft().mode, Mode::Chat);
        assert_eq!(view.draft_model(cx).as_deref(), Some("claude-sonnet-5-5"));
    });
    assert_eq!(backend.defaults().mode, Mode::Chat);
    cx.update(|cx| prefs::update(cx, |prefs| prefs.new_sessions.handover_at = Some(400_000)));
    assert_eq!(backend.defaults().handover_at, Some(400_000));
    // The current draft keeps its mode. The new mode applies to the next
    // draft.
    cx.update(|cx| {
        prefs::update(cx, |prefs| {
            prefs.new_sessions.mode = prefs::NewSessionMode::Agent
        })
    });
    let mode = cx.read(|cx| workspace.read(cx).session_view().read(cx).draft().mode);
    assert_eq!(mode, Mode::Chat);
    let (_, second) = open(cx, 1300.);
    let mode = cx.read(|cx| second.read(cx).session_view().read(cx).draft().mode);
    assert_eq!(mode, Mode::Agent);
}

/// Checks that the default mode, Last used, follows the most recent
/// session's initial mode or any later switch. Before the first session the
/// default is Agent.
#[gpui_kit::test]
fn last_used_starts_a_new_session_in_the_last_mode(cx: &mut TestAppContext) {
    let backend = start_with(cx, prefs::Prefs::default());
    assert_eq!(
        cx.read(|cx| prefs::get(cx).new_sessions.mode),
        prefs::NewSessionMode::Last
    );
    let (_, first) = open(cx, 1300.);
    let mode = cx.read(|cx| first.read(cx).session_view().read(cx).draft().mode);
    assert_eq!(mode, Mode::Agent);
    assert_eq!(backend.defaults().mode, Mode::Agent);
    cx.update(|cx| {
        prefs::update(cx, |prefs| {
            prefs.new_sessions.last_mode = Some(prefs::NewSessionMode::Chat)
        })
    });
    let (_, second) = open(cx, 1300.);
    let mode = cx.read(|cx| second.read(cx).session_view().read(cx).draft().mode);
    assert_eq!(mode, Mode::Chat);
    assert_eq!(backend.defaults().mode, Mode::Chat);
    // A mode chosen in Settings wins over the last one.
    cx.update(|cx| {
        prefs::update(cx, |prefs| {
            prefs.new_sessions.mode = prefs::NewSessionMode::Agent
        })
    });
    let (_, third) = open(cx, 1300.);
    let mode = cx.read(|cx| third.read(cx).session_view().read(cx).draft().mode);
    assert_eq!(mode, Mode::Agent);
}

/// Checks that changing the default model and effort in an open window
/// updates the new session chip and starts the session with those choices.
#[gpui_kit::test]
fn the_chip_follows_the_defaults_set_in_settings(cx: &mut TestAppContext) {
    start_with(cx, prefs::Prefs::default());
    let (window, workspace) = open(cx, 1300.);
    let view = cx.read(|cx| workspace.read(cx).session_view().clone());
    let chip = |cx: &mut TestAppContext| cx.read(|cx| view.read(cx).chip_label(cx));
    assert_eq!(chip(cx), "Agent · Opus 5.5");
    cx.update(|cx| {
        prefs::update(cx, |prefs| {
            prefs.new_sessions.model = Some("claude-sonnet-5-5".into());
            prefs.new_sessions.effort = Some("high".into());
        })
    });
    act(cx, window, |_, _| {});
    assert_eq!(chip(cx), "Agent · Sonnet 5.5 · high");
    act(cx, window, |window, cx| window.input("Hello", cx));
    act(cx, window, |window, cx| window.press("enter", cx));
    let started = cx.read(|cx| view.read(cx).session(cx).map(|session| session.model));
    assert_eq!(
        started.map(|model| arko::models::display_name(&model)),
        Some("Sonnet 5.5".to_string())
    );
}

/// Checks that adding an OpenRouter key in Settings refreshes the composer's
/// model list, where the OpenRouter models were dimmed for want of it.
#[gpui_kit::test]
fn a_key_added_in_settings_makes_its_models_usable(cx: &mut TestAppContext) {
    let group = |name: &str, way, needs: Option<&str>, models: &[(&str, &str)]| ModelGroup {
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
        openai_auth: None,
        way: Some(way),
    };
    let backend = FakeBackend::sample("/arko", SystemTime::now())
        .with_models(ModelChoices {
            groups: vec![
                group(
                    "Anthropic · API",
                    "Anthropic API",
                    None,
                    &[("claude-opus-5-5", "opus")],
                ),
                group(
                    "OpenRouter · API",
                    "OpenRouter API",
                    Some("OPENROUTER_API_KEY"),
                    &[("openrouter:moonshotai/kimi-k3", "kimi")],
                ),
            ],
            default: Some("claude-opus-5-5".into()),
            ..ModelChoices::default()
        })
        .with_groups_following_keys();
    start_on(cx, backend, prefs::Prefs::default());
    let (window, _, _) = settings_window(cx, ACCOUNTS_PAGE, 1400.);
    act(cx, window, |window, cx| window.press("escape", cx));
    // Whether the composer's model list says the OpenRouter model needs its
    // key.
    let needs_key = |cx: &mut TestAppContext| {
        act(cx, window, |window, cx| window.click("mode-model", cx));
        let mut needs = false;
        act(cx, window, |window, cx| {
            needs = window
                .find("model-1-0")
                .label()
                .is_some_and(|label| label.contains(", needs OPENROUTER_API_KEY"));
            window.press("escape", cx);
        });
        needs
    };
    assert!(needs_key(cx));
    act(cx, window, |window, cx| {
        window.dispatch_action(Box::new(crate::menus::OpenAccounts), cx)
    });
    act(cx, window, |window, cx| window.click("key-openrouter", cx));
    act(cx, window, |window, cx| {
        window.input("sk-or-v1-0123456789abcdef", cx)
    });
    act(cx, window, |window, cx| window.click("key-save", cx));
    act(cx, window, |window, cx| window.press("escape", cx));
    assert!(!needs_key(cx));
}

/// Checks that the backend adds a key from a masked field, replaces it, and
/// removes it after confirmation. Only keys saved by Arko can be removed
/// here.
#[gpui_kit::test]
fn api_keys_are_added_and_removed_through_the_backend(cx: &mut TestAppContext) {
    let backend = start_with(cx, prefs::Prefs::default());
    let (window, _, _) = settings_window(cx, ACCOUNTS_PAGE, 1400.);
    act(cx, window, |window, _| {
        assert!(window.try_find("key-openrouter").is_some());
        // Only Replace is available for the OpenAI key from the environment.
        assert!(window.try_find("remove-openai").is_none());
        assert!(window.try_find("remove-anthropic").is_some());
    });
    act(cx, window, |window, cx| window.click("key-openrouter", cx));
    act(cx, window, |window, cx| {
        assert!(window.has_active_dialog(cx));
        window.input("short", cx);
    });
    act(cx, window, |window, cx| window.click("key-save", cx));
    act(cx, window, |window, _| {
        assert!(window.try_find("key-error").is_some());
    });
    act(cx, window, |window, cx| window.press("secondary-a", cx));
    act(cx, window, |window, cx| {
        window.input("sk-or-v1-0123456789abcdef", cx)
    });
    act(cx, window, |window, cx| window.click("key-save", cx));
    let added = backend.added_keys();
    assert_eq!(added.last().map(|(id, _)| id.as_str()), Some("openrouter"));
    act(cx, window, |window, cx| {
        assert!(!window.has_active_dialog(cx));
        assert_eq!(window.notifications(cx).len(), 1);
        // Saved in the keyring now, so it can be removed.
        assert!(window.try_find("remove-openrouter").is_some());
    });
    act(cx, window, |window, cx| {
        window.click("remove-openrouter", cx)
    });
    assert!(
        cx.read(|_| backend
            .accounts()
            .key("openrouter")
            .unwrap()
            .masked
            .is_some()),
        "asks first"
    );
    act(cx, window, |window, cx| {
        window.within("dialog").click("ok", cx)
    });
    assert_eq!(backend.accounts().key("openrouter").unwrap().masked, None);
    act(cx, window, |window, _| {
        assert!(window.try_find("remove-openrouter").is_none());
    });
}

/// Checks that Enter in the key field works like Save. If the field is
/// empty, the dialog stays open and explains why.
#[gpui_kit::test]
fn enter_in_the_key_field_saves_the_key(cx: &mut TestAppContext) {
    let backend = start_with(cx, prefs::Prefs::default());
    let (window, _, _) = settings_window(cx, ACCOUNTS_PAGE, 1400.);
    act(cx, window, |window, cx| window.click("key-openrouter", cx));
    act(cx, window, |window, cx| window.press("enter", cx));
    act(cx, window, |window, cx| {
        assert!(window.has_active_dialog(cx));
        assert!(window.try_find("key-error").is_some());
    });
    act(cx, window, |window, cx| {
        window.input("sk-or-v1-0123456789abcdef", cx)
    });
    act(cx, window, |window, cx| window.press("enter", cx));
    assert_eq!(
        backend.added_keys(),
        [(
            "openrouter".to_string(),
            "sk-or-v1-0123456789abcdef".to_string()
        )]
    );
    act(cx, window, |window, cx| {
        assert!(!window.has_active_dialog(cx));
    });
}

/// Tests that "Check again" refreshes Claude Code status and choosing
/// `auth.json` adds a ChatGPT login. The page lists logins in order with
/// Make first and Remove. Removing the last chosen login restores Codex's
/// own.
#[gpui_kit::test]
fn logins_are_checked_and_chosen(cx: &mut TestAppContext) {
    let backend = start_with(cx, prefs::Prefs::default());
    let (window, _, settings) = settings_window(cx, ACCOUNTS_PAGE, 2400.);
    let read = backend.accounts_read();
    act(cx, window, |window, cx| {
        window.click("check-claude-code", cx)
    });
    assert_eq!(backend.accounts_read(), read + 1);
    let page = cx.read(|cx| settings.read(cx).accounts().clone());
    let logins = |cx: &mut TestAppContext| -> Vec<(String, LoginState)> {
        cx.read(|cx| {
            let accounts = page.read(cx).accounts().unwrap();
            accounts
                .chatgpt
                .iter()
                .map(|login| {
                    let path = login.path.as_ref().unwrap();
                    (path.display().to_string(), login.state.clone())
                })
                .collect()
        })
    };
    act(cx, window, |window, cx| {
        super::accounts::add_login(&page, "/home/ada/notes.txt".into(), window, cx)
    });
    act(cx, window, |window, cx| {
        assert_eq!(window.notifications(cx).len(), 1, "says why not");
        super::accounts::add_login(&page, "/home/ada/.codex/auth.json".into(), window, cx)
    });
    act(cx, window, |window, cx| {
        super::accounts::add_login(&page, "/home/ada/.codex-2/auth.json".into(), window, cx)
    });
    let ready = LoginState::Ready;
    assert_eq!(
        logins(cx),
        [
            ("/home/ada/.codex/auth.json".to_string(), ready.clone()),
            ("/home/ada/.codex-2/auth.json".to_string(), ready.clone()),
        ]
    );
    // The second takes over first, and the one before it goes second.
    act(cx, window, |window, cx| {
        window.click(("first-login", 1usize), cx)
    });
    assert_eq!(logins(cx)[0].0, "/home/ada/.codex-2/auth.json");
    act(cx, window, |window, _| {
        assert!(window.try_find(("first-login", 0usize)).is_none());
    });
    // Removing the last chosen one goes back to Codex's own.
    act(cx, window, |window, cx| {
        window.click(("remove-login", 0usize), cx)
    });
    act(cx, window, |window, cx| {
        window.click(("remove-login", 0usize), cx)
    });
    assert_eq!(
        logins(cx),
        [(
            "/home/ada/.codex/auth.json".to_string(),
            LoginState::Missing
        )]
    );
    let source = cx.read(|cx| page.read(cx).accounts().unwrap().chatgpt[0].source);
    assert_eq!(source, crate::backend::account_words::LoginSource::Default);
    act(cx, window, |window, _| {
        assert!(window.try_find(("remove-login", 0usize)).is_none());
    });
}

/// With no ChatGPT login at all the page still offers Add and no Remove.
#[gpui_kit::test]
fn the_accounts_page_copes_with_no_chatgpt_login(cx: &mut TestAppContext) {
    let backend = start_with(cx, prefs::Prefs::default());
    backend.set_chatgpt_logins(Vec::new());
    let (window, _, _) = settings_window(cx, ACCOUNTS_PAGE, 2400.);
    act(cx, window, |window, _| {
        assert!(window.try_find("choose-login").is_some());
        assert!(window.try_find(("remove-login", 0usize)).is_none());
    });
}

/// Waits for Settings to validate and save the input after a pause in
/// typing.
fn rest(cx: &mut TestAppContext) {
    cx.executor().advance_clock(super::fields::TYPING_REST);
    cx.run_until_parked();
}

/// Checks that Settings saves sizes and times after a pause in typing if
/// Arko accepts them. Invalid input leaves the setting unchanged and shows
/// an error. Reset empties the field.
#[gpui_kit::test]
fn typed_session_defaults_are_checked_and_saved(cx: &mut TestAppContext) {
    let backend = start_with(cx, prefs::Prefs::default());
    let (window, _, settings) = settings_window(cx, SESSIONS_PAGE, 2400.);
    let page = cx.read(|cx| settings.read(cx).sessions().clone());
    act(cx, window, |window, cx| window.click("handover-at", cx));
    act(cx, window, |window, cx| window.input("5k", cx));
    // The user might still enter 50k, so the field waits to report an error.
    assert_eq!(cx.read(|cx| page.read(cx).errors())[0], None);
    rest(cx);
    let errors = cx.read(|cx| page.read(cx).errors());
    assert!(errors[0].is_some());
    assert_eq!(cx.read(|cx| prefs::get(cx).new_sessions.handover_at), None);
    act(cx, window, |window, _| {
        assert!(window.try_find("handover-at-error").is_some());
    });
    act(cx, window, |window, cx| window.press("secondary-a", cx));
    act(cx, window, |window, cx| window.input("500k", cx));
    // Valid input clears the error immediately. Saving waits for a pause.
    assert_eq!(cx.read(|cx| page.read(cx).errors())[0], None);
    assert_eq!(cx.read(|cx| prefs::get(cx).new_sessions.handover_at), None);
    rest(cx);
    assert_eq!(
        cx.read(|cx| prefs::get(cx).new_sessions.handover_at),
        Some(500_000)
    );
    assert_eq!(backend.defaults().handover_at, Some(500_000));

    act(cx, window, |window, cx| {
        window.click("background-after", cx)
    });
    act(cx, window, |window, cx| window.input("2h", cx));
    // Enter checks it at once.
    act(cx, window, |window, cx| window.press("enter", cx));
    assert!(cx.read(|cx| page.read(cx).errors())[2].is_some());
    act(cx, window, |window, cx| window.press("secondary-a", cx));
    act(cx, window, |window, cx| window.input("off", cx));
    rest(cx);
    assert_eq!(
        cx.read(|cx| prefs::get(cx).new_sessions.background_after),
        Some(0)
    );

    // Monitor wakes takes a day at most, auto, always, or off.
    act(cx, window, |window, cx| window.click("monitor-wakes", cx));
    act(cx, window, |window, cx| window.input("25h", cx));
    act(cx, window, |window, cx| window.press("enter", cx));
    assert!(cx.read(|cx| page.read(cx).errors())[3].is_some());
    act(cx, window, |window, cx| window.press("secondary-a", cx));
    act(cx, window, |window, cx| window.input("always", cx));
    rest(cx);
    assert_eq!(
        cx.read(|cx| prefs::get(cx).new_sessions.monitor_wakes.clone()),
        Some("always".into())
    );
    assert_eq!(
        backend.defaults().monitor_wakes,
        Some(arko::monitors::Wakes::Always)
    );

    act(cx, window, |window, cx| {
        window.click("chat-instructions", cx)
    });
    act(cx, window, |window, cx| window.input("Answer briefly.", cx));
    assert_eq!(
        cx.read(|cx| prefs::get(cx).new_sessions.chat_instructions.clone()),
        ""
    );
    // Another setting changing meanwhile leaves what's typed alone.
    cx.update(|cx| prefs::update(cx, |prefs| prefs.appearance.render_markdown = false));
    rest(cx);
    assert_eq!(
        cx.read(|cx| prefs::get(cx).new_sessions.chat_instructions.clone()),
        "Answer briefly."
    );
    // Leaving the field saves immediately. The active window notifies the
    // field on the next frame.
    act(cx, window, |window, _| window.activate_window());
    act(cx, window, |window, cx| window.input(" Always.", cx));
    act(cx, window, |window, cx| window.click("handover-at", cx));
    act(cx, window, |_, _| {});
    assert_eq!(
        cx.read(|cx| prefs::get(cx).new_sessions.chat_instructions.clone()),
        "Answer briefly. Always."
    );

    // The fields reflect the same reset as on the page.
    cx.update(|cx| {
        prefs::update(cx, |prefs| {
            prefs.new_sessions.handover_at = None;
            prefs.new_sessions.chat_instructions.clear();
        })
    });
    act(cx, window, |_, _| {});
    let typed = cx.read(|cx| page.read(cx).typed(cx));
    assert_eq!(typed[0].as_ref(), "");
    assert_eq!(typed[2].as_ref(), "off");
}

/// Checks that Sessions uses Arko's wording for who selects worker models,
/// worker billing, daily API budget, and worker depth. The page shows the
/// saved choices and the backend applies them to new sessions.
#[gpui_kit::test]
fn the_worker_settings_are_chosen_and_passed_on(cx: &mut TestAppContext) {
    use arko::WorkerBilling;

    let mut settings = prefs::Prefs::default();
    settings.new_sessions.worker_models = arko::ModelChoice::Profiles;
    let backend = start_with(cx, settings);
    let (window, _, _) = settings_window(cx, SESSIONS_PAGE, 900.);
    // The first two items set the main agent's and workers' handover sizes.
    // Models for workers, worker billing, daily API budget, and worker depth
    // follow.
    let label = |cx: &mut TestAppContext, item: usize| {
        let mut label = None;
        act(cx, window, |window, _| {
            label = window
                .within("group-0")
                .within(format!("item-{item}"))
                .find("btn")
                .label()
                .map(str::to_string);
        });
        label
    };
    let budget_on = |cx: &mut TestAppContext| {
        let mut checked = None;
        act(cx, window, |window, _| {
            checked = window
                .within("group-0")
                .within("item-4")
                .find("check")
                .checked();
        });
        checked.unwrap()
    };
    let started_with = || {
        let mut options = arko::Options::default();
        backend.defaults().apply(&mut options, Some(Mode::Agent));
        (
            options.worker_models,
            options.worker_billing,
            options.api_budget,
            options.worker_depth,
        )
    };
    assert_eq!(label(cx, 2).as_deref(), Some("Profiles only"));
    // Billing shows Arko's default, and leaves it to Arko.
    assert_eq!(label(cx, 3).as_deref(), Some("Ask before API"));
    assert!(!budget_on(cx));
    assert_eq!(label(cx, 5).as_deref(), Some("2"));
    assert_eq!(
        started_with(),
        (Some(arko::ModelChoice::Profiles), None, None, Some(2))
    );
    // The menus use Arko's labels and order.
    for (item, choice) in [(2, 2usize), (3, 0usize), (5, 3usize)] {
        act(cx, window, |window, cx| {
            window
                .within("group-0")
                .within(format!("item-{item}"))
                .click("btn", cx)
        });
        act(cx, window, |window, cx| {
            window.within("popup-menu").click(choice, cx)
        });
    }
    act(cx, window, |window, cx| {
        window.within("group-0").within("item-4").click("check", cx)
    });
    assert_eq!(
        cx.read(|cx| prefs::get(cx).new_sessions.worker_models),
        arko::ModelChoice::Session
    );
    assert_eq!(
        cx.read(|cx| prefs::get(cx).new_sessions.worker_billing),
        Some(WorkerBilling::Plans)
    );
    assert_eq!(
        cx.read(|cx| prefs::get(cx).new_sessions.api_budget),
        Some(true)
    );
    assert_eq!(cx.read(|cx| prefs::get(cx).new_sessions.worker_depth), 4);
    assert_eq!(label(cx, 2).as_deref(), Some("Session’s worker model"));
    assert_eq!(label(cx, 3).as_deref(), Some("Plans only"));
    assert!(budget_on(cx));
    assert_eq!(label(cx, 5).as_deref(), Some("4"));
    assert_eq!(
        started_with(),
        (
            Some(arko::ModelChoice::Session),
            Some(WorkerBilling::Plans),
            Some(Some(arko::workers::DEFAULT_BUDGET)),
            Some(4)
        )
    );
    // A choice made elsewhere shows at once.
    cx.update(|cx| {
        prefs::update(cx, |prefs| {
            prefs.new_sessions.worker_models = arko::ModelChoice::Agent;
            prefs.new_sessions.worker_billing = Some(WorkerBilling::Api);
            prefs.new_sessions.api_budget = Some(false);
            prefs.new_sessions.worker_depth = 1;
        })
    });
    act(cx, window, |_, _| {});
    assert_eq!(label(cx, 2).as_deref(), Some("Main agent chooses"));
    assert_eq!(label(cx, 3).as_deref(), Some("API allowed"));
    assert!(!budget_on(cx));
    assert_eq!(label(cx, 5).as_deref(), Some("1"));
}

/// Checks that Sessions shows `ARKO_WORKER_BILLING` and `ARKO_API_BUDGET`
/// when preferences leave worker billing and the daily API budget to Arko.
/// Arko reads these variables for new sessions. Choosing a value overrides
/// the variable until Reset.
#[gpui_kit::test]
fn worker_billing_and_the_budget_show_what_the_variables_say(cx: &mut TestAppContext) {
    use crate::backend::{SetIn, VariablesFromEnv};
    use arko::WorkerBilling;
    use gpui_kit::component::setting::SettingItem;
    use gpui_kit::component::text::Text;

    let backend =
        FakeBackend::sample("/arko", SystemTime::now()).with_variables_from_env(VariablesFromEnv {
            worker_billing: Some(WorkerBilling::Plans),
            api_budget: Some(Some(20.0)),
            billing_set_in: Some(SetIn::File),
            budget_set_in: Some(SetIn::Environment),
            ..VariablesFromEnv::default()
        });
    let backend = start_on(cx, backend, prefs::Prefs::default());
    let (window, _, settings) = settings_window(cx, SESSIONS_PAGE, 900.);
    let page = cx.read(|cx| settings.read(cx).sessions().clone());
    let billing = |cx: &mut TestAppContext| {
        let mut label = None;
        act(cx, window, |window, _| {
            label = window
                .within("group-0")
                .within("item-3")
                .find("btn")
                .label()
                .map(str::to_string);
        });
        label.unwrap()
    };
    let budget_on = |cx: &mut TestAppContext| {
        let mut checked = None;
        act(cx, window, |window, _| {
            checked = window
                .within("group-0")
                .within("item-4")
                .find("check")
                .checked();
        });
        checked.unwrap()
    };
    let budget_name = |cx: &mut TestAppContext| {
        let mut name = None;
        act(cx, window, |window, _| {
            name = window
                .within("group-0")
                .within("item-4")
                .find("check")
                .label()
                .map(str::to_string);
        });
        name.unwrap()
    };
    let description = |cx: &mut TestAppContext, item: usize| {
        cx.read(|cx| match page.read(cx).agent_items(cx).swap_remove(item) {
            SettingItem::Item {
                description: Some(Text::String(text)),
                ..
            } => text.to_string(),
            _ => String::new(),
        })
    };
    assert_eq!(billing(cx), "Plans only");
    assert!(budget_on(cx));
    // The options' notes are in the menu, so only the variable is described.
    // The project's `.env` overrides defaults in Arko's `.env`. The
    // environment takes precedence over both.
    assert_eq!(
        description(cx, 3),
        "Until it’s set here, ARKO_WORKER_BILLING decides, unless a project’s .env sets it."
    );
    // What the budget does, at its amount, is in the switch's tooltip and
    // accessible name, so the row says only what the variable sets.
    assert_eq!(
        description(cx, 4),
        "Until it’s set here, ARKO_API_BUDGET decides."
    );
    assert!(
        budget_name(cx).starts_with("Daily API budget. New API workers stop at $20 a day"),
        "{}",
        budget_name(cx)
    );
    // Arko reads the variables itself, so the app passes nothing on.
    let started_with = || {
        let mut options = arko::Options::default();
        backend.defaults().apply(&mut options, Some(Mode::Agent));
        (options.worker_billing, options.api_budget)
    };
    assert_eq!(started_with(), (None, None));
    // A choice made there wins over them.
    act(cx, window, |window, cx| {
        window.within("group-0").within("item-3").click("btn", cx)
    });
    act(cx, window, |window, cx| {
        window.within("popup-menu").click(1usize, cx)
    });
    act(cx, window, |window, cx| {
        window.within("group-0").within("item-4").click("check", cx)
    });
    assert_eq!(billing(cx), "Ask before API");
    assert!(!budget_on(cx));
    // Off, it says what on does now, at Arko's amount.
    assert!(
        budget_name(cx).starts_with("Daily API budget. New API workers stop at $10 a day"),
        "{}",
        budget_name(cx)
    );
    assert_eq!(started_with(), (Some(WorkerBilling::Ask), Some(None)));
    // Resetting the page restores the environment values.
    cx.update(|cx| {
        prefs::update(cx, |prefs| {
            prefs.new_sessions.worker_billing = None;
            prefs.new_sessions.api_budget = None;
        })
    });
    assert_eq!(billing(cx), "Plans only");
    assert!(budget_on(cx));
}

/// Checks that an invalid variable for worker billing or the budget prevents
/// new sessions from starting while it controls the setting. The page shows
/// Arko's default and a warning below the setting until the user chooses a
/// value.
#[gpui_kit::test]
fn a_variable_arko_refuses_is_flagged_on_its_setting(cx: &mut TestAppContext) {
    use crate::backend::VariablesFromEnv;

    let backend =
        FakeBackend::sample("/arko", SystemTime::now()).with_variables_from_env(VariablesFromEnv {
            bad_worker_billing: Some("sometimes".into()),
            bad_api_budget: Some("lots".into()),
            ..VariablesFromEnv::default()
        });
    start_on(cx, backend, prefs::Prefs::default());
    let (window, _, _) = settings_window(cx, SESSIONS_PAGE, 1200.);
    let shows = |cx: &mut TestAppContext, id: &'static str| {
        let mut shown = false;
        act(cx, window, |window, _| {
            shown = window.try_find(id).is_some()
        });
        shown
    };
    let billing = |cx: &mut TestAppContext| {
        let mut label = None;
        act(cx, window, |window, _| {
            label = window
                .within("group-0")
                .within("item-3")
                .find("btn")
                .label()
                .map(str::to_string);
        });
        label.unwrap()
    };
    assert!(shows(cx, "worker-billing-variable"));
    assert!(shows(cx, "api-budget-variable"));
    assert_eq!(billing(cx), "Ask before API");
    // Chosen there, worker billing no longer reads the variable.
    act(cx, window, |window, cx| {
        window.within("group-0").within("item-3").click("btn", cx)
    });
    act(cx, window, |window, cx| {
        window.within("popup-menu").click(0usize, cx)
    });
    assert_eq!(
        cx.read(|cx| prefs::get(cx).new_sessions.worker_billing),
        Some(arko::WorkerBilling::Plans)
    );
    assert!(!shows(cx, "worker-billing-variable"));
    assert!(shows(cx, "api-budget-variable"));
    cx.update(|cx| prefs::update(cx, |prefs| prefs.new_sessions.api_budget = Some(false)));
    assert!(!shows(cx, "api-budget-variable"));
}

/// Checks that Tools shows the value of `ARKO_TOOLS` for new sessions unless
/// preferences override it. A choice here applies to new sessions and clears
/// any warning below Tools about an invalid value.
#[cfg(feature = "code-mode")]
#[gpui_kit::test]
fn the_tools_of_new_sessions_show_the_variable_until_chosen(cx: &mut TestAppContext) {
    use crate::backend::{SetIn, VariablesFromEnv};
    use arko::code_mode::Tools;
    use gpui_kit::component::setting::SettingItem;
    use gpui_kit::component::text::Text;

    let backend =
        FakeBackend::sample("/arko", SystemTime::now()).with_variables_from_env(VariablesFromEnv {
            tools: Some(Tools::Both),
            tools_set_in: Some(SetIn::Environment),
            ..VariablesFromEnv::default()
        });
    let backend = start_on(cx, backend, prefs::Prefs::default());
    // Tall enough for the group's items down to Tools.
    let (window, _, settings) = settings_window(cx, SESSIONS_PAGE, 2200.);
    let page = cx.read(|cx| settings.read(cx).sessions().clone());
    // Tools follow Text replies.
    let item = cx.read(|cx| {
        page.read(cx)
            .agent_items(cx)
            .iter()
            .position(|item| {
                matches!(item, SettingItem::Item { title, .. } if title.as_ref() == "Text replies")
            })
            .unwrap()
            + 1
    });
    let tools = |cx: &mut TestAppContext| {
        let mut label = None;
        act(cx, window, |window, _| {
            label = window
                .within("group-0")
                .within(format!("item-{item}"))
                .find("btn")
                .label()
                .map(str::to_string);
        });
        label.unwrap()
    };
    let description = |cx: &mut TestAppContext| {
        cx.read(|cx| match page.read(cx).agent_items(cx).swap_remove(item) {
            SettingItem::Item {
                description: Some(Text::String(text)),
                ..
            } => text.to_string(),
            _ => String::new(),
        })
    };
    let started_with = || {
        let mut options = arko::Options::default();
        backend.defaults().apply(&mut options, Some(Mode::Agent));
        options.tools
    };
    assert_eq!(tools(cx), "Both");
    // The options' notes are in the menu, so only the variable is described.
    assert_eq!(description(cx), "Until it’s set here, ARKO_TOOLS decides.");
    // Arko reads the variable itself, so the app passes nothing on.
    assert_eq!(started_with(), None);
    act(cx, window, |window, cx| {
        window
            .within("group-0")
            .within(format!("item-{item}"))
            .click("btn", cx)
    });
    act(cx, window, |window, cx| {
        window.within("popup-menu").click(2usize, cx)
    });
    assert_eq!(
        cx.read(|cx| prefs::get(cx).new_sessions.tools),
        Some(Tools::Code)
    );
    assert_eq!(tools(cx), "Code");
    assert_eq!(started_with(), Some(Tools::Code));
    // A reset leaves them to the variable again.
    cx.update(|cx| prefs::update(cx, |prefs| prefs.new_sessions.tools = None));
    assert_eq!(tools(cx), "Both");
}

/// Checks that Tools shows Arko's default and flags an invalid `ARKO_TOOLS`
/// value below the setting until the user chooses a value.
#[cfg(feature = "code-mode")]
#[gpui_kit::test]
fn a_tools_variable_arko_refuses_is_flagged(cx: &mut TestAppContext) {
    use crate::backend::VariablesFromEnv;
    use arko::code_mode::Tools;

    let backend =
        FakeBackend::sample("/arko", SystemTime::now()).with_variables_from_env(VariablesFromEnv {
            bad_tools: Some("direct".into()),
            ..VariablesFromEnv::default()
        });
    start_on(cx, backend, prefs::Prefs::default());
    let (window, _, _) = settings_window(cx, SESSIONS_PAGE, 2200.);
    let shows = |cx: &mut TestAppContext| {
        let mut shown = false;
        act(cx, window, |window, _| {
            shown = window.try_find("tools-variable").is_some()
        });
        shown
    };
    assert!(shows(cx));
    cx.update(|cx| prefs::update(cx, |prefs| prefs.new_sessions.tools = Some(Tools::Classic)));
    assert!(!shows(cx));
}

/// The chat instructions type as Settings › Input says, as it changes
/// with Settings open.
#[gpui_kit::test]
fn the_chat_instructions_follow_the_input_settings(cx: &mut TestAppContext) {
    start_with(cx, prefs::Prefs::default());
    let (_, _, settings) = settings_window(cx, SESSIONS_PAGE, 900.);
    let page = cx.read(|cx| settings.read(cx).sessions().clone());
    let typing = |cx: &mut TestAppContext| cx.read(|cx| page.read(cx).instructions_input(cx));
    assert_eq!(
        typing(cx),
        (
            true,
            crate::composer::text_keymap(prefs::Keymap::Standard),
            true
        )
    );
    cx.update(|cx| {
        prefs::update(cx, |prefs| {
            prefs.input.smooth_typing = false;
            prefs.input.keymap = prefs::Keymap::Vim;
            prefs.input.spell_check = false;
        })
    });
    assert_eq!(
        typing(cx),
        (
            false,
            crate::composer::text_keymap(prefs::Keymap::Vim),
            false
        )
    );
}

/// Checks that opening Settings performs no reads on the UI thread.
/// Installed fonts and accounts load in the background while the page is
/// visible. Fonts load once per app.
#[gpui_kit::test]
fn opening_settings_leaves_the_reading_to_the_background(cx: &mut TestAppContext) {
    let backend = start_with(cx, prefs::Prefs::default());
    let (window, workspace) = open(cx, 1300.);
    cx.update_window(window, |_, window, cx| {
        window.dispatch_action(Box::new(crate::menus::OpenSettings), cx)
    })
    .unwrap();
    let settings = cx.read(|cx| workspace.read(cx).settings().unwrap().clone());
    cx.read(|cx| {
        let settings = settings.read(cx);
        assert!(
            settings.font_pickers().is_none(),
            "fonts read on the UI thread"
        );
        assert!(settings.accounts().read(cx).accounts().is_none());
    });
    assert_eq!(backend.accounts_read(), 0);
    act(cx, window, |window, _| {
        assert!(window.try_find("settings-page").is_some());
    });
    cx.read(|cx| {
        let settings = settings.read(cx);
        assert!(settings.font_pickers().is_some());
        assert!(settings.accounts().read(cx).accounts().is_some());
    });
    // Opened again, the pickers have the fonts at once.
    act(cx, window, |window, cx| window.press("escape", cx));
    cx.update_window(window, |_, window, cx| {
        window.dispatch_action(Box::new(crate::menus::OpenSettings), cx)
    })
    .unwrap();
    let settings = cx.read(|cx| workspace.read(cx).settings().unwrap().clone());
    assert!(cx.read(|cx| settings.read(cx).font_pickers().is_some()));
}

/// Checks that background font loading shortly after startup makes the font
/// pickers available immediately on the first and later visits to Settings.
#[gpui_kit::test]
fn the_fonts_settings_lists_are_read_a_moment_after_the_start(cx: &mut TestAppContext) {
    start_with(cx, prefs::Prefs::default());
    let (window, workspace) = open(cx, 1300.);
    cx.update(crate::fonts::warm_up);
    cx.run_until_parked();
    assert!(
        cx.read(crate::fonts::picker_catalog).is_none(),
        "not while the app starts"
    );
    cx.executor().advance_clock(crate::fonts::WARM_UP_AFTER);
    cx.run_until_parked();
    assert!(cx.read(crate::fonts::picker_catalog).is_some());
    cx.update_window(window, |_, window, cx| {
        window.dispatch_action(Box::new(crate::menus::OpenSettings), cx)
    })
    .unwrap();
    let settings = cx.read(|cx| workspace.read(cx).settings().unwrap().clone());
    assert!(cx.read(|cx| settings.read(cx).font_pickers().is_some()));
}

/// Monospace only narrows the code font's list, and starts on. The
/// interface font has no use for it and doesn't offer it.
#[gpui_kit::test]
fn only_the_code_font_offers_monospace_only(cx: &mut TestAppContext) {
    start_with(cx, prefs::Prefs::default());
    let (window, _, settings) = settings_window(cx, APPEARANCE_PAGE, 1200.);
    assert!(cx.read(|cx| settings.read(cx).font_pickers().is_some()));
    act(cx, window, |window, _| {
        // A second checkbox, the interface font's, would make the ID
        // ambiguous. This one is on, as only the code font's starts.
        let monospace = window.find("font-picker-monospace");
        assert_eq!(monospace.checked(), Some(true));
    });
}

/// Models & accounts opens on the row it's asked for, with the keyboard
/// there.
#[gpui_kit::test]
fn models_and_accounts_opens_on_an_accounts_row(cx: &mut TestAppContext) {
    start_with(cx, prefs::Prefs::default());
    let (window, workspace) = open(cx, 1300.);
    let view = cx.read(|cx| workspace.read(cx).session_view().clone());
    cx.update(|cx| {
        view.update(cx, |_, cx| {
            cx.emit(crate::session_view::SessionViewEvent::OpenAccounts(Some(
                "openai",
            )))
        })
    });
    act(cx, window, |_, _| {});
    let settings = cx.read(|cx| workspace.read(cx).settings().unwrap().clone());
    let (page, target, focus) = cx.read(|cx| {
        let accounts = settings.read(cx).accounts().read(cx);
        (
            settings.read(cx).page(),
            accounts.target(),
            accounts.focus_of("openai").unwrap(),
        )
    });
    assert_eq!(page, 2);
    assert_eq!(target, Some("openai"));
    act(cx, window, |window, _| {
        assert!(focus.is_focused(window));
        assert!(window.try_find("account-openai").is_some());
    });
    // Enter on the row opens the key dialog just like the button.
    act(cx, window, |window, cx| window.press("enter", cx));
    act(cx, window, |window, cx| {
        assert!(window.has_active_dialog(cx));
        assert!(window.try_find("key-form").is_some());
    });
}

/// The web page's address and port are checked as typed, and every
/// session serves its page there from the start once that's on.
#[gpui_kit::test]
fn the_web_page_address_and_port_are_checked_and_used(cx: &mut TestAppContext) {
    let backend = start_with(cx, prefs::Prefs::default());
    let (window, _, settings) = settings_window(cx, WEB_PAGE_PAGE, 2400.);
    let page = cx.read(|cx| settings.read(cx).web_page().clone());
    act(cx, window, |window, cx| {
        window.click("web-page-address", cx)
    });
    // On the way to 0.0.0.0, "0." is no error yet.
    act(cx, window, |window, cx| window.input("0.", cx));
    assert_eq!(cx.read(|cx| page.read(cx).errors())[0], None);
    act(cx, window, |window, cx| window.press("secondary-a", cx));
    act(cx, window, |window, cx| window.input("my-laptop", cx));
    rest(cx);
    assert!(cx.read(|cx| page.read(cx).errors())[0].is_some());
    act(cx, window, |window, cx| window.press("secondary-a", cx));
    act(cx, window, |window, cx| window.input("127.0.0.1", cx));
    assert_eq!(cx.read(|cx| page.read(cx).errors())[0], None);
    act(cx, window, |window, cx| window.click("web-page-port", cx));
    act(cx, window, |window, cx| window.input("70000", cx));
    rest(cx);
    assert!(cx.read(|cx| page.read(cx).errors())[1].is_some());
    act(cx, window, |window, cx| window.press("secondary-a", cx));
    // 9, 90, and 900 aren't saved on the way to 9000.
    for key in ["9", "0", "0", "0"] {
        act(cx, window, |window, cx| window.input(key, cx));
        assert_eq!(cx.read(|cx| prefs::get(cx).web_page.port), None);
    }
    rest(cx);
    cx.read(|cx| {
        let web = &prefs::get(cx).web_page;
        assert_eq!(web.address.as_deref(), Some("127.0.0.1"));
        assert_eq!(web.port, Some(9000));
        assert_eq!(web.bind_argument(), "127.0.0.1:9000");
    });
    assert_eq!(backend.defaults().web_page, None, "not shared by default");
    cx.update(|cx| prefs::update(cx, |prefs| prefs.web_page.share_by_default = true));
    let bind = backend.defaults().web_page.unwrap();
    assert_eq!(bind.ip.to_string(), "127.0.0.1");
    assert_eq!(bind.port, Some(9000));
}

/// An open session's changes that don't start or stop its web page (a
/// reply streaming in) leave Settings as it is drawn.
#[gpui_kit::test]
fn a_sessions_updates_leave_settings_as_drawn(cx: &mut TestAppContext) {
    let backend = start_with(cx, prefs::Prefs::default());
    let (window, _, settings) = settings_window(cx, WEB_PAGE_PAGE, 900.);
    let entry = backend.sessions().unwrap().remove(0);
    let session = cx.update(|cx| crate::live::LiveSession::resume(&entry, cx));
    let builds = |cx: &mut TestAppContext| cx.read(|cx| settings.read(cx).builds);
    let frame = |cx: &mut TestAppContext| {
        cx.run_until_parked();
        cx.update_window(window, |_, window, cx| window.draw(cx).clear(cx))
            .unwrap();
    };
    frame(cx);
    let before = builds(cx);
    for _ in 0..5 {
        cx.update(|cx| session.update(cx, |_, cx| cx.notify()));
        frame(cx);
    }
    assert_eq!(builds(cx), before);
}

/// A project's remembered answer about its MCP servers can be forgotten,
/// so its next session asks again.
#[gpui_kit::test]
fn a_projects_mcp_answer_is_forgotten(cx: &mut TestAppContext) {
    use crate::backend::extensions::Approval;
    start_with(cx, prefs::Prefs::default());
    let (window, _, settings) = settings_window(cx, EXTENSIONS_PAGE, 2400.);
    let page = cx.read(|cx| settings.read(cx).extensions().clone());
    let approval = |cx: &mut TestAppContext| {
        cx.read(|cx| page.read(cx).extensions().unwrap().projects[0].approval)
    };
    assert_eq!(approval(cx), Approval::Approved);
    act(cx, window, |window, cx| {
        window.click(("forget-approval", 0usize), cx)
    });
    assert_eq!(approval(cx), Approval::NotAsked);
    act(cx, window, |window, cx| {
        assert_eq!(window.notifications(cx).len(), 1);
        assert!(window.try_find(("forget-approval", 0usize)).is_none());
    });
}

/// Whether the switch `id` of `window` is on, as last drawn.
fn switch_on(cx: &mut TestAppContext, window: AnyWindowHandle, id: &'static str) -> Option<bool> {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.try_find(id).and_then(|found| found.checked())
    })
    .unwrap()
}

/// Checks the approval defaults. Agents must ask before adding MCP servers
/// and can save project skills without asking. Disabling MCP approval
/// requires confirmation. Enabling skill review makes agents ask. Without an
/// open session, Studio writes to Arko's folder.
#[gpui_kit::test]
fn the_approvals_switches_save_what_agents_may_add(cx: &mut TestAppContext) {
    use crate::backend::extensions::Switch;
    let backend = start_with(cx, prefs::Prefs::default());
    let (window, _, settings) = settings_window(cx, EXTENSIONS_PAGE, 2400.);
    let page = cx.read(|cx| settings.read(cx).extensions().clone());
    assert_eq!(switch_on(cx, window, "ask-before-adding-mcp"), Some(true));
    assert_eq!(switch_on(cx, window, "review-project-skills"), Some(false));
    // Turning it off asks, and Cancel keeps it on.
    act(cx, window, |window, cx| {
        window.click("ask-before-adding-mcp", cx)
    });
    let dialog = |cx: &mut TestAppContext| {
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.has_active_dialog(cx)
        })
        .unwrap()
    };
    assert!(dialog(cx));
    act(cx, window, |window, cx| {
        window.within("dialog").click("cancel", cx)
    });
    cx.run_until_parked();
    assert!(!dialog(cx));
    assert!(backend.switches_saved().is_empty());
    assert_eq!(switch_on(cx, window, "ask-before-adding-mcp"), Some(true));
    // Turn off saves it.
    act(cx, window, |window, cx| {
        window.click("ask-before-adding-mcp", cx)
    });
    act(cx, window, |window, cx| {
        window.within("dialog").click("ok", cx)
    });
    cx.run_until_parked();
    assert_eq!(switch_on(cx, window, "ask-before-adding-mcp"), Some(false));
    // Turning it on and reviewing skills ask nothing.
    act(cx, window, |window, cx| {
        window.click("review-project-skills", cx)
    });
    act(cx, window, |window, cx| {
        window.click("ask-before-adding-mcp", cx)
    });
    cx.run_until_parked();
    assert!(!dialog(cx));
    let saved: Vec<(Switch, bool)> = backend
        .switches_saved()
        .into_iter()
        .map(|(switch, on, _)| (switch, on))
        .collect();
    assert_eq!(
        saved,
        [
            (Switch::AskMcp, false),
            (Switch::ReviewSkills, true),
            (Switch::AskMcp, true)
        ]
    );
    let approvals = cx.read(|cx| page.read(cx).extensions().unwrap().approvals);
    assert!(approvals.ask_before_adding_mcp);
    assert!(approvals.review_project_skills);
}

/// With a session open, a switch is saved for its project, and the session
/// is sent nothing, so its transcript has no line for it.
#[gpui_kit::test]
fn the_approvals_switches_are_saved_for_the_open_sessions(cx: &mut TestAppContext) {
    use crate::backend::extensions::Switch;
    use crate::live::{LiveSession, LiveSessions};
    let backend = start_with(cx, prefs::Prefs::default());
    let work = std::path::PathBuf::from("/home/ada/src/mesa");
    let session = cx.new(|cx| {
        let mut session = LiveSession::for_tests("s1", cx);
        session.set_workspace(work.clone());
        session
    });
    cx.update(|cx| LiveSessions::add_for_tests(session.clone(), cx));
    let (window, _, _) = settings_window(cx, EXTENSIONS_PAGE, 2400.);
    act(cx, window, |window, cx| {
        window.click("review-project-skills", cx)
    });
    cx.run_until_parked();
    assert!(cx.read(|cx| session.read(cx).queued().is_empty()));
    assert_eq!(
        backend.switches_saved(),
        [(Switch::ReviewSkills, true, vec![work])]
    );
    assert_eq!(switch_on(cx, window, "review-project-skills"), Some(true));
}

/// A skill or a server an agent added says when and why, and Remove asks
/// before removing it.
#[gpui_kit::test]
fn what_an_agent_added_is_removed_after_asking(cx: &mut TestAppContext) {
    use arko::extensions::Added;
    let home = std::path::Path::new("/home/ada");
    let backend = start_on(
        cx,
        FakeBackend::sample("/arko", SystemTime::now()).with_extensions(
            crate::backend::extensions::Extensions::sample_added(home, "/arko".as_ref()),
        ),
        prefs::Prefs::default(),
    );
    let (window, _, settings) = settings_window(cx, EXTENSIONS_PAGE, 2400.);
    let page = cx.read(|cx| settings.read(cx).extensions().clone());
    // figma in Arko's mcp.json, sentry in the project's .arko/mcp.json, then
    // the skill release-notes, each with Remove.
    act(cx, window, |window, _| {
        assert!(window.try_find(("remove-added", 2usize)).is_some());
        assert!(window.try_find(("remove-added", 3usize)).is_none());
    });
    act(cx, window, |window, cx| {
        window.click(("remove-added", 2usize), cx)
    });
    act(cx, window, |window, cx| {
        assert!(window.has_active_dialog(cx));
        window.within("dialog").click("ok", cx)
    });
    cx.run_until_parked();
    let skill = home.join("src/arko/.arko/skills/release-notes");
    assert_eq!(backend.removed(), [Added::Skill { path: skill }]);
    act(cx, window, |window, cx| {
        assert_eq!(window.notifications(cx).len(), 1);
        assert!(window.try_find(("remove-added", 2usize)).is_none());
    });
    act(cx, window, |window, cx| {
        window.click(("remove-added", 1usize), cx)
    });
    // Cancel keeps it.
    act(cx, window, |window, cx| {
        window.within("dialog").click("cancel", cx)
    });
    cx.run_until_parked();
    assert_eq!(backend.removed().len(), 1);
    act(cx, window, |window, cx| {
        window.click(("remove-added", 1usize), cx)
    });
    act(cx, window, |window, cx| {
        window.within("dialog").click("ok", cx)
    });
    cx.run_until_parked();
    assert_eq!(
        backend.removed()[1],
        Added::Server {
            file: home.join("src/arko/.arko/mcp.json"),
            name: "sentry".into()
        }
    );
    let projects = cx.read(|cx| page.read(cx).extensions().unwrap().projects.clone());
    assert!(projects[0].servers.as_ref().unwrap().is_empty());
}

/// Checks that new sessions use the global and individual settings for
/// Arko's built-in skills. This includes turning a skill back on.
#[gpui_kit::test]
fn the_built_in_skill_switches_reach_the_sessions_options(cx: &mut TestAppContext) {
    let backend = start_with(cx, prefs::Prefs::default());
    let (window, _, _) = settings_window(cx, EXTENSIONS_PAGE, 2400.);
    // Left to Arko until chosen.
    assert_eq!(backend.defaults().builtin_skills, None);
    assert_eq!(backend.defaults().builtin_skills_off, None);
    let on = |cx: &mut TestAppContext, id: &'static str| {
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.try_find(id).and_then(|found| found.checked())
        })
        .unwrap()
    };
    assert_eq!(on(cx, "builtin-skills"), Some(true));
    assert_eq!(on(cx, "builtin-skill-ponytail"), Some(true));
    // The session options retain Arko's `prose` skill.
    act(cx, window, |window, cx| {
        window.click("builtin-skill-prose", cx)
    });
    assert_eq!(
        backend.defaults().builtin_skills_off,
        Some(vec!["prose".to_string()])
    );
    assert_eq!(backend.defaults().builtin_skills, None);
    assert_eq!(on(cx, "builtin-skill-prose"), Some(false));
    assert_eq!(on(cx, "builtin-skill-ponytail"), Some(true));
    act(cx, window, |window, cx| window.click("builtin-skills", cx));
    assert_eq!(backend.defaults().builtin_skills, Some(false));
    assert_eq!(on(cx, "builtin-skills"), Some(false));
    // Switched back on, each is passed on, so a resumed session that kept
    // them off gets them again.
    act(cx, window, |window, cx| window.click("builtin-skills", cx));
    act(cx, window, |window, cx| {
        window.click("builtin-skill-prose", cx)
    });
    assert_eq!(backend.defaults().builtin_skills, Some(true));
    assert_eq!(backend.defaults().builtin_skills_off, Some(Vec::new()));
    assert_eq!(on(cx, "builtin-skill-prose"), Some(true));
}

/// MCP config files added under Advanced reach every session's options,
/// and Remove takes one out. Extensions lists what's there as it changes.
#[gpui_kit::test]
fn mcp_config_files_are_added_and_removed(cx: &mut TestAppContext) {
    let backend = start_with(cx, prefs::Prefs::default());
    let (window, _, settings) = settings_window(cx, ADVANCED_PAGE, 2400.);
    let extensions = cx.read(|cx| settings.read(cx).extensions().clone());
    let listed = |cx: &mut TestAppContext| {
        cx.read(|cx| {
            let found = extensions.read(cx).extensions().unwrap();
            found.files.iter().filter(|file| !file.arko).count()
        })
    };
    let file = std::path::PathBuf::from("/home/ada/mcp/work.json");
    cx.update(|cx| {
        settings.update(cx, |settings, cx| {
            settings.add_mcp_configs(vec![file.clone(), file.clone()], cx)
        })
    });
    assert_eq!(
        backend.defaults().mcp_config,
        std::slice::from_ref(&file),
        "once"
    );
    act(cx, window, |_, _| {});
    assert_eq!(listed(cx), 1);
    act(cx, window, |window, cx| {
        window.click(("remove-mcp-config", 0usize), cx)
    });
    assert!(backend.defaults().mcp_config.is_empty());
    assert!(cx.read(|cx| prefs::get(cx).advanced.mcp_config.is_empty()));
    assert_eq!(listed(cx), 0);
}

/// Checks that Add… under Advanced accepts only MCP configuration files. It
/// explains why it rejects any other file and still adds the valid ones.
#[gpui_kit::test]
fn only_mcp_config_files_are_added(cx: &mut TestAppContext) {
    let backend = start_with(cx, prefs::Prefs::default());
    let (window, _, settings) = settings_window(cx, ADVANCED_PAGE, 2400.);
    let temp = tempfile::tempdir().unwrap();
    let good = temp.path().join("servers.json");
    let notes = temp.path().join("notes.txt");
    std::fs::write(
        &good,
        r#"{"mcpServers": {"files": {"command": "mcp-files"}}}"#,
    )
    .unwrap();
    std::fs::write(&notes, "Buy pears.").unwrap();
    act(cx, window, |window, cx| {
        settings.update(cx, |settings, cx| {
            settings.add_checked_mcp_configs(vec![notes.clone(), good.clone()], window, cx)
        })
    });
    assert_eq!(backend.defaults().mcp_config, [good]);
    act(cx, window, |window, cx| {
        assert_eq!(window.notifications(cx).len(), 1, "says why not");
    });
}

/// Checks that Remove deletes MCP configuration files one at a time. Reset
/// on Advanced preserves the list because restoring it would require a file
/// dialog for every file.
#[gpui_kit::test]
fn advanced_resets_keep_the_mcp_config_files(cx: &mut TestAppContext) {
    let mut settings = prefs::Prefs::default();
    settings.advanced.mcp_config = vec![std::path::PathBuf::from("/home/ada/mcp/work.json")];
    start_with(cx, settings);
    let (window, _, _) = settings_window(cx, ADVANCED_PAGE, 900.);
    act(cx, window, |window, _| {
        assert!(window.try_find(("remove-mcp-config", 0usize)).is_some());
        assert!(window.try_find("reset").is_none(), "nothing else to reset");
    });
}

/// Checks that Settings avoids rebuilding pages when moving or resizing the
/// window updates its saved placement many times a second. Changes to
/// displayed preferences still appear immediately.
#[gpui_kit::test]
fn a_resize_leaves_the_pages_as_they_are(cx: &mut TestAppContext) {
    start_with(cx, prefs::Prefs::default());
    let (window, _, settings) = settings_window(cx, APPEARANCE_PAGE, 900.);
    let builds = |cx: &mut TestAppContext| cx.read(|cx| settings.read(cx).builds);
    // Only changed content redraws on a frame requested by the platform.
    let frame = |cx: &mut TestAppContext| {
        cx.run_until_parked();
        cx.update_window(window, |_, window, cx| window.draw(cx).clear(cx))
            .unwrap();
    };
    frame(cx);
    let before = builds(cx);
    for step in 0..5 {
        cx.update(|cx| {
            prefs::update(cx, |prefs| {
                prefs.window = Some(prefs::WindowPlacement {
                    x: 10. * step as f32,
                    y: 0.,
                    width: 1300. + step as f32,
                    height: 900.,
                    maximized: false,
                });
            })
        });
        frame(cx);
    }
    assert_eq!(builds(cx), before);
    cx.update(|cx| prefs::update(cx, |prefs| prefs.appearance.render_markdown = false));
    frame(cx);
    assert!(builds(cx) > before);
}

/// Checks that choices on Input, Models & accounts, and Sessions stay within
/// their rows at widths from 460 to 1300 pixels. They appear beside the
/// title when space allows, below it otherwise, and across the page in narrow
/// windows.
#[gpui_kit::test]
fn the_choices_stay_inside_their_rows(cx: &mut TestAppContext) {
    use gpui_kit::{ElementId, Window, base::test_support::snapshots};
    start_with(cx, prefs::Prefs::default());
    let (window, _, settings) = settings_window(cx, INPUT_PAGE, 1200.);
    let show = |cx: &mut TestAppContext, page: usize| {
        cx.update(|cx| settings.update(cx, |settings, cx| settings.show_page(page, cx)));
        act(cx, window, |_, _| {});
    };
    // Measure the right edges of the visible dropdown buttons for both
    // GPUI Kit and OpenRouter menus.
    let menus = [
        "btn",
        "openrouter-region",
        "openrouter-sort",
        "openrouter-precision",
    ]
    .map(|id| ElementId::Name(id.into()));
    let choices = |window: &Window| {
        snapshots(window)
            .into_iter()
            .filter(|element| {
                element
                    .path()
                    .last()
                    .is_some_and(|last| menus.contains(last))
                    && element
                        .path()
                        .contains(&ElementId::Name("settings-page".into()))
            })
            .map(|element| element.bounds().right())
            .collect::<Vec<_>>()
    };
    // Count visible choices on each page across all widths. Narrow pages can
    // push choices below the window.
    let mut checked = [0; 3];
    for width in (460..=1300).step_by(40) {
        cx.simulate_window_resize(window, size(px(width as f32), px(1200.)));
        show(cx, INPUT_PAGE);
        // The paste number field ends where the rows end, in either layout.
        let mut inset = px(0.);
        act(cx, window, |window, _| {
            let page = window.find("settings-page").bounds();
            let edge = window.within("group-2").find("increment").bounds().right();
            inset = page.right() - edge;
        });
        for (ix, page) in [INPUT_PAGE, ACCOUNTS_PAGE, SESSIONS_PAGE]
            .into_iter()
            .enumerate()
        {
            show(cx, page);
            act(cx, window, |window, _| {
                let edge = window.find("settings-page").bounds().right() - inset;
                let choices = choices(window);
                checked[ix] += choices.len();
                for right in choices {
                    assert!(
                        right <= edge + px(1.),
                        "a choice on page {page} at {width} px ends at {right:?}, past {edge:?}"
                    );
                }
            });
        }
    }
    assert!(checked.iter().all(|&count| count > 20), "{checked:?}");
}

/// Checks that a Settings group immediately reflects an external preference
/// change and redraws only when its displayed data changes.
#[gpui_kit::test]
fn a_group_shows_a_preference_changed_elsewhere(cx: &mut TestAppContext) {
    start_with(cx, prefs::Prefs::default());
    // Sound follows the four notification triggers in the list.
    let (window, _, _) = settings_window(cx, NOTIFICATIONS_PAGE, 900.);
    let sound = |cx: &mut TestAppContext| {
        let mut checked = None;
        act(cx, window, |window, _| {
            checked = window.within("item-4").find("check").checked();
        });
        checked.unwrap()
    };
    let on = sound(cx);
    for _ in 0..2 {
        let now = sound(cx);
        cx.update(|cx| prefs::update(cx, |prefs| prefs.notifications.sound = !now));
        assert_eq!(sound(cx), !now);
    }
    assert_eq!(sound(cx), on);
}

/// Returns the sample Anthropic models and Kimi K3 on OpenRouter for the
/// model settings tests.
pub(super) fn openrouter_models() -> ModelChoices {
    let choice = |name: &str, alias: &str, billing: &str| ModelChoice {
        name: name.into(),
        alias: alias.into(),
        billing: Some(billing.into()),
    };
    ModelChoices {
        groups: vec![
            ModelGroup {
                name: "Anthropic · API".into(),
                needs: None,
                models: vec![
                    choice("claude-opus-5-5", "opus", "API, $4/$20"),
                    choice("claude-sonnet-5-5", "sonnet", "API, $2/$10"),
                ],
                openai_auth: None,
                way: Some("Anthropic API"),
            },
            ModelGroup {
                name: "OpenRouter · API".into(),
                needs: None,
                models: vec![choice("openrouter:moonshotai/kimi-k3", "", "API")],
                openai_auth: None,
                way: Some("OpenRouter API"),
            },
        ],
        default: Some("claude-opus-5-5".into()),
        ..ModelChoices::default()
    }
}

/// A model setting whose model can't be used is dimmed, and its button's
/// tooltip and accessible name say what it needs. The row keeps its words,
/// so choosing such a model moves nothing.
#[gpui_kit::test]
fn a_model_setting_that_cant_be_used_says_what_it_lacks(cx: &mut TestAppContext) {
    use gpui_kit::component::setting::SettingItem;
    use gpui_kit::component::text::Text;
    let mut models = openrouter_models();
    models.groups[0].needs = Some("ANTHROPIC_API_KEY".into());
    let backend = FakeBackend::sample("/arko", SystemTime::now()).with_models(models);
    let mut chosen = prefs::Prefs::default();
    chosen.new_sessions.model = Some("opus".into());
    chosen.new_sessions.worker_model = Some("sonnet".into());
    start_on(cx, backend, chosen);
    let (window, _, settings) = settings_window(cx, ACCOUNTS_PAGE, 2800.);
    let description = |cx: &mut TestAppContext, title: &str| {
        cx.read(|cx| {
            let accounts = settings.read(cx).accounts().read(cx);
            accounts
                .new_session_items(cx)
                .into_iter()
                .find_map(|item| match item {
                    SettingItem::Item {
                        title: shown,
                        description: Some(Text::String(text)),
                        ..
                    } if shown.as_ref() == title => Some(text.to_string()),
                    _ => None,
                })
                .unwrap()
        })
    };
    assert!(description(cx, "Model").starts_with("The main agent’s."));
    assert!(description(cx, "Workers’ model").starts_with("Used when the main agent"));
    act(cx, window, |window, _| {
        assert_eq!(
            window.find("new-sessions-model-button").label(),
            Some("Model, Opus 5.5 · Anthropic API, needs ANTHROPIC_API_KEY")
        );
    });
}

/// Checks that typing finds Model and Workers' model. For a model
/// missing from all groups, the OpenRouter catalog opens with the typed
/// query and allows selection there.
#[gpui_kit::test]
fn the_model_settings_find_a_model_and_browse_openrouter(cx: &mut TestAppContext) {
    let backend = FakeBackend::sample("/arko", SystemTime::now())
        .with_models(openrouter_models())
        .with_catalog(crate::backend::sample_catalog(SystemTime::now()));
    let backend = start_on(cx, backend, prefs::Prefs::default());
    let (window, _, _) = settings_window(cx, ACCOUNTS_PAGE, 2800.);
    let pick = super::profiles_tests::pick_model;
    pick(cx, window, "new-sessions-model-button", "sonnet");
    assert_eq!(
        cx.read(|cx| prefs::get(cx).new_sessions.model.clone())
            .as_deref(),
        Some("claude-sonnet-5-5")
    );
    act(cx, window, |window, _| {
        assert_eq!(
            window.find("new-sessions-model-button").label(),
            Some("Model, Sonnet 5.5 · Anthropic API")
        );
    });
    // GLM 5 isn't listed. Enter selects the only remaining row and opens the
    // catalog on "glm". Enter there selects the model.
    pick(cx, window, "new-sessions-worker-model-button", "glm");
    act(cx, window, |window, cx| {
        assert!(window.has_active_dialog(cx));
        assert!(window.try_find("openrouter-browser").is_some());
        window.press("enter", cx);
    });
    act(cx, window, |window, cx| {
        assert!(!window.has_active_dialog(cx));
    });
    assert_eq!(
        cx.read(|cx| prefs::get(cx).new_sessions.worker_model.clone())
            .as_deref(),
        Some("openrouter:z-ai/glm-5")
    );
    assert_eq!(backend.catalog_fetches(), 0, "the sample was fresh");
    act(cx, window, |window, _| {
        assert_eq!(
            window.find("new-sessions-worker-model-button").label(),
            Some("Workers’ model, GLM 5 · OpenRouter API")
        );
    });
}

/// Checks that the backend saves each OpenRouter routing change and Refresh
/// fetches the models again. Zero data retention enforces "No data
/// collection".
#[gpui_kit::test]
fn the_openrouter_settings_are_saved_through_the_backend(cx: &mut TestAppContext) {
    use arko::openrouter::{Precision, Region, Sort};
    let backend = FakeBackend::sample("/arko", SystemTime::now())
        .with_catalog(crate::backend::sample_catalog(SystemTime::now()));
    let backend = start_on(cx, backend, prefs::Prefs::default());
    let (window, _, settings) = settings_window(cx, ACCOUNTS_PAGE, 2400.);
    let part = cx.read(|cx| settings.read(cx).accounts().read(cx).openrouter().clone());
    let words = |cx: &mut TestAppContext| cx.read(|cx| part.read(cx).models_words());
    assert_eq!(words(cx), "6 with tool use, updated 1 minute ago");

    act(cx, window, |window, cx| window.click("openrouter-zdr", cx));
    assert!(backend.openrouter().zdr());
    assert!(cx.read(|cx| part.read(cx).settings().unwrap().data_collection_implied()));
    // The dimmed switch says why, to screen readers too.
    act(cx, window, |window, _| {
        assert_eq!(
            window.find("openrouter-data-collection").label(),
            Some("No data collection. Zero data retention covers it.")
        );
    });
    // Region, Providers by, and Precision list choices in Arko's order.
    for (menu, choice) in [
        ("openrouter-region", 3usize),
        ("openrouter-sort", 2),
        ("openrouter-precision", 2),
    ] {
        act(cx, window, |window, cx| window.click(menu, cx));
        act(cx, window, |window, cx| {
            window.within("popup-menu").click(choice, cx)
        });
    }
    let saved = backend.openrouter();
    assert_eq!(saved.region(), Region::UsOrEu);
    assert_eq!(saved.sort(), Sort::Throughput);
    assert_eq!(saved.precision(), Precision::Bf16);
    assert!(saved.zdr(), "the changes before stay");

    // The provider lists are saved on Enter, as Arko reads them.
    let (only, _) = cx.read(|cx| part.read(cx).inputs());
    act(cx, window, |window, cx| {
        only.update(cx, |only, cx| only.focus(window, cx))
    });
    act(cx, window, |window, cx| {
        window.input("Anthropic, google-vertex", cx)
    });
    act(cx, window, |window, cx| window.press("enter", cx));
    assert_eq!(backend.openrouter().only(), ["anthropic", "google-vertex"]);

    act(cx, window, |window, cx| {
        window.click("openrouter-refresh", cx)
    });
    assert_eq!(backend.catalog_fetches(), 1);
    assert_eq!(words(cx), "6 with tool use, updated just now");
}

/// The Settings page's OpenRouter part, in `window`.
fn openrouter_part(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
) -> Entity<super::openrouter::OpenRouterPart> {
    let part = cx
        .update_window(window, |_, window, cx| {
            cx.new(|cx| super::openrouter::OpenRouterPart::new(window, cx))
        })
        .unwrap();
    cx.run_until_parked();
    part
}

/// Checks that two windows can read the same OpenRouter settings and then
/// change one control each. Both windows show both changes, including zero
/// data retention. A later edit also preserves a change made outside Studio.
#[gpui_kit::test]
fn openrouter_changes_from_two_windows_keep_each_other(cx: &mut TestAppContext) {
    use arko::openrouter::{Region, Sort};
    let backend = start_on(
        cx,
        FakeBackend::sample("/arko", SystemTime::now()),
        prefs::Prefs::default(),
    );
    let (window, _) = open(cx, 1300.);
    let (first, second) = (openrouter_part(cx, window), openrouter_part(cx, window));
    cx.update(|cx| {
        first.update(cx, |part, cx| {
            part.change(|settings| settings.set_zdr(true), cx)
        });
        second.update(cx, |part, cx| {
            part.change(|settings| settings.set_region(Region::Us), cx)
        });
    });
    cx.run_until_parked();
    let saved = backend.openrouter();
    assert!(saved.zdr());
    assert_eq!(saved.region(), Region::Us);
    for part in [&first, &second] {
        assert_eq!(
            cx.read(|cx| part.read(cx).settings().cloned()),
            Some(saved.clone())
        );
    }
    // Choosing a region here preserves the provider order set in the
    // terminal.
    backend.change_openrouter_elsewhere(|settings| settings.set_sort(Sort::Latency));
    cx.update(|cx| {
        first.update(cx, |part, cx| {
            part.change(|settings| settings.set_region(Region::Eu), cx)
        })
    });
    cx.run_until_parked();
    let saved = backend.openrouter();
    assert_eq!((saved.sort(), saved.region()), (Sort::Latency, Region::Eu));
    assert!(saved.zdr());
}

/// Checks that a failed save shows the reason and restores the previous
/// settings. If another change was pending, the page shows what that later
/// save wrote instead.
#[gpui_kit::test]
fn a_failed_openrouter_save_shows_what_is_saved(cx: &mut TestAppContext) {
    use arko::openrouter::{Region, Sort};
    let backend = start_on(
        cx,
        FakeBackend::sample("/arko", SystemTime::now()),
        prefs::Prefs::default(),
    );
    let (window, _) = open(cx, 1300.);
    let part = openrouter_part(cx, window);
    let shown = |cx: &mut TestAppContext| cx.read(|cx| part.read(cx).settings().cloned().unwrap());
    let problem = |cx: &mut TestAppContext| cx.read(|cx| part.read(cx).problem(cx).is_some());
    // Alone, it goes back to the settings saved.
    backend.fail_openrouter_saves(1);
    cx.update(|cx| part.update(cx, |part, cx| part.change(|s| s.set_zdr(true), cx)));
    cx.run_until_parked();
    assert!(!shown(cx).zdr());
    assert!(!backend.openrouter().zdr());
    assert!(problem(cx));
    // With a change after it waiting, that one's save shows.
    backend.fail_openrouter_saves(1);
    cx.update(|cx| {
        part.update(cx, |part, cx| {
            part.change(|s| s.set_region(Region::Eu), cx);
            part.change(|s| s.set_sort(Sort::Price), cx);
        })
    });
    cx.run_until_parked();
    let saved = backend.openrouter();
    assert_eq!((saved.region(), saved.sort()), (Region::Any, Sort::Price));
    assert_eq!(shown(cx), saved);
}

/// A reading begun while changes wait, and landing after the last of them
/// was saved, doesn't put an earlier save's settings back on screen.
#[gpui_kit::test(iterations = 50)]
fn a_read_of_an_earlier_save_does_not_replace_the_last_one(cx: &mut TestAppContext) {
    let backend = start_on(
        cx,
        FakeBackend::sample("/arko", SystemTime::now()),
        prefs::Prefs::default(),
    );
    let (window, _) = open(cx, 1300.);
    let (first, second) = (openrouter_part(cx, window), openrouter_part(cx, window));
    // The first window reads the settings again as the earlier save lands.
    let _reread = cx.update(|cx| {
        let first = first.clone();
        cx.observe_global::<crate::backend::OpenRouterSaved>(move |cx| {
            let saved = cx.global::<crate::backend::OpenRouterSaved>().settings();
            if saved.is_some_and(|saved| saved.zdr()) {
                first.update(cx, |part, cx| part.read(cx));
            }
        })
    });
    // The second turns zero data retention on and off again.
    cx.update(|cx| {
        second.update(cx, |part, cx| {
            part.change(|settings| settings.set_zdr(true), cx);
            part.change(|settings| settings.set_zdr(false), cx);
        })
    });
    cx.run_until_parked();
    assert!(!backend.openrouter().zdr());
    for part in [&first, &second] {
        let shown = cx.read(|cx| part.read(cx).settings().unwrap().zdr());
        assert!(!shown, "the last save's settings show");
    }
}

/// A reading begun while a change is saved doesn't land first and show the
/// settings as they were, not even for a moment.
#[gpui_kit::test(iterations = 50)]
fn a_read_begun_while_a_change_is_written_never_flickers(cx: &mut TestAppContext) {
    let backend = start_on(
        cx,
        FakeBackend::sample("/arko", SystemTime::now()),
        prefs::Prefs::default(),
    );
    let (window, _) = open(cx, 1300.);
    let part = openrouter_part(cx, window);
    let zdr = |cx: &TestAppContext| cx.read(|cx| part.read(cx).settings().unwrap().zdr());
    cx.update(|cx| {
        part.update(cx, |part, cx| {
            part.change(|settings| settings.set_zdr(true), cx);
            part.read(cx);
        })
    });
    // One task at a time, so the reading can land before the save does.
    loop {
        assert!(zdr(cx), "the change shows at every step");
        if !cx.executor().tick() {
            break;
        }
    }
    cx.run_until_parked();
    assert!(backend.openrouter().zdr());
    assert!(zdr(cx));
}

/// A saved change to what rules OpenRouter's models out fetches them again,
/// also when the save of a later change fails.
#[gpui_kit::test]
fn a_saved_filter_fetches_the_models_again_when_a_later_save_fails(cx: &mut TestAppContext) {
    use arko::openrouter::Sort;
    let backend = start_on(
        cx,
        FakeBackend::sample("/arko", SystemTime::now()),
        prefs::Prefs::default(),
    );
    let (window, _) = open(cx, 1300.);
    let part = openrouter_part(cx, window);
    let asked = backend.catalog_asks();
    // The save that follows the one for zero data retention fails.
    let _fail_next = cx.update(|cx| {
        let backend = backend.clone();
        cx.observe_global::<crate::backend::OpenRouterSaved>(move |cx| {
            let saved = cx.global::<crate::backend::OpenRouterSaved>().settings();
            if saved.is_some_and(|saved| saved.zdr()) {
                backend.fail_openrouter_saves(1);
            }
        })
    });
    cx.update(|cx| {
        part.update(cx, |part, cx| {
            part.change(|settings| settings.set_zdr(true), cx);
            part.change(|settings| settings.set_sort(Sort::Price), cx);
        })
    });
    cx.run_until_parked();
    let saved = backend.openrouter();
    assert!(saved.zdr());
    assert_eq!(saved.sort(), Sort::Default);
    assert_eq!(cx.read(|cx| part.read(cx).settings().cloned()), Some(saved));
    assert_eq!(
        backend.catalog_asks(),
        asked + 1,
        "the models are asked for under the saved filter"
    );
}

/// Checks that screen readers announce the model, access method, and state
/// for each model row and the field and value for each OpenRouter control.
#[gpui_kit::test]
fn the_model_rows_and_openrouter_controls_have_names(cx: &mut TestAppContext) {
    use gpui_kit::base::test_support::snapshots;
    let backend = FakeBackend::sample("/arko", SystemTime::now()).with_models(openrouter_models());
    start_on(cx, backend, prefs::Prefs::default());
    let (window, _, _) = settings_window(cx, ACCOUNTS_PAGE, 2800.);
    act(cx, window, |window, _| {
        assert_eq!(
            window.find("openrouter-zdr").label(),
            Some("Zero data retention")
        );
        assert_eq!(
            window.find("openrouter-data-collection").label(),
            Some("No data collection")
        );
        assert_eq!(
            window.find("openrouter-region").label(),
            Some("Region, Any")
        );
        assert_eq!(
            window.find("openrouter-sort").label(),
            Some("Providers by, Default")
        );
        assert_eq!(
            window.find("openrouter-precision").label(),
            Some("Precision, Any")
        );
        for (field, name) in [
            ("openrouter-only", "Only these providers"),
            ("openrouter-ignore", "Never these providers"),
        ] {
            let field = gpui_kit::ElementId::Name(field.into());
            assert!(
                snapshots(window)
                    .iter()
                    .any(|element| element.path().contains(&field) && element.label() == Some(name)),
                "{name}"
            );
        }
    });
    act(cx, window, |window, cx| {
        window.click("new-sessions-model-button", cx)
    });
    // A model billed per token is heard with its billing, as Arko says it,
    // less an "API" its way already says.
    act(cx, window, |window, _| {
        let list = window.within("new-sessions-model");
        assert_eq!(list.find("model-row-0-0").label(), Some("Last used"));
        assert_eq!(
            list.find("model-row-1-0").label(),
            Some("Opus 5.5, Anthropic API, $4/$20")
        );
        assert_eq!(
            list.find("model-row-2-0").label(),
            Some("Kimi K3, OpenRouter API")
        );
        assert_eq!(
            list.find("model-row-2-1").label(),
            Some("All OpenRouter models")
        );
    });
}

/// Providers typed into OpenRouter's list and left with Escape, before the
/// typing rested, are saved as Settings closes, as Enter would save them.
#[gpui_kit::test]
fn typed_providers_are_saved_when_settings_closes_before_the_typing_rests(cx: &mut TestAppContext) {
    let backend = start_on(
        cx,
        FakeBackend::sample("/arko", SystemTime::now()),
        prefs::Prefs::default(),
    );
    let (window, workspace, settings) = settings_window(cx, ACCOUNTS_PAGE, 2400.);
    let part = cx.read(|cx| settings.read(cx).accounts().read(cx).openrouter().clone());
    let (only, _) = cx.read(|cx| part.read(cx).inputs());
    act(cx, window, |window, cx| {
        only.update(cx, |only, cx| only.focus(window, cx))
    });
    act(cx, window, |window, cx| window.input("anthropic", cx));
    assert!(
        backend.openrouter().only().is_empty(),
        "the typing hasn't rested"
    );
    drop((part, only, settings));
    act(cx, window, |window, cx| window.press("escape", cx));
    assert!(cx.read(|cx| workspace.read(cx).settings().is_none()));
    assert_eq!(backend.openrouter().only(), ["anthropic"]);
    rest(cx);
    assert_eq!(backend.openrouter().only(), ["anthropic"]);
}

/// A size typed into Settings › Sessions and left with Escape, before the
/// typing rested, is saved as Settings closes.
#[gpui_kit::test]
fn a_typed_size_is_saved_when_settings_closes_before_the_typing_rests(cx: &mut TestAppContext) {
    let backend = start_with(cx, prefs::Prefs::default());
    let (window, workspace, settings) = settings_window(cx, SESSIONS_PAGE, 2400.);
    act(cx, window, |window, cx| window.click("handover-at", cx));
    act(cx, window, |window, cx| window.input("500k", cx));
    assert_eq!(cx.read(|cx| prefs::get(cx).new_sessions.handover_at), None);
    drop(settings);
    act(cx, window, |window, cx| window.press("escape", cx));
    assert!(cx.read(|cx| workspace.read(cx).settings().is_none()));
    assert_eq!(
        cx.read(|cx| prefs::get(cx).new_sessions.handover_at),
        Some(500_000)
    );
    rest(cx);
    assert_eq!(backend.defaults().handover_at, Some(500_000));
}
