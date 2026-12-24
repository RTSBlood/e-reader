//! Controller of the built-in file browser. Folders are listed on a short
//! thread so that the interface never waits for the disk.

use crate::library_ui::format_of;
use crate::models::sync;
use crate::{AppWindow, BrowserEntry, BrowserUi, Place, PlaceKind};
use e_reader_core::scan::Listing;
use slint::{ComponentHandle, VecModel};
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// Average width of a character of the path, to truncate it in the middle.
const CHAR_WIDTH: f32 = 7.5;

pub struct Browser {
    ui: slint::Weak<AppWindow>,
    entries: Rc<VecModel<BrowserEntry>>,
    places: Rc<VecModel<Place>>,
    place_paths: Vec<PathBuf>,
    pub dir: Option<PathBuf>,
    listing: Listing,
    width: f32,
    /// Number of the latest listing asked for; older answers are ignored.
    pub request: u64,
}

impl Browser {
    pub fn new(window: &AppWindow) -> Self {
        let entries = Rc::new(VecModel::default());
        let places = Rc::new(VecModel::default());
        let ui = window.global::<BrowserUi>();
        ui.set_entries(entries.clone().into());
        ui.set_places(places.clone().into());
        Browser {
            ui: window.as_weak(),
            entries,
            places,
            place_paths: Vec::new(),
            dir: None,
            listing: Listing::default(),
            width: 400.0,
            request: 0,
        }
    }

    pub fn set_places(&mut self, places: Vec<(PlaceKind, String, PathBuf)>) {
        self.place_paths = places.iter().map(|p| p.2.clone()).collect();
        let rows = places
            .into_iter()
            .map(|(kind, name, _)| Place {
                kind,
                name: name.into(),
            })
            .collect();
        sync(&self.places, rows);
    }

    pub fn place(&self, index: usize) -> Option<PathBuf> {
        self.place_paths.get(index).cloned()
    }

    /// Starts listing `dir`; returns the request number to match the answer.
    pub fn begin(&mut self, dir: PathBuf) -> u64 {
        self.request += 1;
        self.dir = Some(dir);
        self.show_path();
        self.request
    }

    /// The listing of request `request` arrived.
    pub fn listed(&mut self, request: u64, result: std::io::Result<Listing>) {
        if request != self.request {
            return;
        }
        let failed = result.is_err();
        self.listing = result.unwrap_or_default();
        let rows = self
            .listing
            .entries
            .iter()
            .map(|e| BrowserEntry {
                name: e.name.clone().into(),
                folder: e.format.is_none(),
                format: e.format.map_or(crate::BookFormat::Pdf, format_of),
                size: e.size as f32 / (1024.0 * 1024.0),
            })
            .collect();
        sync(&self.entries, rows);
        let has_images = self.listing.has_images;
        let can_go_up = self.parent().is_some();
        self.with_ui(|ui| {
            ui.set_listing(request as i32);
            ui.set_failed(failed);
            ui.set_has_images(has_images);
            ui.set_can_go_up(can_go_up);
        });
    }

    pub fn entry(&self, index: usize) -> Option<&e_reader_core::scan::Entry> {
        self.listing.entries.get(index)
    }

    pub fn parent(&self) -> Option<PathBuf> {
        self.dir
            .as_deref()
            .and_then(Path::parent)
            .map(Path::to_path_buf)
    }

    pub fn set_width(&mut self, width: f32) {
        self.width = width;
        self.show_path();
    }

    fn show_path(&self) {
        let text = self
            .dir
            .as_deref()
            .map(|d| d.to_string_lossy().into_owned())
            .unwrap_or_default();
        let max = (self.width / CHAR_WIDTH).max(8.0) as usize;
        let shown = middle_truncate(&text, max);
        self.with_ui(|ui| ui.set_path(shown.into()));
    }

    fn with_ui(&self, f: impl FnOnce(BrowserUi<'_>)) {
        if let Some(window) = self.ui.upgrade() {
            f(window.global::<BrowserUi>());
        }
    }
}

/// Keeps the start and the end of `text`, with an ellipsis in the middle.
pub fn middle_truncate(text: &str, max: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= max {
        return text.to_string();
    }
    let keep = max.saturating_sub(1);
    let head = keep / 2;
    let tail = keep - head;
    let mut out: String = chars[..head].iter().collect();
    out.push('…');
    out.extend(&chars[chars.len() - tail..]);
    out
}

#[cfg(test)]
mod tests {
    use super::middle_truncate;

    #[test]
    fn truncates_in_the_middle() {
        assert_eq!(middle_truncate("short", 10), "short");
        assert_eq!(middle_truncate("abcdefghij", 5), "ab…ij");
        assert_eq!(middle_truncate("éèàùç-öäüßñ", 6), "éè…üßñ");
    }
}
