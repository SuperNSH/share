use std::{
    sync::{Arc, Mutex, PoisonError, mpsc},
    thread,
};

use windows::{
    ApplicationModel::DataTransfer::{
        DataPackage, DataRequestedEventArgs, DataTransferManager, ShareCompletedEventArgs,
    },
    Foundation::{TypedEventHandler, Uri},
    Storage::{IStorageItem, StorageFile},
    Win32::{
        Foundation::HWND,
        System::Threading::GetCurrentProcessId,
        System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
        UI::Shell::IDataTransferManagerInterop,
        UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId},
    },
    core::{HSTRING, IInspectable, Interface, Ref, factory},
};

use windows_collections::IIterable;

use crate::{
    backend::{Backend, BackendFuture, MediaDone, ShareDone},
    error::{ErrorKind, ShareError},
    options::ShareParams,
    receive::SharedMedia,
    share::{ShareResult, ShareResultStatus},
};

pub(crate) struct NativeBackend;

struct ComGuard {
    should_uninit: bool,
}

impl ComGuard {
    fn new_multithreaded() -> Self {
        // SAFETY: Ok covers S_OK and S_FALSE and means this thread owes an RoUninitialize;
        Self {
            should_uninit: unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.is_ok(),
        }
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.should_uninit {
            // SAFETY: paired with the RoInitialize that set `should_uninit`.
            unsafe { RoUninitialize() };
        }
    }
}

#[derive(Default, Clone, PartialEq, Debug)]
struct Sheet {
    title: Option<String>,
    body: Option<String>,
    uri: Option<String>,
}

fn sheet_from_params(params: &ShareParams) -> Sheet {
    let content = |value: &Option<String>| {
        value
            .as_deref()
            .filter(|v| !v.trim().is_empty())
            .map(str::to_owned)
    };
    let text = content(&params.text);
    let uri = content(&params.uri);
    let title = content(&params.title)
        .or_else(|| content(&params.subject))
        .or_else(|| text.clone().or_else(|| uri.clone()));
    Sheet {
        title,
        body: uri.clone().or(text),
        uri,
    }
}

struct Session {
    done: Mutex<Option<ShareDone>>,
    wake: mpsc::Sender<()>,
}

impl Session {
    fn new(done: ShareDone, wake: mpsc::Sender<()>) -> Self {
        Self {
            done: Mutex::new(Some(done)),
            wake,
        }
    }

    fn resolve(&self, answer: Result<ShareResult, ShareError>) {
        let done = self
            .done
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(done) = done {
            done(answer);
        }
        let _ = self.wake.send(());
    }
}

fn answered(status: ShareResultStatus) -> Result<ShareResult, ShareError> {
    Ok(ShareResult {
        raw: String::new(),
        status,
    })
}

fn backend_error(error: windows::core::Error) -> ShareError {
    ShareError::new(ErrorKind::Backend).with_status(i64::from(error.code().0))
}

fn bail(session: &Session, error: windows::core::Error) -> windows::core::Error {
    session.resolve(Err(backend_error(error.clone())));
    error
}

fn foreground_window() -> Option<HWND> {
    // SAFETY: GetForegroundWindow only reads the window manager's state; the handle stays valid
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.0.is_null() {
        return None;
    }
    let mut process = 0u32;
    // SAFETY: GetWindowThreadProcessId only writes through the out pointer, valid for the call.
    let owner = unsafe { GetWindowThreadProcessId(hwnd, Some(&mut process)) };
    // SAFETY: GetCurrentProcessId only reads this process's kernel id.
    (owner != 0 && process == unsafe { GetCurrentProcessId() }).then_some(hwnd)
}

fn stage_files(paths: &[String]) -> windows::core::Result<Vec<IStorageItem>> {
    let mut items = Vec::with_capacity(paths.len());
    for path in paths {
        let opened = StorageFile::GetFileFromPathAsync(&HSTRING::from(path.as_str()))?.join()?;
        items.push(opened.cast::<IStorageItem>()?);
    }
    Ok(items)
}

struct Staged(Vec<IStorageItem>);

// SAFETY: StorageFile is an agile WinRT class and this session runs in the MTA, so its
unsafe impl Send for Staged {}
unsafe impl Sync for Staged {}

