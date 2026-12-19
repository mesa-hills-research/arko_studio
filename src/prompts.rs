//! Session dialogs request credentials, ask whether to start a project's
//! MCP servers, and confirm stopping jobs and workers when closing the
//! session. A session may need an API key entered in a masked field, a
//! ChatGPT login file, or an installation of Claude Code with an active
//! login.
//!
//! Closing a dialog without answering leaves the question pending. The
//! user can look something up or open Settings and then return to the
//! dialog from a strip in the session view.

use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::menu::DropdownMenu as _;
use gpui_kit::component::{
    ActiveTheme as _, ControlStyle, Selectable as _, Sizable as _, StyledExt as _, WindowExt as _,
};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::backend::SharedBackend;
use crate::live::{
    Credentials, KeyEntry, LiveSession, McpRequest, PromptAnswer, PromptId, PromptKind,
};
use crate::prefs;
use crate::workers;

/// The names Arko uses for the provider keys a session can request.
const KEY_PROVIDERS: [(&str, &str); 4] = [
    ("anthropic", "Anthropic"),
    ("openai", "OpenAI"),
    ("gemini", "Gemini"),
    ("openrouter", "OpenRouter"),
];

/// Summarizes the session's requirement in one line for the strip and
/// dialog title.
pub fn need_title(need: &arko::Need) -> String {
    match need {
        arko::Need::Any => "Arko needs a way to reach a model.".to_string(),
        arko::Need::AnthropicKey { model } => {
            format!("{} needs an Anthropic API key.", shown(model))
        }
        arko::Need::OpenAiKey { model } => format!("{} needs an OpenAI API key.", shown(model)),
        arko::Need::GeminiKey { model } => format!("{} needs a Gemini API key.", shown(model)),
        arko::Need::OpenRouterKey { model } => {
            format!("{} needs an OpenRouter API key.", shown(model))
        }
        arko::Need::ChatGptLogin { model, .. } => {
            format!("{} needs your ChatGPT login.", shown(model))
        }
        arko::Need::ClaudeCode { model, .. } => format!("{} runs in Claude Code.", shown(model)),
        arko::Need::Antigravity { model, .. } => format!("{} runs in Antigravity.", shown(model)),
    }
}

fn shown(model: &str) -> String {
    arko::models::display_name(model)
}

/// Returns the provider if `need` requests a provider key, otherwise
/// `None`.
pub fn key_provider(need: &arko::Need) -> Option<&'static str> {
    match need {
        arko::Need::AnthropicKey { .. } => Some("anthropic"),
        arko::Need::OpenAiKey { .. } => Some("openai"),
        arko::Need::GeminiKey { .. } => Some("gemini"),
        arko::Need::OpenRouterKey { .. } => Some("openrouter"),
        _ => None,
    }
}

/// Shows the pending prompt for `session`, if any.
pub fn show(session: &Entity<LiveSession>, window: &mut Window, cx: &mut App) {
    if window.has_active_dialog(cx) {
        return;
    }
    let (Some(id), Some(kind)) = (session.read(cx).prompt_id(), session.read(cx).prompt()) else {
        return;
    };
    match kind {
        PromptKind::Credentials(credentials) => {
            let credentials = credentials.clone();
            show_credentials(session.clone(), id, credentials, window, cx)
        }
        PromptKind::Mcp(request) => {
            let request = request.clone();
            show_mcp(session.clone(), id, request, window, cx)
        }
    }
}

/// Returns whether a key from the dialog or environment satisfies `need`.
/// A key can satisfy a request for any credentials or for a specific
/// provider's key.
pub(crate) fn takes_key(need: &arko::Need) -> bool {
    matches!(need, arko::Need::Any) || key_provider(need).is_some()
}

/// The form in the credentials dialog.
pub struct CredentialsForm {
    session: Entity<LiveSession>,
    /// The prompt it answers, and no other.
    prompt: PromptId,
    need: arko::Need,
    /// The prompt specifies where to enter a key if a key can satisfy
    /// this request.
    key_entry: Option<KeyEntry>,
    /// The provider whose key is entered.
    provider: &'static str,
    key: Entity<InputState>,
    error: Option<SharedString>,
    /// A key is being saved, or a login file chosen.
    busy: bool,
}

