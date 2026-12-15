//! Studio registers bundled and user fonts at startup. It stores user
//! font files in `<arko folder>/fonts`.

use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, anyhow};
use gpui_kit::component::font_picker::FontCatalog;
use gpui_kit::component::{ActiveTheme as _, Theme};
use gpui_kit::{
    App, AppContext as _, BorrowAppContext as _, Font, FontFeatures, FontWeight, Global,
    SharedString, Styled, font,
};

/// Font files Arko Studio reads from the fonts folder.
const FONT_EXTENSIONS: [&str; 4] = ["ttf", "otf", "ttc", "otc"];

/// Returns OpenType features that disable code ligatures. JetBrains Mono
/// uses `calt` for ligatures and other fonts use `liga`.
pub fn no_ligatures() -> FontFeatures {
    FontFeatures(Arc::new(vec![("calt".into(), 0), ("liga".into(), 0)]))
}

/// Styles an element with the code font and the features selected by the
/// "Code ligatures" setting.
pub trait CodeFont: Styled + Sized {
    fn code_font(self, theme: &Theme) -> Self {
        self.font_family(theme.mono_font_family.clone())
            .font_features(theme.mono_font_features.clone())
    }
}

impl<T: Styled> CodeFont for T {}

/// Returns GPUI Kit's bundled fonts. Studio uses Work Sans for the
/// interface and JetBrains Mono for code. Both are variable fonts with
/// upright and italic styles.
pub fn bundled() -> Vec<Cow<'static, [u8]>> {
    gpui_kit::assets::fonts::all()
}

/// Reads previously added font files from `folder`.
pub fn added(folder: &Path) -> Vec<Cow<'static, [u8]>> {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut paths: Vec<PathBuf> = entries
        .filter_map(|entry| Some(entry.ok()?.path()))
        .filter(|path| is_font_file(path))
        .collect();
    paths.sort();
    paths
        .into_iter()
        .filter_map(|path| match std::fs::read(&path) {
            Ok(data) => Some(keep(data)),
            Err(error) => {
                tracing::warn!("couldn't read the font {} ({error})", path.display());
                None
            }
        })
        .collect()
}

/// Keeps font data for the lifetime of the app so font lists can borrow
/// the bytes without copying. The text system also retains registered
/// fonts for that long.
pub fn keep(data: Vec<u8>) -> Cow<'static, [u8]> {
    Cow::Borrowed(Box::leak(data.into_boxed_slice()))
}

fn is_font_file(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| FONT_EXTENSIONS.contains(&extension.to_lowercase().as_str()))
}

/// Registered fonts available to the font pickers.
#[derive(Default)]
pub struct Fonts {
    bundled: Vec<Cow<'static, [u8]>>,
    added: Vec<Cow<'static, [u8]>>,
}

impl Global for Fonts {}

impl Fonts {
    pub fn bundled(&self) -> Vec<Cow<'static, [u8]>> {
        self.bundled.clone()
    }

    pub fn added(&self) -> Vec<Cow<'static, [u8]>> {
        self.added.clone()
    }
}

/// Registers the bundled fonts and the ones the user added.
pub fn init(bundled: Vec<Cow<'static, [u8]>>, added: Vec<Cow<'static, [u8]>>, cx: &mut App) {
    for font in bundled.iter().chain(added.iter()) {
        if let Err(error) = cx.text_system().add_fonts(vec![font.clone()]) {
            tracing::error!("couldn't load a font ({error})");
        }
    }
    cx.set_global(Fonts { bundled, added });
}

/// Returns whether the text system can draw `family` from the system
/// fonts or the fonts registered by the app.
pub fn is_available(family: &str, cx: &App) -> bool {
    cx.text_system().has_font_family(family)
}

/// Records a font the user just added and registered. New font lists
/// include it. Existing lists update once the background task has read
/// its families. If a list is still loading, the update waits for it.
pub fn note_added(data: Cow<'static, [u8]>, cx: &mut App) {
    let fonts = cx.default_global::<Fonts>();
    fonts.added.push(data.clone());
    let picker = cx.default_global::<PickerCatalog>();
    // The first scan picks up this font along with the others already
    // added.
    if picker.catalog.is_none() && picker.loading.is_none() {
        return;
    }
    picker.waiting.push(data);
    add_waiting(cx);
}

