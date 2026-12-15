//! Reads API keys, ChatGPT logins, and Claude Code status for Settings ›
//! Models & accounts without opening a session.

use std::path::{Path, PathBuf};

pub use arko::accounts::{
    ChatGptLogin, ClaudeCodeStatus, KEYRING, KeySource, KeyState, KeyringNote, LoginSource,
    LoginState, Problem, Ready, keys_in, outdated_text,
};

/// The environment variable that enables longer prompt caching for Arko
/// sessions. The cache lasts an hour on Claude and 12 hours on OpenAI
/// GPT-5.6 and later with an API key.
pub const CACHE_1H_VARIABLE: &str = "ARKO_CACHE_1H";

/// The current credentials and sign-in status for model providers.
#[derive(Debug, Clone, PartialEq)]
pub struct Accounts {
    /// All supported API keys in the order they appear in Arko's keys menu
    /// (Anthropic, OpenAI, Gemini, OpenRouter, and Voyage).
    pub keys: Vec<KeyState>,
    /// Why Arko can't read or save keys if the keyring is unavailable or
    /// stays locked.
    pub keyring: Option<KeyringNote>,
    /// ChatGPT logins in the order Arko uses them. If none are configured,
    /// Arko uses only Codex's own login.
    pub chatgpt: Vec<ChatGptLogin>,
    pub claude_code: ClaudeCodeStatus,
    /// The long cache setting from `ARKO_CACHE_1H` in the environment or a
    /// `.env` file. `None` if unset.
    pub cache_1h: Option<bool>,
}

impl Accounts {
    /// Reads the current API keys, ChatGPT logins, and Claude Code status.
    /// Arko looks for keys in the keyring for `root` and in the app's
    /// environment. It reads the keyring once so a locked keyring prompts
    /// only once.
    ///
    /// Call this off the UI thread. It runs `claude` and may wait for the
    /// keyring.
    pub fn read(root: &Path) -> Self {
        let keys = keys_in(root);
        Self {
            keys: keys.states,
            keyring: keys.keyring,
            chatgpt: arko::accounts::chatgpt_logins_in(root),
            claude_code: arko::accounts::claude_code(),
            cache_1h: arko::Env::for_folder_in(None, true, Some(root))
                .var(CACHE_1H_VARIABLE)
                .and_then(|value| switch_value(&value)),
        }
    }

    /// Returns the key state for a provider named as in `/keys add` (for
    /// example, `anthropic`).
    pub fn key(&self, provider: &str) -> Option<&KeyState> {
        self.keys.iter().find(|state| state.key.id == provider)
    }

    /// Returns sample accounts for tests and screenshots. The sample uses
    /// paths under `home` and ignores the Arko folder `_arko`.
    ///
    /// The Anthropic key is in the keyring. The OpenAI and Gemini keys come
    /// from the environment. Gemini uses its old variable name. Claude Code
    /// is signed in to a Claude plan. There's no ChatGPT login.
    pub fn sample(home: &Path, _arko: &Path) -> Self {
        let state = |id: &str, masked: Option<&str>, source: Option<KeySource>| {
            let key = key_named(id).expect("arko takes this key");
            KeyState {
                key,
                masked: masked.map(str::to_string),
                variable: key.name,
                source,
                unused: None,
            }
        };
        let claude = home.join(".local/bin/claude");
        Self {
            keys: vec![
                state("anthropic", Some("sk-ant-…3f9a"), Some(KeySource::Keyring)),
                state("openai", Some("sk-…b20c"), Some(KeySource::Environment)),
                KeyState {
                    variable: "GOOGLE_API_KEY",
                    ..state("gemini", Some("AIza…k1Qe"), Some(KeySource::Environment))
                },
                state("openrouter", None, None),
                state("voyage", None, None),
            ],
            keyring: None,
            chatgpt: vec![ChatGptLogin {
                path: Some(home.join(".codex/auth.json")),
                source: LoginSource::Default,
                state: LoginState::Missing,
            }],
            claude_code: ClaudeCodeStatus {
                path: Some(claude.clone()),
                on_path: true,
                version: Some("2.1.42 (Claude Code)".into()),
                ready: Ok(Ready {
                    path: claude,
                    method: Some("claude.ai".into()),
                    plan: Some("max".into()),
                }),
            },
            cache_1h: None,
        }
    }
}

