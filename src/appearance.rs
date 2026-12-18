//! Settings › Appearance controls theme previews, interface and code
//! fonts, zoom, and motion. Users can follow the system appearance or
//! always use light or dark mode. Each mode has its own theme.
//!
//! GPUI Kit's theme registry holds the bundled themes and the themes
//! in `<arko folder>/themes`. Changes to this folder take effect
//! immediately. The terminal app reads the same folder. Both apps prefer
//! a user theme over a bundled theme with the same name.

use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::component::{FontOverrides, Theme, ThemeConfig, ThemeRegistry, ThemeSet};
use gpui_kit::{App, Global, SharedString, WindowAppearance, px};

use crate::fonts;
use crate::prefs::{self, Motion, PrefsStore};

/// The delay before the selected theme appears in the preview.
pub const PREVIEW_REST: Duration = Duration::from_millis(350);

/// Parses the bundled themes. Each file contains a family's light and
/// dark variants.
pub fn parse_bundled() -> Vec<ThemeConfig> {
    crate::bundled_themes::BUNDLED
        .iter()
        .flat_map(|(file, text)| parse(file, text))
        .collect()
}

fn parse(file: &str, text: &str) -> Vec<ThemeConfig> {
    match serde_json::from_str::<ThemeSet>(text) {
        Ok(set) => set.themes,
        Err(error) => {
            tracing::warn!("ignored the theme file {file} ({error})");
            Vec::new()
        }
    }
}

/// Lists the bundled and user themes for light or dark mode. Names are
/// sorted case-insensitively.
pub fn theme_names(dark: bool, cx: &App) -> Vec<SharedString> {
    let kit_defaults = &cx.global::<KitDefaults>().0;
    let mut names: Vec<SharedString> = ThemeRegistry::global(cx)
        .themes()
        .values()
        .filter(|theme| theme.mode.is_dark() == dark)
        .filter(|theme| !kit_defaults.iter().any(|kit| Rc::ptr_eq(kit, theme)))
        .map(|theme| theme.name.clone())
        .collect();
    names.sort_by_key(|name| name.to_lowercase());
    names
}

/// Finds a theme by `name`. Falls back to a case-insensitive search if
/// there's no exact match.
pub fn find(name: &str, cx: &App) -> Option<Rc<ThemeConfig>> {
    ThemeRegistry::global(cx).theme(name).cloned()
}

/// GPUI Kit's light and dark fallback themes. They replace missing themes
/// but don't appear in the theme lists.
struct KitDefaults(Vec<Rc<ThemeConfig>>);

impl Global for KitDefaults {}

/// The system appearance (light or dark) last reported by the windows.
pub struct SystemAppearance {
    dark: bool,
}

impl Global for SystemAppearance {}

/// The temporary theme shown while the selection rests on an item in the
/// theme list.
#[derive(Default)]
pub struct Preview {
    theme: Option<Rc<ThemeConfig>>,
}

impl Global for Preview {}

/// What was applied last, so that a change elsewhere in the preferences
/// leaves the theme alone.
#[derive(Default, Clone)]
struct Applied {
    theme: Option<Rc<ThemeConfig>>,
    fonts: Option<FontOverrides>,
    motion: Option<Motion>,
}

impl Global for Applied {}

/// The user's theme folder and whether to watch it for changes.
pub enum ThemesFolder {
    /// Read now and again whenever a file in it changes.
    Watch(PathBuf),
    /// A single read for tests. The test executor rejects the watcher
    /// thread.
    ReadOnce(PathBuf),
}

/// Registers the bundled themes and any user themes in `themes_folder`.
/// Applies the preferences and watches for changes.
pub fn init(themes: Vec<ThemeConfig>, themes_folder: Option<ThemesFolder>, cx: &mut App) {
    let registry = ThemeRegistry::global_mut(cx);
    let kit_defaults = vec![
        registry.default_light_theme().clone(),
        registry.default_dark_theme().clone(),
    ];
    registry.add_bundled_themes(themes);
    cx.set_global(KitDefaults(kit_defaults));
    let dark = matches!(
        cx.window_appearance(),
        WindowAppearance::Dark | WindowAppearance::VibrantDark
    );
    cx.set_global(SystemAppearance { dark });
    cx.set_global(Preview::default());
    cx.set_global(Applied::default());
    apply(cx);
    cx.observe_global::<PrefsStore>(apply).detach();
    // A theme file that changes in the folder may be the one in force.
    cx.observe_global::<ThemeRegistry>(apply).detach();
    match themes_folder {
        Some(ThemesFolder::Watch(folder)) => {
            if let Err(error) = ThemeRegistry::watch_dir(folder, cx, apply) {
                tracing::error!("couldn't watch the themes folder ({error})");
            }
        }
        Some(ThemesFolder::ReadOnce(folder)) => ThemeRegistry::load_dir(folder, cx, apply),
        None => {}
    }
}

