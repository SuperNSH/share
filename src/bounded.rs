use std::time::Duration;

use crate::backend::ShareDone;

/// Longer than anyone keeps a share sheet open on purpose.
pub(crate) const LONGEST_SHARE: Duration = Duration::from_secs(600);

/// A share that the system never answers resolves as `unavailable` after `limit`, and one whose
/// backend drops `done` fails.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn bounded(done: ShareDone, limit: Duration) -> ShareDone {
    use std::sync::{Arc, Mutex, PoisonError, mpsc};

    let take = |done: &Mutex<Option<ShareDone>>| {
        done.lock().unwrap_or_else(PoisonError::into_inner).take()
    };
    let done = Arc::new(Mutex::new(Some(done)));
    let (answered, waiting) = mpsc::channel::<()>();
    let late = Arc::clone(&done);
    std::thread::spawn(move || {
        let answer = match waiting.recv_timeout(limit) {
            Ok(()) => return,
            Err(mpsc::RecvTimeoutError::Timeout) => Ok(unavailable()),
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(crate::error::ShareError::new(
                crate::error::ErrorKind::Backend,
            )),
        };
        if let Some(done) = take(&late) {
            done(answer);
        }
    });
    Box::new(move |answer| {
        let first = take(&done);
        let _ = answered.send(());
        if let Some(done) = first {
            done(answer);
        }
    })
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn bounded(done: ShareDone, limit: Duration) -> ShareDone {
    use std::sync::{Arc, Mutex, PoisonError};

    use wasm_bindgen::{JsCast, closure::Closure};

    let done = Arc::new(Mutex::new(Some(done)));
    let late = Arc::clone(&done);
    let expire = Closure::once_into_js(move || {
        let done = late.lock().unwrap_or_else(PoisonError::into_inner).take();
        if let Some(done) = done {
            done(Ok(unavailable()));
        }
    });
    if let Some(window) = web_sys::window() {
        let limit = i32::try_from(limit.as_millis()).unwrap_or(i32::MAX);
        let _ = window
            .set_timeout_with_callback_and_timeout_and_arguments_0(expire.unchecked_ref(), limit);
    }
    Box::new(move |answer| {
        let done = done.lock().unwrap_or_else(PoisonError::into_inner).take();
        if let Some(done) = done {
            done(answer);
        }
    })
}

fn unavailable() -> crate::share::ShareResult {
    crate::share::ShareResult {
        raw: String::new(),
        status: crate::share::ShareResultStatus::Unavailable,
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use std::sync::mpsc;

    use super::*;
    use crate::share::ShareResultStatus;

    fn answers(limit: Duration) -> (ShareDone, mpsc::Receiver<Option<ShareResultStatus>>) {
        let (sent, received) = mpsc::channel();
        let done: ShareDone = Box::new(move |answer| {
            let _ = sent.send(answer.ok().map(|result| result.status));
        });
        (bounded(done, limit), received)
    }

    #[test]
    fn a_share_nobody_answers_ends_as_unavailable() {
        let (done, received) = answers(Duration::from_millis(20));
        let answer = received.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(answer, Some(ShareResultStatus::Unavailable));
        done(Ok(unavailable()));
        assert!(received.try_recv().is_err());
    }

    #[test]
    fn a_dropped_answer_is_a_failure_and_a_given_one_is_passed_on() {
        let (done, received) = answers(Duration::from_secs(60));
        drop(done);
        assert_eq!(
            received.recv_timeout(Duration::from_secs(10)).unwrap(),
            None
        );
        let (done, received) = answers(Duration::from_secs(60));
        done(Ok(unavailable()));
        assert_eq!(
            received.recv_timeout(Duration::from_secs(10)).unwrap(),
            Some(ShareResultStatus::Unavailable)
        );
        assert!(received.recv_timeout(Duration::from_secs(10)).is_err());
    }
}
