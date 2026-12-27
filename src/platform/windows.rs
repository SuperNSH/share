use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock, PoisonError, mpsc},
    thread,
    time::Duration,
};

use windows::{
    ApplicationModel::{
        Activation::{ActivationKind, ShareTargetActivatedEventArgs},
        AppInstance,
        DataTransfer::{
            DataPackage, DataPackageView, DataRequestedEventArgs, DataTransferManager,
            ShareCompletedEventArgs, StandardDataFormats, TargetApplicationChosenEventArgs,
        },
    },
    Foundation::{TypedEventHandler, Uri},
    Storage::{
        IStorageItem, NameCollisionOption, StorageFile, StorageFolder,
        Streams::RandomAccessStreamReference,
    },
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, WPARAM},
        System::Threading::{GetCurrentProcessId, GetCurrentThreadId},
        System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
        UI::Shell::IDataTransferManagerInterop,
        UI::WindowsAndMessaging::{
            CWPSTRUCT, CallNextHookEx, EnumWindows, GW_OWNER, GetForegroundWindow, GetWindow,
            GetWindowThreadProcessId, HC_ACTION, IsWindowVisible, RegisterWindowMessageW,
            SMTO_ABORTIFHUNG, SendMessageTimeoutW, SetWindowsHookExW, UnhookWindowsHookEx,
            WH_CALLWNDPROC,
        },
    },
    core::{BOOL, HSTRING, IInspectable, Interface, Ref, factory, w},
};

use windows_collections::IIterable;

use crate::{
    backend::{Backend, BackendFuture, MediaDone, ShareDone},
    error::{ErrorKind, ShareError},
    files,
    inbox::Expected,
    opened,
    options::ShareParams,
    receive::SharedMedia,
    share::{ShareResult, ShareResultStatus},
};

const SHEET_BOUND: Duration = Duration::from_secs(600);

/// `opened`: whether this backend also reads what the system opens the app with.
pub(crate) struct NativeBackend {
    pub(crate) opened: bool,
}

struct ComGuard {
    should_uninit: bool,
}