impl CredentialsForm {
    fn new(
        session: Entity<LiveSession>,
        prompt: PromptId,
        credentials: Credentials,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let key = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder("Paste the key")
        });
        let Credentials {
            need,
            key: key_entry,
        } = credentials;
        if key_entry == Some(KeyEntry::Dialog) {
            key.update(cx, |key, cx| key.focus(window, cx));
        }
        Self {
            provider: key_provider(&need).unwrap_or("anthropic"),
            session,
            prompt,
            need,
            key_entry,
            key,
            error: None,
            busy: false,
        }
    }

    /// Sends the answer from a dialog button and closes that dialog. The
    /// session ignores the answer if someone already answered elsewhere.
    fn answer(&mut self, answer: PromptAnswer, window: &mut Window, cx: &mut Context<Self>) {
        let prompt = self.prompt;
        self.session
            .update(cx, |session, cx| session.answer_prompt(prompt, answer, cx));
        window.close_dialog(cx);
    }

    /// Sends the answer after saving a key or choosing a login file.
    /// Another dialog may now be on top, so close it only if the prompt
    /// accepts the answer.
    fn answered(&mut self, answer: PromptAnswer, window: &mut Window, cx: &mut Context<Self>) {
        let prompt = self.prompt;
        if self
            .session
            .update(cx, |session, cx| session.answer_prompt(prompt, answer, cx))
        {
            window.close_dialog(cx);
        }
    }

    /// Saves the key in the keyring and asks the session to check again.
    /// Pressing Enter twice won't start a second save while the first
    /// runs.
    fn save_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let value = self.key.read(cx).value().trim().to_string();
        if value.is_empty() {
            self.error = Some("Paste the key first.".into());
            self.key.update(cx, |key, cx| key.focus(window, cx));
            cx.notify();
            return;
        }
        self.busy = true;
        self.error = None;
        cx.notify();
        let backend = cx.global::<SharedBackend>().clone();
        let provider = self.provider;
        let saving = cx.background_spawn(async move { backend.add_key(provider, &value) });
        cx.spawn_in(window, async move |this, cx| {
            let saved = saving.await;
            this.update_in(cx, |this, window, cx| {
                this.busy = false;
                match saved {
                    Ok(_) => this.answered(PromptAnswer::Again, window, cx),
                    Err(why) => {
                        this.error = Some(why.into());
                        this.key.update(cx, |key, cx| key.focus(window, cx));
                        cx.notify();
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    /// Asks for Codex's `auth.json` and lets the session check again.
    /// Ignores repeat requests while the user chooses a file or the app
    /// processes it.
    fn choose_login(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        cx.notify();
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Use".into()),
        });
        let backend = cx.global::<SharedBackend>().clone();
        cx.spawn_in(window, async move |this, cx| {
            let path = match paths.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                _ => None,
            };
            let chosen = match path {
                Some(path) => Some(
                    cx.background_spawn(async move { backend.set_chatgpt_login(&path) })
                        .await,
                ),
                None => None,
            };
            this.update_in(cx, |this, window, cx| {
                this.busy = false;
                match chosen {
                    Some(Ok(_)) => this.answered(PromptAnswer::Again, window, cx),
                    Some(Err(why)) => this.error = Some(why.into()),
                    None => {}
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

/// Returns the instructions for `need` in the credentials dialog. Without
/// a keyring, only the instructions for API keys change. Sign-ins and
/// installs work as usual. Arko Studio must restart to pick up a key from
/// the environment.
fn credentials_text(need: &arko::Need, key_entry: Option<KeyEntry>) -> String {
    if key_entry == Some(KeyEntry::Environment) {
        if matches!(need, arko::Need::Any) {
            return "Sign in to ChatGPT (`codex login`) or Claude Code, then check again. No keyring is reachable here, so Arko can’t save an API key. Set one in the environment Arko Studio starts in, then restart Arko Studio.".to_string();
        }
        if let Some(key) =
            key_provider(need).and_then(|id| arko::accounts::KEYS.iter().find(|key| key.id == id))
        {
            return format!(
                "No keyring is reachable here, so Arko can’t save the key. Set {} in the environment Arko Studio starts in, then restart Arko Studio.",
                key.name
            );
        }
    }
    match need {
            arko::Need::Any => "Add an API key, or sign in to ChatGPT (`codex login`) or Claude Code, then check again.".to_string(),
            arko::Need::ChatGptLogin { problem, .. } => format!(
                "Arko couldn’t use your ChatGPT login ({problem}). Sign in with `codex login`, or choose Codex’s auth.json file."
            ),
            arko::Need::ClaudeCode {
                problem: arko::accounts::Problem::Missing,
                ..
            } => "Install Claude Code (see claude.com/claude-code), sign in, then check again.".to_string(),
            arko::Need::ClaudeCode {
                problem: arko::accounts::Problem::SignedOut(path),
                ..
            } => format!(
                "Claude Code ({}) isn’t signed in. Run `claude auth login` in a terminal, then check again.",
                path.display()
            ),
            arko::Need::ClaudeCode {
                problem: arko::accounts::Problem::Outdated { version },
                ..
            } => arko::accounts::outdated_text(version),
            // Use Arko's instructions to install, sign in, or update the CLI.
            arko::Need::Antigravity { .. } => need.message(),
            _ => "The session uses the key at once.".to_string(),
        }
}

impl Render for CredentialsForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let enters_key = self.key_entry == Some(KeyEntry::Dialog);
        // A key set in the environment needs a restart, so checking again
        // helps only a sign-in.
        let checks_again =
            !enters_key && (self.key_entry.is_none() || matches!(self.need, arko::Need::Any));
        let chatgpt = matches!(self.need, arko::Need::ChatGptLogin { .. });
        v_flex()
            .id("credentials-form")
            .test_support()
            // Enter in the key field must save just like the button. Otherwise
            // the dialog closes without answering.
            .when(enters_key, |this| {
                this.on_action(cx.listener(
                    |this, _: &gpui_kit::base::actions::Confirm, window, cx| {
                        this.save_key(window, cx)
                    },
                ))
            })
            .gap_3()
            .child(
                div()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(credentials_text(&self.need, self.key_entry)),
            )
            .when(enters_key && matches!(self.need, arko::Need::Any), |this| {
                this.child(
                    h_flex()
                        .gap_1()
                        .children(KEY_PROVIDERS.iter().map(|(id, name)| {
                            let id: &'static str = id;
                            Button::new(SharedString::from(format!("provider-{id}")))
                                .xsmall()
                                .label(*name)
                                .when(self.provider == id, |this| {
                                    if theme.control_style() != ControlStyle::Standard {
                                        this.selected(true)
                                    } else {
                                        this.primary()
                                    }
                                })
                                .when(self.provider != id, |this| this.ghost())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.provider = id;
                                    cx.notify();
                                }))
                        })),
                )
            })
            .when(enters_key, |this| {
                this.child(
                    div()
                        .id("credentials-key")
                        .test_support()
                        .child(Input::new(&self.key).small()),
                )
            })
            .child(
                // Why the key was refused shows in a bubble above the
                // buttons, so the dialog keeps its size.
                h_flex()
                    .relative()
                    .when_some(self.error.clone(), |this, error| {
                        this.child(crate::settings_page::fields::error_bubble_above(
                            "credentials-error",
                            error,
                            true,
                            cx,
                        ))
                    })
                    .gap_2()
                    .justify_end()
                    .child(
                        Button::new("credentials-settings")
                            .ghost()
                            .small()
                            .label("Open settings")
                            .tooltip("Settings › Models & accounts. The session waits.")
                            .on_click(|_, window, cx| {
                                window.close_dialog(cx);
                                window.dispatch_action(Box::new(crate::menus::OpenAccounts), cx);
                            }),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new("credentials-cancel")
                            .ghost()
                            .small()
                            .label("Cancel")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.answer(PromptAnswer::Cancel, window, cx)
                            })),
                    )
                    .when(chatgpt, |this| {
                        this.child(
                            Button::new("credentials-login")
                                .outline()
                                .small()
                                .label("Choose auth.json…")
                                .loading(self.busy)
                                .on_click(
                                    cx.listener(|this, _, window, cx| {
                                        this.choose_login(window, cx)
                                    }),
                                ),
                        )
                    })
                    .map(|this| {
                        if enters_key {
                            this.child(
                                Button::new("credentials-save")
                                    .primary()
                                    .small()
                                    .label("Save and continue")
                                    .loading(self.busy)
                                    .on_click(
                                        cx.listener(|this, _, window, cx| {
                                            this.save_key(window, cx)
                                        }),
                                    ),
                            )
                        } else if checks_again {
                            this.child(
                                Button::new("credentials-again")
                                    .primary()
                                    .small()
                                    .label("Check again")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.answer(PromptAnswer::Again, window, cx)
                                    })),
                            )
                        } else {
                            this
                        }
                    }),
            )
    }
}

