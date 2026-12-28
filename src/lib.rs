mod backend;
mod bounded;
mod error;
mod fake;
mod files;
mod inbox;
mod native;
#[cfg(any(
    target_vendor = "apple",
    target_os = "android",
    target_os = "linux",
    target_os = "windows"
))]
mod opened;
mod options;
mod platform;
mod receive;
mod share;

use nsh_core::prelude::*;

pub use backend::{Backend, BackendFuture, MediaDone, ShareDone};
pub use error::{ErrorKind, ShareError};
pub use fake::FakeBackend;
pub use native::{
    NativeRect, NativeShare, NativeShareFile, NativeShareParams, NativeShareResult,
    NativeSharedMedia,
};
pub use options::{Rect, ShareFile, ShareParams};
pub use receive::{ReceiveSharingIntent, SharedMedia, SharedMediaType};
pub use share::{Share, ShareResult, ShareResultStatus};

#[native_module("nsh-share/native")]
fn native(registry: &mut Registry) {
    registry.class::<NativeShare>();
}