/// Returns Arko's key definition for the provider named in `/keys add`.
pub fn key_named(provider: &str) -> Option<&'static arko::accounts::Key> {
    arko::accounts::KEYS
        .into_iter()
        .find(|key| key.id == provider)
}

/// Parses a boolean setting as Arko does. `1`, `true`, `yes`, and `on`
/// enable it. `0`, `false`, `no`, and `off` disable it.
pub fn switch_value(text: &str) -> Option<bool> {
    match text.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => None,
    }
}

/// Masks a key as Arko does. The provider's prefix stays visible if
/// present. If the key has at least 12 characters excluding any prefix,
/// the last 4 characters stay visible too.
pub fn masked(value: &str, prefix: &str) -> String {
    let start = if value.starts_with(prefix) {
        prefix
    } else {
        ""
    };
    let count = value.chars().count();
    if count >= start.chars().count() + 12 {
        let end: String = value.chars().skip(count - 4).collect();
        format!("{start}…{end}")
    } else {
        format!("{start}…")
    }
}

/// Returns a short description of the key's source (keyring or
/// environment).
pub fn source_words(source: &KeySource, _home: Option<&Path>) -> String {
    match source {
        KeySource::Keyring => format!("saved in {KEYRING}"),
        KeySource::Environment => "from the environment".to_string(),
    }
}

/// Formats `path` with `~` in place of `home` on macOS and Linux. On
/// Windows it shows the full path.
pub fn tilde(path: &Path, home: Option<&Path>) -> String {
    let home = home.filter(|_| !cfg!(windows));
    match home.and_then(|home| path.strip_prefix(home).ok()) {
        Some(rest) if rest.as_os_str().is_empty() => "~".to_string(),
        Some(rest) => format!("~{}{}", std::path::MAIN_SEPARATOR, rest.display()),
        None => path.display().to_string(),
    }
}

/// The environment variable that specifies the Codex auth file for ChatGPT.
pub const CODEX_AUTH_VARIABLE: &str = "ARKO_CODEX_AUTH";

/// Returns where [`CODEX_AUTH_VARIABLE`] is set if the value takes
/// precedence over the `.env` file in Arko's folder. The result is "from the
/// environment", "from the .env beside Arko Studio", or `None`. Studio saves
/// login choices in Arko's folder, so either setting takes precedence again
/// on the next launch.
pub fn login_set_first() -> Option<String> {
    arko::Env::for_folder_in(None, true, None).var(CODEX_AUTH_VARIABLE)?;
    let from_environment =
        std::env::var(CODEX_AUTH_VARIABLE).is_ok_and(|value| !value.trim().is_empty());
    Some(if from_environment {
        "from the environment".to_string()
    } else {
        "from the .env beside Arko Studio".to_string()
    })
}

/// Describes how long the new ChatGPT login order applies. If `first`
/// from [`login_set_first`] is set, the order holds until Studio quits.
/// On the next launch `ARKO_CODEX_AUTH` takes precedence again.
pub fn login_chosen_words(first: Option<&str>) -> String {
    match first {
        None => {
            "Arko uses the ChatGPT logins in this order from now on, in new sessions and in arko in the terminal."
                .to_string()
        }
        Some(source) => format!(
            "Arko uses the ChatGPT logins in this order until Arko Studio quits. After that, {CODEX_AUTH_VARIABLE} {source} comes first again, so change it there to change them for good."
        ),
    }
}

/// Describes the effect of removing a login based on the logins `left`.
/// Arko uses Codex's own login after the last selected login is removed.
pub fn login_removed_words(left: &[ChatGptLogin], first: Option<&str>) -> String {
    if left
        .first()
        .is_some_and(|login| login.source == LoginSource::Default)
    {
        "Arko uses Codex’s own login for new sessions. Sign in with “codex login” if needed.".into()
    } else {
        login_chosen_words(first)
    }
}