fn show_credentials(
    session: Entity<LiveSession>,
    prompt: PromptId,
    credentials: Credentials,
    window: &mut Window,
    cx: &mut App,
) {
    let title = need_title(&credentials.need);
    let form = cx.new(|cx| CredentialsForm::new(session, prompt, credentials, window, cx));
    window.open_dialog(cx, move |dialog, _, _| {
        let form = form.clone();
        dialog
            .w(px(460.))
            .title(
                h_flex()
                    .gap_2()
                    .child(gpui_kit::component::Icon::new(
                        gpui_kit::assets::IconName::KeyRound,
                    ))
                    .child(title.clone()),
            )
            .content(move |content, _, _| content.child(form.clone()))
    });
}

/// Asks whether to start the project's MCP servers. The buttons answer
/// only `prompt` and close the dialog.
fn show_mcp(
    session: Entity<LiveSession>,
    prompt: PromptId,
    request: McpRequest,
    window: &mut Window,
    cx: &mut App,
) {
    window.open_dialog(cx, move |dialog, _, cx| {
        let theme = cx.theme();
        let request = request.clone();
        let (start, refuse) = (session.clone(), session.clone());
        dialog
            .w(px(520.))
            .title(
                h_flex()
                    .gap_2()
                    .child(gpui_kit::component::Icon::new(gpui_kit::assets::IconName::Plug))
                    .child("Start this project’s MCP servers?"),
            )
            .content({
                let muted = theme.muted_foreground;
                let mono = theme.mono_font_family.clone();
                let mono_features = theme.mono_font_features.clone();
                move |content, _, _| {
                    let request = request.clone();
                    content.child(
                        v_flex()
                            .id("mcp-approval")
                            .test_support()
                            .gap_2()
                            .text_sm()
                            .child(div().text_color(muted).child(format!(
                                "{} asks to run these programs on your computer. Arko remembers your answer until the file changes.",
                                request.file.display()
                            )))
                            .children(request.servers.iter().map(|(name, command)| {
                                v_flex()
                                    .gap_0p5()
                                    .child(div().font_medium().child(name.clone()))
                                    .child(
                                        div()
                                            .font_family(mono.clone())
                                            .font_features(mono_features.clone())
                                            .text_xs()
                                            .text_color(muted)
                                            .child(command.clone()),
                                    )
                            }))
                            .when(!request.skipped.is_empty(), |this| {
                                this.child(div().text_xs().text_color(muted).child(format!(
                                    "Left out {}",
                                    request.skipped.join(", ")
                                )))
                            }),
                    )
                }
            })
            .footer(
                h_flex()
                    .gap_2()
                    .justify_end()
                    .child(
                        Button::new("mcp-refuse")
                            .ghost()
                            .small()
                            .label("Don’t start")
                            .on_click(move |_, window, cx| {
                                refuse.update(cx, |session, cx| {
                                    session.answer_prompt(prompt, PromptAnswer::Mcp(Some(false)), cx)
                                });
                                window.close_dialog(cx);
                            }),
                    )
                    .child(
                        Button::new("mcp-start")
                            .primary()
                            .small()
                            .label("Start")
                            .on_click(move |_, window, cx| {
                                start.update(cx, |session, cx| {
                                    session.answer_prompt(prompt, PromptAnswer::Mcp(Some(true)), cx)
                                });
                                window.close_dialog(cx);
                            }),
                    ),
            )
    });
}

