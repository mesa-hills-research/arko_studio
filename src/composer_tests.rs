//! Tests the composer and session dialogs with the fake backend's sample
//! sessions. Studio displays the sessions without running them.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::SystemTime;

use gpui_kit::component::WindowExt as _;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, AppContext as _, ClipboardItem, Entity, TestAppContext};

use crate::backend::FakeBackend;
use crate::composer::ComposerEvent;
use crate::live::{Credentials, KeyEntry, PromptAnswer, PromptKind};
use crate::prefs::{self, SendKey};
use crate::tests::{act, open, open_title, row_of};
use crate::workspace::Workspace;
use crate::{Startup, drafts};

fn start(cx: &mut TestAppContext) -> (Arc<FakeBackend>, AnyWindowHandle, Entity<Workspace>) {
    let backend = Arc::new(FakeBackend::sample("/arko", SystemTime::now()));
    cx.update(|cx| crate::init(Startup::for_tests(backend.clone()), cx));
    let (window, workspace) = open(cx, 1300.);
    (backend, window, workspace)
}

fn composer_text(workspace: &Entity<Workspace>, cx: &mut TestAppContext) -> String {
    cx.read(|cx| {
        workspace
            .read(cx)
            .session_view()
            .read(cx)
            .composer()
            .read(cx)
            .text(cx)
    })
}

fn open_row(
    window: AnyWindowHandle,
    workspace: &Entity<Workspace>,
    title: &str,
    cx: &mut TestAppContext,
) {
    let row = row_of(workspace, title, cx);
    act(cx, window, |window, cx| window.click(("row", row), cx));
}

#[gpui_kit::test]
fn each_session_keeps_its_draft(cx: &mut TestAppContext) {
    let (_, window, workspace) = start(cx);
    act(cx, window, |window, cx| {
        window.input("For the new session", cx)
    });
    open_row(window, &workspace, "Split the engine out of main.rs", cx);
    assert_eq!(composer_text(&workspace, cx), "");
    act(cx, window, |window, cx| window.input("About the split", cx));
    open_row(window, &workspace, "Naming a desktop app", cx);
    assert_eq!(composer_text(&workspace, cx), "");
    open_row(window, &workspace, "Split the engine out of main.rs", cx);
    assert_eq!(composer_text(&workspace, cx), "About the split");
    act(cx, window, |window, cx| window.press("secondary-n", cx));
    assert_eq!(composer_text(&workspace, cx), "For the new session");
    // Studio also saves the drafts for the next run.
    assert_eq!(
        cx.read(|cx| drafts::get("20261016-091200-a1b2", cx))
            .map(|draft| draft.text)
            .as_deref(),
        Some("About the split")
    );
}

#[gpui_kit::test]
fn closing_the_window_keeps_what_was_just_typed(cx: &mut TestAppContext) {
    let (_, window, _) = start(cx);
    // Close the window before the usual pause in typing that triggers a
    // draft save.
    act(cx, window, |window, cx| window.input("Half a thought", cx));
    cx.update_window(window, |_, window, _| window.remove_window())
        .unwrap();
    cx.run_until_parked();
    assert_eq!(
        cx.read(|cx| drafts::get(drafts::NEW_SESSION, cx))
            .map(|draft| draft.text)
            .as_deref(),
        Some("Half a thought")
    );
}

#[gpui_kit::test]
fn a_saved_draft_comes_back_at_start(cx: &mut TestAppContext) {
    let backend = Arc::new(FakeBackend::sample("/arko", SystemTime::now()));
    let drafts = BTreeMap::from([(
        drafts::NEW_SESSION.to_string(),
        "Half a thought".to_string(),
    )]);
    cx.update(|cx| crate::init(Startup::for_tests(backend).with_drafts(drafts), cx));
    let (_, workspace) = open(cx, 1300.);
    assert_eq!(composer_text(&workspace, cx), "Half a thought");
}

#[gpui_kit::test]
fn up_and_down_walk_the_history_at_the_edges(cx: &mut TestAppContext) {
    let (_, window, workspace) = start(cx);
    cx.update(|cx| {
        crate::history::add("First message", cx);
        crate::history::add("Second message", cx);
    });
    act(cx, window, |window, cx| window.input("Draft", cx));
    act(cx, window, |window, cx| window.press("up", cx));
    assert_eq!(composer_text(&workspace, cx), "Second message");
    act(cx, window, |window, cx| window.press("up", cx));
    assert_eq!(composer_text(&workspace, cx), "First message");
    act(cx, window, |window, cx| window.press("up", cx));
    assert_eq!(
        composer_text(&workspace, cx),
        "First message",
        "stops at the oldest"
    );
    act(cx, window, |window, cx| window.press("down", cx));
    assert_eq!(composer_text(&workspace, cx), "Second message");
    act(cx, window, |window, cx| window.press("down", cx));
    assert_eq!(composer_text(&workspace, cx), "Draft", "back to the draft");
}

/// Checks that Up and Down navigate input history from an empty composer in
/// every keymap, including Vim's normal and insert modes.
#[gpui_kit::test]
fn empty_history_arrows_work_in_every_keymap_and_both_vim_modes(cx: &mut TestAppContext) {
    use crate::prefs::Keymap as InputKeymap;
    let (_, window, workspace) = start(cx);
    cx.update(|cx| {
        crate::history::add("First message", cx);
        crate::history::add("Second message", cx);
    });
    for (keymap, insert) in [
        (InputKeymap::Standard, false),
        (InputKeymap::Emacs, false),
        (InputKeymap::Vim, false),
        (InputKeymap::Vim, true),
    ] {
        cx.update(|cx| prefs::update(cx, |prefs| prefs.input.keymap = keymap));
        act(cx, window, |window, cx| {
            if keymap == InputKeymap::Vim {
                window.press("escape", cx);
                if insert {
                    window.press("i", cx);
                }
            }
        });
        act(cx, window, |window, cx| window.press("up", cx));
        assert_eq!(
            composer_text(&workspace, cx),
            "Second message",
            "{keymap:?} insert {insert}"
        );
        act(cx, window, |window, cx| window.press("up", cx));
        assert_eq!(composer_text(&workspace, cx), "First message");
        act(cx, window, |window, cx| window.press("down", cx));
        act(cx, window, |window, cx| window.press("down", cx));
        assert_eq!(composer_text(&workspace, cx), "");
    }
    // With a count, Up remains a Vim motion.
    act(cx, window, |window, cx| {
        window.press("escape", cx);
        window.press("2", cx);
        window.press("up", cx);
    });
    assert_eq!(composer_text(&workspace, cx), "");
}

#[gpui_kit::test]
fn a_long_paste_becomes_a_token_that_sends_whole(cx: &mut TestAppContext) {
    let (_, window, workspace) = start(cx);
    let pasted: String = (1..=30).map(|line| format!("line {line}\n")).collect();
    cx.update(|cx| cx.write_to_clipboard(ClipboardItem::new_string(pasted.clone())));
    act(cx, window, |window, cx| window.input("Look: ", cx));
    act(cx, window, |window, cx| window.press("ctrl-v", cx));
    let composer = cx.read(|cx| {
        workspace
            .read(cx)
            .session_view()
            .read(cx)
            .composer()
            .clone()
    });
    let (tokens, text, expanded) = cx.read(|cx| {
        let composer = composer.read(cx);
        (
            composer.textarea().read(cx).tokens().len(),
            composer.text(cx),
            composer.expanded_text(cx),
        )
    });
    assert_eq!(tokens, 1);
    assert_eq!(text, "Look: [Pasted 30 lines #1]");
    assert_eq!(expanded, format!("Look: {pasted}"));
    // A short paste remains plain text.
    cx.update(|cx| cx.write_to_clipboard(ClipboardItem::new_string("two\nlines".into())));
    act(cx, window, |window, cx| window.press("ctrl-v", cx));
    assert_eq!(
        cx.read(|cx| composer.read(cx).textarea().read(cx).tokens().len()),
        1
    );
    assert!(composer_text(&workspace, cx).ends_with("two\nlines"));
}

#[gpui_kit::test]
fn the_send_key_follows_settings_and_mod_enter_always_sends(cx: &mut TestAppContext) {
    let (_, window, workspace) = start(cx);
    cx.update(|cx| prefs::update(cx, |prefs| prefs.input.send_key = SendKey::ModEnter));
    act(cx, window, |window, cx| window.input("One", cx));
    act(cx, window, |window, cx| window.press("enter", cx));
    act(cx, window, |window, cx| window.input("Two", cx));
    assert_eq!(
        composer_text(&workspace, cx),
        "One\nTwo",
        "Enter adds a line"
    );
    assert_eq!(open_title(&workspace, cx), None);
    act(cx, window, |window, cx| window.press("secondary-enter", cx));
    // Sending starts a new sample session with the message and clears the
    // composer.
    assert!(open_title(&workspace, cx).is_some());
    assert_eq!(composer_text(&workspace, cx), "");

    cx.update(|cx| prefs::update(cx, |prefs| prefs.input.send_key = SendKey::ShiftEnter));
    act(cx, window, |window, cx| window.press("secondary-n", cx));
    act(cx, window, |window, cx| window.input("Three", cx));
    act(cx, window, |window, cx| window.press("enter", cx));
    assert_eq!(composer_text(&workspace, cx), "Three\n");
    act(cx, window, |window, cx| window.press("shift-enter", cx));
    assert_eq!(composer_text(&workspace, cx), "");
}

#[gpui_kit::test]
fn the_slash_menu_takes_tab_and_enter_and_mod_enter_sends_as_typed(cx: &mut TestAppContext) {
    let (_, window, workspace) = start(cx);
    let composer = cx.read(|cx| {
        workspace
            .read(cx)
            .session_view()
            .read(cx)
            .composer()
            .clone()
    });
    let sent: Rc<RefCell<Vec<String>>> = Rc::default();
    let _subscription = cx.update(|cx| {
        let sent = sent.clone();
        cx.subscribe(&composer, move |_, event, _| {
            if let ComposerEvent::Submit(outgoing) = event {
                sent.borrow_mut().push(outgoing.text.clone());
            }
        })
    });
    // Simulate typing into an empty composer while r1, r10, and r11 run.
    let type_text = |text: &str, cx: &mut TestAppContext| {
        let reading = Arc::new(arko::remote::Reading {
            workers_running: vec![
                ("r1".into(), None),
                ("r10".into(), None),
                ("r11".into(), None),
            ],
            ..arko::remote::Reading::default()
        });
        cx.update(|cx| {
            composer.update(cx, |composer, _| {
                composer.set_session_state(reading, false, true)
            })
        });
        act(cx, window, |window, cx| {
            composer.update(cx, |composer, cx| composer.set_text("", window, cx))
        });
        act(cx, window, |window, cx| window.input(text, cx));
    };

    // Tab and Enter accept the highlighted completion.
    type_text("/stop-workers r", cx);
    act(cx, window, |window, cx| window.press("enter", cx));
    assert_eq!(composer_text(&workspace, cx), "/stop-workers r1 ");
    type_text("/stop-workers r1", cx);
    act(cx, window, |window, cx| window.press("tab", cx));
    assert_eq!(composer_text(&workspace, cx), "/stop-workers r10 ");
    assert!(sent.borrow().is_empty());
    // Enter sends a complete command as typed even when the menu suggests
    // r10 and r11.
    type_text("/stop-workers r1", cx);
    assert!(cx.read(|cx| composer.read(cx).menu().is_some()));
    act(cx, window, |window, cx| window.press("enter", cx));
    assert_eq!(*sent.borrow(), ["/stop-workers r1"]);
    // Mod+Enter ignores suggestions and sends the text as typed.
    type_text("/stop-workers r", cx);
    act(cx, window, |window, cx| window.press("secondary-enter", cx));
    assert_eq!(
        sent.borrow().last().map(String::as_str),
        Some("/stop-workers r")
    );
}

#[gpui_kit::test]
fn told_not_to_ask_a_switch_to_agent_still_asks_for_the_folder(cx: &mut TestAppContext) {
    let (_, window, workspace) = start(cx);
    cx.update(|cx| prefs::update(cx, |prefs| prefs.sessions.ask_before_switch = false));
    open_row(window, &workspace, "Naming a desktop app", cx);
    let view = cx.read(|cx| workspace.read(cx).session_view().clone());
    act(cx, window, |window, cx| {
        view.update(cx, |view, cx| {
            view.choose_mode(crate::backend::Mode::Agent, window, cx)
        })
    });
    act(cx, window, |window, cx| {
        assert!(window.try_find("switch-mode").is_some());
        assert!(window.try_find("switch-folder").is_some());
        assert!(window.try_find("dont-ask-switch").is_none());
        window.within("dialog").click("cancel", cx);
    });
}