impl ComGuard {
    fn new_multithreaded() -> Self {
        // SAFETY: Ok covers S_OK and S_FALSE and means this thread owes an RoUninitialize;
        // RPC_E_CHANGED_MODE leaves the thread's apartment as it is.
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
    title: String,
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
    let parts: Vec<&str> = [&text, &uri]
        .into_iter()
        .filter_map(Option::as_deref)
        .collect();
    // why: Windows shows nothing and reports an error for a share without a title.
    let title = content(&params.title)
        .or_else(|| content(&params.subject))
        .or_else(|| text.clone().or_else(|| uri.clone()))
        .or_else(|| {
            let first = params.files.first()?;
            let name = params.file_name_overrides.first().map(String::as_str);
            Some(files::staged_name(&first.path, name))
        })
        .unwrap_or_else(|| "Share".to_owned());
    Sheet {
        title,
        body: (!parts.is_empty()).then(|| parts.join("\n")),
        uri,
    }
}

struct Session {
    done: Mutex<Option<ShareDone>>,
    wake: mpsc::Sender<()>,
    chosen: Mutex<String>,
}

static ACTIVE: Mutex<Option<Arc<Session>>> = Mutex::new(None);

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Session {
    fn new(done: ShareDone, wake: mpsc::Sender<()>) -> Self {
        Self {
            done: Mutex::new(Some(done)),
            wake,
            chosen: Mutex::new(String::new()),
        }
    }

    fn resolve(&self, answer: Result<ShareResult, ShareError>) {
        let done = lock(&self.done).take();
        if let Some(done) = done {
            done(answer);
        }
        let _ = self.wake.send(());
    }
}

fn answered(status: ShareResultStatus, raw: String) -> Result<ShareResult, ShareError> {
    Ok(ShareResult { raw, status })
}

fn backend_error(error: windows::core::Error) -> ShareError {
    ShareError::new(ErrorKind::Backend).with_status(i64::from(error.code().0))
}

fn bail(session: &Session, error: windows::core::Error) -> windows::core::Error {
    session.resolve(Err(backend_error(error.clone())));
    error
}

fn is_ours(hwnd: HWND) -> bool {
    let mut process = 0u32;
    // SAFETY: GetWindowThreadProcessId only writes through the out pointer, valid for the call.
    let owner = unsafe { GetWindowThreadProcessId(hwnd, Some(&mut process)) };
    // SAFETY: GetCurrentProcessId only reads this process's kernel id.
    owner != 0 && process == unsafe { GetCurrentProcessId() }
}

unsafe extern "system" fn first_visible(hwnd: HWND, found: LPARAM) -> BOOL {
    // SAFETY: both calls only read the window the enumeration gave.
    let shown = unsafe {
        IsWindowVisible(hwnd).as_bool() && GetWindow(hwnd, GW_OWNER).is_err() && is_ours(hwnd)
    };
    if shown {
        // SAFETY: `found` is the pointer `own_window` passed, alive for the enumeration.
        unsafe { *(found.0 as *mut usize) = hwnd.0 as usize };
    }
    BOOL::from(!shown)
}

/// The window the sheet belongs to: ours in front, else a visible one of ours.
fn own_window() -> Option<HWND> {
    // SAFETY: GetForegroundWindow only reads the window manager's state.
    let front = unsafe { GetForegroundWindow() };
    if !front.0.is_null() && is_ours(front) {
        return Some(front);
    }
    let mut found = 0usize;
    // SAFETY: the callback writes only the usize behind the pointer, during this call. An
    // enumeration the callback stops reports an error, which says nothing here.
    let _ = unsafe {
        EnumWindows(
            Some(first_visible),
            LPARAM(std::ptr::from_mut(&mut found) as isize),
        )
    };
    (found != 0).then(|| HWND(found as *mut core::ffi::c_void))
}

type Job = Box<dyn FnOnce() + Send>;

static JOB: Mutex<Option<Job>> = Mutex::new(None);

fn job_message() -> u32 {
    static MESSAGE: OnceLock<u32> = OnceLock::new();
    // SAFETY: a constant string; registering a name twice gives the same number.
    *MESSAGE.get_or_init(|| unsafe { RegisterWindowMessageW(w!("nsh-share.run")) })
}

unsafe extern "system" fn run_job(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // SAFETY: a WH_CALLWNDPROC hook gets a CWPSTRUCT for this code.
        let call = unsafe { &*(lparam.0 as *const CWPSTRUCT) };
        if call.message == job_message() {
            let job = lock(&JOB).take();
            if let Some(job) = job {
                job();
            }
        }
    }
    // SAFETY: passes the hook's own arguments on.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

/// Runs `job` on the thread that owns `hwnd`, which is where Windows wants its share UI
/// asked for; `None` when that thread does not answer.
fn on_window_thread<R: Send + 'static>(
    hwnd: HWND,
    job: impl FnOnce() -> R + Send + 'static,
) -> Option<R> {
    // SAFETY: only reads the window's thread id.
    let thread = unsafe { GetWindowThreadProcessId(hwnd, None) };
    // SAFETY: only reads the calling thread's id.
    if thread == unsafe { GetCurrentThreadId() } {
        return Some(job());
    }
    static ONE: Mutex<()> = Mutex::new(());
    let _one = lock(&ONE);
    let (sent, received) = mpsc::channel();
    *lock(&JOB) = Some(Box::new(move || {
        let _ = sent.send(job());
    }));
    // SAFETY: a hook on a thread of this process needs no module, and is removed below.
    let hook = unsafe { SetWindowsHookExW(WH_CALLWNDPROC, Some(run_job), None, thread) }.ok()?;
    // SAFETY: a private message without pointers; the hook runs the job while it is delivered.
    unsafe {
        SendMessageTimeoutW(
            hwnd,
            job_message(),
            WPARAM(0),
            LPARAM(0),
            SMTO_ABORTIFHUNG,
            10_000,
            None,
        );
        let _ = UnhookWindowsHookEx(hook);
    }
    lock(&JOB).take();
    received.recv_timeout(Duration::from_secs(10)).ok()
}