/// Formats a token count for the context ring ("8.2k", "142k", or
/// "1.02M").
pub fn short_tokens(tokens: usize) -> String {
    // Round before choosing the unit so 999,600 becomes 1.00M instead of
    // 1000k.
    let thousands = tokens as f64 / 1e3;
    if tokens < 1_000 {
        tokens.to_string()
    } else if (thousands * 10.).round() < 100. {
        format!("{thousands:.1}k")
    } else if thousands.round() < 1_000. {
        format!("{}k", thousands.round())
    } else {
        format!("{:.2}M", tokens as f64 / 1e6)
    }
}

/// Describes the cost of switching in one sentence. The conversation must
/// be read again without its cache.
pub fn switch_cost_text(cost: Option<&arko::details::SwitchCost>) -> String {
    match cost {
        Some(cost) => match (cost.dollars, cost.plan) {
            (Some(dollars), _) => format!(
                "Arko re-reads about {} tokens of this conversation without its cache, costing ≈ ${dollars:.2}.",
                short_tokens(cost.tokens)
            ),
            (None, Some(plan)) => format!(
                "Arko re-reads about {} tokens of this conversation without its cache, using {plan}.",
                short_tokens(cost.tokens)
            ),
            (None, None) => format!(
                "Arko re-reads about {} tokens of this conversation without its cache.",
                short_tokens(cost.tokens)
            ),
        },
        None => "Arko re-reads this conversation without its cache.".to_string(),
    }
}