#[gpui_kit::test]
fn spell_check_and_suggestions_follow_settings(cx: &mut TestAppContext) {
    let (_, _, workspace) = start(cx);
    let textarea = cx.read(|cx| {
        workspace
            .read(cx)
            .session_view()
            .read(cx)
            .composer()
            .read(cx)
            .textarea()
            .clone()
    });
    let mode = |cx: &mut TestAppContext| {
        cx.read(|cx| {
            cx.global::<crate::writing::WritingAids>()
                .0
                .suggestion_mode()
        })
    };
    assert!(cx.read(|cx| textarea.read(cx).is_spell_checking()));
    assert_eq!(mode(cx), gpui_kit::writing::SuggestionMode::Quiet);
    cx.update(|cx| {
        prefs::update(cx, |prefs| {
            prefs.input.spell_check = false;
            prefs.input.suggestions = prefs::Suggestions::Off;
        })
    });
    assert!(!cx.read(|cx| textarea.read(cx).is_spell_checking()));
    assert_eq!(mode(cx), gpui_kit::writing::SuggestionMode::Off);
}

#[gpui_kit::test]
fn the_placeholder_and_send_button_follow_the_state(cx: &mut TestAppContext) {
    let (_, window, workspace) = start(cx);
    let view = cx.read(|cx| workspace.read(cx).session_view().clone());
    assert_eq!(cx.read(|cx| view.read(cx).placeholder(cx)), "Message Arko");
    act(cx, window, |window, _| {
        assert!(window.try_find("send").is_some());
        assert!(window.try_find("stop").is_none());
    });
    // Sample sessions don't run, so Studio displays a notification and keeps
    // the unsent text.
    open_row(window, &workspace, "Split the engine out of main.rs", cx);
    act(cx, window, |window, cx| window.input("Hello", cx));
    act(cx, window, |window, cx| window.press("enter", cx));
    assert_eq!(composer_text(&workspace, cx), "Hello");
    act(cx, window, |window, cx| {
        assert_eq!(window.notifications(cx).len(), 1)
    });
}

/// Checks that the model list shows an info icon after Claude Mythos 5.1.
/// Its tooltip explains that the user needs access first. Models without a
/// note have no icon, and every row has the same height.
#[gpui_kit::test]
fn the_model_list_says_what_access_mythos_needs(cx: &mut TestAppContext) {
    use crate::backend::{ModelChoice, ModelChoices, ModelGroup};
    let models = [
        ("cc:claude-opus-5-5", "cc:opus"),
        ("cc:claude-mythos-5-1", "cc:mythos"),
    ];
    let backend = FakeBackend::sample("/arko", SystemTime::now()).with_models(ModelChoices {
        groups: vec![ModelGroup {
            name: "Anthropic · Claude Plan".into(),
            needs: None,
            models: models
                .iter()
                .map(|(name, alias)| ModelChoice {
                    name: (*name).into(),
                    alias: (*alias).into(),
                    billing: None,
                })
                .collect(),
            openai_auth: None,
            way: Some("Claude Plan"),
        }],
        default: Some("cc:claude-opus-5-5".into()),
        ..ModelChoices::default()
    });
    cx.update(|cx| crate::init(Startup::for_tests(Arc::new(backend)), cx));
    let (window, _) = open(cx, 1300.);
    act(cx, window, |window, cx| window.click("mode-model", cx));
    let info = cx
        .update_window(window, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("model-note-0-0").is_none());
            let height = |id: &'static str| window.find(id).bounds().size.height;
            assert_eq!(height("model-0-1"), height("model-0-0"));
            window.find("model-note-0-1").bounds().center()
        })
        .unwrap();
    let cx = &mut gpui_kit::VisualTestContext::from_window(window, cx);
    assert!(cx.debug_bounds("tooltip").is_none());
    cx.simulate_mouse_move(info, None, gpui_kit::Modifiers::default());
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(2));
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(cx.debug_bounds("tooltip").is_some());
}

/// Checks that prices for models billed per token appear at the end of the
/// row as in Arko's picker. Screen readers announce billing after the model
/// name. Models covered by a plan have no billing label.
#[gpui_kit::test]
fn the_model_list_says_how_a_model_is_billed(cx: &mut TestAppContext) {
    use crate::backend::{ModelChoice, ModelChoices, ModelGroup};
    let group = |name: &str, way, model: &str, alias: &str, billing: Option<&str>| ModelGroup {
        name: name.into(),
        needs: None,
        models: vec![ModelChoice {
            name: model.into(),
            alias: alias.into(),
            billing: billing.map(str::to_string),
        }],
        openai_auth: None,
        way: Some(way),
    };
    let billing = "API, $4/$20";
    let choices = ModelChoices {
        groups: vec![
            group(
                "Anthropic · Claude Plan",
                "Claude Plan",
                "cc:claude-opus-5-5",
                "cc:opus",
                None,
            ),
            group(
                "Anthropic · API",
                "Anthropic API",
                "claude-opus-5-5",
                "opus",
                Some(billing),
            ),
        ],
        default: Some("cc:claude-opus-5-5".into()),
        ..ModelChoices::default()
    };
    let backend = FakeBackend::sample("/arko", SystemTime::now()).with_models(choices);
    cx.update(|cx| crate::init(Startup::for_tests(Arc::new(backend)), cx));
    let (window, _) = open(cx, 1300.);
    act(cx, window, |window, cx| window.click("mode-model", cx));
    act(cx, window, |window, _| {
        assert!(window.try_find("model-billing-0-0").is_none());
        assert!(window.try_find("model-billing-1-0").is_some());
        // As in Settings, the accessible name includes the provider only
        // once.
        assert_eq!(
            window.find("model-0-0").label(),
            Some("Opus 5.5, Claude Plan")
        );
        assert_eq!(
            window.find("model-1-0").label(),
            Some("Opus 5.5, Anthropic API, $4/$20")
        );
    });
}

/// A way without its credential is dimmed, and its rows say what it needs
/// and can't be chosen. `/model` keeps the OpenAI way it's given and
/// refuses one without its credential.
#[gpui_kit::test]
fn a_new_session_keeps_an_openai_way_and_refuses_a_missing_one(cx: &mut TestAppContext) {
    use crate::backend::ModelChoices;
    let status = arko::remote::Models {
        openai_auth: Some(arko::OpenAiAuth::ChatGpt.describe().into()),
        reachable: vec!["chatgpt".into()],
        ..Default::default()
    };
    let groups = arko::models::menu(&status, |name| arko::models::needs(&status, name));
    let mut choices = ModelChoices::from_arko(groups, &status);
    choices.groups.retain(|group| group.openai_auth.is_some());
    let backend = FakeBackend::sample("/arko", SystemTime::now()).with_models(choices);
    cx.update(|cx| crate::init(Startup::for_tests(Arc::new(backend)), cx));
    let (window, workspace) = open(cx, 1300.);
    act(cx, window, |window, cx| window.click("mode-model", cx));
    act(cx, window, |window, cx| {
        assert_eq!(
            window.find("model-0-0").label(),
            Some("GPT-6.2 Sol, ChatGPT Plan")
        );
        assert_eq!(
            window.find("model-1-0").label(),
            Some("GPT-6.2 Sol, OpenAI API, $2/$10, needs OPENAI_API_KEY")
        );
        // A dimmed row can't be chosen.
        window.click("model-1-0", cx);
    });
    assert_eq!(draft_model(&workspace, cx), None);
    act(cx, window, |window, cx| window.press("escape", cx));
    let run = |name: &str, cx: &mut TestAppContext| {
        act(cx, window, |window, cx| {
            window.input(&format!("/model {name}"), cx)
        });
        act(cx, window, |window, cx| window.press("escape", cx));
        act(cx, window, |window, cx| window.press("enter", cx));
    };
    run("chatgpt:sol", cx);
    assert_eq!(composer_text(&workspace, cx), "");
    assert_eq!(
        draft_model(&workspace, cx).as_deref(),
        Some("chatgpt:gpt-6.2-sol")
    );
    run("openai:sol", cx);
    assert_eq!(composer_text(&workspace, cx), "/model openai:sol");
    assert_eq!(
        draft_model(&workspace, cx).as_deref(),
        Some("chatgpt:gpt-6.2-sol")
    );
}

#[gpui_kit::test]
fn the_mode_chip_lists_the_models_and_picks_one(cx: &mut TestAppContext) {
    let (_, window, workspace) = start(cx);
    let view = cx.read(|cx| workspace.read(cx).session_view().clone());
    act(cx, window, |window, cx| window.click("mode-model", cx));
    act(cx, window, |window, cx| {
        assert!(window.try_find("model-list").is_some());
        // Sonnet is the second model in the only group.
        window.click("model-0-1", cx);
    });
    // Selecting Sonnet shows its effort options until Esc closes the list.
    act(cx, window, |window, cx| {
        assert!(window.try_find("effort-high").is_some());
        window.press("escape", cx);
    });
    act(cx, window, |window, _| {
        assert!(window.try_find("model-list").is_none());
    });
    assert_eq!(
        cx.read(|cx| view.read(cx).draft().model.clone()).as_deref(),
        Some("claude-sonnet-5-5")
    );
    assert_eq!(
        cx.read(|cx| view.read(cx).chip_label(cx)),
        "Agent · Sonnet 5.5"
    );
    // In a new session, `/model` also selects a model without starting the
    // session.
    act(cx, window, |window, cx| {
        window.input("/model claude-opus-5-5 high", cx)
    });
    act(cx, window, |window, cx| window.press("escape", cx));
    act(cx, window, |window, cx| window.press("enter", cx));
    assert_eq!(
        cx.read(|cx| view.read(cx).chip_label(cx)),
        "Agent · Opus 5.5 · high"
    );
    assert_eq!(open_title(&workspace, cx), None, "no session started");
    // Studio rejects unknown names and leaves the command in the composer
    // for correction.
    act(cx, window, |window, cx| {
        window.input("/model claude-sonnet-5", cx)
    });
    act(cx, window, |window, cx| window.press("escape", cx));
    act(cx, window, |window, cx| window.press("enter", cx));
    assert_eq!(composer_text(&workspace, cx), "/model claude-sonnet-5");
    assert_eq!(
        cx.read(|cx| view.read(cx).draft().model.clone()).as_deref(),
        Some("claude-opus-5-5")
    );
    assert_eq!(open_title(&workspace, cx), None);
    // An OpenRouter slug works even if the model isn't listed.
    let composer = cx.read(|cx| view.read(cx).composer().clone());
    act(cx, window, |window, cx| {
        composer.update(cx, |composer, cx| composer.set_text("", window, cx))
    });
    act(cx, window, |window, cx| {
        window.input("/model openrouter:z-ai/glm-5", cx)
    });
    act(cx, window, |window, cx| window.press("escape", cx));
    act(cx, window, |window, cx| window.press("enter", cx));
    assert_eq!(
        cx.read(|cx| view.read(cx).draft().model.clone()).as_deref(),
        Some("openrouter:z-ai/glm-5")
    );
    assert_eq!(composer_text(&workspace, cx), "");
    assert_eq!(open_title(&workspace, cx), None);
}