fn open_file(path: &str) -> windows::core::Result<StorageFile> {
    // why: WinRT takes only absolute paths with backslashes.
    let full = std::path::absolute(path).unwrap_or_else(|_| PathBuf::from(path));
    StorageFile::GetFileFromPathAsync(&HSTRING::from(full.as_path()))?.join()
}

fn stage_files(paths: &[String]) -> windows::core::Result<Vec<IStorageItem>> {
    let mut items = Vec::with_capacity(paths.len());
    for path in paths {
        items.push(open_file(path)?.cast::<IStorageItem>()?);
    }
    Ok(items)
}

struct Content {
    sheet: Sheet,
    items: Vec<IStorageItem>,
    thumbnail: Option<RandomAccessStreamReference>,
}

// SAFETY: StorageFile and stream references are agile WinRT classes.
unsafe impl Send for Content {}
// SAFETY: as above.
unsafe impl Sync for Content {}

fn fill_package(package: &DataPackage, content: &Content) -> windows::core::Result<()> {
    let properties = package.Properties()?;
    let sheet = &content.sheet;
    properties.SetTitle(&HSTRING::from(sheet.title.as_str()))?;
    if let Some(thumbnail) = &content.thumbnail {
        properties.SetThumbnail(thumbnail)?;
    }
    if let Some(body) = &sheet.body {
        properties.SetDescription(&HSTRING::from(body.as_str()))?;
        package.SetText(&HSTRING::from(body.as_str()))?;
    }
    if let Some(uri) = &sheet.uri
        && let Ok(link) = Uri::CreateUri(&HSTRING::from(uri.as_str()))
    {
        if uri.starts_with("http://") || uri.starts_with("https://") {
            package.SetWebLink(&link)?;
        } else {
            package.SetApplicationLink(&link)?;
        }
    }
    if !content.items.is_empty() {
        let staged: Vec<Option<IStorageItem>> = content.items.iter().cloned().map(Some).collect();
        package.SetStorageItemsReadOnly(&IIterable::<IStorageItem>::from(staged))?;
    }
    Ok(())
}

struct Tokens {
    requested: i64,
    chosen: Option<i64>,
}

fn manager_for(
    window: usize,
) -> windows::core::Result<(IDataTransferManagerInterop, HWND, DataTransferManager)> {
    let hwnd = HWND(window as *mut core::ffi::c_void);
    let interop = factory::<DataTransferManager, IDataTransferManagerInterop>()?;
    // SAFETY: `hwnd` was checked live and ours; GetForWindow only reads it.
    let manager: DataTransferManager = unsafe { interop.GetForWindow(hwnd) }?;
    Ok((interop, hwnd, manager))
}

/// Runs on the window's thread.
fn show(window: usize, session: &Arc<Session>, content: Content) -> windows::core::Result<Tokens> {
    let (interop, hwnd, manager) = manager_for(window)?;
    let requested: TypedEventHandler<DataTransferManager, DataRequestedEventArgs> =
        TypedEventHandler::new({
            let session = Arc::clone(session);
            let content = Arc::new(content);
            move |_: Ref<'_, DataTransferManager>, args: Ref<'_, DataRequestedEventArgs>| {
                let args = args.ok().map_err(|error| bail(&session, error))?;
                let request = args.Request().map_err(|error| bail(&session, error))?;
                let package = request.Data().map_err(|error| bail(&session, error))?;
                if let Err(error) = fill_package(&package, &content) {
                    session.resolve(Err(backend_error(error.clone())));
                    let _ = request
                        .FailWithDisplayText(&HSTRING::from("The share could not be prepared."));
                    return Err(error);
                }
                listen(&package, &session).map_err(|error| bail(&session, error))
            }
        });
    let requested = manager.DataRequested(&requested)?;
    let chosen: TypedEventHandler<DataTransferManager, TargetApplicationChosenEventArgs> =
        TypedEventHandler::new({
            let session = Arc::clone(session);
            move |_: Ref<'_, DataTransferManager>,
                  args: Ref<'_, TargetApplicationChosenEventArgs>| {
                if let Some(name) = args.as_ref().and_then(|args| args.ApplicationName().ok()) {
                    *lock(&session.chosen) = name.to_string_lossy();
                }
                Ok(())
            }
        });
    let chosen = manager.TargetApplicationChosen(&chosen).ok();
    // SAFETY: the same live `hwnd`; ShowShareUIForWindow only reads it to pick the anchor.
    unsafe { interop.ShowShareUIForWindow(hwnd) }?;
    Ok(Tokens { requested, chosen })
}

