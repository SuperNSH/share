#![allow(dead_code)]

use std::{
    collections::VecDeque,
    sync::{Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use crate::{
    backend::MediaDone,
    error::{ErrorKind, ShareError},
    receive::{SharedMedia, SharedMediaType},
};

const MAX_PENDING: usize = 64;
const QUIET: Duration = Duration::from_millis(300);
const LONGEST: Duration = Duration::from_secs(10);

/// What the launch of the app announces, so the first read waits for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(crate) enum Expected {
    #[default]
    Nothing,
    Text,
    Files,
}

impl Expected {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Expected::Nothing => "none",
            Expected::Text => "text",
            Expected::Files => "files",
        }
    }
}

fn is_text(item: &SharedMedia) -> bool {
    matches!(item.kind, SharedMediaType::Text | SharedMediaType::Url)
}

/// Items that arrived and the one call waiting for the next of them.
pub(crate) struct Inbox {
    state: Mutex<State>,
}

struct State {
    queue: VecDeque<SharedMedia>,
    waiter: Option<MediaDone>,
    arrived: u64,
}

impl Inbox {
    pub(crate) const fn new() -> Self {
        Self {
            state: Mutex::new(State {
                queue: VecDeque::new(),
                waiter: None,
                arrived: 0,
            }),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn push(&self, items: impl IntoIterator<Item = SharedMedia>) {
        let mut state = self.lock();
        for item in items {
            state.queue.push_back(item);
            state.arrived += 1;
        }
        while state.queue.len() > MAX_PENDING {
            state.queue.pop_front();
        }
        if state.waiter.is_some()
            && let Some(item) = state.queue.pop_front()
            && let Some(waiter) = state.waiter.take()
        {
            drop(state);
            waiter(Ok(item));
        }
    }

    pub(crate) fn wait(&self, done: MediaDone) -> Result<(), ShareError> {
        let mut state = self.lock();
        if state.waiter.is_some() {
            return Err(ShareError::new(ErrorKind::InProgress));
        }
        match state.queue.pop_front() {
            Some(item) => {
                drop(state);
                done(Ok(item));
            }
            None => state.waiter = Some(done),
        }
        Ok(())
    }

    pub(crate) fn take_waiter(&self) -> Option<MediaDone> {
        self.lock().waiter.take()
    }

    pub(crate) fn drain(&self) -> Vec<SharedMedia> {
        self.lock().queue.drain(..).collect()
    }

    /// Whether the launch's items are all here: what was announced arrived and nothing more
    /// came for a moment, or it has been too long.
    pub(crate) fn settled(&self, expected: Expected, quiet: Duration, waited: Duration) -> bool {
        let state = self.lock();
        let here = match expected {
            Expected::Nothing => true,
            Expected::Text => !state.queue.is_empty(),
            Expected::Files => state.queue.iter().any(|item| !is_text(item)),
        };
        (quiet >= QUIET && here) || waited >= LONGEST
    }

    /// How many items ever arrived, to tell when a burst has ended.
    pub(crate) fn arrived(&self) -> u64 {
        self.lock().arrived
    }
}

/// The text that came with files becomes their message, as one share is one thing.
pub(crate) fn combine(items: Vec<SharedMedia>) -> Vec<SharedMedia> {
    let is_text =
        |item: &SharedMedia| matches!(item.kind, SharedMediaType::Text | SharedMediaType::Url);
    let (texts, mut files): (Vec<_>, Vec<_>) = items.into_iter().partition(is_text);
    if files.is_empty() {
        return texts;
    }
    if !texts.is_empty() {
        let message = texts
            .iter()
            .map(|item| item.path.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        for file in &mut files {
            file.message.get_or_insert_with(|| message.clone());
        }
    }
    files
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, mpsc};

    use super::*;
    use crate::files::{describe_file, describe_text};

    fn waiting(inbox: &Inbox) -> mpsc::Receiver<Result<SharedMedia, ShareError>> {
        let (sender, receiver) = mpsc::channel();
        inbox
            .wait(Box::new(move |answer| {
                let _ = sender.send(answer);
            }))
            .unwrap();
        receiver
    }

    #[test]
    fn items_that_came_first_are_delivered_first() {
        let inbox = Inbox::new();
        inbox.push([describe_file("/a.png"), describe_file("/b.png")]);
        assert_eq!(waiting(&inbox).try_recv().unwrap().unwrap().path, "/a.png");
        assert_eq!(waiting(&inbox).try_recv().unwrap().unwrap().path, "/b.png");
        let next = waiting(&inbox);
        assert!(next.try_recv().is_err());
        inbox.push([describe_file("/c.png")]);
        assert_eq!(next.try_recv().unwrap().unwrap().path, "/c.png");
        assert_eq!(inbox.arrived(), 3);
    }

    #[test]
    fn a_second_waiter_is_refused_and_a_cancelled_one_takes_nothing() {
        let inbox = Arc::new(Inbox::new());
        let first = waiting(&inbox);
        let refused = inbox.wait(Box::new(|_| {})).unwrap_err();
        assert_eq!(refused.kind(), ErrorKind::InProgress);
        assert!(inbox.take_waiter().is_some());
        assert!(first.try_recv().is_err());
        inbox.push([describe_file("/kept.png")]);
        assert_eq!(inbox.drain().len(), 1);
    }

    #[test]
    fn the_first_read_waits_for_what_the_launch_announced() {
        let inbox = Inbox::new();
        let second = Duration::from_secs(1);
        assert!(inbox.settled(Expected::Nothing, second, second));
        assert!(!inbox.settled(Expected::Nothing, Duration::ZERO, second));
        assert!(!inbox.settled(Expected::Files, second, second));
        inbox.push([describe_text("caption", None)]);
        assert!(inbox.settled(Expected::Text, second, second));
        assert!(!inbox.settled(Expected::Files, second, second));
        inbox.push([describe_file("/a.png")]);
        assert!(inbox.settled(Expected::Files, second, second));
        assert!(Inbox::new().settled(Expected::Files, Duration::ZERO, LONGEST));
    }

    #[test]
    fn text_that_came_with_files_is_their_message() {
        let text = describe_text("caption", None);
        let mixed = combine(vec![
            text.clone(),
            describe_file("/a.png"),
            describe_file("/b.png"),
        ]);
        assert_eq!(mixed.len(), 2);
        assert!(
            mixed
                .iter()
                .all(|item| item.message.as_deref() == Some("caption"))
        );
        assert_eq!(combine(vec![text.clone()]), vec![text]);
    }
}