/// Records changes to the system appearance reported by the windows.
pub fn set_system_appearance(appearance: WindowAppearance, cx: &mut App) {
    let dark = matches!(
        appearance,
        WindowAppearance::Dark | WindowAppearance::VibrantDark
    );
    if cx.global::<SystemAppearance>().dark != dark {
        cx.global_mut::<SystemAppearance>().dark = dark;
        apply(cx);
    }
}

/// Previews `name` or restores the chosen theme.
pub fn preview(name: Option<&str>, cx: &mut App) {
    let theme = name.and_then(|name| find(name, cx));
    cx.global_mut::<Preview>().theme = theme;
    apply(cx);
}

/// Returns the theme being previewed, if any.
pub fn previewing(cx: &App) -> Option<SharedString> {
    cx.global::<Preview>()
        .theme
        .as_ref()
        .map(|theme| theme.name.clone())
}

/// Returns whether the preferences select a dark theme. Ignores previews.
pub fn is_dark(cx: &App) -> bool {
    match prefs::get(cx).appearance.theme_mode {
        prefs::ThemeMode::System => cx.global::<SystemAppearance>().dark,
        prefs::ThemeMode::Light => false,
        prefs::ThemeMode::Dark => true,
    }
}

/// Returns the preferred theme for the current appearance. Uses the
/// default for that mode if the theme is missing.
pub fn chosen_theme(cx: &App) -> Rc<ThemeConfig> {
    let appearance = &prefs::get(cx).appearance;
    let dark = is_dark(cx);
    let (name, fallback) = if dark {
        (&appearance.dark_theme, prefs::DEFAULT_DARK_THEME)
    } else {
        (&appearance.light_theme, prefs::DEFAULT_LIGHT_THEME)
    };
    find(name, cx)
        .or_else(|| find(fallback, cx))
        .unwrap_or_else(|| {
            let kit_defaults = &cx.global::<KitDefaults>().0;
            kit_defaults[usize::from(dark)].clone()
        })
}

/// Applies the theme, fonts, zoom, and motion from the preferences and any
/// active preview. Updates only what changed.
pub fn apply(cx: &mut App) {
    let theme = cx
        .global::<Preview>()
        .theme
        .clone()
        .unwrap_or_else(|| chosen_theme(cx));
    let fonts = font_overrides(cx);
    let motion = prefs::get(cx).appearance.motion;
    let last = cx.global::<Applied>().clone();

    // A theme file reloaded from the folder is a new config under the same
    // name, so the configs are compared, not their names.
    let theme_changed = !last
        .theme
        .as_ref()
        .is_some_and(|last| Rc::ptr_eq(last, &theme));
    let fonts_changed = last.fonts.as_ref() != Some(&fonts);
    if theme_changed || fonts_changed {
        // The fonts outlast every theme applied after them.
        Theme::update(cx, |t| {
            if fonts_changed {
                t.set_font_overrides(fonts.clone());
            }
            if theme_changed {
                t.apply_config(&theme);
            }
        });
    }
    if last.motion != Some(motion) {
        match motion {
            Motion::System => gpui_kit::base::apply_system_reduce_motion(cx),
            Motion::On => cx.set_reduce_motion(false),
            Motion::Off => cx.set_reduce_motion(true),
        }
    }
    cx.set_global(Applied {
        theme: Some(theme),
        fonts: Some(fonts),
        motion: Some(motion),
    });
}

