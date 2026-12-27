#![allow(dead_code)]

use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

use nsh_core::{
    element::access,
    prelude::{Owner, next_open_files, next_open_text, spawn, timer},
};

use crate::{
    backend::MediaDone,
    error::{ErrorKind, ShareError},
    files::{describe_file, describe_text},
    inbox::{Expected, Inbox, combine},
    receive::SharedMedia,
};

pub(crate) static INBOX: Inbox = Inbox::new();

pub(crate) fn running() -> bool {
    access().is_some()
}

struct Watching(&'static AtomicBool);

impl Drop for Watching {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

// why: NSH has one reader each for opened files and text, and a newer call replaces it.
pub(crate) fn watch() {
    static FILES: AtomicBool = AtomicBool::new(false);
    static TEXT: AtomicBool = AtomicBool::new(false);
    if !running() {
        return;
    }
    Owner::detached().run(|| {
        if !FILES.swap(true, Ordering::SeqCst) {
            let watching = Watching(&FILES);
            drop(spawn(async move {
                let _watching = watching;
                loop {
                    let paths = next_open_files().await;
                    INBOX.push(
                        paths
                            .iter()
                            .map(|path| describe_file(&path.to_string_lossy())),
                    );
                }
            }));
        }
        if !TEXT.swap(true, Ordering::SeqCst) {
            let watching = Watching(&TEXT);
            drop(spawn(async move {
                let _watching = watching;
                loop {
                    let shared = next_open_text().await;
                    INBOX.push([describe_text(&shared.text, Some(&shared.subject))]);
                }
            }));
        }
    });
}

pub(crate) fn listen(done: MediaDone) -> Result<(), ShareError> {
    if !running() {
        return Err(ShareError::new(ErrorKind::NotAvailable));
    }
    watch();
    INBOX.wait(done)
}

pub(crate) fn stop() {
    if let Some(waiter) = INBOX.take_waiter() {
        waiter(Err(ShareError::new(ErrorKind::Backend)));
    }
}

pub(crate) async fn initial(expected: Expected) -> Vec<SharedMedia> {
    if running() {
        watch();
        let step = Duration::from_millis(50);
        let (mut waited, mut quiet) = (Duration::ZERO, Duration::ZERO);
        let mut seen = INBOX.arrived();
        while !INBOX.settled(expected, quiet, waited) {
            timer(step).await;
            waited += step;
            quiet += step;
            if INBOX.arrived() != seen {
                seen = INBOX.arrived();
                quiet = Duration::ZERO;
            }
        }
    }
    combine(INBOX.drain())
}