fn listen(package: &DataPackage, session: &Arc<Session>) -> windows::core::Result<()> {
    let completed: TypedEventHandler<DataPackage, ShareCompletedEventArgs> =
        TypedEventHandler::new({
            let session = Arc::clone(session);
            move |_: Ref<'_, DataPackage>, args: Ref<'_, ShareCompletedEventArgs>| {
                let raw = args
                    .as_ref()
                    .and_then(|args| args.ShareTarget().ok())
                    .and_then(|target| target.AppUserModelId().ok())
                    .map(|id| id.to_string_lossy())
                    .filter(|id| !id.is_empty())
                    .unwrap_or_else(|| lock(&session.chosen).clone());
                session.resolve(answered(ShareResultStatus::Success, raw));
                Ok(())
            }
        });
    package.ShareCompleted(&completed)?;
    let canceled: TypedEventHandler<DataPackage, IInspectable> = TypedEventHandler::new({
        let session = Arc::clone(session);
        move |_, _| {
            session.resolve(answered(ShareResultStatus::Dismissed, String::new()));
            Ok(())
        }
    });
    // why: older Windows builds lack these events, so failing to add them is not an error.
    let _ = package.ShareCanceled(&canceled);
    let destroyed: TypedEventHandler<DataPackage, IInspectable> = TypedEventHandler::new({
        let session = Arc::clone(session);
        move |_, _| {
            session.resolve(answered(ShareResultStatus::Unavailable, String::new()));
            Ok(())
        }
    });
    let _ = package.Destroyed(&destroyed);
    Ok(())
}

fn content_for(params: &ShareParams) -> Result<Content, ShareError> {
    let renamed = params
        .file_name_overrides
        .iter()
        .any(|name| !name.is_empty());
    let paths: Vec<String> = if renamed && !params.files.is_empty() {
        let root = files::staging_root(&std::env::temp_dir());
        let (_, staged) = files::stage(&root, &params.files, &params.file_name_overrides)?;
        staged
            .into_iter()
            .map(|file| file.path.to_string_lossy().into_owned())
            .collect()
    } else {
        params.files.iter().map(|file| file.path.clone()).collect()
    };
    let thumbnail = params.thumbnail_path().and_then(|path| {
        let file = open_file(&path.to_string_lossy()).ok()?;
        RandomAccessStreamReference::CreateFromFile(&file).ok()
    });
    Ok(Content {
        sheet: sheet_from_params(params),
        items: stage_files(&paths).map_err(backend_error)?,
        thumbnail,
    })
}

fn run_session(
    session: &Arc<Session>,
    window: usize,
    params: &ShareParams,
    wake: &mpsc::Receiver<()>,
) -> Result<(), ShareError> {
    let _com = ComGuard::new_multithreaded();
    let content = content_for(params)?;
    if lock(&session.done).is_none() {
        return Ok(());
    }
    let hwnd = HWND(window as *mut core::ffi::c_void);
    let shown = {
        let session = Arc::clone(session);
        on_window_thread(hwnd, move || show(window, &session, content))
    };
    let tokens = shown
        .ok_or_else(|| ShareError::new(ErrorKind::NoActivity))?
        .map_err(backend_error)?;
    if wake.recv_timeout(SHEET_BOUND).is_err() {
        session.resolve(Err(ShareError::new(ErrorKind::Backend)));
    }
    let hwnd = HWND(window as *mut core::ffi::c_void);
    on_window_thread(hwnd, move || {
        if let Ok((_, _, manager)) = manager_for(window) {
            let _ = manager.RemoveDataRequested(tokens.requested);
            if let Some(chosen) = tokens.chosen {
                let _ = manager.RemoveTargetApplicationChosen(chosen);
            }
        }
    });
    Ok(())
}