/// Returns the ChatGPT login Arko records when the user selects `path`.
pub fn chosen_login(path: PathBuf) -> ChatGptLogin {
    ChatGptLogin {
        path: Some(path),
        source: LoginSource::Entered,
        state: LoginState::Ready,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switches_read_as_arko_reads_them() {
        assert_eq!(switch_value(" On "), Some(true));
        assert_eq!(switch_value("0"), Some(false));
        assert_eq!(switch_value("maybe"), None);
    }

    #[test]
    fn keys_are_masked_as_arko_masks_them() {
        assert_eq!(
            masked("sk-ant-api03-abcdefghijkl1234", "sk-ant-"),
            "sk-ant-…1234"
        );
        assert_eq!(masked("pa-abcdefghijklmnop", "sk-"), "…mnop");
        assert_eq!(masked("short", "sk-"), "…");
    }

    #[test]
    fn sources_read_in_words() {
        let home = Path::new("/home/ada");
        assert_eq!(
            source_words(&KeySource::Environment, Some(home)),
            "from the environment"
        );
        assert_eq!(
            source_words(&KeySource::Keyring, Some(home)),
            format!("saved in {KEYRING}")
        );
        assert_eq!(tilde(Path::new("/srv/x"), Some(home)), "/srv/x");
    }

    /// A key saved after Studio last read the keyring appears on its row,
    /// even if the terminal app saved it. A key in Arko's `.env` stays
    /// hidden.
    #[test]
    fn key_rows_read_the_keyring_as_it_is_now() {
        if std::env::var_os("OPENROUTER_API_KEY").is_some() {
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let set = |root: &Path| {
            keys_in(root)
                .states
                .into_iter()
                .any(|state| state.key.id == "openrouter" && state.masked.is_some())
        };
        assert!(!set(root.path()));
        std::fs::write(
            root.path().join(".env"),
            "OPENROUTER_API_KEY=sk-or-v1-notarealkey0000000000\n",
        )
        .unwrap();
        assert!(!set(root.path()));
        let key = key_named("openrouter").unwrap();
        let added = arko::accounts::add(
            root.path(),
            key,
            arko::accounts::Secret::new("sk-or-v1-notarealkey0000000000"),
        );
        assert!(
            matches!(added, arko::accounts::Outcome::Done { .. }),
            "{added:?}"
        );
        assert!(set(root.path()));
    }

    /// Studio saves ChatGPT logins in Arko's folder and tells the user when
    /// another setting will take precedence again on the next launch.
    #[test]
    fn a_chosen_login_says_for_how_long() {
        assert!(login_chosen_words(None).contains("from now on"));
        let words = login_chosen_words(Some("from the environment"));
        assert!(words.contains("until Arko Studio quits"), "{words}");
        assert!(
            words.contains("ARKO_CODEX_AUTH from the environment comes first again"),
            "{words}"
        );
    }

    /// Removing the last selected login restores Codex's own login. If other
    /// logins remain, the message explains that Arko uses them in order.
    #[test]
    fn a_removed_login_says_what_is_used_now() {
        let login = |source| ChatGptLogin {
            path: Some("/home/ada/.codex/auth.json".into()),
            source,
            state: LoginState::Ready,
        };
        let words = login_removed_words(&[login(LoginSource::Default)], None);
        assert!(words.starts_with("Arko uses Codex’s own login"), "{words}");
        let words = login_removed_words(&[login(LoginSource::Entered)], None);
        assert!(words.contains("in this order from now on"), "{words}");
    }

    #[test]
    fn the_sample_has_every_key_arko_takes() {
        let sample = Accounts::sample(Path::new("/home/ada"), Path::new("/arko"));
        let ids: Vec<&str> = sample.keys.iter().map(|state| state.key.id).collect();
        let arko: Vec<&str> = arko::accounts::KEYS.iter().map(|key| key.id).collect();
        assert_eq!(ids, arko);
        assert!(sample.key("voyage").is_some_and(|key| key.masked.is_none()));
    }
}