/// System, bundled, and user font families and faces for the font pickers.
/// Building the catalog opens every installed font file. Studio does this
/// once in the background shortly after startup ([`warm_up`]) or when
/// Settings opens, whichever comes first. Font pickers wait for the
/// catalog.
#[derive(Default)]
pub struct PickerCatalog {
    catalog: Option<FontCatalog>,
    /// The current catalog version. Lists based on an older version need
    /// updating.
    version: u64,
    loading: Option<gpui_kit::Task<()>>,
    /// Fonts added while the catalog is read, or while it takes others.
    waiting: Vec<Cow<'static, [u8]>>,
    /// Takes fonts added since the catalog was read.
    adding: Option<gpui_kit::Task<()>>,
}

impl Global for PickerCatalog {}

/// Returns the fonts available to the pickers once
/// [`load_picker_catalog`] finishes.
pub fn picker_catalog(cx: &App) -> Option<FontCatalog> {
    cx.try_global::<PickerCatalog>()?.catalog.clone()
}

/// Returns the version of the catalog from [`picker_catalog`]. Each new
/// catalog has a higher version.
pub fn picker_catalog_version(cx: &App) -> u64 {
    cx.try_global::<PickerCatalog>()
        .map_or(0, |picker| picker.version)
}

/// The delay before [`warm_up`] reads the font catalog. This gives the
/// first window time to draw and list sessions.
pub const WARM_UP_AFTER: Duration = Duration::from_secs(2);

/// Prepares the app's font weights in the background before a transcript
/// needs them. The font pickers' catalog follows after the first window draws.
pub fn warm_up(cx: &mut App) {
    let fonts = app_fonts(cx.theme());
    let text_system = cx.text_system().clone();
    cx.background_spawn(async move { text_system.prewarm_fonts(&fonts) })
        .detach();
    cx.spawn(async move |cx| {
        cx.background_executor().timer(WARM_UP_AFTER).await;
        cx.update(load_picker_catalog)
    })
    .detach();
}

/// The interface weights used by Settings and transcript height estimates,
/// and the code font.
fn app_fonts(theme: &Theme) -> Vec<Font> {
    let interface = |weight| Font {
        weight,
        ..font(theme.font_family.clone())
    };
    let code = Font {
        features: theme.mono_font_features.clone(),
        ..font(theme.mono_font_family.clone())
    };
    vec![
        interface(FontWeight::NORMAL),
        interface(FontWeight::MEDIUM),
        interface(FontWeight::SEMIBOLD),
        interface(FontWeight::BOLD),
        code,
    ]
}

/// Starts reading fonts for the pickers unless the catalog is ready or
/// loading. Notifies observers of [`PickerCatalog`] when the catalog is
/// ready.
pub fn load_picker_catalog(cx: &mut App) {
    let picker = cx.default_global::<PickerCatalog>();
    if picker.catalog.is_some() || picker.loading.is_some() {
        return;
    }
    let (bundled, added) = cx
        .try_global::<Fonts>()
        .map(|fonts| (fonts.bundled(), fonts.added()))
        .unwrap_or_default();
    let system = FontCatalog::load(cx);
    let loading = cx.spawn(async move |cx| {
        let system = system.await;
        // The faces of the fonts the app registered from its own data are in
        // that data, not in the installed files.
        let catalog = cx
            .background_executor()
            .spawn(async move {
                let mut catalog = system;
                catalog.include_fonts(&bundled);
                catalog.add_fonts(&added);
                catalog
            })
            .await;
        cx.update(|cx| {
            cx.update_global::<PickerCatalog, _>(|picker, _| {
                picker.catalog = Some(catalog);
                picker.version += 1;
                picker.loading = None;
            });
            add_waiting(cx);
        });
    });
    cx.global_mut::<PickerCatalog>().loading = Some(loading);
}