/// Asks before switching an open session between Chat and Agent. Explains
/// what changes and what it costs. For Agent, offers `folders` with the
/// first folder selected. Only Switch calls `answer` with the chosen
/// folder (`None` for Chat) and applies "Don't ask again".
///
/// If the user previously chose "Don't ask again", `folder_only` asks
/// only for the folder. It omits the cost and the checkbox.
#[allow(clippy::too_many_arguments)]
pub fn confirm_switch(
    to: crate::backend::Mode,
    cost: Option<arko::details::SwitchCost>,
    folder_only: bool,
    folders: Vec<std::path::PathBuf>,
    home: Option<std::path::PathBuf>,
    window: &mut Window,
    cx: &mut App,
    answer: impl Fn(Option<std::path::PathBuf>, &mut Window, &mut App) + 'static,
) {
    use crate::backend::Mode;
    let answer = std::rc::Rc::new(answer);
    let dont_ask = std::rc::Rc::new(std::cell::Cell::new(false));
    let folder = std::rc::Rc::new(std::cell::RefCell::new(folders.first().cloned()));
    let (title, change) = match to {
        Mode::Agent => (
            "Switch to Agent mode?",
            "From your next message the agent has its tools and Arko’s agent instructions, and works in the folder below.",
        ),
        Mode::Chat => (
            "Switch to Chat mode?",
            "From your next message Arko answers without tools, as a chat.",
        ),
    };
    let description = if folder_only {
        change.to_string()
    } else {
        format!("{change} {}", switch_cost_text(cost.as_ref()))
    };
    window.open_alert_dialog(cx, move |alert, _, cx| {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let (checked, remembered) = (dont_ask.clone(), dont_ask.clone());
        let (chosen, shown) = (folder.clone(), folder.clone());
        let folders = folders.clone();
        let home = home.clone();
        let ok = answer.clone();
        alert
            .title(title)
            .description(description.clone())
            .content(move |content, _, _| {
                let checked = checked.clone();
                let current = shown.borrow().clone();
                let choices = folders.clone();
                let chosen = chosen.clone();
                let home = home.clone();
                content.child(
                    v_flex()
                        .id("switch-mode")
                        .test_support()
                        .gap_2()
                        .text_sm()
                        .when(to == Mode::Agent, |this| {
                            let label = current
                                .as_deref()
                                .map(|folder| {
                                    crate::session_view::shown_folder(folder, home.as_deref())
                                })
                                .unwrap_or_else(|| "Choose a folder".to_string());
                            // As wide as the longest folder, so choosing one
                            // moves nothing.
                            let mut labels: Vec<SharedString> = choices
                                .iter()
                                .map(|path| {
                                    crate::session_view::shown_folder(path, home.as_deref()).into()
                                })
                                .collect();
                            labels.push("Choose a folder".into());
                            let shown = labels
                                .iter()
                                .position(|shown| shown.as_ref() == label)
                                .unwrap_or_else(|| {
                                    labels.push(label.clone().into());
                                    labels.len() - 1
                                });
                            this.child(
                                h_flex()
                                    .gap_2()
                                    .child(div().text_color(muted).child("Folder"))
                                    .child(
                                        crate::settings_page::menu::button(
                                            "switch-folder",
                                            &labels,
                                            Some(shown),
                                        )
                                        .small()
                                        // Inside the dialog. A longer folder
                                        // is shortened.
                                        .max_w(rems(20.))
                                            .dropdown_menu(move |menu, _, _| {
                                                let menu = choices.iter().fold(menu, |menu, path| {
                                                    let chosen = chosen.clone();
                                                    let path = path.clone();
                                                    menu.item(
                                                        gpui_kit::component::menu::PopupMenuItem::new(
                                                            crate::session_view::shown_folder(
                                                                &path,
                                                                home.as_deref(),
                                                            ),
                                                        )
                                                        .on_click(move |_, window, _| {
                                                            *chosen.borrow_mut() =
                                                                Some(path.clone());
                                                            window.refresh();
                                                        }),
                                                    )
                                                });
                                                let chosen = chosen.clone();
                                                menu.separator().item(
                                                    gpui_kit::component::menu::PopupMenuItem::new(
                                                        "Browse…",
                                                    )
                                                    .on_click(move |_, window, cx| {
                                                        browse_into(chosen.clone(), window, cx)
                                                    }),
                                                )
                                            }),
                                    ),
                            )
                        })
                        .when(!folder_only, |this| {
                            this.child(
                                Checkbox::new("dont-ask-switch")
                                    .label("Don’t ask again")
                                    .checked(checked.get())
                                    .on_click(move |on, window, _| {
                                        checked.set(*on);
                                        window.refresh();
                                    }),
                            )
                        }),
                )
            })
            .confirm()
            .ok_text("Switch")
            .on_ok({
                let folder = folder.clone();
                move |_, window, cx| {
                    let chosen = folder.borrow().clone();
                    if to == Mode::Agent && chosen.is_none() {
                        window.push_notification("Choose a folder for the agent first.", cx);
                        return false;
                    }
                    if remembered.get() {
                        prefs::update(cx, |prefs| prefs.sessions.ask_before_switch = false);
                    }
                    ok(chosen.filter(|_| to == Mode::Agent), window, cx);
                    true
                }
            })
    });
}

