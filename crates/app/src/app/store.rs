//! Writes the data files on a thread of their own, so that the interface
//! never waits for the disk. Writes keep their order.

use std::path::PathBuf;
use std::sync::mpsc::{Sender, channel};
use std::thread::JoinHandle;

pub struct Store {
    sender: Option<Sender<(PathBuf, Vec<u8>)>>,
    thread: Option<JoinHandle<()>>,
}

impl Store {
    pub fn spawn() -> std::io::Result<Store> {
        let (sender, receiver) = channel::<(PathBuf, Vec<u8>)>();
        let thread = std::thread::Builder::new()
            .name("storage".into())
            .spawn(move || {
                for (path, bytes) in receiver {
                    if let Err(err) = e_reader_core::storage::write_atomic(&path, &bytes) {
                        log::error!("cannot save a data file: {err}");
                    }
                }
            })?;
        Ok(Store {
            sender: Some(sender),
            thread: Some(thread),
        })
    }

    pub fn write(&self, path: PathBuf, bytes: Vec<u8>) {
        if let Some(sender) = &self.sender {
            // Fails only if the thread is gone, after a flush.
            let _ = sender.send((path, bytes));
        }
    }

    /// Waits until every pending write is on disk; later writes are dropped.
    pub fn flush(&mut self) {
        self.sender = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
