#[cfg(not(target_os = "android"))]
use std::path::Path;
use std::path::PathBuf;
use std::time::Duration;

use crate::error::{Error, Result};

pub const APP_NAME: &str = "Noteon";
pub const DATABASE_FILE: &str = "noteon.sqlite";
pub const WINDOW_TITLE: &str = "Noteon — Make room for your thoughts.";
pub const UNTITLED: &str = "Untitled";
pub const BLOCK_BATCH_SIZE: usize = 128;
pub const CACHED_BATCHES: usize = 8;
pub const AUTOSAVE_DELAY: Duration = Duration::from_millis(450);
pub const SEARCH_DELAY: Duration = Duration::from_millis(180);
pub const SEARCH_LIMIT: usize = 50;
pub const MAX_IMPORT_BYTES: u64 = 16 * 1024 * 1024;
pub const SIDEBAR_WIDTH: f32 = 258.0;
pub const ASSISTANT_PANEL_WIDTH: f32 = 380.0;
pub const ASSISTANT_PANEL_MIN_WIDTH: f32 = 280.0;
pub const MIN_FONT_SCALE: f32 = 0.8;
pub const MAX_FONT_SCALE: f32 = 1.5;
pub const DEFAULT_FONT_SCALE: f32 = 1.0;
pub const COLOR_ICONS: &[(&str, &str)] = include!("ui/icons/color.rs");

const LEGACY_MONOCHROME_ICONS: &[(&str, &str)] = &[
    ("sparkles", "✦"),
    ("four star", "✧"),
    ("page", "▤"),
    ("check", "☑"),
    ("white diamond", "◇"),
    ("menu", "☰"),
    ("circle", "○"),
    ("star", "★"),
    ("star hollow", "☆"),
    ("star circled", "✪"),
    ("burst", "✶"),
    ("sunburst", "✹"),
    ("grid", "▦"),
    ("square striped", "▨"),
    ("black square", "■"),
    ("white square", "□"),
    ("ballot x", "☒"),
    ("empty box", "☐"),
    ("black diamond", "◆"),
    ("lozenge", "◈"),
    ("hexagon", "⬡"),
    ("hexagon filled", "⬢"),
    ("circle black", "●"),
    ("fisheye", "◉"),
    ("bullseye", "⦿"),
    ("dotted circle", "◌"),
    ("play", "▶"),
    ("triangle", "▲"),
    ("down triangle", "▼"),
    ("pointer right", "▷"),
    ("pointer left", "◁"),
    ("cross", "❖"),
    ("flower", "✿"),
    ("floret", "❀"),
    ("gear", "⚙"),
    ("flag black", "⚑"),
    ("flag white", "⚐"),
    ("anchor", "⚓"),
    ("swords", "⚔"),
    ("scales", "⚖"),
    ("hourglass", "⌛"),
    ("scissors", "✂"),
    ("pencil", "✎"),
    ("envelope", "✉"),
    ("airplane", "✈"),
    ("search", "⌕"),
    ("command", "⌘"),
    ("option", "⌥"),
    ("shift", "⇧"),
    ("sun", "☼"),
    ("crescent", "☽"),
    ("lightning", "⚡"),
    ("heart", "♥"),
    ("music", "♫"),
    ("paragraph", "¶"),
    ("section", "§"),
    ("asterisk", "※"),
];

pub(crate) const MONOCHROME_GLYPHS: &[(&str, &str, &str)] = include!("ui/icons/monochrome.rs");

pub const MONOCHROME_ICONS: &[(&str, &str)] = &{
    let mut icons = [("", ""); LEGACY_MONOCHROME_ICONS.len() + MONOCHROME_GLYPHS.len()];
    let mut index = 0;
    while index < LEGACY_MONOCHROME_ICONS.len() {
        icons[index] = LEGACY_MONOCHROME_ICONS[index];
        index += 1;
    }
    let mut glyph_index = 0;
    while glyph_index < MONOCHROME_GLYPHS.len() {
        let (name, value, _) = MONOCHROME_GLYPHS[glyph_index];
        icons[index + glyph_index] = (name, value);
        glyph_index += 1;
    }
    icons
};

pub const PAGE_ICONS: &[(&str, &str)] = COLOR_ICONS;

pub fn is_color_icon(icon: &str) -> bool {
    COLOR_ICONS.iter().any(|&(_, candidate)| candidate == icon)
}

#[derive(Clone, Copy)]
pub enum SettingKey {
    LastPage,
    Dark,
    LightBackground,
    DarkBackground,
    AccentColor,
    FontScale,
    DockLayout,
    SidebarPinned,
    CustomTheme,
}