/// A change to the main agent's model after the conversation starts.
pub struct ModelSwitch {
    /// The model name shown in the model list.
    pub label: String,
    /// The starting effort level. If `efforts` has entries, this is one
    /// of them.
    pub effort: Option<String>,
    /// The effort levels offered in the dialog. Empty if the effort is
    /// already set or the model doesn't support it.
    pub efforts: Vec<String>,
    /// Whether only the effort changes and the model stays the same.
    pub keeps_model: bool,
}

/// Returns the title and description for `switch`.
pub fn model_switch_text(switch: &ModelSwitch) -> (String, String) {
    let label = &switch.label;
    match (&switch.effort, switch.keeps_model) {
        (Some(effort), true) => (
            format!("Switch to {effort} effort?"),
            format!(
                "A new conversation starts at {effort} effort, carrying this one over. This one stays in the conversation list."
            ),
        ),
        _ => (
            format!("Switch to {label}?"),
            format!(
                "A new conversation starts on {label}, carrying this one over. This one stays in the conversation list."
            ),
        ),
    }
}

/// Asks before changing the main agent's model or effort in a new
/// conversation that carries over the current one. Only Switch passes the
/// effort to `answer` and applies "Don't ask again".
pub fn confirm_model_switch(
    switch: ModelSwitch,
    window: &mut Window,
    cx: &mut App,
    answer: impl Fn(Option<String>, &mut Window, &mut App) + 'static,
) {
    let (title, description) = model_switch_text(&switch);
    let answer = std::rc::Rc::new(answer);
    let dont_ask = std::rc::Rc::new(std::cell::Cell::new(false));
    let effort = std::rc::Rc::new(std::cell::RefCell::new(switch.effort.clone()));
    let efforts = switch.efforts;
    window.open_alert_dialog(cx, move |alert, _, cx| {
        let muted = cx.theme().muted_foreground;
        let (checked, remembered) = (dont_ask.clone(), dont_ask.clone());
        let (chosen, shown) = (effort.clone(), effort.clone());
        let efforts = efforts.clone();
        let ok = answer.clone();
        alert
            .title(title.clone())
            .description(description.clone())
            .content(move |content, _, _| {
                let checked = checked.clone();
                let current = shown.borrow().clone();
                let efforts = efforts.clone();
                let chosen = chosen.clone();
                content.child(
                    v_flex()
                        .id("switch-model")
                        .test_support()
                        .gap_2()
                        .text_sm()
                        .when_some(current.filter(|_| !efforts.is_empty()), |this, current| {
                            this.child(
                                h_flex()
                                    .gap_2()
                                    .child(div().text_color(muted).child("Effort"))
                                    .child({
                                        // As wide as the longest effort, so
                                        // choosing one moves nothing.
                                        let labels: Vec<SharedString> =
                                            efforts.iter().map(|effort| effort.clone().into()).collect();
                                        let shown = efforts.iter().position(|effort| *effort == current);
                                        crate::settings_page::menu::button(
                                            "switch-effort",
                                            &labels,
                                            shown,
                                        )
                                            .small()
                                            // Named with its label, as heard.
                                            .accessibility_label(format!("Effort, {current}"))
                                            .dropdown_menu(move |menu, _, _| {
                                                efforts.iter().fold(menu, |menu, effort| {
                                                    let chosen = chosen.clone();
                                                    let effort = effort.clone();
                                                    menu.item(
                                                        gpui_kit::component::menu::PopupMenuItem::new(
                                                            effort.clone(),
                                                        )
                                                        .on_click(move |_, window, _| {
                                                            *chosen.borrow_mut() =
                                                                Some(effort.clone());
                                                            window.refresh();
                                                        }),
                                                    )
                                                })
                                            })
                                    }),
                            )
                        })
                        .child(
                            Checkbox::new("dont-ask-switch")
                                .label("Don’t ask again")
                                .checked(checked.get())
                                .on_click(move |on, window, _| {
                                    checked.set(*on);
                                    window.refresh();
                                }),
                        ),
                )
            })
            .confirm()
            .ok_text("Switch")
            .on_ok({
                let effort = effort.clone();
                move |_, window, cx| {
                    if remembered.get() {
                        prefs::update(cx, |prefs| prefs.sessions.ask_before_switch = false);
                    }
                    ok(effort.borrow().clone(), window, cx);
                    true
                }
            })
    });
}

/// Returns the title and description for the dialog that confirms
/// continuing `worker` with a message. Includes Arko's cost `warning`.
pub fn continue_text(worker: &str, warning: &str) -> (String, String) {
    (format!("Continue {worker}?"), workers::curly(warning))
}

