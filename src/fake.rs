use std::{
    future::ready,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use crate::{
    backend::{Backend, BackendFuture, MediaDone, ShareDone},
    error::ShareError,
    options::ShareParams,
    receive::SharedMedia,
    share::ShareResult,
};

#[derive(Clone)]
pub struct FakeBackend {
    state: Arc<Mutex<FakeState>>,
}

struct FakeState {
    available: Result<bool, ShareError>,
    can_receive: Result<bool, ShareError>,
    next_start_error: Option<ShareError>,
    waiting_share: Option<ShareDone>,
    waiting_media: Option<MediaDone>,
    initial_media: Vec<SharedMedia>,
    shares: usize,
    cancels: usize,
    listens: usize,
    last_params: Option<ShareParams>,
}

impl Default for FakeBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl FakeBackend {
    pub fn new() -> Self {
        Self {
            state: Arc::new(Mutex::new(FakeState {
                available: Ok(true),
                can_receive: Ok(false),
                next_start_error: None,
                waiting_share: None,
                waiting_media: None,
                initial_media: Vec::new(),
                shares: 0,
                cancels: 0,
                listens: 0,
                last_params: None,
            })),
        }
    }

    fn lock(&self) -> MutexGuard<'_, FakeState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn set_available(&self, answer: Result<bool, ShareError>) {
        self.lock().available = answer;
    }

    pub fn set_can_receive(&self, answer: Result<bool, ShareError>) {
        self.lock().can_receive = answer;
    }

    pub fn fail_next_share(&self, error: ShareError) {
        self.lock().next_start_error = Some(error);
    }

    pub fn pending_share(&self) -> bool {
        self.lock().waiting_share.is_some()
    }

    pub fn deliver_share(&self, answer: Result<ShareResult, ShareError>) -> bool {
        let waiting = self.lock().waiting_share.take();
        match waiting {
            Some(done) => {
                done(answer);
                true
            }
            None => false,
        }
    }

    pub fn deliver_media(&self, answer: Result<SharedMedia, ShareError>) -> bool {
        let waiting = self.lock().waiting_media.take();
        match waiting {
            Some(done) => {
                done(answer);
                true
            }
            None => false,
        }
    }

    pub fn set_initial_media(&self, media: Vec<SharedMedia>) {
        self.lock().initial_media = media;
    }

    pub fn shares_started(&self) -> usize {
        self.lock().shares
    }

    pub fn cancels(&self) -> usize {
        self.lock().cancels
    }

    pub fn listens_started(&self) -> usize {
        self.lock().listens
    }

    pub fn last_params(&self) -> Option<ShareParams> {
        self.lock().last_params.clone()
    }
}

impl Backend for FakeBackend {
    fn is_available(&self) -> BackendFuture<'_, Result<bool, ShareError>> {
        Box::pin(ready(self.lock().available.clone()))
    }

    fn can_receive(&self) -> BackendFuture<'_, Result<bool, ShareError>> {
        Box::pin(ready(self.lock().can_receive.clone()))
    }

    fn start_share(&self, params: &ShareParams, done: ShareDone) -> Result<(), ShareError> {
        let mut state = self.lock();
        state.last_params = Some(params.clone());
        if let Some(error) = state.next_start_error.take() {
            return Err(error);
        }
        state.shares += 1;
        state.waiting_share = Some(done);
        Ok(())
    }

    fn cancel_share(&self) {
        self.lock().cancels += 1;
    }

    fn get_initial_media(&self) -> BackendFuture<'_, Result<Vec<SharedMedia>, ShareError>> {
        Box::pin(ready(Ok(self.lock().initial_media.clone())))
    }

    fn start_listen(&self, done: MediaDone) -> Result<(), ShareError> {
        let mut state = self.lock();
        state.listens += 1;
        state.waiting_media = Some(done);
        Ok(())
    }

    fn stop_listen(&self) {}

    fn reset(&self) {
        self.lock().initial_media.clear();
    }
}
