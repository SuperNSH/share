use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use tokio::sync::oneshot;

use crate::{
    backend::{Backend, ShareDone},
    bounded::{LONGEST_SHARE, bounded},
    error::{ErrorKind, ShareError},
    options::{Rect, ShareFile, ShareParams},
};

type Answer = Result<ShareResult, ShareError>;

#[derive(PartialEq, Debug, Clone)]
pub struct ShareResult {
    pub raw: String,
    pub status: ShareResultStatus,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ShareResultStatus {
    Success,
    Dismissed,
    Unavailable,
}

impl ShareResultStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            ShareResultStatus::Success => "success",
            ShareResultStatus::Dismissed => "dismissed",
            ShareResultStatus::Unavailable => "unavailable",
        }
    }
}

#[derive(Default)]
struct Gate {
    busy: bool,
    next_id: u64,
    waiting: Option<(u64, oneshot::Sender<Answer>)>,
}

struct Shared {
    backend: Arc<dyn Backend>,
    gate: Mutex<Gate>,
}

impl Shared {
    fn gate(&self) -> MutexGuard<'_, Gate> {
        self.gate.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[derive(Clone)]
pub struct Share {
    shared: Arc<Shared>,
}

impl Share {
    pub fn new() -> Self {
        static PLATFORM: OnceLock<Share> = OnceLock::new();
        PLATFORM
            .get_or_init(|| Self::from_arc(crate::platform::default_backend()))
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
            }),
        }
    }

    pub async fn is_available(&self) -> Result<bool, ShareError> {
        self.shared.backend.is_available().await
    }

    pub async fn share(&self, params: ShareParams) -> Result<ShareResult, ShareError> {
        validate(&params)?;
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
        let done: ShareDone = Box::new(move |answer| answered(&shared, generation, answer));
        let done = bounded(done, LONGEST_SHARE);
        if let Err(error) = self.shared.backend.start_share(&params, done) {
            let mut gate = self.shared.gate();
            if matches!(&gate.waiting, Some((id, _)) if *id == generation) {
                gate.busy = false;
                gate.waiting = None;
            }
            return Err(error);
        }
        let mut owner = Owner {
            shared: Arc::clone(&self.shared),
            generation,
            armed: true,
        };
        let answer = receiver.await;
        owner.armed = false;
        answer.unwrap_or_else(|_| Err(ShareError::new(ErrorKind::Backend)))
    }

    pub fn cancel(&self) -> bool {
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
        self.shared.backend.cancel_share();
        let _ = sender.send(Ok(ShareResult {
            raw: String::new(),
            status: ShareResultStatus::Dismissed,
        }));
        true
    }

    pub async fn prepare(&self, files: &[ShareFile]) -> Result<(), ShareError> {
        validate_files(files)?;
        self.shared.backend.prepare(files).await
    }

    pub async fn share_uri(
        &self,
        uri: impl Into<String>,
        title: Option<String>,
    ) -> Result<ShareResult, ShareError> {
        let params = ShareParams {
            uri: Some(uri.into()),
            title,
            ..ShareParams::default()
        };
        self.share(params).await
    }

    pub async fn share_files(
        &self,
        files: Vec<ShareFile>,
        text: Option<String>,
        origin: Option<Rect>,
    ) -> Result<ShareResult, ShareError> {
        let params = ShareParams {
            files,
            text,
            share_position_origin: origin,
            ..ShareParams::default()
        };
        self.share(params).await
    }
}

impl Default for Share {
    fn default() -> Self {
        Self::new()
    }
}

fn validate(params: &ShareParams) -> Result<(), ShareError> {
    let has_text = params.text.as_deref().is_some_and(|t| !t.is_empty());
    let has_uri = params.uri.as_deref().is_some_and(|u| !u.is_empty());
    if !has_text && !has_uri && params.files.is_empty() {
        return Err(ShareError::new(ErrorKind::InvalidArgument));
    }
    validate_files(&params.files)
}

fn validate_files(files: &[ShareFile]) -> Result<(), ShareError> {
    for file in files {
        if file.path.contains("://") || file.path.starts_with("file:") {
            return Err(ShareError::new(ErrorKind::InvalidArgument));
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let path = std::path::Path::new(&file.path);
            if path.is_dir() {
                return Err(ShareError::new(ErrorKind::InvalidArgument));
            }
            if !path.exists() {
                return Err(ShareError::new(ErrorKind::FileNotFound));
            }
        }
    }
    Ok(())
}