/// Asks before a message continues a finished `worker` if its prompt
/// cache expired or its status is unknown. Shows Arko's cost `warning`
/// and calls `answer` on Continue.
pub fn confirm_continue(
    worker: &str,
    warning: &str,
    window: &mut Window,
    cx: &mut App,
    answer: impl Fn(&mut Window, &mut App) + 'static,
) {
    let (title, description) = continue_text(worker, warning);
    let answer = std::rc::Rc::new(answer);
    window.open_alert_dialog(cx, move |alert, _, _| {
        let ok = answer.clone();
        alert
            .title(title.clone())
            .description(description.clone())
            .confirm()
            .ok_text("Continue")
            .on_ok(move |_, window, cx| {
                ok(window, cx);
                true
            })
    });
}

/// Asks for a folder and stores it in `chosen`.
fn browse_into(
    chosen: std::rc::Rc<std::cell::RefCell<Option<std::path::PathBuf>>>,
    window: &mut Window,
    cx: &mut App,
) {
    let paths = cx.prompt_for_paths(PathPromptOptions {
        files: false,
        directories: true,
        multiple: false,
        prompt: Some("Choose".into()),
    });
    window
        .spawn(cx, async move |cx| {
            if let Ok(Ok(Some(paths))) = paths.await
                && let Some(folder) = paths.into_iter().next()
            {
                *chosen.borrow_mut() = Some(folder);
                cx.update(|window, _| window.refresh()).ok();
            }
        })
        .detach();
}

/// Session titles and the jobs and workers that would stop if those
/// sessions closed.
pub type Work = Vec<(SharedString, arko::QuitAsk)>;

/// Asks before stopping jobs and workers when closing a session or
/// quitting the app (`quitting`). Calls `answer` on Quit (`true`) or
/// Cancel. Remembers "Don't ask again" only if the user quits.
pub fn confirm_stop(
    work: Work,
    quitting: bool,
    window: &mut Window,
    cx: &mut App,
    answer: impl Fn(bool, &mut Window, &mut App) + 'static,
) {
    let answer = std::rc::Rc::new(answer);
    let dont_ask = std::rc::Rc::new(std::cell::Cell::new(false));
    let quit_label = if !quitting {
        "Close session"
    } else if cfg!(target_os = "windows") {
        "Exit"
    } else {
        "Quit"
    };
    window.open_alert_dialog(cx, move |alert, _, cx| {
        let theme = cx.theme();
        let (muted, mono) = (theme.muted_foreground, theme.mono_font_family.clone());
        let mono_features = theme.mono_font_features.clone();
        let work = work.clone();
        let (ok, cancel) = (answer.clone(), answer.clone());
        let checked = dont_ask.clone();
        let remembered = dont_ask.clone();
        let several = work.len() > 1;
        alert
            .title(if quitting {
                "Stop the work still running?"
            } else {
                "Stop this session’s work?"
            })
            .description(
                "Background jobs stop for good. Workers stop too, and resuming the session lets the agent continue them.",
            )
            .content(move |content, _, _| {
                let work = work.clone();
                let checked = checked.clone();
                content.child(
                    v_flex()
                        .id("quit-work")
                        .test_support()
                        .gap_2()
                        .text_sm()
                        .children(work.iter().map(|(title, ask)| {
                            v_flex()
                                .gap_0p5()
                                .when(several, |this| {
                                    this.child(div().font_medium().child(title.clone()))
                                })
                                .when(!ask.workers.is_empty(), |this| {
                                    this.child(
                                        div()
                                            .text_color(muted)
                                            .child(workers::running_text(&ask.workers)),
                                    )
                                })
                                .children(ask.jobs.iter().map(|job| {
                                    div()
                                        .font_family(mono.clone())
                                        .font_features(mono_features.clone())
                                        .text_xs()
                                        .text_color(muted)
                                        .truncate()
                                        .child(job.command.clone())
                                }))
                        }))
                        .child(
                            Checkbox::new("dont-ask")
                                .label("Don’t ask again")
                                .checked(checked.get())
                                .on_click(move |on, window, _| {
                                    checked.set(*on);
                                    window.refresh();
                                }),
                        ),
                )
            })
            .confirm()
            .ok_text(quit_label)
            .ok_variant(ButtonVariant::Danger)
            .on_ok(move |_, window, cx| {
                if remembered.get() {
                    prefs::update(cx, |prefs| prefs.sessions.ask_before_quit = false);
                }
                ok(true, window, cx);
                true
            })
            .on_cancel(move |_, window, cx| {
                cancel(false, window, cx);
                true
            })
    });
}

#[cfg(test)]
mod tests {
    use super::{
        KeyEntry, ModelSwitch, continue_text, credentials_text, model_switch_text, short_tokens,
        switch_cost_text,
    };

