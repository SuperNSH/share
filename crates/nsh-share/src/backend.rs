use std::{future::Future, pin::Pin};

use crate::{error::ShareError, options::ShareParams, receive::SharedMedia, share::ShareResult};

pub type BackendFuture<'a, T> = Pin<Box<dyn Future<Output = T> + 'a>>;

pub type ShareDone = Box<dyn FnOnce(Result<ShareResult, ShareError>) + Send>;

pub type MediaDone = Box<dyn FnOnce(Result<SharedMedia, ShareError>) + Send>;

pub trait Backend: Send + Sync {
    fn is_available(&self) -> BackendFuture<'_, Result<bool, ShareError>>;

    fn can_receive(&self) -> BackendFuture<'_, Result<bool, ShareError>>;

    fn start_share(&self, params: &ShareParams, done: ShareDone) -> Result<(), ShareError>;

    fn cancel_share(&self);

    fn get_initial_media(&self) -> BackendFuture<'_, Result<Vec<SharedMedia>, ShareError>>;

    fn start_listen(&self, done: MediaDone) -> Result<(), ShareError>;

    fn stop_listen(&self);
}
