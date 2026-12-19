//! Controller of the settings screen: shows the settings and turns the
//! choices of the screen into changes of the settings.

use crate::{AppWindow, SettingKey, SettingsUi};
use e_reader_core::settings::*;
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

/// Copies the settings into the screen.
pub fn show(window: &AppWindow, s: &Settings) {
    let ui = window.global::<SettingsUi>();
    ui.set_language(match s.language {
        Language::System => 0,
        Language::En => 1,
        Language::Fr => 2,
    });
    ui.set_theme(match s.theme {
        ThemeSetting::System => 0,
        ThemeSetting::Light => 1,
        ThemeSetting::Sepia => 2,
        ThemeSetting::Dark => 3,
    });
    ui.set_keep_screen_on(s.keep_screen_on);
    ui.set_dimmer(s.dimmer);
    ui.set_mode_documents(match s.default_mode_documents {
        ReadingMode::Paged => 0,
        ReadingMode::Scroll => 1,
    });
    ui.set_mode_images(match s.default_mode_images {
        ImageModeSetting::Auto => 0,
        ImageModeSetting::Paged => 1,
        ImageModeSetting::Scroll => 2,
    });
    ui.set_transition(transition_index(s.page_transition));
    ui.set_direction(i32::from(s.reading_direction == Direction::Rtl));
    ui.set_tap_zones(s.tap_zones);
    ui.set_fit(i32::from(s.paged_fit == Fit::Width));
    ui.set_scroll_max_width(s.scroll_max_width as f32);
    ui.set_pdf_invert(s.pdf_invert_dark);
    ui.set_epub_font(match s.epub_font {
        EpubFont::Literata => 0,
        EpubFont::SystemSerif => 1,
        EpubFont::SystemSans => 2,
    });
    ui.set_epub_font_size(s.epub_font_size as f32);
    ui.set_epub_line_height(s.epub_line_height);
    ui.set_epub_margin(s.epub_margin as f32);
    ui.set_epub_justify(s.epub_justify);
    let folders: Vec<SharedString> = s
        .library_folders
        .iter()
        .map(|f| f.to_string_lossy().into_owned().into())
        .collect();
    ui.set_folders(ModelRc::new(VecModel::from(folders)));
    ui.set_mobile(cfg!(target_os = "android"));
}

pub fn transition_index(transition: PageTransition) -> i32 {
    match transition {
        PageTransition::Curl => 0,
        PageTransition::Slide => 1,
        PageTransition::None => 2,
    }
}

pub fn transition_of(index: i32) -> PageTransition {
    match index {
        1 => PageTransition::Slide,
        2 => PageTransition::None,
        _ => PageTransition::Curl,
    }
}

pub fn theme_of(index: i32) -> ThemeSetting {
    match index {
        1 => ThemeSetting::Light,
        2 => ThemeSetting::Sepia,
        3 => ThemeSetting::Dark,
        _ => ThemeSetting::System,
    }
}

/// Applies a choice among options.
pub fn set_choice(s: &mut Settings, key: SettingKey, index: i32) {
    match key {
        SettingKey::Language => {
            s.language = match index {
                1 => Language::En,
                2 => Language::Fr,
                _ => Language::System,
            }
        }
        SettingKey::Theme => s.theme = theme_of(index),
        SettingKey::ModeDocuments => {
            s.default_mode_documents = if index == 1 {
                ReadingMode::Scroll
            } else {
                ReadingMode::Paged
            }
        }
        SettingKey::ModeImages => {
            s.default_mode_images = match index {
                1 => ImageModeSetting::Paged,
                2 => ImageModeSetting::Scroll,
                _ => ImageModeSetting::Auto,
            }
        }
        SettingKey::Transition => s.page_transition = transition_of(index),
        SettingKey::Direction => {
            s.reading_direction = if index == 1 {
                Direction::Rtl
            } else {
                Direction::Ltr
            }
        }
        SettingKey::Fit => s.paged_fit = if index == 1 { Fit::Width } else { Fit::Page },
        SettingKey::EpubFont => {
            s.epub_font = match index {
                1 => EpubFont::SystemSerif,
                2 => EpubFont::SystemSans,
                _ => EpubFont::Literata,
            }
        }
        _ => {}
    }
}

/// Applies a number from a slider.
pub fn set_number(s: &mut Settings, key: SettingKey, value: f32) {
    match key {
        SettingKey::Dimmer => s.dimmer = value,
        SettingKey::ScrollMaxWidth => s.scroll_max_width = value.round() as u32,
        SettingKey::EpubFontSize => s.epub_font_size = value.round() as u32,
        SettingKey::EpubLineHeight => s.epub_line_height = (value * 10.0).round() / 10.0,
        SettingKey::EpubMargin => s.epub_margin = value.round() as u32,
        _ => {}
    }
}

/// Applies a switch.
pub fn set_switch(s: &mut Settings, key: SettingKey, on: bool) {
    match key {
        SettingKey::KeepScreenOn => s.keep_screen_on = on,
        SettingKey::TapZones => s.tap_zones = on,
        SettingKey::PdfInvert => s.pdf_invert_dark = on,
        SettingKey::EpubJustify => s.epub_justify = on,
        _ => {}
    }
}