    /// Without a keyring, explain where to set the key and why Arko
    /// Studio must restart. Checking again can't pick up an environment
    /// change.
    #[test]
    fn without_a_keyring_a_key_is_set_in_the_environment() {
        let need = arko::Need::AnthropicKey {
            model: "claude-opus-5-5".into(),
        };
        assert_eq!(
            credentials_text(&need, Some(KeyEntry::Environment)),
            "No keyring is reachable here, so Arko can’t save the key. Set ANTHROPIC_API_KEY in the environment Arko Studio starts in, then restart Arko Studio."
        );
        assert_eq!(
            credentials_text(&need, Some(KeyEntry::Dialog)),
            "The session uses the key at once."
        );
        assert_eq!(
            credentials_text(&arko::Need::Any, Some(KeyEntry::Environment)),
            "Sign in to ChatGPT (`codex login`) or Claude Code, then check again. No keyring is reachable here, so Arko can’t save an API key. Set one in the environment Arko Studio starts in, then restart Arko Studio."
        );
    }

    /// Keyring availability affects only requests that a key can satisfy.
    /// Sign-in and installation instructions stay the same regardless of
    /// the dialog's input.
    #[test]
    fn a_sign_in_reads_as_ever_without_a_keyring() {
        let signed_out = arko::Need::ClaudeCode {
            model: "cc:claude-opus-5-5".into(),
            problem: arko::accounts::Problem::SignedOut("/home/ada/.local/bin/claude".into()),
        };
        let missing = arko::Need::ClaudeCode {
            model: "cc:claude-opus-5-5".into(),
            problem: arko::accounts::Problem::Missing,
        };
        let login = arko::Need::ChatGptLogin {
            model: "gpt-5.5".into(),
            problem: "No login".into(),
        };
        for need in [&signed_out, &missing, &login] {
            assert_eq!(
                credentials_text(need, Some(KeyEntry::Environment)),
                credentials_text(need, None)
            );
        }
        assert_eq!(
            credentials_text(&signed_out, None),
            "Claude Code (/home/ada/.local/bin/claude) isn’t signed in. Run `claude auth login` in a terminal, then check again."
        );
    }

    /// Name the worker and explain when its cache expired and what
    /// continuing will reread. Keep Arko's wording with Studio's
    /// apostrophes.
    #[test]
    fn continuing_a_worker_says_what_it_re_reads() {
        let worker = crate::workers::ended_with_cache("r3", 2 * 3_600_000 + 60_000, 340_000);
        let cache = worker.cache().unwrap();
        assert_eq!(
            continue_text("r3", &cache.warning(chrono::Utc::now())),
            (
                "Continue r3?".to_string(),
                "r3’s cache expired 2 hours ago. Continuing re-reads about 340k tokens without it (≈ $1.36 at API prices).".to_string()
            )
        );
    }

    /// A switch of model says what starts, on what, and where the current
    /// conversation stays.
    #[test]
    fn a_model_switch_says_a_new_conversation_starts() {
        let switch = |effort: Option<&str>, keeps_model| ModelSwitch {
            label: "GPT-6.1 Sol".into(),
            effort: effort.map(String::from),
            efforts: Vec::new(),
            keeps_model,
        };
        assert_eq!(
            model_switch_text(&switch(Some("high"), false)),
            (
                "Switch to GPT-6.1 Sol?".to_string(),
                "A new conversation starts on GPT-6.1 Sol, carrying this one over. This one stays in the conversation list.".to_string()
            )
        );
        assert_eq!(
            model_switch_text(&switch(Some("low"), true)),
            (
                "Switch to low effort?".to_string(),
                "A new conversation starts at low effort, carrying this one over. This one stays in the conversation list.".to_string()
            )
        );
    }

    #[test]
    fn token_counts_read_as_the_context_ring_says() {
        assert_eq!(short_tokens(820), "820");
        assert_eq!(short_tokens(8_200), "8.2k");
        assert_eq!(short_tokens(142_318), "142k");
        assert_eq!(short_tokens(1_020_000), "1.02M");
        assert_eq!(short_tokens(9_960), "10k");
        assert_eq!(short_tokens(999_600), "1.00M");
    }

    #[test]
    fn a_switch_says_what_it_costs() {
        let cost = |dollars, plan| arko::details::SwitchCost {
            tokens: 180_000,
            dollars,
            plan,
        };
        assert_eq!(
            switch_cost_text(Some(&cost(Some(0.9), None))),
            "Arko re-reads about 180k tokens of this conversation without its cache, costing ≈ $0.90."
        );
        assert_eq!(
            switch_cost_text(Some(&cost(None, Some("your Claude plan")))),
            "Arko re-reads about 180k tokens of this conversation without its cache, using your Claude plan."
        );
        assert_eq!(
            switch_cost_text(None),
            "Arko re-reads this conversation without its cache."
        );
    }
}
