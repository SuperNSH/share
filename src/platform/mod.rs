#[cfg(target_os = "android")]
mod android;
#[cfg(target_vendor = "apple")]
mod apple;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(any(
    test,
    not(any(
        target_vendor = "apple",
        target_os = "android",
        target_os = "linux",
        target_os = "windows",
        target_arch = "wasm32"
    ))
))]
mod unsupported;
#[cfg(target_arch = "wasm32")]
mod web;
#[cfg(target_os = "windows")]
mod windows;

use std::sync::Arc;

use crate::{backend::Backend, inbox::Expected};

pub(crate) fn default_backend() -> Arc<dyn Backend> {
    backend(true)
}

/// For the native module: receives only what a share extension or share target left, since
/// TSX reads what the system opens the app with through `Application.on`.
pub(crate) fn handoff_backend() -> Arc<dyn Backend> {
    backend(false)
}

/// What the launch of the app announces that it was opened with.
pub(crate) async fn launch_expectation() -> Expected {
    #[cfg(target_os = "android")]
    return android::launch_expectation().await;
    #[cfg(not(target_os = "android"))]
    Expected::Nothing
}

fn backend(opened: bool) -> Arc<dyn Backend> {
    #[cfg(target_vendor = "apple")]
    return Arc::new(apple::NativeBackend { opened });
    #[cfg(target_os = "android")]
    return Arc::new(android::NativeBackend { opened });
    #[cfg(target_os = "linux")]
    return Arc::new(linux::NativeBackend { opened });
    #[cfg(target_os = "windows")]
    return Arc::new(windows::NativeBackend { opened });
    #[cfg(target_arch = "wasm32")]
    {
        let _ = opened;
        Arc::new(web::NativeBackend)
    }
    #[cfg(not(any(
        target_vendor = "apple",
        target_os = "android",
        target_os = "linux",
        target_os = "windows",
        target_arch = "wasm32"
    )))]
    {
        let _ = opened;
        Arc::new(unsupported::NativeBackend)
    }
}