impl SettingKey {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::LastPage => "last_page",
            Self::Dark => "dark",
            Self::LightBackground => "light_background",
            Self::DarkBackground => "dark_background",
            Self::AccentColor => "accent_color",
            Self::FontScale => "font_scale",
            Self::DockLayout => "dock_layout",
            Self::SidebarPinned => "sidebar_pinned",
            Self::CustomTheme => "custom_theme",
        }
    }
}

pub fn data_directory() -> Result<PathBuf> {
    if let Some(path) = std::env::var_os("NOTEON_DATA_DIR") {
        return Ok(PathBuf::from(path));
    }
    #[cfg(target_os = "android")]
    return crate::platform::android::data_directory().ok_or(Error::DataDirectory);
    #[cfg(not(target_os = "android"))]
    desktop_data_directory()
}

#[cfg(not(target_os = "android"))]
fn desktop_data_directory() -> Result<PathBuf> {
    let executable = std::env::current_exe()?;
    let directory = executable
        .parent()
        .ok_or(Error::DataDirectory)?
        .join("data");
    if let Some(legacy) = directories::ProjectDirs::from("", "Kargalar", APP_NAME) {
        migrate_legacy_data(legacy.data_local_dir(), &directory)?;
    }
    Ok(directory)
}

#[cfg(not(target_os = "android"))]
fn migrate_legacy_data(source: &Path, destination: &Path) -> Result<()> {
    if destination.exists() || !source.join(DATABASE_FILE).is_file() {
        return Ok(());
    }
    match std::fs::rename(source, destination) {
        Ok(()) => return Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::CrossesDevices => {}
        Err(error) => return Err(error.into()),
    }
    let staging = destination.with_extension(format!("migration-{}", std::process::id()));
    std::fs::create_dir(&staging)?;
    let result = (|| {
        copy_legacy_files(source, &staging)?;
        let database = rusqlite::Connection::open(source.join(DATABASE_FILE))?;
        database.backup(rusqlite::MAIN_DB, staging.join(DATABASE_FILE), None)?;
        std::fs::rename(&staging, destination)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_dir_all(&staging);
    }
    result
}

#[cfg(not(target_os = "android"))]
fn copy_legacy_files(source: &Path, destination: &Path) -> Result<()> {
    for entry in std::fs::read_dir(source)? {
        let entry = entry?;
        let path = entry.path();
        let target = destination.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            std::fs::create_dir(&target)?;
            copy_legacy_files(&path, &target)?;
        } else if entry.file_type()?.is_file()
            && !(source.join(DATABASE_FILE).is_file()
                && matches!(
                    entry.file_name().to_str(),
                    Some("noteon.sqlite" | "noteon.sqlite-wal" | "noteon.sqlite-shm")
                ))
        {
            std::fs::copy(path, target)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_workspace_moves_without_copying_or_overwriting() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("legacy");
        let destination = root.path().join("data");
        std::fs::create_dir(&source).unwrap();
        std::fs::write(source.join(DATABASE_FILE), b"workspace").unwrap();
        std::fs::write(source.join("attachment"), b"media").unwrap();
        migrate_legacy_data(&source, &destination).unwrap();
        assert!(!source.exists());
        assert_eq!(
            std::fs::read(destination.join("attachment")).unwrap(),
            b"media"
        );
        std::fs::create_dir(&source).unwrap();
        std::fs::write(source.join(DATABASE_FILE), b"other").unwrap();
        migrate_legacy_data(&source, &destination).unwrap();
        assert_eq!(
            std::fs::read(destination.join(DATABASE_FILE)).unwrap(),
            b"workspace"
        );
    }

    #[test]
    fn test_icon_separation() {
        assert!(!COLOR_ICONS.is_empty());
        assert!(!MONOCHROME_ICONS.is_empty());
        assert!(is_color_icon("😀"));
        assert!(is_color_icon("🚀"));
        assert!(!is_color_icon("✦"));
        assert!(!is_color_icon("▤"));
    }

    #[test]
    fn test_all_color_icons_have_twemoji() {
        let mut seen = std::collections::HashSet::new();
        for &(name, icon) in COLOR_ICONS {
            assert!(
                seen.insert(icon.replace('\u{fe0f}', "")),
                "Duplicate: {name}"
            );
            assert!(
                crate::ui::emoji_image_source(icon).is_some(),
                "Emoji for '{}' ({}) should resolve to a valid Twemoji SVG",
                name,
                icon
            );
        }
        assert!(seen.len() >= 194 * 5);
    }
}