/// What another app's share handed over: copies of its files under safe names, then its link
/// and text.
fn read_package(view: &DataPackageView, folder: &Path) -> windows::core::Result<Vec<SharedMedia>> {
    let mut media = Vec::new();
    if view.Contains(&StandardDataFormats::StorageItems()?)? {
        let items = view.GetStorageItemsAsync()?.join()?;
        let destination = StorageFolder::GetFolderFromPathAsync(&HSTRING::from(folder))?.join()?;
        for index in 0..items.Size()? {
            let Ok(file) = items.GetAt(index)?.cast::<StorageFile>() else {
                continue;
            };
            let name = files::safe_file_name(&file.Name()?.to_string_lossy(), "shared");
            let copy = file
                .CopyOverload(
                    &destination,
                    &HSTRING::from(name),
                    NameCollisionOption::GenerateUniqueName,
                )?
                .join()?;
            media.push(files::describe_file(&copy.Path()?.to_string_lossy()));
        }
    }
    if view.Contains(&StandardDataFormats::WebLink()?)? {
        let link = view.GetWebLinkAsync()?.join()?;
        media.push(files::describe_text(
            &link.AbsoluteUri()?.to_string_lossy(),
            None,
        ));
    } else if view.Contains(&StandardDataFormats::ApplicationLink()?)? {
        let link = view.GetApplicationLinkAsync()?.join()?;
        media.push(files::describe_text(
            &link.AbsoluteUri()?.to_string_lossy(),
            None,
        ));
    }
    if view.Contains(&StandardDataFormats::Text()?)? {
        let text = view.GetTextAsync()?.join()?.to_string_lossy();
        if !text.is_empty() {
            media.push(files::describe_text(&text, None));
        }
    }
    Ok(media)
}

/// The items of the share that started this app as a Windows share target. Windows says so only
/// to an app with a package identity, and once.
fn share_activation() -> Vec<SharedMedia> {
    static TAKEN: OnceLock<()> = OnceLock::new();
    if TAKEN.set(()).is_err() {
        return Vec::new();
    }
    let _com = ComGuard::new_multithreaded();
    let read = || -> windows::core::Result<Vec<SharedMedia>> {
        let args = AppInstance::GetActivatedEventArgs()?;
        if args.Kind()? != ActivationKind::ShareTarget {
            return Ok(Vec::new());
        }
        let operation = args
            .cast::<ShareTargetActivatedEventArgs>()?
            .ShareOperation()?;
        operation.ReportStarted()?;
        let root = files::staging_root(&std::env::temp_dir().join("nsh-share-inbox"));
        let media = files::stage_folder(&root)
            .map_err(|_| windows::core::Error::empty())
            .and_then(|folder| read_package(&operation.Data()?, &folder));
        match &media {
            Ok(_) => operation.ReportCompleted()?,
            Err(error) => operation.ReportError(&HSTRING::from(error.message()))?,
        }
        media
    };
    read().unwrap_or_default()
}