fn answered(shared: &Shared, generation: u64, answer: Answer) {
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
    generation: u64,
    armed: bool,
}

impl Drop for Owner {
    fn drop(&mut self) {
        if self.armed {
            let mine = {
                let gate = self.shared.gate();
                matches!(&gate.waiting, Some((id, _)) if *id == self.generation)
            };
            if mine {
                self.shared.backend.cancel_share();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancel_resolves_the_waiting_share_as_dismissed_and_frees_the_sheet() {
        let fake = FakeBackend::new();
        let share = Share::with_backend(Arc::new(fake.clone()));
        run(async {
            assert!(!share.cancel());
            let params = ShareParams {
                text: Some("Hello".to_owned()),
                ..ShareParams::default()
            };
            let first = start_share(&share, &fake, params.clone()).await;
            assert!(share.cancel());
            assert_eq!(first.await.unwrap(), dismissed());
            assert_eq!(fake.cancels(), 1);
            let second = tokio::spawn({
                let share = share.clone();
                async move { share.share(params).await }
            });
            settle(|| fake.shares_started() == 2).await;
            fake.deliver_share(dismissed());
            assert_eq!(second.await.unwrap(), dismissed());
        });
    }

    #[test]
    fn prepare_refuses_what_a_share_would_refuse() {
        let share = Share::with_backend(Arc::new(FakeBackend::new()));
        run(async {
            let file = |path: &str| ShareFile {
                path: path.to_owned(),
                mime_type: None,
            };
            let error = share
                .prepare(&[file("content://media/1")])
                .await
                .unwrap_err();
            assert_eq!(error.kind(), ErrorKind::InvalidArgument);
            let error = share.prepare(&[file("/no/such/file")]).await.unwrap_err();
            assert_eq!(error.kind(), ErrorKind::FileNotFound);
            share.prepare(&[file("Cargo.toml")]).await.unwrap();
        });
    }

    use std::{
        future::{Future, ready},
        pin::Pin,
        sync::{Mutex, MutexGuard},
        task::{Context, Waker},
        time::Duration,
    };

    use crate::{
        backend::BackendFuture,
        fake::FakeBackend,
        share::{ShareResult, ShareResultStatus},
    };

    type SecondCall = Pin<Box<dyn Future<Output = Result<ShareResult, ShareError>> + Send>>;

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
        panic!("the sheet never started");
    }

    async fn start_share(
        share: &Share,
        fake: &FakeBackend,
        params: ShareParams,
    ) -> tokio::task::JoinHandle<Result<ShareResult, ShareError>> {
        let call = share.clone();
        let handle = tokio::spawn(async move { call.share(params).await });
        settle(|| fake.pending_share()).await;
        handle
    }

    fn dismissed() -> Result<ShareResult, ShareError> {
        Ok(ShareResult {
            raw: String::new(),
            status: ShareResultStatus::Dismissed,
        })
    }

    #[test]
    fn a_share_with_no_text_uri_or_files_is_refused_without_a_sheet() {
        let fake = FakeBackend::new();
        let share = Share::with_backend(Arc::new(fake.clone()));
        run(async {
            let error = share.share(ShareParams::default()).await.unwrap_err();
            assert_eq!(error.kind(), ErrorKind::InvalidArgument);
            assert_eq!(error.code(), "ERR_SHARE_INVALID_ARGUMENT");
            assert_eq!(fake.shares_started(), 0);
        });
    }

    #[test]
    fn a_file_uri_is_refused_without_a_sheet() {
        let fake = FakeBackend::new();
        let share = Share::with_backend(Arc::new(fake.clone()));
        run(async {
            let params = |path: &str| ShareParams {
                text: Some("Look".to_owned()),
                files: vec![ShareFile {
                    path: path.to_owned(),
                    mime_type: None,
                }],
                ..ShareParams::default()
            };
            for path in ["file:///tmp/a.png", "content://media/1", "file:a.png"] {
                let error = share.share(params(path)).await.unwrap_err();
                assert_eq!(
                    error.kind(),
                    ErrorKind::InvalidArgument,
                    "{path} was shared"
                );
            }
            assert_eq!(fake.shares_started(), 0);
        });
    }

    #[test]
    fn a_missing_file_is_refused_without_a_sheet() {
        let fake = FakeBackend::new();
        let share = Share::with_backend(Arc::new(fake.clone()));
        run(async {
            let params = ShareParams {
                text: Some("Look".to_owned()),
                files: vec![ShareFile {
                    path: "/nsh-share/does-not-exist.png".to_owned(),
                    mime_type: None,
                }],
                ..ShareParams::default()
            };
            let error = share.share(params).await.unwrap_err();
            assert_eq!(error.kind(), ErrorKind::FileNotFound);
            assert_eq!(error.code(), "ERR_SHARE_FILE_NOT_FOUND");
            assert_eq!(fake.shares_started(), 0);
        });
    }

    #[test]
    fn a_folder_is_refused_without_a_sheet() {
        let fake = FakeBackend::new();
        let share = Share::with_backend(Arc::new(fake.clone()));
        run(async {
            let params = ShareParams {
                files: vec![ShareFile {
                    path: std::env::temp_dir().to_string_lossy().into_owned(),
                    mime_type: None,
                }],
                ..ShareParams::default()
            };
            let error = share.share(params).await.unwrap_err();
            assert_eq!(error.kind(), ErrorKind::InvalidArgument);
            assert_eq!(fake.shares_started(), 0);
        });
    }

    #[test]
    fn an_existing_file_reaches_the_backend() {
        let fake = FakeBackend::new();
        let share = Share::with_backend(Arc::new(fake.clone()));
        run(async {
            let params = ShareParams {
                text: Some("Look".to_owned()),
                files: vec![ShareFile {
                    path: real_file(),
                    mime_type: Some("image/png".to_owned()),
                }],
                ..ShareParams::default()
            };
            let call = start_share(&share, &fake, params.clone()).await;
            assert_eq!(fake.last_params(), Some(params));
            fake.deliver_share(dismissed());
            let answer = call.await.unwrap().unwrap();
            assert_eq!(answer.status, ShareResultStatus::Dismissed);
        });
    }

    #[test]
    fn a_second_share_is_refused_while_a_sheet_is_up() {
        let fake = FakeBackend::new();
        let share = Share::with_backend(Arc::new(fake.clone()));
        run(async {
            let first = start_share(&share, &fake, text_params("One")).await;
            let second = share.share(text_params("Two")).await.unwrap_err();
            assert_eq!(second.kind(), ErrorKind::InProgress);
            assert_eq!(fake.shares_started(), 1);
            fake.deliver_share(dismissed());
            assert_eq!(
                first.await.unwrap().unwrap().status,
                ShareResultStatus::Dismissed
            );
        });
    }

    #[test]
    fn a_share_resolves_once_and_a_late_second_answer_is_ignored() {
        let fake = FakeBackend::new();
        let share = Share::with_backend(Arc::new(fake.clone()));
        run(async {
            let call = start_share(&share, &fake, text_params("One")).await;
            assert!(fake.deliver_share(dismissed()));
            assert_eq!(
                call.await.unwrap().unwrap().status,
                ShareResultStatus::Dismissed
            );
            assert!(
                !fake.deliver_share(dismissed()),
                "nothing waits for a second answer"
            );

            let next = start_share(&share, &fake, text_params("Two")).await;
            fake.deliver_share(dismissed());
            assert_eq!(
                next.await.unwrap().unwrap().status,
                ShareResultStatus::Dismissed
            );
        });
    }

    #[test]
    fn a_stale_answer_from_an_older_generation_cannot_resolve_a_newer_call() {
        let backend = LateAnswerBackend::new();
        let share = Share::with_backend(Arc::new(backend.clone()));
        run(async {
            backend.fail_next_start();
            let first = tokio::spawn({
                let call = share.clone();
                async move { call.share(text_params("One")).await }
            });
            settle(|| backend.shares_started() == 1).await;
            assert_eq!(
                first.await.unwrap().unwrap_err().code(),
                "ERR_SHARE_BACKEND"
            );

            let second = tokio::spawn({
                let call = share.clone();
                async move { call.share(text_params("Two")).await }
            });
            settle(|| backend.shares_started() == 2).await;
            assert!(backend.answer(0, Ok(success("stale"))));
            assert!(
                !second.is_finished(),
                "the newer call must still be waiting"
            );
            assert!(backend.answer(1, Ok(success("notes"))));
            assert_eq!(second.await.unwrap().unwrap().raw, "notes");
        });
    }

    #[test]
    fn a_backend_that_answers_then_fails_the_start_cannot_wreck_the_next_call() {
        let backend = FireAndFailBackend::new();
        let share = Share::with_backend(Arc::new(backend.clone()));
        run(async {
            let slot: Arc<Mutex<Option<SecondCall>>> = Arc::new(Mutex::new(None));
            let hook_slot = Arc::clone(&slot);
            let hook_share = share.clone();
            backend.fire_fail_with(Box::new(move || {
                let mut second: SecondCall = Box::pin({
                    let call = hook_share.clone();
                    async move { call.share(text_params("Two")).await }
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
                let call = share.clone();
                async move { call.share(text_params("One")).await }
            });
            settle(|| backend.shares_started() == 2).await;
            assert_eq!(
                first.await.unwrap().unwrap_err().code(),
                "ERR_SHARE_BACKEND"
            );

            assert!(backend.answer(1, Ok(success("notes"))));
            let second = slot.lock().unwrap().take().expect("the hook ran");
            let answer = tokio::time::timeout(Duration::from_secs(1), second)
                .await
                .expect("the newer call must resolve with its own answer");
            assert_eq!(answer.unwrap().raw, "notes");
        });
    }

    #[test]
    fn cancelling_the_call_does_not_resolve_it_and_the_answer_frees_the_gate() {
        let fake = FakeBackend::new();
        let share = Share::with_backend(Arc::new(fake.clone()));
        run(async {
            let call = start_share(&share, &fake, text_params("One")).await;
            call.abort();
            let _ = call.await;
            assert_eq!(
                fake.cancels(),
                1,
                "dropping the call asks to dismiss the sheet"
            );

            let refused = share.share(text_params("Two")).await.unwrap_err();
            assert_eq!(refused.kind(), ErrorKind::InProgress);

            fake.deliver_share(dismissed());
            let next = start_share(&share, &fake, text_params("Three")).await;
            fake.deliver_share(dismissed());
            assert!(next.await.unwrap().is_ok());
        });
    }

    #[test]
    fn a_share_that_fails_to_start_frees_the_gate() {
        let fake = FakeBackend::new();
        let share = Share::with_backend(Arc::new(fake.clone()));
        run(async {
            fake.fail_next_share(ShareError::new(ErrorKind::NoActivity));
            let error = share.share(text_params("One")).await.unwrap_err();
            assert_eq!(error.kind(), ErrorKind::NoActivity);
            assert_eq!(fake.shares_started(), 0);
            assert!(!fake.pending_share());

            let next = start_share(&share, &fake, text_params("Two")).await;
            fake.deliver_share(dismissed());
            assert!(next.await.unwrap().is_ok());
        });
    }

    #[test]
    fn a_platform_error_reaches_the_caller_with_its_status() {
        let fake = FakeBackend::new();
        let share = Share::with_backend(Arc::new(fake.clone()));
        run(async {
            let call = start_share(&share, &fake, text_params("One")).await;
            fake.deliver_share(Err(ShareError::new(ErrorKind::Backend).with_status(-13)));
            let error = call.await.unwrap().unwrap_err();
            assert_eq!(error.status(), Some(-13));
        });
    }

    #[test]
    fn the_convenience_calls_carry_what_they_are_given() {
        let fake = FakeBackend::new();
        let share = Share::with_backend(Arc::new(fake.clone()));
        run(async {
            let call = {
                let share = share.clone();
                tokio::spawn(async move {
                    share
                        .share_uri("https://nsh.dev", Some("NSH".to_owned()))
                        .await
                })
            };
            settle(|| fake.pending_share()).await;
            let params = fake.last_params().unwrap();
            assert_eq!(params.uri.as_deref(), Some("https://nsh.dev"));
            assert_eq!(params.title.as_deref(), Some("NSH"));
            fake.deliver_share(dismissed());
            assert!(call.await.unwrap().is_ok());
        });

        run(async {
            let call = {
                let share = share.clone();
                tokio::spawn(async move {
                    share
                        .share_files(
                            vec![ShareFile {
                                path: real_file(),
                                mime_type: None,
                            }],
                            Some("A file".to_owned()),
                            Some(Rect {
                                x: 1.0,
                                y: 2.0,
                                width: 3.0,
                                height: 4.0,
                            }),
                        )
                        .await
                })
            };
            settle(|| fake.pending_share()).await;
            let params = fake.last_params().unwrap();
            assert_eq!(params.files.len(), 1);
            assert_eq!(params.text.as_deref(), Some("A file"));
            assert_eq!(
                params.share_position_origin,
                Some(Rect {
                    x: 1.0,
                    y: 2.0,
                    width: 3.0,
                    height: 4.0,
                })
            );
            fake.deliver_share(dismissed());
            assert!(call.await.unwrap().is_ok());
        });
    }

    #[test]
    fn the_availability_query_passes_through_the_backend() {
        let fake = FakeBackend::new();
        let share = Share::with_backend(Arc::new(fake.clone()));
        run(async {
            assert!(share.is_available().await.unwrap());
            fake.set_available(Err(ShareError::new(ErrorKind::Backend)));
            assert_eq!(
                share.is_available().await.unwrap_err().code(),
                "ERR_SHARE_BACKEND"
            );
        });
    }

    fn real_file() -> String {
        concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml").to_owned()
    }

    fn text_params(text: &str) -> ShareParams {
        ShareParams {
            text: Some(text.to_owned()),
            ..ShareParams::default()
        }
    }

    fn success(raw: &str) -> ShareResult {
        ShareResult {
            raw: raw.to_owned(),
            status: ShareResultStatus::Success,
        }
    }

    #[derive(Clone)]
    struct LateAnswerBackend {
        state: Arc<Mutex<LateState>>,
    }

    struct LateState {
        started: usize,
        fail_next: bool,
        dones: Vec<Option<ShareDone>>,
    }

    impl LateAnswerBackend {
        fn new() -> Self {
            Self {
                state: Arc::new(Mutex::new(LateState {
                    started: 0,
                    fail_next: false,
                    dones: Vec::new(),
                })),
            }
        }

        fn lock(&self) -> MutexGuard<'_, LateState> {
            self.state.lock().unwrap_or_else(PoisonError::into_inner)
        }

        fn shares_started(&self) -> usize {
            self.lock().started
        }

        fn fail_next_start(&self) {
            self.lock().fail_next = true;
        }

        fn answer(&self, sheet: usize, answer: Result<ShareResult, ShareError>) -> bool {
            let done = self.lock().dones.get_mut(sheet).and_then(Option::take);
            match done {
                Some(done) => {
                    done(answer);
                    true
                }
                None => false,
            }
        }
    }

    impl Backend for LateAnswerBackend {
        fn is_available(&self) -> BackendFuture<'_, Result<bool, ShareError>> {
            Box::pin(ready(Ok(true)))
        }

        fn can_receive(&self) -> BackendFuture<'_, Result<bool, ShareError>> {
            Box::pin(ready(Ok(false)))
        }

        fn start_share(&self, _params: &ShareParams, done: ShareDone) -> Result<(), ShareError> {
            let mut state = self.lock();
            state.started += 1;
            state.dones.push(Some(done));
            if state.fail_next {
                state.fail_next = false;
                Err(ShareError::new(ErrorKind::Backend))
            } else {
                Ok(())
            }
        }

        fn cancel_share(&self) {}

        fn get_initial_media(
            &self,
        ) -> BackendFuture<'_, Result<Vec<crate::SharedMedia>, ShareError>> {
            Box::pin(ready(Ok(Vec::new())))
        }

        fn start_listen(&self, _done: crate::MediaDone) -> Result<(), ShareError> {
            Ok(())
        }

        fn stop_listen(&self) {}
    }

    #[derive(Clone)]
    struct FireAndFailBackend {
        state: Arc<Mutex<FireState>>,
    }

    struct FireState {
        started: usize,
        armed: bool,
        dones: Vec<Option<ShareDone>>,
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

        fn shares_started(&self) -> usize {
            self.lock().started
        }

        fn fire_fail_with(&self, interleave: Box<dyn Fn() + Send>) {
            let mut state = self.lock();
            state.armed = true;
            state.interleave = Some(interleave);
        }

        fn answer(&self, sheet: usize, answer: Result<ShareResult, ShareError>) -> bool {
            let done = self.lock().dones.get_mut(sheet).and_then(Option::take);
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
            Box::pin(ready(Ok(false)))
        }

        fn start_share(&self, _params: &ShareParams, done: ShareDone) -> Result<(), ShareError> {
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
            done(dismissed());
            if let Some(run) = interleave {
                run();
            }
            Err(ShareError::new(ErrorKind::Backend))
        }

        fn cancel_share(&self) {}

        fn get_initial_media(
            &self,
        ) -> BackendFuture<'_, Result<Vec<crate::SharedMedia>, ShareError>> {
            Box::pin(ready(Ok(Vec::new())))
        }

        fn start_listen(&self, _done: crate::MediaDone) -> Result<(), ShareError> {
            Ok(())
        }

        fn stop_listen(&self) {}
    }
}