#[gpui_kit::test]
fn missing_credentials_are_entered_in_a_dialog(cx: &mut TestAppContext) {
    let (backend, window, workspace) = start(cx);
    open_row(window, &workspace, "Split the engine out of main.rs", cx);
    let session = cx.read(|cx| workspace.read(cx).live_session().cloned().unwrap());
    let need = || {
        PromptKind::Credentials(Credentials::asked(
            arko::Need::AnthropicKey {
                model: "claude-opus-5-5".into(),
            },
            &*backend,
        ))
    };
    let mut answer = cx.update(|cx| session.update(cx, |session, cx| session.ask(need(), cx)));
    act(cx, window, |window, cx| {
        assert!(window.has_active_dialog(cx));
        assert!(window.try_find("credentials-form").is_some());
    });
    // Trying to save an empty key shows an error and keeps the dialog open.
    act(cx, window, |window, cx| {
        window.click("credentials-save", cx)
    });
    act(cx, window, |window, _| {
        assert!(window.try_find("credentials-error").is_some())
    });
    act(cx, window, |window, cx| {
        window.input("sk-ant-test-0123456789", cx)
    });
    // Enter in the field has the same effect as Save.
    act(cx, window, |window, cx| window.press("enter", cx));
    assert_eq!(
        backend.added_keys(),
        [(
            "anthropic".to_string(),
            "sk-ant-test-0123456789".to_string()
        )]
    );
    assert_eq!(answer.try_recv(), Ok(PromptAnswer::Again));
    act(cx, window, |window, cx| {
        assert!(!window.has_active_dialog(cx))
    });

    // Dismissing the dialog leaves the request pending. The strip reopens
    // the dialog and Cancel sends the answer to the engine.
    let mut answer = cx.update(|cx| session.update(cx, |session, cx| session.ask(need(), cx)));
    act(cx, window, |window, cx| window.close_dialog(cx));
    act(cx, window, |window, cx| window.click("prompt-show", cx));
    act(cx, window, |window, cx| {
        window.click("credentials-cancel", cx)
    });
    assert_eq!(answer.try_recv(), Ok(PromptAnswer::Cancel));
    act(cx, window, |window, _| {
        assert!(window.try_find("prompt-strip").is_none())
    });
}

/// Simulates a session that couldn't reach the keyring at startup.
fn no_keyring(backend: &FakeBackend) {
    backend.set_keyring(Some(arko::accounts::KeyringNote {
        text: "No keyring is reachable here, so Arko can't save keys. Set them in the environment instead.".into(),
        unreachable: true,
    }));
}

/// Draws the dialog in `window` before any other tasks run. Returns whether
/// the key field, Save, and Check again are present in that frame.
fn first_frame(window: AnyWindowHandle, cx: &mut TestAppContext) -> (bool, bool, bool) {
    cx.update_window(window, |_, window, cx| {
        assert!(window.has_active_dialog(cx));
        window.render_frame(cx);
        assert!(window.try_find("credentials-form").is_some());
        (
            window.try_find("credentials-key").is_some(),
            window.try_find("credentials-save").is_some(),
            window.try_find("credentials-again").is_some(),
        )
    })
    .unwrap()
}

/// Checks that the first frame of the key dialog already reflects keyring
/// availability. With a working keyring, the field and Save appear
/// immediately and the controls stay the same.
#[gpui_kit::test]
fn the_key_dialog_is_whole_from_its_first_frame(cx: &mut TestAppContext) {
    let (backend, window, workspace) = start(cx);
    open_row(window, &workspace, "Split the engine out of main.rs", cx);
    let session = cx.read(|cx| workspace.read(cx).live_session().cloned().unwrap());
    let need = arko::Need::AnthropicKey {
        model: "claude-opus-5-5".into(),
    };
    let asked = Credentials::asked(need, &*backend);
    assert_eq!(asked.key, Some(KeyEntry::Dialog));
    let _answer = cx.update(|cx| {
        session.update(cx, |session, cx| {
            session.ask(PromptKind::Credentials(asked), cx)
        })
    });
    assert_eq!(first_frame(window, cx), (true, true, false));
    cx.run_until_parked();
    assert_eq!(first_frame(window, cx), (true, true, false));
}

/// Checks the key dialog when Studio can't reach the keyring. From the first
/// frame, the dialog omits the key field and Save because saving would fail.
/// The user must set the key in the environment and restart. Check again
/// can't replace a restart, so the only response is Cancel.
#[gpui_kit::test]
fn without_a_keyring_the_key_dialog_points_to_the_environment(cx: &mut TestAppContext) {
    let (backend, window, workspace) = start(cx);
    no_keyring(&backend);
    open_row(window, &workspace, "Split the engine out of main.rs", cx);
    let session = cx.read(|cx| workspace.read(cx).live_session().cloned().unwrap());
    let need = arko::Need::AnthropicKey {
        model: "claude-opus-5-5".into(),
    };
    let asked = Credentials::asked(need, &*backend);
    assert_eq!(asked.key, Some(KeyEntry::Environment));
    let mut answer = cx.update(|cx| {
        session.update(cx, |session, cx| {
            session.ask(PromptKind::Credentials(asked), cx)
        })
    });
    assert_eq!(first_frame(window, cx), (false, false, false));
    cx.run_until_parked();
    assert_eq!(first_frame(window, cx), (false, false, false));
    act(cx, window, |window, cx| {
        window.click("credentials-cancel", cx)
    });
    assert_eq!(answer.try_recv(), Ok(PromptAnswer::Cancel));
    assert!(backend.added_keys().is_empty());
}

/// Checks the prompt when any key or sign-in will do but the keyring is
/// unavailable. The dialog omits the key field and offers Check again for a
/// sign-in.
#[gpui_kit::test]
fn without_a_keyring_any_credentials_are_checked_again(cx: &mut TestAppContext) {
    let (backend, window, workspace) = start(cx);
    no_keyring(&backend);
    open_row(window, &workspace, "Split the engine out of main.rs", cx);
    let session = cx.read(|cx| workspace.read(cx).live_session().cloned().unwrap());
    let asked = Credentials::asked(arko::Need::Any, &*backend);
    assert_eq!(asked.key, Some(KeyEntry::Environment));
    let mut answer = cx.update(|cx| {
        session.update(cx, |session, cx| {
            session.ask(PromptKind::Credentials(asked), cx)
        })
    });
    assert_eq!(first_frame(window, cx), (false, false, true));
    act(cx, window, |window, cx| {
        assert!(window.try_find("provider-anthropic").is_none());
        window.click("credentials-again", cx)
    });
    assert_eq!(answer.try_recv(), Ok(PromptAnswer::Again));
}

/// Checks that a sign-in prompt skips the keyring lookup. Even with an
/// unavailable keyring, a signed-out Claude Code user can choose Check
/// again.
#[gpui_kit::test]
fn a_sign_in_is_asked_for_as_ever_without_a_keyring(cx: &mut TestAppContext) {
    let (backend, window, workspace) = start(cx);
    no_keyring(&backend);
    open_row(window, &workspace, "Split the engine out of main.rs", cx);
    let session = cx.read(|cx| workspace.read(cx).live_session().cloned().unwrap());
    let read = backend.keyring_read();
    let need = arko::Need::ClaudeCode {
        model: "cc:claude-opus-5-5".into(),
        problem: arko::accounts::Problem::SignedOut("/home/ada/.local/bin/claude".into()),
    };
    let asked = Credentials::asked(need, &*backend);
    assert_eq!(asked.key, None);
    assert_eq!(backend.keyring_read(), read, "the keyring wasn't read");
    let mut answer = cx.update(|cx| {
        session.update(cx, |session, cx| {
            session.ask(PromptKind::Credentials(asked), cx)
        })
    });
    assert_eq!(first_frame(window, cx), (false, false, true));
    act(cx, window, |window, cx| {
        window.click("credentials-again", cx)
    });
    assert_eq!(answer.try_recv(), Ok(PromptAnswer::Again));
}

/// Checks what happens if the user presses Enter again while Studio is
/// saving a key. Studio saves it once, answers the session once, and closes
/// the dialog.
#[gpui_kit::test]
fn enter_twice_in_the_key_dialog_saves_the_key_once(cx: &mut TestAppContext) {
    let (backend, window, workspace) = start(cx);
    open_row(window, &workspace, "Split the engine out of main.rs", cx);
    let session = cx.read(|cx| workspace.read(cx).live_session().cloned().unwrap());
    let need = PromptKind::Credentials(Credentials::asked(
        arko::Need::AnthropicKey {
            model: "claude-opus-5-5".into(),
        },
        &*backend,
    ));
    let mut answer = cx.update(|cx| session.update(cx, |session, cx| session.ask(need, cx)));
    // Trying to save an empty key focuses the key field.
    act(cx, window, |window, cx| {
        window.click("credentials-save", cx)
    });
    act(cx, window, |window, cx| {
        window.input("sk-ant-test-0123456789", cx)
    });
    act(cx, window, |window, cx| {
        window.press("enter", cx);
        window.press("enter", cx);
    });
    assert_eq!(backend.added_keys().len(), 1);
    assert_eq!(answer.try_recv(), Ok(PromptAnswer::Again));
    act(cx, window, |window, cx| {
        assert!(!window.has_active_dialog(cx))
    });
}

#[gpui_kit::test]
fn claude_code_is_checked_again_from_its_dialog(cx: &mut TestAppContext) {
    let (backend, window, workspace) = start(cx);
    open_row(window, &workspace, "Split the engine out of main.rs", cx);
    let session = cx.read(|cx| workspace.read(cx).live_session().cloned().unwrap());
    let need = arko::Need::ClaudeCode {
        model: "cc:claude-opus-5-5".into(),
        problem: arko::accounts::Problem::Missing,
    };
    let mut answer = cx.update(|cx| {
        session.update(cx, |session, cx| {
            session.ask(
                PromptKind::Credentials(Credentials::asked(need, &*backend)),
                cx,
            )
        })
    });
    act(cx, window, |window, cx| {
        assert!(
            window.try_find("credentials-save").is_none(),
            "no key to enter"
        );
        window.click("credentials-again", cx);
    });
    assert_eq!(answer.try_recv(), Ok(PromptAnswer::Again));
}

#[gpui_kit::test]
fn ctrl_b_says_when_no_command_runs(cx: &mut TestAppContext) {
    let (_, window, workspace) = start(cx);
    open_row(window, &workspace, "Split the engine out of main.rs", cx);
    act(cx, window, |window, cx| window.press("ctrl-b", cx));
    act(cx, window, |window, cx| {
        assert_eq!(window.notifications(cx).len(), 1)
    });
}

#[gpui_kit::test]
fn closing_a_sample_session_shows_a_new_one(cx: &mut TestAppContext) {
    let (_, window, workspace) = start(cx);
    open_row(window, &workspace, "Split the engine out of main.rs", cx);
    assert!(open_title(&workspace, cx).is_some());
    act(cx, window, |window, cx| {
        window.dispatch_action(Box::new(crate::menus::CloseSession), cx)
    });
    assert_eq!(open_title(&workspace, cx), None);
    open_row(window, &workspace, "Split the engine out of main.rs", cx);
    assert!(open_title(&workspace, cx).is_some());
}

#[gpui_kit::test]
fn an_arko_command_from_the_palette_waits_in_the_composer(cx: &mut TestAppContext) {
    let (_, window, workspace) = start(cx);
    let run = |name: &'static str, cx: &mut TestAppContext| {
        act(cx, window, |window, cx| {
            workspace.update(cx, |workspace, cx| {
                workspace.run(crate::palette::Target::Slash(name), None, window, cx)
            })
        });
    };
    // The composer waits for arguments and offers completions.
    run("/outside", cx);
    assert_eq!(composer_text(&workspace, cx), "/outside ");
    act(cx, window, |window, _| {
        assert!(window.try_find("slash-menu").is_some())
    });
    // Without a session, even a command that takes no arguments waits for
    // the first message.
    run("/cost", cx);
    assert_eq!(composer_text(&workspace, cx), "/cost");
}

#[gpui_kit::test]
fn a_pasted_image_waits_as_a_tile_until_sent_or_removed(cx: &mut TestAppContext) {
    let (_, window, workspace) = start(cx);
    let image =
        gpui_kit::Image::from_bytes(gpui_kit::ImageFormat::Png, crate::testing::PNG.to_vec());
    cx.update(|cx| cx.write_to_clipboard(ClipboardItem::new_image(&image)));
    act(cx, window, |window, cx| window.press("ctrl-v", cx));
    let composer = cx.read(|cx| {
        workspace
            .read(cx)
            .session_view()
            .read(cx)
            .composer()
            .clone()
    });
    assert_eq!(cx.read(|cx| composer.read(cx).images().len()), 1);
    assert_eq!(composer_text(&workspace, cx), "", "no text pasted");
    act(cx, window, |window, _| {
        assert!(window.try_find("composer-images").is_some());
        // An image alone enables Send.
        assert!(window.try_find("send").is_some());
    });
    // The remove button appears on hover.
    let tile: gpui_kit::ElementId = ("image", 0usize).into();
    let remove = gpui_kit::ElementId::from((tile, "remove"));
    act(cx, window, |window, cx| {
        let tiles = window.find("composer-images").bounds();
        let over = tiles.origin + gpui_kit::point(gpui_kit::px(12.), gpui_kit::px(12.));
        window.dispatch_event(
            gpui_kit::PlatformInput::MouseMove(gpui_kit::MouseMoveEvent {
                position: over,
                pressed_button: None,
                modifiers: gpui_kit::Modifiers::default(),
            }),
            cx,
        );
    });
    act(cx, window, |window, cx| window.click(remove, cx));
    assert!(cx.read(|cx| composer.read(cx).images().is_empty()));
    act(cx, window, |window, _| {
        assert!(window.try_find("composer-images").is_none())
    });
}