impl Backend for NativeBackend {
    fn is_available(&self) -> BackendFuture<'_, Result<bool, ShareError>> {
        Box::pin(async {
            let _com = ComGuard::new_multithreaded();
            DataTransferManager::IsSupported().map_err(backend_error)
        })
    }

    fn can_receive(&self) -> BackendFuture<'_, Result<bool, ShareError>> {
        Box::pin(std::future::ready(Ok(self.opened && opened::running())))
    }

    fn start_share(&self, params: &ShareParams, done: ShareDone) -> Result<(), ShareError> {
        let Some(hwnd) = own_window() else {
            return Err(ShareError::new(ErrorKind::NoActivity));
        };
        let params = params.clone();
        let (wake, wake_rx) = mpsc::channel();
        let session = Arc::new(Session::new(done, wake));
        *lock(&ACTIVE) = Some(Arc::clone(&session));
        let window = hwnd.0 as usize;
        let spawned = {
            let session = Arc::clone(&session);
            thread::Builder::new()
                .name("nsh-share-sheet".into())
                .spawn(move || {
                    if let Err(error) = run_session(&session, window, &params, &wake_rx) {
                        session.resolve(Err(error));
                    }
                })
        };
        if spawned.is_err() {
            session.resolve(Err(ShareError::new(ErrorKind::Backend)));
        }
        Ok(())
    }

    fn cancel_share(&self) {
        // why: Windows gives an app no call that closes its share UI.
        let session = lock(&ACTIVE).take();
        if let Some(session) = session {
            session.resolve(answered(ShareResultStatus::Dismissed, String::new()));
        }
    }

    fn get_initial_media(&self) -> BackendFuture<'_, Result<Vec<SharedMedia>, ShareError>> {
        let opened = self.opened;
        Box::pin(async move {
            let running = opened::running();
            if running {
                let shared = nsh_core::prelude::blocking(share_activation).await;
                opened::INBOX.push(shared.unwrap_or_default());
            }
            Ok(if opened {
                opened::initial(Expected::Nothing).await
            } else {
                opened::INBOX.drain()
            })
        })
    }

    fn start_listen(&self, done: MediaDone) -> Result<(), ShareError> {
        if !self.opened {
            return Err(ShareError::new(ErrorKind::NotAvailable));
        }
        opened::listen(done)
    }

    fn stop_listen(&self) {
        if self.opened {
            opened::stop();
        }
    }

    fn reset(&self) {
        opened::INBOX.drain();
    }
}

#[cfg(test)]
mod tests {
    use std::{future::Future, sync::mpsc, thread};

    use windows::{
        ApplicationModel::DataTransfer::DataPackage,
        Foundation::Uri,
        Storage::IStorageItem,
        Win32::{
            System::Threading::GetCurrentThreadId,
            UI::WindowsAndMessaging::{
                CreateWindowExW, DispatchMessageW, GetMessageW, HWND_MESSAGE, MSG,
                PostThreadMessageW, WINDOW_EX_STYLE, WINDOW_STYLE, WM_QUIT,
            },
        },
        core::{HSTRING, w},
    };
    use windows_collections::IIterable;

    use crate::{options::ShareFile, receive::SharedMediaType};