/// Adds queued fonts to the catalog in the background. Waits for the
/// initial scan and any earlier batch to finish.
fn add_waiting(cx: &mut App) {
    let picker = cx.global_mut::<PickerCatalog>();
    if picker.adding.is_some() || picker.waiting.is_empty() {
        return;
    }
    let Some(mut catalog) = picker.catalog.clone() else {
        return;
    };
    let fonts = std::mem::take(&mut picker.waiting);
    let adding = cx.spawn(async move |cx| {
        let catalog = cx
            .background_executor()
            .spawn(async move {
                catalog.add_fonts(&fonts);
                catalog
            })
            .await;
        cx.update(|cx| {
            cx.update_global::<PickerCatalog, _>(|picker, _| {
                picker.catalog = Some(catalog);
                picker.version += 1;
                picker.adding = None;
            });
            add_waiting(cx);
        });
    });
    cx.global_mut::<PickerCatalog>().adding = Some(adding);
}

/// A user-selected font file copied to the fonts folder.
pub struct ImportedFont {
    pub data: Vec<u8>,
    /// The families in the file.
    pub families: Vec<SharedString>,
    /// Whether the folder already contained the file and the font was
    /// already registered.
    pub already_imported: bool,
}

/// Copies the font file at `path` into `folder` under its original name
/// unless the same file is already there. This call blocks, so run it off
/// the UI thread.
pub fn import(path: &Path, folder: &Path) -> anyhow::Result<ImportedFont> {
    let data = std::fs::read(path).with_context(|| format!("Couldn’t read {}.", path.display()))?;
    let families: Vec<SharedString> = FontCatalog::from_fonts(&[&data])
        .families()
        .iter()
        .map(|family| family.name().clone())
        .collect();
    if families.is_empty() {
        return Err(anyhow!("{} isn’t a font file.", file_name(path)));
    }

    std::fs::create_dir_all(folder)
        .with_context(|| format!("Couldn’t make {}.", folder.display()))?;
    let mut target = folder.join(file_name(path));
    let mut copy = 1;
    while target.exists() {
        if std::fs::read(&target).is_ok_and(|existing| existing == data) {
            return Ok(ImportedFont {
                data,
                families,
                already_imported: true,
            });
        }
        copy += 1;
        let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("font");
        let extension = path.extension().and_then(|s| s.to_str()).unwrap_or("ttf");
        target = folder.join(format!("{stem} ({copy}).{extension}"));
    }
    std::fs::write(&target, &data)
        .with_context(|| format!("Couldn’t copy the font to {}.", target.display()))?;
    Ok(ImportedFont {
        data,
        families,
        already_imported: false,
    })
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "font".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_warm_up_includes_transcript_heading_weights() {
        let theme = Theme::default();
        let fonts = app_fonts(&theme);
        for weight in [
            FontWeight::NORMAL,
            FontWeight::MEDIUM,
            FontWeight::SEMIBOLD,
            FontWeight::BOLD,
        ] {
            assert!(
                fonts
                    .iter()
                    .any(|font| { font.family == theme.font_family && font.weight == weight })
            );
        }
        assert!(
            fonts
                .iter()
                .any(|font| font.family == theme.mono_font_family)
        );
    }

    #[test]
    fn a_file_that_isnt_a_font_is_refused_and_not_copied() {
        let folder = tempfile::tempdir().unwrap();
        let source = folder.path().join("notes.ttf");
        std::fs::write(&source, b"not a font").unwrap();
        let fonts = folder.path().join("fonts");
        let error = import(&source, &fonts).err().unwrap();
        assert_eq!(error.to_string(), "notes.ttf isn’t a font file.");
        assert!(!fonts.exists());
    }

    #[test]
    fn only_font_files_are_read_from_the_folder() {
        let folder = tempfile::tempdir().unwrap();
        std::fs::write(folder.path().join("a.TTF"), b"1").unwrap();
        std::fs::write(folder.path().join("b.otf"), b"2").unwrap();
        std::fs::write(folder.path().join("readme.txt"), b"3").unwrap();
        let read: Vec<Vec<u8>> = added(folder.path())
            .into_iter()
            .map(|data| data.into_owned())
            .collect();
        assert_eq!(read, [b"1".to_vec(), b"2".to_vec()]);
        assert!(added(&folder.path().join("missing")).is_empty());
    }
}
