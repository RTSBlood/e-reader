//! Reflowable documents (EPUB): the layout follows the reading area and the
//! settings, and positions are kept as chapter and character.

use super::{PageTone, Reader};
use crate::ReaderStatus;
use e_reader_core::document::LayoutParams;
use e_reader_core::geometry::PageSize;
use e_reader_core::settings::{ReadingMode, Settings};
use e_reader_core::view::{Anchor, ReaderView, ReflowMap};
use std::time::Instant;

impl Reader {
    pub fn is_reflowable(&self) -> bool {
        self.session
            .as_ref()
            .and_then(|s| s.info.as_ref())
            .is_some_and(|i| i.caps.reflowable)
    }

    /// The layout the document needs now, if it differs from the last one asked for.
    pub fn wanted_layout(&self, settings: &Settings) -> Option<LayoutParams> {
        let session = self.session.as_ref()?;
        if !self.is_reflowable() || self.area.0 < 1.0 || self.area.1 < 1.0 {
            return None;
        }
        let settings = session.book.apply(settings);
        let scroll =
            session.book.mode.unwrap_or(settings.default_mode_documents) == ReadingMode::Scroll;
        let width = if scroll {
            self.area.0.min(settings.scroll_max_width as f32)
        } else {
            self.area.0
        };
        let params = LayoutParams {
            scroll,
            width: width.floor(),
            height: self.area.1.floor(),
            font: settings.epub_font,
            font_size: settings.epub_font_size as f32,
            line_height: settings.epub_line_height,
            margin: settings.epub_margin as f32,
            justify: settings.epub_justify,
            scale: self.scale,
        };
        (session.layout.as_ref() != Some(&params)).then_some(params)
    }

    /// The document thread paginates again for `params`, under a new epoch.
    pub fn layout_requested(&mut self, epoch: u64, params: LayoutParams) {
        if let Some(session) = self.session.as_mut() {
            session.epoch = epoch;
            session.layout = Some(params);
            session.arrived.clear();
        }
    }

    pub fn layout_progress(&mut self, epoch: u64, done: f32) {
        if self.epoch() == Some(epoch) && self.view().is_none() {
            self.with_ui(|ui| ui.set_layout_progress(done));
        }
    }

    /// New pages: keeps the reading position, as chapter and character.
    pub fn layout_ready(
        &mut self,
        epoch: u64,
        sizes: Vec<PageSize>,
        map: ReflowMap,
        settings: &Settings,
        tone: PageTone,
    ) {
        let position = self.reflow_position();
        let viewport = self.viewport();
        let scale = f64::from(self.scale);
        let Some(session) = self.session.as_mut().filter(|s| s.epoch == epoch) else {
            return;
        };
        let Some(info) = session.info.clone() else {
            return;
        };
        let settings = session.book.apply(settings);
        let mode = if session.layout.as_ref().is_some_and(|p| p.scroll) {
            ReadingMode::Scroll
        } else {
            ReadingMode::Paged
        };
        let cfg = super::view_config(&info, mode, &settings, tone);
        let mut view = ReaderView::new(cfg, sizes, viewport, scale, epoch);
        let anchor = position
            .or(session.book.position)
            .unwrap_or(Anchor::Reflow {
                section: 0,
                offset: 0,
            });
        let (page, frac) = map.to_fixed(anchor);
        view.restore(Anchor::Fixed {
            page: page as u32,
            frac,
        });
        session.view = Some(view);
        session.reflow = Some(map);
        // Pages of the previous layout.
        session.failed.clear();
        self.remember_place(anchor);
        self.tiles.clear();
        self.with_ui(|ui| {
            ui.set_status(ReaderStatus::Ready);
            ui.set_layout_progress(0.0);
        });
        self.refresh(Instant::now());
    }

    /// Notes that the view shows `anchor`, a chapter and character.
    pub(super) fn remember_place(&mut self, anchor: Anchor) {
        if let Some(session) = self.session.as_mut()
            && let Some(view) = session.view.as_ref()
            && matches!(anchor, Anchor::Reflow { .. })
        {
            session.placed = Some((view.anchor(), anchor));
        }
    }

    /// The position of a reflowable document, as chapter and character.
    pub(super) fn reflow_position(&self) -> Option<Anchor> {
        let session = self.session.as_ref()?;
        let (view, map) = (session.view.as_ref()?, session.reflow.as_ref()?);
        if let Some((place, anchor)) = session.placed
            && place == view.anchor()
        {
            return Some(anchor);
        }
        match view.anchor() {
            Anchor::Fixed { page, frac } => Some(map.to_reflow(page as usize, frac)),
            reflow => Some(reflow),
        }
    }

    /// A position as page and fraction, whatever its kind.
    pub(super) fn to_fixed(&self, anchor: Anchor) -> Anchor {
        match (
            anchor,
            self.session.as_ref().and_then(|s| s.reflow.as_ref()),
        ) {
            (Anchor::Reflow { .. }, Some(map)) => {
                let (page, frac) = map.to_fixed(anchor);
                Anchor::Fixed {
                    page: page as u32,
                    frac,
                }
            }
            _ => anchor,
        }
    }

    /// Page number (from 1) of a position, for bookmarks.
    pub fn page_number(&self, anchor: Anchor) -> i32 {
        match self.to_fixed(anchor) {
            Anchor::Fixed { page, .. } => page as i32 + 1,
            Anchor::Reflow { section, .. } => section as i32 + 1,
        }
    }

    /// Reading progress of a reflowable document, from its characters.
    pub(super) fn reflow_progress(&self, anchor: Anchor) -> Option<f32> {
        self.session
            .as_ref()?
            .reflow
            .as_ref()
            .map(|map| map.progress(anchor))
    }
}