#[gpui_kit::test]
fn an_image_the_model_cant_take_is_refused_before_sending(cx: &mut TestAppContext) {
    // Gemini doesn't accept this 1×1 GIF.
    const GIF: &[u8] = b"GIF89a\x01\x00\x01\x00\x80\x00\x00\xff\xff\xff\x00\x00\x00!\xf9\x04\x01\x00\x00\x00\x00,\x00\x00\x00\x00\x01\x00\x01\x00\x00\x02\x02D\x01\x00;";
    let (_, window, workspace) = start(cx);
    let view = cx.read(|cx| workspace.read(cx).session_view().clone());
    let composer = cx.read(|cx| view.read(cx).composer().clone());
    cx.update(|cx| {
        view.update(cx, |view, cx| {
            view.set_draft_model("gemini-3.1-pro-preview".into(), None, cx)
        });
        composer.update(cx, |composer, cx| {
            composer.attach_image(
                crate::composer::Attached::new(
                    gpui_kit::ImageFormat::Gif,
                    GIF.to_vec(),
                    Some("dot.gif".into()),
                ),
                cx,
            )
        });
    });
    let refusal = cx.read(|cx| composer.read(cx).image_refusal());
    assert!(
        refusal.as_deref().is_some_and(|why| why.contains("GIF")),
        "{refusal:?}"
    );
    act(cx, window, |window, cx| window.input("What is this?", cx));
    act(cx, window, |window, cx| window.press("enter", cx));
    // The composer keeps the unsent text and image for editing.
    assert_eq!(open_title(&workspace, cx), None);
    assert_eq!(composer_text(&workspace, cx), "What is this?");
    assert_eq!(cx.read(|cx| composer.read(cx).images().len()), 1);
    // Switching to a model that accepts GIFs clears the warning.
    cx.update(|cx| {
        view.update(cx, |view, cx| {
            view.set_draft_model("claude-opus-5-5".into(), None, cx)
        })
    });
    assert_eq!(cx.read(|cx| composer.read(cx).image_refusal()), None);
}

#[test]
fn image_files_are_known_by_their_extension() {
    use crate::composer::image_format;
    use std::path::Path;
    assert_eq!(
        image_format(Path::new("a/shot.PNG")),
        Some(gpui_kit::ImageFormat::Png)
    );
    assert_eq!(
        image_format(Path::new("photo.jpeg")),
        Some(gpui_kit::ImageFormat::Jpeg)
    );
    assert_eq!(image_format(Path::new("notes.md")), None);
    assert_eq!(image_format(Path::new("Makefile")), None);
}

#[gpui_kit::test]
fn at_mentions_a_file_of_the_agents_folder_as_a_token(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().to_path_buf();
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(root.join("src/parse.rs"), "").unwrap();
    std::fs::write(root.join("src/main.rs"), "").unwrap();
    std::fs::write(root.join("README.md"), "").unwrap();
    let (_, window, workspace) = start(cx);
    let view = cx.read(|cx| workspace.read(cx).session_view().clone());
    cx.update(|cx| view.update(cx, |view, cx| view.set_draft_folder(root.clone(), cx)));
    let composer = cx.read(|cx| view.read(cx).composer().clone());
    act(cx, window, |window, cx| window.input("Look at @par", cx));
    // The menu offers files once the background directory scan finishes.
    crate::testing::wait_until(cx, "the files", |cx| {
        cx.read(|cx| composer.read(cx).menu().is_some())
    });
    let (kind, first) = cx.read(|cx| {
        let menu = composer.read(cx).menu().unwrap();
        (menu.kind, menu.items[0].insert.clone())
    });
    assert_eq!(kind, crate::composer::MenuKind::Mention);
    assert_eq!(first, "src/parse.rs");
    act(cx, window, |window, cx| window.press("enter", cx));
    // The token shows the file name and expands to its path when sent.
    let (tokens, text) = cx.read(|cx| {
        let composer = composer.read(cx);
        (
            composer.textarea().read(cx).tokens().len(),
            composer.expanded_text(cx),
        )
    });
    assert_eq!(tokens, 1);
    assert_eq!(text, "Look at src/parse.rs ");
    // Chat mode doesn't offer file mentions.
    cx.update(|cx| {
        view.update(cx, |view, cx| {
            view.set_draft_mode(crate::backend::Mode::Chat, cx)
        })
    });
    act(cx, window, |window, cx| window.input("and @mai", cx));
    cx.run_until_parked();
    assert!(cx.read(|cx| composer.read(cx).menu().is_none()));
}

/// Checks that Enter and Tab use the current query when the user types
/// faster than the background search. The previous result may still be
/// visible but neither key should select it.
#[gpui_kit::test]
fn a_fast_enter_or_tab_chooses_the_file_for_what_is_typed_now(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(folder.path().join("src")).unwrap();
    for name in ["main.rs", "parse.rs"] {
        std::fs::write(folder.path().join("src").join(name), "").unwrap();
    }
    let (_, window, workspace) = start(cx);
    let view = cx.read(|cx| workspace.read(cx).session_view().clone());
    view.update(cx, |view, cx| {
        view.set_draft_folder(folder.path().into(), cx)
    });
    let composer = cx.read(|cx| view.read(cx).composer().clone());
    let sent: Rc<RefCell<Vec<String>>> = Rc::default();
    let _subscription = cx.update(|cx| {
        let sent = sent.clone();
        cx.subscribe(&composer, move |_, event, _| {
            if let ComposerEvent::Submit(outgoing) = event {
                sent.borrow_mut().push(outgoing.text.clone());
            }
        })
    });
    let first = |cx: &mut TestAppContext| {
        cx.read(|cx| {
            composer
                .read(cx)
                .menu()
                .and_then(|menu| menu.items.first().map(|item| item.insert.clone()))
        })
    };
    for key in ["enter", "tab"] {
        act(cx, window, |window, cx| window.input("See @ma", cx));
        crate::testing::wait_until(cx, "the first query", |cx| first(cx).is_some());
        // Press the key before the background search replaces the previous
        // results.
        cx.update_window(window, |_, window, cx| {
            window.press("backspace", cx);
            window.press("backspace", cx);
            window.input("pa", cx);
        })
        .unwrap();
        assert_eq!(first(cx).as_deref(), Some("src/main.rs"));
        cx.update_window(window, |_, window, cx| window.press(key, cx))
            .unwrap();
        cx.run_until_parked();
        let text = cx.read(|cx| composer.read(cx).expanded_text(cx));
        assert_eq!(text, "See src/parse.rs ", "{key}");
        assert!(sent.borrow().is_empty(), "{key} sent {:?}", sent.borrow());
        act(cx, window, |window, cx| {
            composer.update(cx, |composer, cx| composer.set_text("", window, cx))
        });
    }
}

/// Checks that Studio ranks files for an @-mention off the UI thread. The
/// previous results stay visible until the ranking for the latest query
/// arrives.
#[gpui_kit::test]
fn an_at_mentions_files_are_ranked_off_the_ui_thread_latest_first(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().to_path_buf();
    std::fs::create_dir_all(root.join("src")).unwrap();
    for file in ["src/main.rs", "src/parse.rs", "README.md"] {
        std::fs::write(root.join(file), "").unwrap();
    }
    let (_, window, workspace) = start(cx);
    let view = cx.read(|cx| workspace.read(cx).session_view().clone());
    cx.update(|cx| view.update(cx, |view, cx| view.set_draft_folder(root.clone(), cx)));
    let composer = cx.read(|cx| view.read(cx).composer().clone());
    act(cx, window, |window, cx| window.input("see @ma", cx));
    crate::testing::wait_until(cx, "the files", |cx| {
        cx.read(|cx| composer.read(cx).menu().is_some())
    });
    let first = |cx: &mut TestAppContext| {
        cx.read(|cx| {
            composer
                .read(cx)
                .menu()
                .map(|menu| (menu.items[0].insert.clone(), menu.range.clone()))
        })
    };
    assert_eq!(first(cx), Some(("src/main.rs".to_string(), 4..7)));
    // Make two changes before the background task runs.
    cx.update_window(window, |_, window, cx| {
        window.press("backspace", cx);
        window.press("backspace", cx);
        window.input("pa", cx);
    })
    .unwrap();
    assert_eq!(first(cx), Some(("src/main.rs".to_string(), 4..7)));
    cx.run_until_parked();
    assert_eq!(first(cx), Some(("src/parse.rs".to_string(), 4..7)));
}

/// Checks that a weak match such as `@here` for `heart-pulse.svg` leaves
/// Enter and Shift+Enter available for sending and inserting a line break.
/// Tab accepts the file. Enter also accepts it after the user moves within
/// the list.
#[gpui_kit::test]
fn a_weak_file_match_leaves_enter_to_send(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().to_path_buf();
    std::fs::create_dir_all(root.join("icons")).unwrap();
    for file in ["icons/heart-pulse.svg", "README.md"] {
        std::fs::write(root.join(file), "").unwrap();
    }
    let (_, window, workspace) = start(cx);
    let view = cx.read(|cx| workspace.read(cx).session_view().clone());
    cx.update(|cx| view.update(cx, |view, cx| view.set_draft_folder(root.clone(), cx)));
    let composer = cx.read(|cx| view.read(cx).composer().clone());
    let sent: Rc<RefCell<Vec<String>>> = Rc::default();
    let _subscription = cx.update(|cx| {
        let sent = sent.clone();
        cx.subscribe(&composer, move |_, event, _| {
            if let ComposerEvent::Submit(outgoing) = event {
                sent.borrow_mut().push(outgoing.text.clone());
            }
        })
    });
    let menu = |cx: &mut TestAppContext| {
        cx.read(|cx| {
            composer
                .read(cx)
                .menu()
                .map(|menu| (menu.items[0].insert.clone(), menu.takes_enter))
        })
    };
    act(cx, window, |window, cx| window.input("Ping @here", cx));
    crate::testing::wait_until(cx, "the files", |cx| menu(cx).is_some());
    assert_eq!(menu(cx), Some(("icons/heart-pulse.svg".to_string(), false)));
    act(cx, window, |window, cx| window.press("shift-enter", cx));
    assert_eq!(composer_text(&workspace, cx), "Ping @here\n");
    act(cx, window, |window, cx| window.press("backspace", cx));
    crate::testing::wait_until(cx, "the files", |cx| menu(cx).is_some());
    act(cx, window, |window, cx| window.press("enter", cx));
    assert_eq!(*sent.borrow(), ["Ping @here"]);
    act(cx, window, |window, cx| window.input("Look at @here", cx));
    crate::testing::wait_until(cx, "the files", |cx| menu(cx).is_some());
    act(cx, window, |window, cx| window.press("down", cx));
    act(cx, window, |window, cx| window.press("up", cx));
    act(cx, window, |window, cx| window.press("enter", cx));
    assert_eq!(sent.borrow().len(), 1);
    assert!(
        cx.read(|cx| composer.read(cx).expanded_text(cx))
            .contains("icons/heart-pulse.svg")
    );
}