fn fill_package(
    package: &DataPackage,
    sheet: &Sheet,
    items: &[IStorageItem],
) -> windows::core::Result<()> {
    let properties = package.Properties()?;
    if let Some(title) = &sheet.title {
        properties.SetTitle(&HSTRING::from(title.as_str()))?;
    }
    if let Some(body) = &sheet.body {
        properties.SetDescription(&HSTRING::from(body.as_str()))?;
        package.SetText(&HSTRING::from(body.as_str()))?;
    }
    if let Some(uri) = &sheet.uri
        && let Ok(uri) = Uri::CreateUri(&HSTRING::from(uri.as_str()))
    {
        package.SetUri(&uri)?;
    }
    if !items.is_empty() {
        let staged: Vec<Option<IStorageItem>> = items.iter().cloned().map(Some).collect();
        package.SetStorageItemsReadOnly(&IIterable::<IStorageItem>::from(staged))?;
    }
    Ok(())
}

fn sheet_flow(
    session: &Arc<Session>,
    hwnd: HWND,
    sheet: &Sheet,
    paths: &[String],
    wake: mpsc::Receiver<()>,
) -> windows::core::Result<()> {
    let items = stage_files(paths)?;
    let interop = factory::<DataTransferManager, IDataTransferManagerInterop>()?;
    // SAFETY: `hwnd` was checked live and ours above; GetForWindow only copies it into the
    let manager: DataTransferManager = unsafe { interop.GetForWindow(hwnd) }?;
    let requested: TypedEventHandler<DataTransferManager, DataRequestedEventArgs> =
        TypedEventHandler::new({
            let session = Arc::clone(session);
            let sheet = sheet.clone();
            let items = Arc::new(Staged(items));
            move |_: Ref<'_, DataTransferManager>, args: Ref<'_, DataRequestedEventArgs>| {
                let args = args.ok().map_err(|error| bail(&session, error))?;
                let request = args.Request().map_err(|error| bail(&session, error))?;
                let package = request.Data().map_err(|error| bail(&session, error))?;
                if let Err(error) = fill_package(&package, &sheet, &items.0) {
                    session.resolve(Err(backend_error(error.clone())));
                    let _ = request
                        .FailWithDisplayText(&HSTRING::from("The share could not be prepared."));
                    return Err(error);
                }
                let completed: TypedEventHandler<DataPackage, ShareCompletedEventArgs> =
                    TypedEventHandler::new({
                        let session = session.clone();
                        move |_, _| {
                            session.resolve(answered(ShareResultStatus::Success));
                            Ok(())
                        }
                    });
                let canceled: TypedEventHandler<DataPackage, IInspectable> =
                    TypedEventHandler::new({
                        let session = session.clone();
                        move |_, _| {
                            session.resolve(answered(ShareResultStatus::Dismissed));
                            Ok(())
                        }
                    });
                package
                    .ShareCompleted(&completed)
                    .map_err(|error| bail(&session, error))?;
                package
                    .ShareCanceled(&canceled)
                    .map_err(|error| bail(&session, error))?;
                Ok(())
            }
        });
    let token = manager.DataRequested(&requested)?;
    // SAFETY: the same live `hwnd`; ShowShareUIForWindow only reads it to pick the anchor.
    unsafe { interop.ShowShareUIForWindow(hwnd) }?;
    let _ = wake.recv();
    let _ = manager.RemoveDataRequested(token);
    Ok(())
}

fn run_session(
    session: &Arc<Session>,
    hwnd: HWND,
    sheet: &Sheet,
    paths: &[String],
    wake: mpsc::Receiver<()>,
) {
    let _com = ComGuard::new_multithreaded();
    if let Err(error) = sheet_flow(session, hwnd, sheet, paths, wake) {
        session.resolve(Err(backend_error(error)));
    }
}

impl Backend for NativeBackend {
    fn is_available(&self) -> BackendFuture<'_, Result<bool, ShareError>> {
        Box::pin(async {
            let _com = ComGuard::new_multithreaded();
            DataTransferManager::IsSupported().map_err(backend_error)
        })
    }

    fn can_receive(&self) -> BackendFuture<'_, Result<bool, ShareError>> {
        Box::pin(std::future::ready(Ok::<bool, ShareError>(false)))
    }

    fn start_share(&self, params: &ShareParams, done: ShareDone) -> Result<(), ShareError> {
        let Some(hwnd) = foreground_window() else {
            return Err(ShareError::new(ErrorKind::NoActivity));
        };
        let sheet = sheet_from_params(params);
        let paths: Vec<String> = params.files.iter().map(|file| file.path.clone()).collect();
        let (wake, wake_rx) = mpsc::channel();
        let session = Arc::new(Session::new(done, wake));
        let window = hwnd.0 as usize;
        let spawned = {
            let session = Arc::clone(&session);
            thread::Builder::new()
                .name("nsh-share-sheet".into())
                .spawn(move || {
                    let hwnd = HWND(window as *mut core::ffi::c_void);
                    run_session(&session, hwnd, &sheet, &paths, wake_rx)
                })
        };
        match spawned {
            Ok(_) => Ok(()),
            Err(_) => {
                session.resolve(Err(ShareError::new(ErrorKind::Backend)));
                Ok(())
            }
        }
    }

    fn cancel_share(&self) {}

    fn get_initial_media(&self) -> BackendFuture<'_, Result<Vec<SharedMedia>, ShareError>> {
        Box::pin(std::future::ready(Ok::<Vec<SharedMedia>, ShareError>(
            Vec::new(),
        )))
    }

    fn start_listen(&self, _done: MediaDone) -> Result<(), ShareError> {
        Err(ShareError::new(ErrorKind::NotAvailable))
    }

    fn stop_listen(&self) {}
}

