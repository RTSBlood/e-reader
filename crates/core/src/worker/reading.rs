//! Interactive jobs of the reader: outline, search and highlights.

use super::{DocState, Job, Progress, WorkerEvent};
use crate::document::MAX_HITS;
use std::time::Instant;

/// Reads the outline of the open document.
pub struct LoadOutline {
    pub epoch: u64,
}

impl Job for LoadOutline {
    fn run(&mut self, state: &mut DocState, _: Instant, emit: &dyn Fn(WorkerEvent)) -> Progress {
        if state.epoch != self.epoch {
            return Progress::Done;
        }
        if let Some(doc) = state.doc.as_mut() {
            let items = doc.outline().unwrap_or_default();
            emit(WorkerEvent::OutlineReady {
                epoch: self.epoch,
                items,
            });
        }
        Progress::Done
    }
}

/// Searches every section of the open document, a slice at a time.
pub struct Search {
    pub epoch: u64,
    /// Identifies the query, to ignore the results of a replaced one.
    pub id: u64,
    pub query: String,
    pub next: usize,
    pub found: usize,
}

impl Job for Search {
    fn run(
        &mut self,
        state: &mut DocState,
        deadline: Instant,
        emit: &dyn Fn(WorkerEvent),
    ) -> Progress {
        if state.epoch != self.epoch {
            return Progress::Done;
        }
        let Some(doc) = state.doc.as_mut() else {
            return Progress::Done;
        };
        let total = doc.section_count();
        let mut hits = Vec::new();
        while self.next < total && self.found < MAX_HITS && Instant::now() < deadline {
            let mut section = doc.search(self.next, &self.query).unwrap_or_default();
            section.truncate(MAX_HITS - self.found);
            self.found += section.len();
            hits.extend(section);
            self.next += 1;
        }
        let done = self.next >= total || self.found >= MAX_HITS;
        emit(WorkerEvent::SearchProgress {
            epoch: self.epoch,
            id: self.id,
            hits,
            searched: self.next,
            total,
            done,
        });
        if done {
            Progress::Done
        } else {
            Progress::Again
        }
    }
}

/// Finds the rectangles of `query` on a few pages.
pub struct Highlights {
    pub epoch: u64,
    pub pages: Vec<usize>,
    pub query: String,
}

impl Job for Highlights {
    fn run(&mut self, state: &mut DocState, _: Instant, emit: &dyn Fn(WorkerEvent)) -> Progress {
        if state.epoch != self.epoch {
            return Progress::Done;
        }
        let Some(doc) = state.doc.as_mut() else {
            return Progress::Done;
        };
        for &page in &self.pages {
            let rects = doc.highlights(page, &self.query).unwrap_or_default();
            emit(WorkerEvent::HighlightsReady {
                epoch: self.epoch,
                page,
                rects,
            });
        }
        Progress::Done
    }
}