/// Checks that the composer shows folders to distinguish files with the same
/// name. It sends paths containing spaces to the model in backticks.
#[gpui_kit::test]
fn a_mentions_token_tells_files_of_one_name_apart(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().to_path_buf();
    for dir in ["src/a", "src/b", "docs"] {
        std::fs::create_dir_all(root.join(dir)).unwrap();
    }
    for file in ["src/a/mod.rs", "src/b/mod.rs", "docs/my notes.md"] {
        std::fs::write(root.join(file), "").unwrap();
    }
    let (_, window, workspace) = start(cx);
    let view = cx.read(|cx| workspace.read(cx).session_view().clone());
    cx.update(|cx| view.update(cx, |view, cx| view.set_draft_folder(root.clone(), cx)));
    let composer = cx.read(|cx| view.read(cx).composer().clone());
    let has_menu = |cx: &mut TestAppContext| cx.read(|cx| composer.read(cx).menu().is_some());
    act(cx, window, |window, cx| window.input("See @a/mod", cx));
    crate::testing::wait_until(cx, "the files", has_menu);
    act(cx, window, |window, cx| window.press("enter", cx));
    act(cx, window, |window, cx| window.input("and (@notes", cx));
    crate::testing::wait_until(cx, "the files", has_menu);
    act(cx, window, |window, cx| window.press("enter", cx));
    let (labels, text) = cx.read(|cx| {
        let composer = composer.read(cx);
        let labels: Vec<String> = composer
            .textarea()
            .read(cx)
            .tokens()
            .iter()
            .map(|span| span.token().label().to_string())
            .collect();
        (labels, composer.expanded_text(cx))
    });
    assert_eq!(labels, ["a/mod.rs", "my notes.md"]);
    assert_eq!(text, "See src/a/mod.rs and (`docs/my notes.md` ");
}

/// Checks that the first `@` starts a background directory scan. The menu
/// shows progress until it can list the files.
#[gpui_kit::test]
fn the_first_at_says_the_files_are_being_listed(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().to_path_buf();
    std::fs::write(root.join("README.md"), "").unwrap();
    let (_, window, workspace) = start(cx);
    let view = cx.read(|cx| workspace.read(cx).session_view().clone());
    cx.update(|cx| view.update(cx, |view, cx| view.set_draft_folder(root.clone(), cx)));
    let composer = cx.read(|cx| view.read(cx).composer().clone());
    let menu = |cx: &mut TestAppContext| {
        cx.read(|cx| {
            composer
                .read(cx)
                .menu()
                .map(|menu| (menu.note.clone(), menu.items.len()))
        })
    };
    cx.update_window(window, |_, window, cx| window.input("See @", cx))
        .unwrap();
    assert_eq!(menu(cx), Some((Some("Listing files…".into()), 0)));
    // During the scan, Enter sends the text as typed and Tab selects
    // nothing.
    let takes_enter = cx.read(|cx| composer.read(cx).menu().map(|menu| menu.takes_enter));
    assert_eq!(takes_enter, Some(false));
    crate::testing::wait_until(cx, "the files", |cx| {
        menu(cx).is_some_and(|(note, items)| note.is_none() && items == 1)
    });
}

/// Checks that Branch from here works even if Studio hasn't opened the
/// session.
#[gpui_kit::test]
fn branch_from_here_accepts_a_closed_session(cx: &mut TestAppContext) {
    let (_, window, workspace) = start(cx);
    let heard = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    cx.update(|cx| {
        let sidebar = workspace.read(cx).sidebar().clone();
        let heard = heard.clone();
        cx.subscribe(
            &sidebar,
            move |_, event: &crate::sidebar::SidebarEvent, _| {
                heard.borrow_mut().push(event.clone())
            },
        )
        .detach();
    });
    let row = row_of(&workspace, "Split the engine out of main.rs", cx);
    act(cx, window, |window, cx| {
        window.right_click(("row", row), cx)
    });
    act(cx, window, |window, cx| {
        let branch = window.within("popup-menu").find(2usize);
        assert_eq!(branch.label(), Some("Branch from here"));
        window.within("popup-menu").click(2usize, cx);
    });
    assert!(
        heard
            .borrow()
            .iter()
            .any(|event| matches!(event, crate::sidebar::SidebarEvent::Branch(_))),
        "{:?}",
        heard.borrow()
    );
}

/// Checks that right-clicking the composer opens the kit's themed menu with
/// the text field's actions. The menu looks the same across platforms.
#[gpui_kit::test]
fn the_composer_menu_is_the_drawn_one(cx: &mut TestAppContext) {
    use gpui_kit::component::input::ContextMenuStyle;

    let (_, window, _) = start(cx);
    assert_eq!(
        cx.read(ContextMenuStyle::app_default),
        Some(ContextMenuStyle::Drawn)
    );
    act(cx, window, |window, cx| window.input("Some words", cx));
    act(cx, window, |window, cx| {
        window.right_click("composer-field", cx)
    });
    act(cx, window, |window, _| {
        assert!(
            window.try_find("popup-menu").is_some(),
            "the drawn menu opened"
        );
        let labels: Vec<String> = (0..12usize)
            .filter_map(|ix| window.within("popup-menu").try_find(ix))
            .filter_map(|item| item.label().map(str::to_string))
            .collect();
        assert!(labels.iter().any(|label| label == "Paste"), "{labels:?}");
    });
}

