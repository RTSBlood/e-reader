//! Conversions between the reader view of the core and the Slint models.

use super::PageTone;
use crate::{DocError as UiError, PageRectData, ReaderUi, TileData, TurnKind};
use e_reader_core::document::{DocInfo, ErrorCode, Format};
use e_reader_core::filters::PageFilter;
use e_reader_core::geometry::{PageSize, RectF};
use e_reader_core::settings::{ImageModeSetting, ReadingMode, Settings};
use e_reader_core::view::{Display, NavKey, ViewConfig};
use slint::{Image, Model, VecModel};

/// Reading mode at the first opening of a book, and whether it is a guess
/// that measured page sizes may revise.
pub(super) fn default_mode(
    info: &DocInfo,
    sizes: &[PageSize],
    settings: &Settings,
) -> (ReadingMode, bool) {
    match info.format {
        Format::Pdf | Format::Epub => (settings.default_mode_documents, false),
        _ => match settings.default_mode_images {
            ImageModeSetting::Paged => (ReadingMode::Paged, false),
            ImageModeSetting::Scroll => (ReadingMode::Scroll, false),
            ImageModeSetting::Auto => {
                let mut aspects: Vec<f64> = sizes
                    .iter()
                    .filter(|s| s.exact)
                    .take(10)
                    .map(PageSize::aspect)
                    .collect();
                aspects.sort_by(f64::total_cmp);
                let median = aspects.get(aspects.len() / 2).copied().unwrap_or(1.0);
                let mode = if median >= 2.0 {
                    ReadingMode::Scroll
                } else {
                    ReadingMode::Paged
                };
                (mode, sizes.iter().any(|s| !s.exact))
            }
        },
    }
}

pub(super) fn view_config(
    info: &DocInfo,
    mode: ReadingMode,
    settings: &Settings,
    tone: PageTone,
) -> ViewConfig {
    let pdf = info.format == Format::Pdf;
    let filter = match tone {
        PageTone::Sepia if pdf => PageFilter::Sepia,
        PageTone::Dark if pdf && settings.pdf_invert_dark => PageFilter::Invert,
        _ => PageFilter::None,
    };
    ViewConfig {
        mode,
        fit: settings.paged_fit,
        direction: settings.reading_direction,
        transition: settings.page_transition,
        tap_zones: settings.tap_zones,
        scroll_max_width: f64::from(settings.scroll_max_width),
        scroll_gap: if pdf { 8.0 } else { 0.0 },
        zoom_enabled: info.caps.zoom,
        filter,
    }
}

pub(super) fn ui_error(code: ErrorCode) -> UiError {
    match code {
        ErrorCode::NotFound => UiError::NotFound,
        ErrorCode::Unsupported => UiError::Unsupported,
        ErrorCode::Corrupt => UiError::Corrupt,
        ErrorCode::PasswordRequired => UiError::PasswordRequired,
        ErrorCode::PasswordIncorrect => UiError::PasswordIncorrect,
        ErrorCode::Drm => UiError::Drm,
        ErrorCode::TooLarge => UiError::TooLarge,
        ErrorCode::EngineMissing => UiError::EngineMissing,
        ErrorCode::Io => UiError::Io,
    }
}

fn logical(v: f64, scale: f32) -> f32 {
    (v / f64::from(scale)) as f32
}

pub(super) fn page_data(rect: &RectF, scale: f32) -> PageRectData {
    PageRectData {
        x: logical(rect.x, scale),
        y: logical(rect.y, scale),
        width: logical(rect.width, scale),
        height: logical(rect.height, scale),
    }
}

pub(super) fn tile_data(rect: &RectF, image: Image, scale: f32) -> TileData {
    TileData {
        x: logical(rect.x, scale),
        y: logical(rect.y, scale),
        width: logical(rect.width, scale),
        height: logical(rect.height, scale),
        image,
    }
}

pub(super) fn set_turn(ui: &ReaderUi<'_>, display: &Display, scale: f32) {
    let Some(turn) = display.turn else {
        ui.set_turn(TurnKind::None);
        return;
    };
    ui.set_rtl(turn.rtl);
    let Some(curl) = turn.curl else {
        ui.set_turn(TurnKind::Slide);
        return;
    };
    let l = |v: f64| logical(v, scale);
    ui.set_top_x(l(turn.top.x));
    ui.set_top_y(l(turn.top.y));
    ui.set_top_width(l(turn.top.width));
    ui.set_top_height(l(turn.top.height));
    ui.set_flat_x(l(curl.flat.x));
    ui.set_flat_width(l(curl.flat.width));
    ui.set_under_shadow_x(l(curl.under_shadow.x));
    ui.set_under_shadow_width(l(curl.under_shadow.width));
    ui.set_under_shadow_alpha(curl.under_shadow.alpha as f32);
    ui.set_flap_x(l(curl.flap.x));
    ui.set_flap_width(l(curl.flap.width));
    ui.set_flap_shadow_x(l(curl.flap_shadow.x));
    ui.set_flap_shadow_width(l(curl.flap_shadow.width));
    ui.set_flap_shadow_alpha(curl.flap_shadow.alpha as f32);
    ui.set_turn(TurnKind::Curl);
}

/// Updates only the rows that change.
pub(super) fn sync<T: Clone + PartialEq + 'static>(model: &VecModel<T>, rows: Vec<T>) {
    let old = model.row_count();
    for (i, row) in rows.iter().enumerate() {
        if i < old {
            if model.row_data(i).as_ref() != Some(row) {
                model.set_row_data(i, row.clone());
            }
        } else {
            model.push(row.clone());
        }
    }
    for i in (rows.len()..old).rev() {
        model.remove(i);
    }
}

/// Navigation key for a Slint key text, if it is one.
pub fn nav_key(text: &str, ctrl: bool, shift: bool) -> Option<NavKey> {
    use slint::platform::Key;
    let is = |key: Key| text == slint::SharedString::from(key).as_str();
    Some(if is(Key::RightArrow) {
        NavKey::Right
    } else if is(Key::LeftArrow) {
        NavKey::Left
    } else if is(Key::UpArrow) {
        NavKey::Up
    } else if is(Key::DownArrow) {
        NavKey::Down
    } else if is(Key::PageDown) || (text == " " && !shift) {
        NavKey::PageDown
    } else if is(Key::PageUp) || (text == " " && shift) {
        NavKey::PageUp
    } else if is(Key::Home) {
        NavKey::Home
    } else if is(Key::End) {
        NavKey::End
    } else if ctrl && (text == "+" || text == "=") {
        NavKey::ZoomIn
    } else if ctrl && text == "-" {
        NavKey::ZoomOut
    } else if ctrl && text == "0" {
        NavKey::ZoomReset
    } else {
        return None;
    })
}