/// The fonts and sizes the preferences and zoom ask for. A family the text
/// system can't draw is left to the theme.
fn font_overrides(cx: &mut App) -> FontOverrides {
    let appearance = prefs::get(cx).appearance.clone();
    let zoom = appearance.zoom();
    let mut fonts = FontOverrides::new()
        .with_font_size(px((appearance.ui_font.size() * zoom).round()))
        .with_mono_font_size(px((appearance.code_font.size() * zoom).round()));
    if fonts::is_available(&appearance.ui_font.family, cx) {
        fonts = fonts.with_font_family(appearance.ui_font.family.clone());
    }
    if fonts::is_available(&appearance.code_font.family, cx) {
        fonts = fonts.with_mono_font_family(appearance.code_font.family.clone());
    }
    if !appearance.code_ligatures {
        fonts = fonts.with_mono_font_features(fonts::no_ligatures());
    }
    fonts
}

/// Zooms in (`direction` > 0), out (< 0), or back to 100 % (0).
pub fn zoom(direction: i32, cx: &mut App) {
    prefs::update(cx, |prefs| {
        prefs.appearance.zoom = if direction == 0 {
            1.0
        } else {
            prefs::step_zoom(prefs.appearance.zoom(), direction)
        };
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_bundled_theme_parses_and_the_default_pair_is_there() {
        let themes = parse_bundled();
        assert!(themes.len() >= 41, "{} themes", themes.len());
        let mode = |name: &str| {
            themes
                .iter()
                .find(|theme| theme.name == name)
                .map(|theme| theme.mode.is_dark())
        };
        assert_eq!(mode(prefs::DEFAULT_LIGHT_THEME), Some(false));
        assert_eq!(mode(prefs::DEFAULT_DARK_THEME), Some(true));
    }

    #[test]
    fn relief_and_connected_use_blue_for_primary_actions_and_switches() {
        use gpui_kit::component::ControlStyle;
        let mut theme = Theme::default();
        let mut styles = Vec::new();
        for config in parse_bundled() {
            theme.apply_config(&Rc::new(config));
            if theme.control_style() == ControlStyle::Standard {
                continue;
            }
            styles.push((
                theme.theme_name().clone(),
                theme.is_dark(),
                theme.control_style(),
            ));
            for neutral in [
                theme.primary,
                theme.switch,
                theme.list_active,
                theme.list_hover,
                theme.sidebar_accent,
                theme.accent,
                theme.selection,
                theme.ring,
            ] {
                assert_eq!(neutral.s, 0.);
            }
            for link in [theme.link, theme.link_hover, theme.link_active] {
                assert_eq!(link, theme.foreground);
            }
            assert_eq!(theme.switch_thumb, gpui_kit::white());
            assert!(
                gpui_kit::component::contrast_ratio(theme.button_primary, theme.switch_thumb) >= 3.
            );
            if theme.control_style() == ControlStyle::Connected {
                for surface in [
                    theme.background,
                    theme.popover,
                    theme.sidebar,
                    theme.button,
                    theme.muted,
                ] {
                    assert!(
                        gpui_kit::component::contrast_ratio(theme.input, surface) >= 3.,
                        "{} edge on {surface:?}",
                        theme.theme_name()
                    );
                }
            }
            assert_eq!(theme.button_primary_foreground, gpui_kit::white());
            for blue in [
                theme.button_primary,
                theme.button_primary_hover,
                theme.button_primary_active,
            ] {
                assert!(blue.to_rgb().b > blue.to_rgb().r);
                assert!(
                    gpui_kit::component::contrast_ratio(blue, theme.button_primary_foreground)
                        >= 4.5
                );
            }
        }
        assert_eq!(
            styles,
            [
                ("Connected Light".into(), false, ControlStyle::Connected),
                ("Connected Dark".into(), true, ControlStyle::Connected),
                ("Relief Light".into(), false, ControlStyle::Relief),
                ("Relief Dark".into(), true, ControlStyle::Relief),
            ]
        );
    }

    /// Check that every bundled theme defines `input.border` for text
    /// fields like GPUI Kit's themes.
    #[test]
    fn every_bundled_theme_outlines_its_inputs() {
        for (file, text) in crate::bundled_themes::BUNDLED {
            let set: serde_json::Value = serde_json::from_str(text).unwrap();
            for theme in set["themes"].as_array().unwrap() {
                assert!(
                    theme["colors"].get("input.border").is_some(),
                    "{file}: {}",
                    theme["name"]
                );
            }
        }
    }
}