    use super::{
        Backend, ErrorKind, NativeBackend, ShareDone, ShareError, ShareParams, Sheet,
        on_window_thread, own_window, read_package, sheet_from_params, stage_files,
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
                title: "Title".into(),
                body: Some("Text".into()),
                ..Sheet::default()
            }
        );
        let subject_only = ShareParams {
            subject: Some("Subject".into()),
            text: Some("Text".into()),
            ..ShareParams::default()
        };
        assert_eq!(sheet_from_params(&subject_only).title, "Subject");
        let bare = ShareParams {
            uri: Some("https://example.com/x".into()),
            ..ShareParams::default()
        };
        assert_eq!(sheet_from_params(&bare).title, "https://example.com/x");
    }

    #[test]
    fn the_body_keeps_both_the_text_and_the_link() {
        let params = ShareParams {
            text: Some("See this".into()),
            uri: Some("https://example.com/x".into()),
            ..ShareParams::default()
        };
        let sheet = sheet_from_params(&params);
        assert_eq!(
            sheet.body.as_deref(),
            Some("See this\nhttps://example.com/x")
        );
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
        assert_eq!(sheet_from_params(&params).title, "photo.png");
    }

    #[test]
    fn relative_and_forward_slash_paths_open() {
        let _com = super::ComGuard::new_multithreaded();
        let manifest = env!("CARGO_MANIFEST_DIR").replace('\\', "/");
        for path in ["Cargo.toml".to_owned(), format!("{manifest}/Cargo.toml")] {
            let opened = stage_files(std::slice::from_ref(&path));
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
        assert_eq!(
            sheet_from_params(&params),
            Sheet {
                title: "Share".into(),
                ..Sheet::default()
            }
        );
    }

    #[test]
    fn start_share_without_a_window_of_ours_answers_no_activity() {
        if own_window().is_some() {
            return;
        }
        let backend = NativeBackend { opened: true };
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
    fn a_job_runs_on_the_windows_own_thread() {
        let (created, window) = mpsc::channel();
        let pump = thread::spawn(move || {
            // SAFETY: a message-only window of a system class, on this thread.
            let hwnd = unsafe {
                CreateWindowExW(
                    WINDOW_EX_STYLE::default(),
                    w!("STATIC"),
                    w!("nsh-share test"),
                    WINDOW_STYLE::default(),
                    0,
                    0,
                    0,
                    0,
                    Some(HWND_MESSAGE),
                    None,
                    None,
                    None,
                )
            }
            .unwrap();
            // SAFETY: only reads this thread's id.
            let id = unsafe { GetCurrentThreadId() };
            created.send((hwnd.0 as usize, id)).unwrap();
            let mut message = MSG::default();
            // SAFETY: the message is a valid out pointer for both calls.
            unsafe {
                while GetMessageW(&mut message, None, 0, 0).0 > 0 {
                    DispatchMessageW(&message);
                }
            }
        });
        let (hwnd, id) = window.recv().unwrap();
        let hwnd = windows::Win32::Foundation::HWND(hwnd as *mut core::ffi::c_void);
        // SAFETY: only reads the calling thread's id.
        let ran = on_window_thread(hwnd, || unsafe { GetCurrentThreadId() });
        assert_eq!(ran, Some(id));
        // SAFETY: the thread has a message queue, since it created a window.
        unsafe { PostThreadMessageW(id, WM_QUIT, Default::default(), Default::default()) }.unwrap();
        pump.join().unwrap();
    }

    #[test]
    fn a_share_targets_package_becomes_safe_copies_and_text() {
        let _com = super::ComGuard::new_multithreaded();
        let folder = std::env::temp_dir().join(format!("nsh-share-target-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let source = concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml").to_owned();
        let items: Vec<Option<IStorageItem>> = stage_files(&[source])
            .unwrap()
            .into_iter()
            .map(Some)
            .collect();
        let package = DataPackage::new().unwrap();
        package
            .SetStorageItemsReadOnly(&IIterable::<IStorageItem>::from(items))
            .unwrap();
        package.SetText(&HSTRING::from("caption")).unwrap();
        package
            .SetWebLink(&Uri::CreateUri(&HSTRING::from("https://nsh.dev/a")).unwrap())
            .unwrap();
        let media = read_package(&package.GetView().unwrap(), &folder).unwrap();
        let copy = folder.join("Cargo.toml");
        assert!(copy.is_file(), "{media:?}");
        assert_eq!(media.len(), 3);
        assert_eq!(std::path::Path::new(&media[0].path), copy);
        assert_eq!(media[0].kind, SharedMediaType::File);
        assert_eq!(media[1].path, "https://nsh.dev/a");
        assert_eq!(media[1].kind, SharedMediaType::Url);
        assert_eq!(media[2].path, "caption");
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn receiving_needs_a_running_app_on_windows() {
        let backend = NativeBackend { opened: true };
        assert!(!run(backend.can_receive()).unwrap());
        assert!(run(backend.get_initial_media()).unwrap().is_empty());
        assert_eq!(
            backend.start_listen(Box::new(|_| {})).unwrap_err().kind(),
            ErrorKind::NotAvailable
        );
    }
}