#[cfg(test)]
mod tests {
    use std::future::Future;

    use crate::options::ShareFile;

    use super::{
        Backend, ErrorKind, NativeBackend, ShareDone, ShareError, ShareParams, Sheet,
        foreground_window, sheet_from_params,
    };

    fn run<F: Future>(future: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap()
            .block_on(future)
    }

    #[test]
    fn sheet_title_prefers_title_then_subject_then_body() {
        let both = ShareParams {
            title: Some("Title".into()),
            subject: Some("Subject".into()),
            text: Some("Text".into()),
            ..ShareParams::default()
        };
        assert_eq!(
            sheet_from_params(&both),
            Sheet {
                title: Some("Title".into()),
                body: Some("Text".into()),
                uri: None,
            }
        );
        let subject_only = ShareParams {
            subject: Some("Subject".into()),
            text: Some("Text".into()),
            ..ShareParams::default()
        };
        assert_eq!(
            sheet_from_params(&subject_only).title,
            Some("Subject".into())
        );
        let bare = ShareParams {
            uri: Some("https://example.com/x".into()),
            ..ShareParams::default()
        };
        assert_eq!(
            sheet_from_params(&bare).title,
            Some("https://example.com/x".into())
        );
    }

    #[test]
    fn sheet_uri_wins_over_text_as_the_body() {
        let params = ShareParams {
            text: Some("See this".into()),
            uri: Some("https://example.com/x".into()),
            ..ShareParams::default()
        };
        let sheet = sheet_from_params(&params);
        assert_eq!(sheet.body.as_deref(), Some("https://example.com/x"));
        assert_eq!(sheet.uri.as_deref(), Some("https://example.com/x"));
    }

    #[test]
    fn a_files_only_share_still_has_the_title_windows_requires() {
        let params = ShareParams {
            files: vec![ShareFile {
                path: "C:\\temp\\photo.png".into(),
                mime_type: None,
            }],
            ..ShareParams::default()
        };
        assert_eq!(
            sheet_from_params(&params).title.as_deref(),
            Some("photo.png")
        );
    }

    #[test]
    fn relative_and_forward_slash_paths_open() {
        let _com = super::ComGuard::new_multithreaded();
        let manifest = env!("CARGO_MANIFEST_DIR").replace('\\', "/");
        for path in ["Cargo.toml".to_owned(), format!("{manifest}/Cargo.toml")] {
            let opened = super::stage_files(std::slice::from_ref(&path));
            assert_eq!(opened.map(|items| items.len()).ok(), Some(1), "{path}");
        }
    }

    #[test]
    fn sheet_ignores_blank_fields() {
        let params = ShareParams {
            title: Some(String::new()),
            text: Some("   ".into()),
            ..ShareParams::default()
        };
        assert_eq!(sheet_from_params(&params), Sheet::default());
    }

    #[test]
    fn start_share_without_a_window_of_ours_answers_no_activity() {
        if foreground_window().is_some() {
            return;
        }
        let backend = NativeBackend;
        let params = ShareParams {
            text: Some("Hello".into()),
            files: vec![ShareFile {
                path: "C:\\temp\\photo.png".into(),
                mime_type: None,
            }],
            ..ShareParams::default()
        };
        let (sent, received) = std::sync::mpsc::channel::<Result<_, ShareError>>();
        let done: ShareDone = Box::new(move |answer| {
            let _ = sent.send(answer);
        });
        let error = backend.start_share(&params, done).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::NoActivity);
        assert!(received.try_recv().is_err());
    }

    #[test]
    fn receiving_is_off_on_windows() {
        let backend = NativeBackend;
        assert!(!run(backend.can_receive()).unwrap());
        assert!(run(backend.get_initial_media()).unwrap().is_empty());
        assert_eq!(
            backend.start_listen(Box::new(|_| {})).unwrap_err().kind(),
            ErrorKind::NotAvailable
        );
    }
}