/// Starts Studio with sample sessions, an OpenRouter group listing Kimi K3,
/// and the supplied OpenRouter catalog.
fn start_with_openrouter(
    cx: &mut TestAppContext,
    catalog: crate::backend::Catalog,
) -> (Arc<FakeBackend>, AnyWindowHandle, Entity<Workspace>) {
    use crate::backend::{ModelChoice, ModelChoices, ModelGroup};
    let choice = |name: &str, alias: &str, billing: &str| ModelChoice {
        name: name.into(),
        alias: alias.into(),
        billing: Some(billing.into()),
    };
    let backend = FakeBackend::sample("/arko", SystemTime::now())
        .with_models(ModelChoices {
            groups: vec![
                ModelGroup {
                    name: "Anthropic · API".into(),
                    needs: None,
                    models: vec![choice("claude-opus-5-5", "opus", "API, $4/$20")],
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
        })
        .with_catalog(catalog);
    let backend = Arc::new(backend);
    cx.update(|cx| crate::init(Startup::for_tests(backend.clone()), cx));
    let (window, workspace) = open(cx, 1300.);
    (backend, window, workspace)
}

/// Types `text` into the model list's search field.
fn find_model(
    workspace: &Entity<Workspace>,
    window: AnyWindowHandle,
    text: &str,
    cx: &mut TestAppContext,
) {
    let filter = cx.read(|cx| {
        workspace
            .read(cx)
            .session_view()
            .read(cx)
            .model_filter()
            .clone()
    });
    let text = text.to_string();
    act(cx, window, |window, cx| {
        filter.update(cx, |filter, cx| {
            filter.set_value(text, window, cx);
            cx.notify();
        })
    });
}

fn draft_model(workspace: &Entity<Workspace>, cx: &mut TestAppContext) -> Option<String> {
    cx.read(|cx| {
        workspace
            .read(cx)
            .session_view()
            .read(cx)
            .draft()
            .model
            .clone()
    })
}

/// Checks that the gear beside the OpenRouter heading opens Models &
/// accounts and focuses the first row of the OpenRouter group.
#[gpui_kit::test]
fn the_openrouter_gear_opens_its_settings(cx: &mut TestAppContext) {
    let (_, window, workspace) =
        start_with_openrouter(cx, crate::backend::sample_catalog(SystemTime::now()));
    act(cx, window, |window, cx| window.click("mode-model", cx));
    act(cx, window, |window, cx| {
        assert!(window.try_find(("model-group-settings", 0usize)).is_none());
        window.click(("model-group-settings", 1usize), cx)
    });
    let settings = cx.read(|cx| workspace.read(cx).settings().unwrap().clone());
    let (page, target, focus) = cx.read(|cx| {
        let accounts = settings.read(cx).accounts().read(cx);
        (
            settings.read(cx).page(),
            accounts.target(),
            accounts.focus_of("openrouter-settings").unwrap(),
        )
    });
    assert_eq!(page, crate::settings_page::ACCOUNTS_PAGE);
    assert_eq!(target, Some("openrouter-settings"));
    act(cx, window, |window, _| {
        assert!(focus.is_focused(window));
        assert!(window.try_find("account-openrouter-settings").is_some());
    });
}

/// Checks that an OpenRouter row's tooltip and accessible name include the
/// context window and prices. Search also finds catalog models missing from
/// the group.
#[gpui_kit::test]
fn a_search_finds_openrouter_models_in_the_catalog(cx: &mut TestAppContext) {
    let (_, window, workspace) =
        start_with_openrouter(cx, crate::backend::sample_catalog(SystemTime::now()));
    act(cx, window, |window, cx| window.click("mode-model", cx));
    act(cx, window, |window, _| {
        assert_eq!(
            window.find("model-1-0").label(),
            Some(
                "Kimi K3, OpenRouter API. 262k context, $0.60 in and $2.50 out per million tokens"
            )
        );
        assert_eq!(
            window.find("model-browse").label(),
            Some("All OpenRouter models")
        );
        assert!(window.try_find("model-found-0").is_none());
    });
    find_model(&workspace, window, "glm", cx);
    act(cx, window, |window, cx| {
        assert!(window.try_find("model-found-1").is_none());
        assert!(window.try_find("model-see-all").is_none());
        window.click("model-found-0", cx)
    });
    assert_eq!(
        draft_model(&workspace, cx).as_deref(),
        Some("openrouter:z-ai/glm-5")
    );
}

/// Checks that a search with more than five OpenRouter matches shows five
/// results and a See all option. See all opens the catalog with the search
/// applied. All OpenRouter models… also opens the catalog.
#[gpui_kit::test]
fn see_all_and_all_openrouter_models_open_the_catalog(cx: &mut TestAppContext) {
    use crate::backend::{Catalog, Listed};
    let catalog = Catalog {
        models: (1..=12)
            .map(|n| Listed {
                name: format!("openrouter:vendor/model-{n}"),
                label: format!("Model {n}"),
                context: Some(128_000),
                input_price: Some(1.),
                output_price: Some(2.),
                zone: None,
            })
            .collect(),
        fetched: Some(SystemTime::now()),
        problem: None,
    };
    let (_, window, workspace) = start_with_openrouter(cx, catalog);
    act(cx, window, |window, cx| window.click("mode-model", cx));
    find_model(&workspace, window, "model", cx);
    act(cx, window, |window, cx| {
        assert!(window.try_find("model-found-4").is_some());
        assert!(window.try_find("model-found-5").is_none());
        assert!(window.try_find("model-browse").is_none());
        assert_eq!(
            window.find("model-see-all").label(),
            Some("See all 12 OpenRouter models found")
        );
        window.click("model-see-all", cx)
    });
    act(cx, window, |window, cx| {
        assert!(window.has_active_dialog(cx));
        assert!(window.try_find("openrouter-browser").is_some());
    });
    // The catalog keeps all twelve matches. Enter selects the first.
    act(cx, window, |window, cx| window.press("enter", cx));
    assert_eq!(
        draft_model(&workspace, cx).as_deref(),
        Some("openrouter:vendor/model-1")
    );
    act(cx, window, |window, cx| {
        assert!(!window.has_active_dialog(cx))
    });

    find_model(&workspace, window, "", cx);
    act(cx, window, |window, cx| window.click("mode-model", cx));
    act(cx, window, |window, cx| window.click("model-browse", cx));
    act(cx, window, |window, cx| {
        window.press("down", cx);
        window.press("enter", cx);
    });
    assert_eq!(
        draft_model(&workspace, cx).as_deref(),
        Some("openrouter:vendor/model-2")
    );
}

/// Without OpenRouter's key, its group and the catalog it opens are dimmed.
/// Each row says what it needs to screen readers and can't be chosen.
#[gpui_kit::test]
fn openrouter_models_without_the_key_say_what_they_need(cx: &mut TestAppContext) {
    use crate::backend::{ModelChoice, ModelChoices, ModelGroup};
    use gpui_kit::base::test_support::snapshots;
    let backend = FakeBackend::sample("/arko", SystemTime::now())
        .with_models(ModelChoices {
            groups: vec![ModelGroup {
                name: "OpenRouter · API".into(),
                needs: Some("OPENROUTER_API_KEY".into()),
                models: vec![ModelChoice {
                    name: "openrouter:moonshotai/kimi-k3".into(),
                    alias: String::new(),
                    billing: Some("API".into()),
                }],
                openai_auth: None,
                way: Some("OpenRouter API"),
            }],
            ..ModelChoices::default()
        })
        .with_catalog(crate::backend::sample_catalog(SystemTime::now()));
    cx.update(|cx| crate::init(Startup::for_tests(Arc::new(backend)), cx));
    let (window, workspace) = open(cx, 1300.);
    act(cx, window, |window, cx| window.click("mode-model", cx));
    act(cx, window, |window, cx| {
        assert_eq!(
            window.find("model-browse").label(),
            Some("All OpenRouter models, needs OPENROUTER_API_KEY")
        );
        window.click("model-browse", cx)
    });
    act(cx, window, |window, cx| {
        assert!(window.try_find("openrouter-browser").is_some());
        let browser = gpui_kit::ElementId::Name("openrouter-browser".into());
        let rows: Vec<_> = snapshots(window)
            .into_iter()
            .filter(|element| element.path().contains(&browser))
            .filter_map(|element| element.label().map(str::to_string))
            .filter(|label| label.starts_with("Kimi K3, "))
            .collect();
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert!(
            rows[0].ends_with(", needs OPENROUTER_API_KEY"),
            "{}",
            rows[0]
        );
        window.press("enter", cx);
    });
    assert_eq!(draft_model(&workspace, cx), None);
}

/// Checks that opening the model list fetches the OpenRouter catalog only
/// when Arko's cached copy is stale.
#[gpui_kit::test]
fn opening_the_model_list_refreshes_a_stale_catalog(cx: &mut TestAppContext) {
    let mut catalog = crate::backend::sample_catalog(SystemTime::now());
    catalog.fetched = Some(SystemTime::now() - std::time::Duration::from_secs(3600));
    let (backend, window, _) = start_with_openrouter(cx, catalog);
    assert_eq!(backend.catalog_fetches(), 0);
    act(cx, window, |window, cx| window.click("mode-model", cx));
    assert_eq!(backend.catalog_fetches(), 1);
    act(cx, window, |window, cx| window.press("escape", cx));
    act(cx, window, |window, cx| window.click("mode-model", cx));
    assert_eq!(backend.catalog_fetches(), 1, "fresh now");
}

fn session_view(
    workspace: &Entity<Workspace>,
    cx: &mut TestAppContext,
) -> Entity<crate::session_view::SessionView> {
    cx.read(|cx| workspace.read(cx).session_view().clone())
}

/// Checks which effort the model list marks for a new session. An explicit
/// choice wins. Otherwise Studio uses the model's last effort, the value in
/// Settings, or `xhigh` in that order. Studio adjusts the result to a level
/// the model supports.
#[gpui_kit::test]
fn the_effort_row_marks_the_effort_a_session_would_use(cx: &mut TestAppContext) {
    use crate::session_view::{EffortFrom, fit_effort};
    let backend = FakeBackend::sample("/arko", SystemTime::now())
        .with_last_effort("claude-sonnet-5-5", "medium");
    cx.update(|cx| crate::init(Startup::for_tests(Arc::new(backend)), cx));
    let (window, workspace) = open(cx, 1300.);
    let view = session_view(&workspace, cx);
    let effort =
        |model: &str, cx: &mut TestAppContext| cx.read(|cx| view.read(cx).effort_for(model, cx));
    act(cx, window, |window, cx| window.click("mode-model", cx));
    assert_eq!(
        effort("claude-opus-5-5", cx),
        Some(("xhigh".to_string(), EffortFrom::Default))
    );
    // The accessible name includes the selected effort and its source.
    act(cx, window, |window, _| {
        assert_eq!(window.find("effort-xhigh").label(), Some("xhigh, default"));
        assert_eq!(window.find("effort-high").label(), Some("high"));
    });
    act(cx, window, |window, cx| window.click("model-0-1", cx));
    assert_eq!(
        effort("claude-sonnet-5-5", cx),
        Some(("medium".to_string(), EffortFrom::LastUsed))
    );
    cx.update(|cx| prefs::update(cx, |prefs| prefs.new_sessions.effort = Some("high".into())));
    assert_eq!(
        effort("claude-opus-5-5", cx),
        Some(("high".to_string(), EffortFrom::Settings))
    );
    assert_eq!(
        effort("claude-sonnet-5-5", cx),
        Some(("medium".to_string(), EffortFrom::LastUsed))
    );
    // Choosing an effort closes the list.
    act(cx, window, |window, cx| window.click("effort-low", cx));
    assert_eq!(
        effort("claude-sonnet-5-5", cx),
        Some(("low".to_string(), EffortFrom::Chosen))
    );
    act(cx, window, |window, cx| window.click("mode-model", cx));
    act(cx, window, |window, cx| {
        assert_eq!(window.find("effort-low").label(), Some("low, chosen"));
        window.press("escape", cx);
    });
    act(cx, window, |window, _| {
        assert!(window.try_find("model-list").is_none());
    });
    // If the requested effort is unavailable, use the highest supported
    // level below it or the first option if there is no lower level.
    let efforts = ["low", "medium", "high"].map(String::from);
    assert_eq!(fit_effort(&efforts, "xhigh").as_deref(), Some("high"));
    assert_eq!(fit_effort(&efforts, "medium").as_deref(), Some("medium"));
    let gemini_pro = ["low", "high"].map(String::from);
    assert_eq!(fit_effort(&gemini_pro, "medium").as_deref(), Some("low"));
}

/// Checks that new sessions use the effort shown in the list even without an
/// explicit choice. Selecting a model without effort options closes the list
/// immediately.
#[gpui_kit::test]
fn a_new_session_starts_with_the_effort_shown(cx: &mut TestAppContext) {
    use crate::backend::{ModelChoice, ModelChoices, ModelGroup};
    let backend = FakeBackend::sample("/arko", SystemTime::now())
        .with_models(ModelChoices {
            groups: vec![ModelGroup {
                name: "Anthropic · API".into(),
                needs: None,
                models: vec![
                    ModelChoice {
                        name: "claude-opus-5-5".into(),
                        alias: "opus".into(),
                        billing: None,
                    },
                    ModelChoice {
                        name: "local-model".into(),
                        alias: String::new(),
                        billing: None,
                    },
                ],
                openai_auth: None,
                way: Some("Anthropic API"),
            }],
            default: Some("claude-opus-5-5".into()),
            ..ModelChoices::default()
        })
        .with_last_effort("claude-opus-5-5", "high");
    let backend = Arc::new(backend);
    cx.update(|cx| crate::init(Startup::for_tests(backend.clone()), cx));
    let (window, workspace) = open(cx, 1300.);
    // Esc after model selection keeps the highlighted effort.
    act(cx, window, |window, cx| window.click("mode-model", cx));
    act(cx, window, |window, cx| window.click("model-0-0", cx));
    act(cx, window, |window, cx| window.press("escape", cx));
    act(cx, window, |window, cx| window.input("Hello", cx));
    act(cx, window, |window, cx| window.press("enter", cx));
    let started = backend.new_sessions();
    assert_eq!(started.len(), 1);
    assert_eq!(started[0].model.as_deref(), Some("claude-opus-5-5"));
    assert_eq!(started[0].effort.as_deref(), Some("high"));
    act(cx, window, |window, cx| window.press("secondary-n", cx));
    act(cx, window, |window, cx| window.click("mode-model", cx));
    act(cx, window, |window, cx| window.click("model-0-1", cx));
    act(cx, window, |window, _| {
        assert!(window.try_find("model-list").is_none());
    });
    assert_eq!(draft_model(&workspace, cx).as_deref(), Some("local-model"));
}

/// Checks that a listed OpenRouter model is searchable by the display name
/// from OpenRouter. Matching the catalog entry as well doesn't duplicate the
/// row.
#[gpui_kit::test]
fn a_listed_openrouter_model_is_found_by_its_shown_name(cx: &mut TestAppContext) {
    use crate::backend::{Catalog, Listed, ModelChoice, ModelChoices, ModelGroup};
    let catalog = Catalog {
        models: vec![Listed {
            name: "openrouter:vendor/model-123".into(),
            label: "Useful Coder".into(),
            context: Some(128_000),
            input_price: Some(1.),
            output_price: Some(2.),
            zone: None,
        }],
        fetched: Some(SystemTime::now()),
        problem: None,
    };
    let backend = FakeBackend::sample("/arko", SystemTime::now())
        .with_models(ModelChoices {
            groups: vec![ModelGroup {
                name: "OpenRouter · API".into(),
                needs: None,
                models: vec![ModelChoice {
                    name: "openrouter:vendor/model-123".into(),
                    alias: String::new(),
                    billing: None,
                }],
                openai_auth: None,
                way: Some("OpenRouter API"),
            }],
            ..ModelChoices::default()
        })
        .with_catalog(catalog);
    cx.update(|cx| crate::init(Startup::for_tests(Arc::new(backend)), cx));
    let (window, workspace) = open(cx, 1300.);
    act(cx, window, |window, cx| window.click("mode-model", cx));
    find_model(&workspace, window, "useful", cx);
    act(cx, window, |window, _| {
        assert!(window.try_find("model-0-0").is_some());
        assert!(window.try_find("model-found-0").is_none());
    });
}

/// Checks that Studio reloads the selected model's last effort when the
/// list opens and after starting a session. The next new session reflects
/// changes made here or elsewhere.
#[gpui_kit::test]
fn the_last_used_effort_is_read_again(cx: &mut TestAppContext) {
    use crate::session_view::EffortFrom;
    let (backend, window, workspace) = start(cx);
    let view = session_view(&workspace, cx);
    let effort =
        |cx: &mut TestAppContext| cx.read(|cx| view.read(cx).effort_for("claude-opus-5-5", cx));
    act(cx, window, |window, cx| window.click("mode-model", cx));
    assert_eq!(effort(cx), Some(("xhigh".to_string(), EffortFrom::Default)));
    act(cx, window, |window, cx| window.press("escape", cx));
    // Simulate another session using Opus at low effort.
    backend.set_last_effort("claude-opus-5-5", "low");
    act(cx, window, |window, cx| window.click("mode-model", cx));
    assert_eq!(effort(cx), Some(("low".to_string(), EffortFrom::LastUsed)));
    act(cx, window, |window, cx| window.press("escape", cx));
    // Start a session with Opus at high effort in this window, then open a
    // new one.
    act(cx, window, |window, cx| window.input("Hello", cx));
    act(cx, window, |window, cx| window.press("enter", cx));
    backend.set_last_effort("claude-opus-5-5", "high");
    act(cx, window, |window, cx| window.press("secondary-n", cx));
    assert_eq!(
        cx.read(|cx| view.read(cx).chip_label(cx)),
        "Agent · Opus 5.5 · high"
    );
}

/// Checks that Studio builds an open session's model list once per change in
/// the reported models rather than on every redraw. It runs the lookup off
/// the UI thread because it may invoke `claude`.
#[gpui_kit::test]
fn an_open_sessions_models_are_listed_once_per_status(cx: &mut TestAppContext) {
    let (backend, window, workspace) = start(cx);
    open_row(window, &workspace, "Split the engine out of main.rs", cx);
    let session = cx.read(|cx| {
        workspace
            .read(cx)
            .session_view()
            .read(cx)
            .live_session()
            .unwrap()
            .clone()
    });
    let status = |main: &str| arko::remote::Reading {
        models: arko::remote::Models {
            main: main.into(),
            workers: main.into(),
            reachable: vec!["anthropic".into()],
            has_workers: true,
            ..arko::remote::Models::default()
        },
        ..arko::remote::Reading::default()
    };
    session.update(cx, |session, cx| {
        session.set_status(status("claude-opus-5-5"), Default::default(), cx)
    });
    act(cx, window, |window, cx| window.click("mode-model", cx));
    assert_eq!(backend.session_menus(), 1);
    act(cx, window, |window, _| {
        assert!(window.try_find("model-0-0").is_some());
    });
    for _ in 0..3 {
        act(cx, window, |window, _| window.refresh());
    }
    act(cx, window, |window, cx| window.press("escape", cx));
    act(cx, window, |window, cx| window.click("mode-model", cx));
    assert_eq!(backend.session_menus(), 1, "drawing lists nothing");
    session.update(cx, |session, cx| {
        session.set_status(status("claude-sonnet-5-5"), Default::default(), cx)
    });
    act(cx, window, |_, _| {});
    assert_eq!(backend.session_menus(), 2, "a new status lists them again");
}

/// Shows a session that queues input. The conversation started on Opus 5.5
/// at high effort and the workers use Sonnet 5.5.
fn started_session(
    cx: &mut TestAppContext,
) -> (
    AnyWindowHandle,
    Entity<Workspace>,
    Entity<crate::live::LiveSession>,
) {
    started_session_on(cx, FakeBackend::sample("/arko", SystemTime::now()))
}

fn started_session_on(
    cx: &mut TestAppContext,
    backend: FakeBackend,
) -> (
    AnyWindowHandle,
    Entity<Workspace>,
    Entity<crate::live::LiveSession>,
) {
    cx.update(|cx| crate::init(Startup::for_tests(Arc::new(backend)), cx));
    let (window, workspace) = open(cx, 1300.);
    let session = cx.new(|cx| crate::live::LiveSession::for_tests("s1", cx));
    session.update(cx, |session, cx| {
        session.set_status(started_reading(), Default::default(), cx)
    });
    act(cx, window, |window, cx| {
        workspace.update(cx, |workspace, cx| {
            workspace.show_session(session.clone(), window, cx)
        })
    });
    (window, workspace, session)
}

fn started_reading() -> arko::remote::Reading {
    arko::remote::Reading {
        models: arko::remote::Models {
            main: "claude-opus-5-5".into(),
            main_effort: "high".into(),
            conversation: "claude-opus-5-5".into(),
            conversation_effort: "high".into(),
            workers: "claude-sonnet-5-5".into(),
            workers_effort: "high".into(),
            started: true,
            reachable: vec!["anthropic".into()],
            has_workers: true,
            ..arko::remote::Models::default()
        },
        ..arko::remote::Reading::default()
    }
}

/// Returns the message text for each queued command.
pub(crate) fn sent(
    session: &Entity<crate::live::LiveSession>,
    cx: &mut TestAppContext,
) -> Vec<String> {
    cx.read(|cx| {
        session
            .read(cx)
            .queued()
            .iter()
            .filter_map(|input| match input {
                arko::Input::Message(message) => Some(message.text.clone()),
                _ => None,
            })
            .collect()
    })
}

/// Returns the ID of the first model row whose accessible name starts with
/// `spoken`.
fn model_row(
    window: AnyWindowHandle,
    spoken: &str,
    cx: &mut TestAppContext,
) -> gpui_kit::SharedString {
    cx.update_window(window, |_, window, _| {
        (0..8)
            .flat_map(|group| (0..12).map(move |ix| format!("model-{group}-{ix}").into()))
            .find(|id: &gpui_kit::SharedString| {
                window
                    .try_find(id.clone())
                    .is_some_and(|row| row.label().is_some_and(|label| label.starts_with(spoken)))
            })
    })
    .unwrap()
    .unwrap_or_else(|| panic!("no row for {spoken}"))
}

/// Checks that the model list opens on Main agent after a conversation
/// starts. Choosing another model asks for confirmation before starting a
/// new conversation at the effort shown in the dialog. Choosing the current
/// model sends nothing.
#[gpui_kit::test]
fn after_the_start_another_main_model_asks_then_switches(cx: &mut TestAppContext) {
    let (window, workspace, session) = started_session(cx);
    act(cx, window, |window, cx| window.click("mode-model", cx));
    let opus = model_row(window, "Opus 5.5, Anthropic API", cx);
    act(cx, window, |window, cx| window.click(opus.clone(), cx));
    assert!(sent(&session, cx).is_empty(), "its own model");
    act(cx, window, |window, cx| window.click("mode-model", cx));
    find_model(&workspace, window, "sonnet", cx);
    let sonnet = model_row(window, "Sonnet 5.5, Anthropic API", cx);
    act(cx, window, |window, cx| window.click(sonnet.clone(), cx));
    act(cx, window, |window, _| {
        assert!(window.try_find("switch-model").is_some());
        // Sonnet supports the current effort. The accessible name includes
        // both the field label and its value.
        assert_eq!(window.find("switch-effort").label(), Some("Effort, high"));
    });
    assert!(sent(&session, cx).is_empty(), "it asks first");
    act(cx, window, |window, cx| window.click("switch-effort", cx));
    act(cx, window, |window, cx| {
        window.within("popup-menu").click(0usize, cx)
    });
    act(cx, window, |window, _| {
        assert_eq!(window.find("switch-effort").label(), Some("Effort, low"));
    });
    act(cx, window, |window, cx| {
        window.within("dialog").click("ok", cx)
    });
    assert_eq!(sent(&session, cx), ["/model claude-sonnet-5-5 low"]);
}

/// Checks that disabling confirmation lets users switch models or change the
/// current model's effort immediately.
#[gpui_kit::test]
fn told_not_to_ask_a_model_switches_at_once(cx: &mut TestAppContext) {
    let (window, workspace, session) = started_session(cx);
    cx.update(|cx| prefs::update(cx, |prefs| prefs.sessions.ask_before_switch = false));
    act(cx, window, |window, cx| window.click("mode-model", cx));
    find_model(&workspace, window, "sonnet", cx);
    let sonnet = model_row(window, "Sonnet 5.5, Anthropic API", cx);
    act(cx, window, |window, cx| window.click(sonnet.clone(), cx));
    act(cx, window, |window, _| {
        assert!(window.try_find("switch-model").is_none());
    });
    act(cx, window, |window, cx| window.click("mode-model", cx));
    act(cx, window, |window, cx| window.click("effort-low", cx));
    assert_eq!(
        sent(&session, cx),
        ["/model claude-sonnet-5-5", "/model claude-opus-5-5 low"]
    );
}

/// Checks that changing the current model's effort also asks for
/// confirmation and names the new effort. Cancel sends nothing. “Don't ask
/// again” takes effect only on Switch.
#[gpui_kit::test]
fn another_effort_after_the_start_asks_too(cx: &mut TestAppContext) {
    let (window, _, session) = started_session(cx);
    act(cx, window, |window, cx| window.click("mode-model", cx));
    act(cx, window, |window, cx| window.click("effort-high", cx));
    assert!(sent(&session, cx).is_empty(), "the effort it runs at");
    act(cx, window, |window, cx| window.click("mode-model", cx));
    act(cx, window, |window, cx| window.click("effort-low", cx));
    act(cx, window, |window, cx| {
        assert!(window.try_find("switch-model").is_some());
        assert!(window.try_find("switch-effort").is_none(), "chosen already");
        window.within("dialog").click("cancel", cx);
    });
    assert!(sent(&session, cx).is_empty());
    act(cx, window, |window, cx| window.click("mode-model", cx));
    act(cx, window, |window, cx| window.click("effort-low", cx));
    act(cx, window, |window, cx| window.click("dont-ask-switch", cx));
    act(cx, window, |window, cx| {
        window.within("dialog").click("ok", cx)
    });
    assert_eq!(sent(&session, cx), ["/model claude-opus-5-5 low"]);
    assert!(!cx.read(|cx| prefs::get(cx).sessions.ask_before_switch));
}

/// Checks that after a conversation starts, switching the list to New
/// workers lets users change the model for future workers.
#[gpui_kit::test]
fn after_the_start_the_new_workers_models_are_a_click_away(cx: &mut TestAppContext) {
    let (window, _, session) = started_session(cx);
    act(cx, window, |window, cx| window.click("mode-model", cx));
    act(cx, window, |window, cx| {
        window.click("model-for-workers", cx)
    });
    let opus = model_row(window, "Opus 5.5, Anthropic API", cx);
    act(cx, window, |window, cx| {
        assert!(window.try_find("effort-high").is_none(), "the main agent's");
        window.click(opus.clone(), cx);
    });
    assert_eq!(sent(&session, cx), ["/model worker claude-opus-5-5"]);
    // Reopening the list returns to Main agent.
    act(cx, window, |window, cx| window.click("mode-model", cx));
    act(cx, window, |window, _| {
        assert!(window.try_find("effort-high").is_some());
    });
}

/// Checks that the main agent's model can't change during a turn.
#[gpui_kit::test]
fn the_main_agents_models_wait_for_the_turn(cx: &mut TestAppContext) {
    let (window, workspace, session) = started_session(cx);
    let working = arko::remote::Activity {
        working: true,
        ..Default::default()
    };
    session.update(cx, |session, cx| {
        session.set_status(started_reading(), working, cx)
    });
    act(cx, window, |window, cx| window.click("mode-model", cx));
    find_model(&workspace, window, "sonnet", cx);
    let sonnet = model_row(window, "Sonnet 5.5, Anthropic API", cx);
    act(cx, window, |window, cx| window.click(sonnet.clone(), cx));
    act(cx, window, |window, _| {
        assert!(window.try_find("switch-model").is_none());
    });
    assert!(sent(&session, cx).is_empty());
}

/// Checks that after `/resume` restores a conversation on another model, the
/// chip shows that model and the conversation's own effort rather than the
/// effort for new conversations.
#[gpui_kit::test]
fn the_chip_names_the_conversations_model(cx: &mut TestAppContext) {
    let (window, workspace, session) = started_session(cx);
    let mut reading = started_reading();
    reading.models.conversation = "claude-sonnet-5-5".into();
    reading.models.conversation_effort = "medium".into();
    session.update(cx, |session, cx| {
        session.set_status(reading, Default::default(), cx)
    });
    act(cx, window, |_, _| {});
    let view = session_view(&workspace, cx);
    let label = cx.read(|cx| view.read(cx).chip_label(cx));
    assert!(label.ends_with("Sonnet 5.5 · medium"), "{label}");
    // Switching back to Opus requires confirmation.
    act(cx, window, |window, cx| window.click("mode-model", cx));
    let opus = model_row(window, "Opus 5.5, Anthropic API", cx);
    act(cx, window, |window, cx| window.click(opus.clone(), cx));
    act(cx, window, |window, _| {
        assert!(window.try_find("switch-model").is_some());
    });
}

/// Checks that the session stays busy while the previous model writes a
/// report for a new conversation. The composer shows Stop. Clicking it
/// interrupts the report and skips it.
#[gpui_kit::test]
fn stop_skips_the_report_of_a_switch(cx: &mut TestAppContext) {
    let (window, _, session) = started_session(cx);
    let reporting = arko::remote::Activity {
        working: true,
        since: Some(crate::figures::now_ms()),
        ..Default::default()
    };
    session.update(cx, |session, cx| {
        session.set_status(started_reading(), reporting, cx)
    });
    act(cx, window, |window, _| {
        assert_eq!(window.find("stop").label(), Some("Stop"));
        assert!(window.try_find("send").is_none());
    });
    act(cx, window, |window, cx| window.click("stop", cx));
    assert!(cx.read(|cx| matches!(
        session.read(cx).queued().as_slice(),
        [arko::Input::Interrupt]
    )));
}

/// Checks that the chip and model list show the resumed conversation's
/// effort even when new conversations use a different one. Selecting the
/// same effort sends nothing. A change requires confirmation. The chip omits
/// the effort if Arko doesn't know it.
#[gpui_kit::test]
fn a_conversation_gone_back_to_keeps_its_own_effort(cx: &mut TestAppContext) {
    let (window, workspace, session) = started_session(cx);
    // Simulate `/resume 1` after conversation 1 used high effort and
    // conversation 2 used low effort.
    let mut reading = started_reading();
    reading.models.main_effort = "low".into();
    session.update(cx, |session, cx| {
        session.set_status(reading.clone(), Default::default(), cx)
    });
    act(cx, window, |_, _| {});
    let view = session_view(&workspace, cx);
    let label = cx.read(|cx| view.read(cx).chip_label(cx));
    assert!(label.ends_with("Opus 5.5 · high"), "{label}");
    act(cx, window, |window, cx| window.click("mode-model", cx));
    act(cx, window, |window, cx| {
        assert_eq!(window.find("effort-high").label(), Some("high, chosen"));
        window.click("effort-high", cx);
    });
    act(cx, window, |window, _| {
        assert!(window.try_find("switch-model").is_none());
    });
    act(cx, window, |window, cx| window.click("mode-model", cx));
    act(cx, window, |window, cx| window.click("effort-low", cx));
    act(cx, window, |window, cx| {
        assert!(window.try_find("switch-model").is_some());
        window.within("dialog").click("cancel", cx);
    });
    assert!(sent(&session, cx).is_empty());
    reading.models.conversation_effort = String::new();
    session.update(cx, |session, cx| {
        session.set_status(reading, Default::default(), cx)
    });
    act(cx, window, |_, _| {});
    let label = cx.read(|cx| view.read(cx).chip_label(cx));
    assert!(label.ends_with("Opus 5.5"), "{label}");
}

/// Returns a fake backend offering Opus 5.5 and Sonnet 5.5 through the
/// Anthropic API for an open session.
fn two_models() -> FakeBackend {
    use crate::backend::{ModelChoice, ModelChoices, ModelGroup};
    let choice = |name: &str, alias: &str| ModelChoice {
        name: name.into(),
        alias: alias.into(),
        billing: None,
    };
    FakeBackend::sample("/arko", SystemTime::now()).with_session_models(ModelChoices {
        groups: vec![ModelGroup {
            name: "Anthropic · API".into(),
            needs: None,
            models: vec![
                choice("claude-opus-5-5", "opus"),
                choice("claude-sonnet-5-5", "sonnet"),
            ],
            openai_auth: None,
            way: Some("Anthropic API"),
        }],
        ..ModelChoices::default()
    })
}

/// Returns whether `id` has keyboard focus.
fn has_keyboard(
    window: AnyWindowHandle,
    id: impl Into<gpui_kit::ElementId>,
    cx: &mut TestAppContext,
) -> bool {
    let id = id.into();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.try_find(id).and_then(|found| found.focused()) == Some(true)
    })
    .unwrap()
}

