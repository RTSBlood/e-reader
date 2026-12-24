//! User settings, stored in `settings.json`.
//!
//! Unknown fields are ignored and missing ones take their default value, so
//! that files written by older or newer versions still load.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Language {
    #[default]
    System,
    En,
    Fr,
}

impl Language {
    /// Bundled translation to select: `"fr"` or `""` (English, the source language).
    pub fn resolve(self, system_locale: Option<&str>) -> &'static str {
        match self {
            Language::En => "",
            Language::Fr => "fr",
            Language::System => match system_locale {
                Some(locale) if locale.to_ascii_lowercase().starts_with("fr") => "fr",
                _ => "",
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ThemeSetting {
    #[default]
    System,
    Light,
    Sepia,
    Dark,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ReadingMode {
    #[default]
    Paged,
    Scroll,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ImageModeSetting {
    #[default]
    Auto,
    Paged,
    Scroll,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PageTransition {
    #[default]
    Curl,
    Slide,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Direction {
    #[default]
    Ltr,
    Rtl,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Fit {
    #[default]
    Page,
    Width,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum EpubFont {
    #[default]
    Literata,
    SystemSerif,
    SystemSans,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LibrarySort {
    #[default]
    Recent,
    Title,
    Added,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowSize {
    pub width: u32,
    pub height: u32,
}

impl Default for WindowSize {
    fn default() -> Self {
        WindowSize {
            width: 1100,
            height: 800,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub language: Language,
    pub theme: ThemeSetting,
    pub keep_screen_on: bool,
    /// Black veil over the reading area, 0.0 to 0.8.
    pub dimmer: f32,
    pub default_mode_documents: ReadingMode,
    pub default_mode_images: ImageModeSetting,
    pub page_transition: PageTransition,
    pub reading_direction: Direction,
    pub tap_zones: bool,
    pub paged_fit: Fit,
    /// Logical pixels, 480 to 2000.
    pub scroll_max_width: u32,
    pub pdf_invert_dark: bool,
    pub epub_font: EpubFont,
    /// Logical pixels, 12 to 32.
    pub epub_font_size: u32,
    /// 1.2 to 2.0.
    pub epub_line_height: f32,
    /// Logical pixels, 8 to 64.
    pub epub_margin: u32,
    pub epub_justify: bool,
    pub library_sort: LibrarySort,
    #[serde(serialize_with = "crate::storage::paths_text")]
    pub library_folders: Vec<PathBuf>,
    #[serde(serialize_with = "crate::storage::optional_path_text")]
    pub last_browser_dir: Option<PathBuf>,
    pub window_size: WindowSize,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            language: Language::System,
            theme: ThemeSetting::System,
            keep_screen_on: true,
            dimmer: 0.0,
            default_mode_documents: ReadingMode::Paged,
            default_mode_images: ImageModeSetting::Auto,
            page_transition: PageTransition::Curl,
            reading_direction: Direction::Ltr,
            tap_zones: true,
            paged_fit: Fit::Page,
            scroll_max_width: 900,
            pdf_invert_dark: true,
            epub_font: EpubFont::Literata,
            epub_font_size: 18,
            epub_line_height: 1.5,
            epub_margin: 24,
            epub_justify: false,
            library_sort: LibrarySort::Recent,
            library_folders: Vec::new(),
            last_browser_dir: None,
            window_size: WindowSize::default(),
        }
    }
}

impl Settings {
    /// Brings every numeric value back into its allowed range.
    pub fn clamp(&mut self) {
        let finite_or = |v: f32, d: f32| if v.is_finite() { v } else { d };
        self.dimmer = finite_or(self.dimmer, 0.0).clamp(0.0, 0.8);
        self.scroll_max_width = self.scroll_max_width.clamp(480, 2000);
        self.epub_font_size = self.epub_font_size.clamp(12, 32);
        self.epub_line_height = finite_or(self.epub_line_height, 1.5).clamp(1.2, 2.0);
        self.epub_margin = self.epub_margin.clamp(8, 64);
        self.window_size.width = self.window_size.width.clamp(320, 16384);
        self.window_size.height = self.window_size.height.clamp(320, 16384);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_and_unknown_fields() {
        let s: Settings = serde_json::from_str(r#"{"theme":"dark","future_key":3}"#).unwrap();
        assert_eq!(s.theme, ThemeSetting::Dark);
        assert_eq!(s.epub_font_size, 18);
        assert!(s.keep_screen_on);
    }

    #[test]
    fn clamps_out_of_range_values() {
        let mut s = Settings {
            dimmer: 3.0,
            epub_font_size: 2,
            epub_line_height: f32::NAN,
            ..Settings::default()
        };
        s.clamp();
        assert_eq!(s.dimmer, 0.8);
        assert_eq!(s.epub_font_size, 12);
        assert_eq!(s.epub_line_height, 1.5);
    }

    #[test]
    fn resolves_language() {
        assert_eq!(Language::System.resolve(Some("fr-FR")), "fr");
        assert_eq!(Language::System.resolve(Some("en-US")), "");
        assert_eq!(Language::System.resolve(None), "");
        assert_eq!(Language::Fr.resolve(Some("de")), "fr");
    }

    #[test]
    fn round_trip() {
        let s = Settings {
            page_transition: PageTransition::Slide,
            ..Settings::default()
        };
        let json = serde_json::to_string(&s).unwrap();
        assert_eq!(serde_json::from_str::<Settings>(&json).unwrap(), s);
    }
}
