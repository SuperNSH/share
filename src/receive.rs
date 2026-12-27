use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use tokio::sync::oneshot;

use crate::{
    backend::{Backend, MediaDone},
    error::{ErrorKind, ShareError},
};

#[derive(PartialEq, Debug, Clone)]
pub struct SharedMedia {
    pub path: String,
    pub thumbnail: Option<String>,
    pub duration: Option<u64>,
    pub kind: SharedMediaType,
    pub mime_type: Option<String>,
    pub message: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SharedMediaType {
    Image,
    Video,
    Text,
    File,
    Url,
}

impl SharedMediaType {
    pub fn as_str(self) -> &'static str {
        match self {
            SharedMediaType::Image => "image",
            SharedMediaType::Video => "video",
            SharedMediaType::Text => "text",
            SharedMediaType::File => "file",
            SharedMediaType::Url => "url",
        }
    }
}

#[derive(Default)]
struct Gate {
    busy: bool,
    next_id: u64,
    waiting: Option<(u64, oneshot::Sender<Result<SharedMedia, ShareError>>)>,
}

struct Shared {
    backend: Arc<dyn Backend>,
    gate: Mutex<Gate>,
    initial: Mutex<Option<Vec<SharedMedia>>>,
}

impl Shared {
    fn gate(&self) -> MutexGuard<'_, Gate> {
        self.gate.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn initial(&self) -> MutexGuard<'_, Option<Vec<SharedMedia>>> {
        self.initial.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[derive(Clone)]
pub struct ReceiveSharingIntent {
    shared: Arc<Shared>,
}

impl ReceiveSharingIntent {
    pub fn new() -> Self {
        static PLATFORM: OnceLock<ReceiveSharingIntent> = OnceLock::new();
        PLATFORM
            .get_or_init(|| Self::from_arc(crate::platform::default_backend()))
            .clone()
    }

    /// The native module's: it receives only share extension and share target items.
    pub(crate) fn handoff() -> Self {
        static HANDOFF: OnceLock<ReceiveSharingIntent> = OnceLock::new();
        HANDOFF
            .get_or_init(|| Self::from_arc(crate::platform::handoff_backend()))
            .clone()
    }

    pub fn with_backend(backend: Arc<dyn Backend>) -> Self {
        Self::from_arc(backend)
    }

    fn from_arc(backend: Arc<dyn Backend>) -> Self {
        Self {
            shared: Arc::new(Shared {
                backend,
                gate: Mutex::new(Gate::default()),
                initial: Mutex::new(None),
            }),
        }
    }

    pub async fn get_initial_media(&self) -> Result<Vec<SharedMedia>, ShareError> {
        if let Some(media) = self.shared.initial().clone() {
            return Ok(media);
        }
        let media = self.shared.backend.get_initial_media().await?;
        *self.shared.initial() = Some(media.clone());
        Ok(media)
    }

    pub async fn receive(&self) -> Result<SharedMedia, ShareError> {
        let (sender, receiver) = oneshot::channel();
        let generation = {
            let mut gate = self.shared.gate();
            if gate.busy {
                return Err(ShareError::new(ErrorKind::InProgress));
            }
            gate.busy = true;
            let generation = gate.next_id;
            gate.next_id += 1;
            gate.waiting = Some((generation, sender));
            generation
        };
        let shared = Arc::clone(&self.shared);
        let done: MediaDone = Box::new(move |answer| answered(&shared, generation, answer));
        if let Err(error) = self.shared.backend.start_listen(done) {
            let mut gate = self.shared.gate();
            if matches!(&gate.waiting, Some((id, _)) if *id == generation) {
                gate.busy = false;
                gate.waiting = None;
            }
            return Err(error);
        }
        let mut owner = Owner {
            shared: Arc::clone(&self.shared),
            armed: true,
        };
        let answer = receiver.await;
        owner.armed = false;
        answer.unwrap_or_else(|_| Err(ShareError::new(ErrorKind::Backend)))
    }

    pub async fn can_receive(&self) -> Result<bool, ShareError> {
        self.shared.backend.can_receive().await
    }