/// Presses Tab until `id` has keyboard focus.
fn tab_to(window: AnyWindowHandle, id: &'static str, cx: &mut TestAppContext) {
    for _ in 0..40 {
        if has_keyboard(window, id, cx) {
            return;
        }
        act(cx, window, |window, cx| window.press("tab", cx));
    }
    panic!("Tab never reached {id}");
}

/// Checks that Enter selects a model from the list. The switch dialog
/// returns focus to the model chip after Esc, Cancel, or Switch.
#[gpui_kit::test]
fn the_switch_dialog_gives_the_keyboard_back_to_the_chip(cx: &mut TestAppContext) {
    let (window, workspace, session) = started_session_on(cx, two_models());
    let view = session_view(&workspace, cx);
    act(cx, window, |window, cx| {
        view.update(cx, |view, cx| view.focus_composer(window, cx))
    });
    for close in ["escape", "cancel", "ok"] {
        tab_to(window, "mode-model", cx);
        act(cx, window, |window, cx| window.press("enter", cx));
        tab_to(window, "model-0-1", cx);
        act(cx, window, |window, cx| window.press("enter", cx));
        act(cx, window, |window, cx| {
            assert!(window.try_find("switch-model").is_some());
            assert!(window.try_find("model-list").is_none(), "closed first");
            match close {
                "escape" => window.press("escape", cx),
                button => window.within("dialog").click(button, cx),
            }
        });
        // Wait for the dialog to fade out after Switch.
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(1));
        act(cx, window, |window, cx| {
            assert!(!window.has_active_dialog(cx), "{close}");
        });
        assert!(has_keyboard(window, "mode-model", cx), "after {close}");
    }
    assert_eq!(sent(&session, cx), ["/model claude-sonnet-5-5 high"]);
    // The effort dialog also returns focus to the chip.
    act(cx, window, |window, cx| window.press("enter", cx));
    tab_to(window, "effort-low", cx);
    act(cx, window, |window, cx| window.press("enter", cx));
    act(cx, window, |window, cx| {
        assert!(window.try_find("switch-model").is_some());
        window.press("escape", cx);
    });
    assert!(has_keyboard(window, "mode-model", cx), "after an effort");
}

