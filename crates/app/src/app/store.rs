//! Writes the data files on a thread of their own, so that the interface
//! never waits for the disk. Writes keep their order.

use e_reader_core::library::Library;
use e_reader_core::storage::{to_json, write_atomic};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread::JoinHandle;
use std::time::Duration;

enum Write {
    Settings(Vec<u8>),
    Library(Box<Library>),
    /// Answers once everything sent before is on disk.
    Sync(Sender<()>),
}

/// The files to write; none for one that must not be replaced.
pub struct Files {
    pub settings: Option<PathBuf>,
    pub library: Option<PathBuf>,
}

pub struct Store {
    sender: Option<Sender<Write>>,
    thread: Option<JoinHandle<()>>,
}

impl Store {
    /// `library` is the state read from the file at startup.
    pub fn spawn(files: Files, library: Library) -> std::io::Result<Store> {
        let (sender, receiver) = channel();
        let thread = std::thread::Builder::new()
            .name("storage".into())
            .spawn(move || run(&receiver, &files, library))?;
        Ok(Store {
            sender: Some(sender),
            thread: Some(thread),
        })
    }

    fn send(&self, write: Write) {
        if let Some(sender) = &self.sender {
            // Fails only if the thread is gone, after a flush.
            let _ = sender.send(write);
        }
    }

    pub fn write_settings(&self, json: Vec<u8>) {
        self.send(Write::Settings(json));
    }

    pub fn write_library(&self, library: Library) {
        self.send(Write::Library(Box::new(library)));
    }

    /// Waits a moment for the pending writes: Android may freeze or end the
    /// application as soon as it is in the background.
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    pub fn sync(&self, limit: Duration) {
        let (done, wait) = channel();
        self.send(Write::Sync(done));
        let _ = wait.recv_timeout(limit);
    }

    /// Waits until every pending write is on disk; later writes are dropped.
    pub fn flush(&mut self) {
        self.sender = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn run(receiver: &Receiver<Write>, files: &Files, mut library: Library) {
    let mut settings = Vec::new();
    for write in receiver {
        let result = match write {
            Write::Settings(json) => match &files.settings {
                Some(file) if json != settings => {
                    write_atomic(file, &json).map(|()| settings = json)
                }
                _ => Ok(()),
            },
            Write::Library(new) => match &files.library {
                Some(file) if *new != library => {
                    save_library(file, &library, &new).map(|()| library = *new)
                }
                _ => Ok(()),
            },
            Write::Sync(done) => {
                let _ = done.send(());
                Ok(())
            }
        };
        if let Err(err) = result {
            log::error!("cannot save a data file: {err}");
        }
    }
}

/// Brings the changes from `before` to `after` into the file. On a computer
/// another window may have written it meanwhile: what it changed is kept.
fn save_library(file: &Path, before: &Library, after: &Library) -> std::io::Result<()> {
    let on_disk = std::fs::read(file)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Library>(&bytes).ok());
    let json = match on_disk {
        Some(mut library) => {
            library.apply_changes(before, after);
            to_json(&library)
        }
        None => to_json(after),
    };
    match json {
        Some(json) => write_atomic(file, &json),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use e_reader_core::document::Format;
    use e_reader_core::library::Probe;
    use e_reader_core::storage::load_or_default;

    fn probe(id: &str) -> Probe {
        Probe {
            id: id.into(),
            path: id.into(),
            format: Format::Pdf,
            title: id.into(),
            author: None,
            page_count: 1,
        }
    }

    #[test]
    fn two_windows_do_not_erase_the_books_of_each_other() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("library.json");
        let open = || {
            let library: Library = load_or_default(&file).value;
            let files = Files {
                settings: None,
                library: Some(file.clone()),
            };
            (Store::spawn(files, library.clone()).unwrap(), library)
        };
        let (mut first, mut a) = open();
        let (mut second, mut b) = open();
        a.add(probe("a"), 1);
        first.write_library(a.clone());
        first.sync(Duration::from_secs(5));
        b.add(probe("b"), 1);
        second.write_library(b);
        second.flush();
        // Closing without any change writes nothing.
        first.write_library(a);
        first.flush();
        let saved: Library = load_or_default(&file).value;
        assert!(saved.get("a").is_some() && saved.get("b").is_some());
    }

    #[test]
    fn a_file_that_must_be_kept_is_not_written() {
        let dir = tempfile::tempdir().unwrap();
        let files = Files {
            settings: None,
            library: None,
        };
        let mut store = Store::spawn(files, Library::default()).unwrap();
        let mut library = Library::default();
        library.add(probe("a"), 1);
        store.write_library(library);
        store.write_settings(b"{}".to_vec());
        store.flush();
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }
}