    /// Ends the waiting `receive` with a backend error. `false` when nothing was waiting.
    pub fn stop(&self) -> bool {
        let sender = {
            let mut gate = self.shared.gate();
            let waiting = gate.waiting.take();
            if waiting.is_some() {
                gate.busy = false;
            }
            waiting.map(|(_, sender)| sender)
        };
        let Some(sender) = sender else {
            return false;
        };
        self.shared.backend.stop_listen();
        let _ = sender.send(Err(ShareError::new(ErrorKind::Backend)));
        true
    }

    /// Forgets the initial media, here and in the platform.
    pub fn reset(&self) {
        self.shared.backend.reset();
        *self.shared.initial() = Some(Vec::new());
    }
}

impl Default for ReceiveSharingIntent {
    fn default() -> Self {
        Self::new()
    }
}

fn answered(shared: &Shared, generation: u64, answer: Result<SharedMedia, ShareError>) {
    let sender = {
        let mut gate = shared.gate();
        if matches!(&gate.waiting, Some((id, _)) if *id == generation) {
            gate.busy = false;
            gate.waiting.take().map(|(_, sender)| sender)
        } else {
            None
        }
    };
    if let Some(sender) = sender {
        let _ = sender.send(answer);
    }
}

struct Owner {
    shared: Arc<Shared>,
    armed: bool,
}

impl Drop for Owner {
    fn drop(&mut self) {
        if self.armed {
            let busy = self.shared.gate().busy;
            if busy {
                self.shared.backend.stop_listen();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reset_reaches_the_backend_so_a_new_listener_sees_nothing_old() {
        let fake = FakeBackend::new();
        fake.set_initial_media(vec![image("/tmp/inbox/old.png")]);
        let first = ReceiveSharingIntent::with_backend(Arc::new(fake.clone()));
        run(async {
            assert_eq!(first.get_initial_media().await.unwrap().len(), 1);
            first.reset();
            let second = ReceiveSharingIntent::with_backend(Arc::new(fake.clone()));
            assert!(second.get_initial_media().await.unwrap().is_empty());
        });
    }

    #[test]
    fn stop_ends_the_waiting_receive_and_frees_the_listener() {
        let fake = FakeBackend::new();
        let receive = ReceiveSharingIntent::with_backend(Arc::new(fake.clone()));
        run(async {
            assert!(!receive.stop());
            let call = tokio::spawn({
                let receive = receive.clone();
                async move { receive.receive().await }
            });
            settle(|| fake.listens_started() == 1).await;
            assert!(receive.stop());
            let error = call.await.unwrap().unwrap_err();
            assert_eq!(error.kind(), ErrorKind::Backend);
            let again = tokio::spawn({
                let receive = receive.clone();
                async move { receive.receive().await }
            });
            settle(|| fake.listens_started() == 2).await;
            assert!(receive.stop());
            assert!(again.await.unwrap().is_err());
        });
    }

    #[test]
    fn can_receive_is_the_backends_answer() {
        let fake = FakeBackend::new();
        let receive = ReceiveSharingIntent::with_backend(Arc::new(fake.clone()));
        run(async {
            assert!(!receive.can_receive().await.unwrap());
            fake.set_can_receive(Ok(true));
            assert!(receive.can_receive().await.unwrap());
        });
    }

    use std::{
        future::{Future, ready},
        pin::Pin,
        task::{Context, Waker},
        time::Duration,
    };

    use crate::{backend::BackendFuture, fake::FakeBackend};

    type Waiter = Pin<Box<dyn Future<Output = Result<SharedMedia, ShareError>> + Send>>;

    fn run<F: Future>(future: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap()
            .block_on(future)
    }

    async fn settle(ready: impl Fn() -> bool) {
        for _ in 0..1000 {
            if ready() {
                return;
            }
            tokio::task::yield_now().await;
        }
        panic!("the listener never started");
    }

    fn image(path: &str) -> SharedMedia {
        SharedMedia {
            path: path.to_owned(),
            thumbnail: None,
            duration: None,
            kind: SharedMediaType::Image,
            mime_type: Some("image/png".to_owned()),
            message: None,
        }
    }

    #[test]
    fn the_initial_media_resolve_once_from_the_backend_snapshot() {
        let fake = FakeBackend::new();
        fake.set_initial_media(vec![image("/tmp/inbox/1.png")]);
        let receive = ReceiveSharingIntent::with_backend(Arc::new(fake.clone()));
        run(async {
            assert_eq!(
                receive.get_initial_media().await.unwrap(),
                vec![image("/tmp/inbox/1.png")]
            );
            fake.set_initial_media(vec![image("/tmp/inbox/2.png")]);
            assert_eq!(
                receive.get_initial_media().await.unwrap(),
                vec![image("/tmp/inbox/1.png")]
            );
        });
    }

    #[test]
    fn a_plain_launch_answers_empty_and_never_an_error() {
        let fake = FakeBackend::new();
        let receive = ReceiveSharingIntent::with_backend(Arc::new(fake.clone()));
        run(async {
            assert!(receive.get_initial_media().await.unwrap().is_empty());
        });
    }

    #[test]
    fn reset_clears_the_stored_initial_media() {
        let fake = FakeBackend::new();
        fake.set_initial_media(vec![image("/tmp/inbox/1.png")]);
        let receive = ReceiveSharingIntent::with_backend(Arc::new(fake.clone()));
        run(async {
            assert_eq!(receive.get_initial_media().await.unwrap().len(), 1);
            receive.reset();
            assert!(receive.get_initial_media().await.unwrap().is_empty());
        });
    }

    #[test]
    fn receive_waits_for_the_next_item_and_resolves_once() {
        let fake = FakeBackend::new();
        let receive = ReceiveSharingIntent::with_backend(Arc::new(fake.clone()));
        run(async {
            let call = {
                let receive = receive.clone();
                tokio::spawn(async move { receive.receive().await })
            };
            settle(|| fake.listens_started() == 1).await;
            assert!(fake.deliver_media(Ok(image("/tmp/inbox/1.png"))));
            assert_eq!(call.await.unwrap().unwrap(), image("/tmp/inbox/1.png"));
            assert!(!fake.deliver_media(Ok(image("/tmp/inbox/2.png"))));
        });
    }

    #[test]
    fn a_second_receive_is_refused_while_one_waits() {
        let fake = FakeBackend::new();
        let receive = ReceiveSharingIntent::with_backend(Arc::new(fake.clone()));
        run(async {
            let call = {
                let receive = receive.clone();
                tokio::spawn(async move { receive.receive().await })
            };
            settle(|| fake.listens_started() == 1).await;
            let refused = receive.receive().await.unwrap_err();
            assert_eq!(refused.kind(), ErrorKind::InProgress);
            assert_eq!(fake.listens_started(), 1);

            fake.deliver_media(Ok(image("/tmp/inbox/1.png")));
            assert!(call.await.unwrap().is_ok());

            let next = {
                let receive = receive.clone();
                tokio::spawn(async move { receive.receive().await })
            };
            settle(|| fake.listens_started() == 2).await;
            fake.deliver_media(Err(ShareError::new(ErrorKind::Backend)));
            assert_eq!(next.await.unwrap().unwrap_err().kind(), ErrorKind::Backend);
        });
    }

    #[test]
    fn dropping_the_wait_stops_the_listener_and_the_delivery_frees_the_gate() {
        let fake = FakeBackend::new();
        let receive = ReceiveSharingIntent::with_backend(Arc::new(fake.clone()));
        run(async {
            let call = {
                let receive = receive.clone();
                tokio::spawn(async move { receive.receive().await })
            };
            settle(|| fake.listens_started() == 1).await;
            call.abort();
            let _ = call.await;

            let refused = receive.receive().await.unwrap_err();
            assert_eq!(
                refused.kind(),
                ErrorKind::InProgress,
                "the drop must not free the gate; only the delivery does"
            );

            fake.deliver_media(Ok(image("/tmp/inbox/1.png")));
            let next = {
                let receive = receive.clone();
                tokio::spawn(async move { receive.receive().await })
            };
            settle(|| fake.listens_started() == 2).await;
            fake.deliver_media(Ok(image("/tmp/inbox/2.png")));
            assert_eq!(next.await.unwrap().unwrap(), image("/tmp/inbox/2.png"));
        });
    }

    #[test]
    fn reset_never_resolves_a_waiting_receive() {
        let fake = FakeBackend::new();
        let receive = ReceiveSharingIntent::with_backend(Arc::new(fake.clone()));
        run(async {
            let call = {
                let receive = receive.clone();
                tokio::spawn(async move { receive.receive().await })
            };
            settle(|| fake.listens_started() == 1).await;
            receive.reset();
            assert!(!call.is_finished(), "reset must not resolve the waiter");
            fake.deliver_media(Ok(image("/tmp/inbox/1.png")));
            assert_eq!(call.await.unwrap().unwrap(), image("/tmp/inbox/1.png"));
        });
    }

    #[test]
    fn a_backend_that_answers_then_fails_the_start_cannot_wreck_the_next_call() {
        let backend = FireAndFailBackend::new();
        let receive = ReceiveSharingIntent::with_backend(Arc::new(backend.clone()));
        run(async {
            let slot: Arc<Mutex<Option<Waiter>>> = Arc::new(Mutex::new(None));
            let hook_slot = Arc::clone(&slot);
            let hook_receive = receive.clone();
            backend.fire_fail_with(Box::new(move || {
                let mut second: Waiter = Box::pin({
                    let call = hook_receive.clone();
                    async move { call.receive().await }
                });
                let waker = Waker::noop();
                let mut cx = Context::from_waker(waker);
                assert!(
                    second.as_mut().poll(&mut cx).is_pending(),
                    "the second call must register and wait"
                );
                *hook_slot.lock().unwrap() = Some(second);
            }));

            let first = tokio::spawn({
                let call = receive.clone();
                async move { call.receive().await }
            });
            settle(|| backend.listens_started() == 2).await;
            assert_eq!(
                first.await.unwrap().unwrap_err().code(),
                "ERR_SHARE_BACKEND"
            );

            assert!(backend.deliver(1, Ok(image("/tmp/inbox/2.png"))));
            let second = slot.lock().unwrap().take().expect("the hook ran");
            let answer = tokio::time::timeout(Duration::from_secs(1), second)
                .await
                .expect("the newer call must resolve with its own answer");
            assert_eq!(answer.unwrap(), image("/tmp/inbox/2.png"));
        });
    }

    #[derive(Clone)]
    struct FireAndFailBackend {
        state: Arc<Mutex<FireState>>,
    }

    struct FireState {
        started: usize,
        armed: bool,
        dones: Vec<Option<MediaDone>>,
        interleave: Option<Box<dyn Fn() + Send>>,
    }

    impl FireAndFailBackend {
        fn new() -> Self {
            Self {
                state: Arc::new(Mutex::new(FireState {
                    started: 0,
                    armed: false,
                    dones: Vec::new(),
                    interleave: None,
                })),
            }
        }

        fn lock(&self) -> MutexGuard<'_, FireState> {
            self.state.lock().unwrap_or_else(PoisonError::into_inner)
        }

        fn listens_started(&self) -> usize {
            self.lock().started
        }

        fn fire_fail_with(&self, interleave: Box<dyn Fn() + Send>) {
            let mut state = self.lock();
            state.armed = true;
            state.interleave = Some(interleave);
        }

        fn deliver(&self, listener: usize, answer: Result<SharedMedia, ShareError>) -> bool {
            let done = self.lock().dones.get_mut(listener).and_then(Option::take);
            match done {
                Some(done) => {
                    done(answer);
                    true
                }
                None => false,
            }
        }
    }

    impl Backend for FireAndFailBackend {
        fn is_available(&self) -> BackendFuture<'_, Result<bool, ShareError>> {
            Box::pin(ready(Ok(true)))
        }

        fn can_receive(&self) -> BackendFuture<'_, Result<bool, ShareError>> {
            Box::pin(ready(Ok(true)))
        }

        fn start_share(
            &self,
            _params: &crate::ShareParams,
            _done: crate::ShareDone,
        ) -> Result<(), ShareError> {
            Err(ShareError::new(ErrorKind::NotAvailable))
        }

        fn cancel_share(&self) {}

        fn get_initial_media(&self) -> BackendFuture<'_, Result<Vec<SharedMedia>, ShareError>> {
            Box::pin(ready(Ok(Vec::new())))
        }

        fn start_listen(&self, done: MediaDone) -> Result<(), ShareError> {
            let interleave = {
                let mut state = self.lock();
                state.started += 1;
                if state.armed && state.started == 1 {
                    state.armed = false;
                    state.dones.push(None);
                    state.interleave.take()
                } else {
                    state.dones.push(Some(done));
                    return Ok(());
                }
            };
            done(Ok(image("/tmp/inbox/1.png")));
            if let Some(run) = interleave {
                run();
            }
            Err(ShareError::new(ErrorKind::Backend))
        }

        fn stop_listen(&self) {}
    }
}