/// Checks that Main agent and New workers form a radio group like Chat and
/// Agent. A screen reader announces the selection. When the group has focus,
/// the left and right arrow keys change the selection.
#[gpui_kit::test]
fn main_agent_or_new_workers_is_a_radio_group(cx: &mut TestAppContext) {
    use gpui_kit::Role;
    let (window, workspace, _) = started_session_on(cx, two_models());
    let view = session_view(&workspace, cx);
    act(cx, window, |window, cx| {
        view.update(cx, |view, cx| view.focus_composer(window, cx))
    });
    tab_to(window, "mode-model", cx);
    act(cx, window, |window, cx| window.press("enter", cx));
    let chosen = |window: AnyWindowHandle, cx: &mut TestAppContext| {
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            ["model-for-main", "model-for-workers"].map(|id| {
                let segment = window.find(id);
                assert_eq!(segment.role(), Some(Role::RadioButton), "{id}");
                assert_eq!(segment.checked(), segment.selected(), "{id}");
                segment.selected() == Some(true)
            })
        })
        .unwrap()
    };
    act(cx, window, |window, _| {
        let group = window.find("model-for");
        assert_eq!(group.role(), Some(Role::RadioGroup));
        assert_eq!(group.label(), Some("Agents"));
        assert_eq!(window.find("model-for-main").label(), Some("Main agent"));
    });
    assert_eq!(chosen(window, cx), [true, false]);
    tab_to(window, "model-for", cx);
    act(cx, window, |window, cx| window.press("right", cx));
    assert_eq!(chosen(window, cx), [false, true]);
    act(cx, window, |window, _| {
        assert!(window.try_find("effort-high").is_none(), "the main agent's");
    });
    act(cx, window, |window, cx| window.press("left", cx));
    assert_eq!(chosen(window, cx), [true, false]);
    act(cx, window, |window, cx| {
        window.click("model-for-workers", cx)
    });
    assert_eq!(chosen(window, cx), [false, true]);
}

/// Returns the session activity while the previous model writes a report for
/// a switch.
fn reporting() -> arko::remote::Activity {
    arko::remote::Activity {
        working: true,
        reporting: true,
        since: Some(crate::figures::now_ms()),
        ..Default::default()
    }
}

/// Replies to all pending messages with a refusal of the given `kind` and
/// lets the window process the replies.
fn refuse(
    session: &Entity<crate::live::LiveSession>,
    kind: arko::RefusalKind,
    words: &str,
    window: AnyWindowHandle,
    cx: &mut TestAppContext,
) {
    session.update(cx, |session, _| {
        session.answer_sends(|_| arko::Verdict::refused(kind.clone(), words))
    });
    act(cx, window, |_, _| {});
}

fn notifications(window: AnyWindowHandle, cx: &mut TestAppContext) -> usize {
    cx.update_window(window, |_, window, cx| window.notifications(cx).len())
        .unwrap()
}

/// Checks how Studio handles messages while the previous model writes its
/// report. The strip above the composer explains the delay and the button
/// changes to Stop. Studio sends messages to the main agent but restores
/// them without another notification when Arko refuses them. Commands and
/// messages to workers still go through. The strip disappears when the
/// report is ready.
#[gpui_kit::test]
fn a_message_arko_refuses_while_the_report_is_written_comes_back(cx: &mut TestAppContext) {
    let (window, workspace, session) = started_session(cx);
    session.update(cx, |session, cx| {
        session.set_status(started_reading(), reporting(), cx)
    });
    let view = session_view(&workspace, cx);
    act(cx, window, |window, cx| {
        view.update(cx, |view, cx| view.focus_composer(window, cx))
    });
    act(cx, window, |window, cx| window.input("Carry on.", cx));
    act(cx, window, |window, cx| window.press("enter", cx));
    assert_eq!(sent(&session, cx), ["Carry on."]);
    assert_eq!(composer_text(&workspace, cx), "");
    refuse(
        &session,
        arko::RefusalKind::Reporting,
        "Writing the report. Stopping skips it.",
        window,
        cx,
    );
    assert_eq!(composer_text(&workspace, cx), "Carry on.");
    assert_eq!(notifications(window, cx), 0);
    act(cx, window, |window, _| {
        assert!(window.try_find("reporting-strip").is_some());
        assert!(window.try_find("send").is_none());
        assert_eq!(window.find("stop").label(), Some("Stop"));
    });
    let composer = cx.read(|cx| view.read(cx).composer().clone());
    act(cx, window, |window, cx| {
        composer.update(cx, |composer, cx| composer.set_text("/cost", window, cx))
    });
    act(cx, window, |window, cx| window.press("enter", cx));
    assert_eq!(sent(&session, cx), ["/cost"]);
    act(cx, window, |window, cx| {
        view.update(cx, |view, cx| {
            view.set_target(Some("r1".into()), window, cx)
        })
    });
    act(cx, window, |window, cx| window.input("Use tabs.", cx));
    act(cx, window, |window, cx| window.press("enter", cx));
    assert_eq!(sent(&session, cx), ["/cost", "/message r1 Use tabs."]);
    session.update(cx, |session, cx| {
        session.set_status(started_reading(), Default::default(), cx)
    });
    act(cx, window, |window, _| {
        assert!(window.try_find("reporting-strip").is_none());
        assert!(window.try_find("send").is_some());
    });
}

/// Checks that a refused message to Arko returns to the composer with Arko
/// as the recipient even if the user selected a worker in the meantime.
/// Studio explains the refusal and Enter retries the message to Arko.
#[gpui_kit::test]
fn a_message_arko_refused_comes_back_to_arko(cx: &mut TestAppContext) {
    let (window, workspace, session) = started_session(cx);
    let view = session_view(&workspace, cx);
    act(cx, window, |window, cx| {
        view.update(cx, |view, cx| view.focus_composer(window, cx))
    });
    act(cx, window, |window, cx| window.input("Carry on.", cx));
    act(cx, window, |window, cx| window.press("enter", cx));
    act(cx, window, |window, cx| {
        view.update(cx, |view, cx| {
            view.set_target(Some("r1".into()), window, cx)
        })
    });
    refuse(
        &session,
        arko::RefusalKind::Undelivered,
        "The message didn't reach Arko.",
        window,
        cx,
    );
    assert_eq!(composer_text(&workspace, cx), "Carry on.");
    assert_eq!(cx.read(|cx| view.read(cx).target().cloned()), None);
    assert_eq!(notifications(window, cx), 1);
    act(cx, window, |window, cx| window.press("enter", cx));
    assert_eq!(sent(&session, cx), ["Carry on."]);
}

/// Checks that the composer restores a refused message in full. If the user
/// has typed more, it appends the refused message after the new text. Even a
/// message containing only an image comes back intact. Accepted messages
/// stay sent.
#[gpui_kit::test]
fn a_message_arko_refused_comes_back_whole(cx: &mut TestAppContext) {
    let (window, workspace, session) = started_session(cx);
    let view = session_view(&workspace, cx);
    act(cx, window, |window, cx| {
        view.update(cx, |view, cx| view.focus_composer(window, cx))
    });
    act(cx, window, |window, cx| window.input("Carry on", cx));
    act(cx, window, |window, cx| window.press("shift-enter", cx));
    act(cx, window, |window, cx| window.input("with the tests.", cx));
    act(cx, window, |window, cx| window.press("enter", cx));
    assert_eq!(sent(&session, cx), ["Carry on\nwith the tests."]);
    assert_eq!(composer_text(&workspace, cx), "");
    let refused = |cx: &mut TestAppContext| {
        refuse(
            &session,
            arko::RefusalKind::Images,
            "This model takes no images.",
            window,
            cx,
        )
    };
    refused(cx);
    assert_eq!(composer_text(&workspace, cx), "Carry on\nwith the tests.");
    act(cx, window, |window, cx| window.press("enter", cx));
    session.update(cx, |session, _| {
        session.answer_sends(|_| arko::Verdict::accepted(arko::remote::Delivery::Turn, None))
    });
    act(cx, window, |_, _| {});
    assert_eq!(composer_text(&workspace, cx), "");
    act(cx, window, |window, cx| window.input("Carry on.", cx));
    act(cx, window, |window, cx| window.press("enter", cx));
    act(cx, window, |window, cx| window.input("Wait.", cx));
    refused(cx);
    assert_eq!(composer_text(&workspace, cx), "Wait.\n\nCarry on.");
    let composer = cx.read(|cx| view.read(cx).composer().clone());
    act(cx, window, |window, cx| {
        composer.update(cx, |composer, cx| {
            composer.set_text("", window, cx);
            composer.attach_image(
                crate::composer::Attached::new(
                    gpui_kit::ImageFormat::Png,
                    crate::testing::PNG.to_vec(),
                    Some("shot.png".into()),
                ),
                cx,
            );
        })
    });
    act(cx, window, |window, cx| window.press("enter", cx));
    let images = |cx: &mut TestAppContext| cx.read(|cx| composer.read(cx).images().len());
    assert_eq!(images(cx), 0, "sent");
    refused(cx);
    assert_eq!(images(cx), 1);
    assert_eq!(composer_text(&workspace, cx), "");
}
