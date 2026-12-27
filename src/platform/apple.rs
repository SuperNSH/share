use std::{
    future::ready,
    path::PathBuf,
    sync::{
        Mutex, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
};

use block2::RcBlock;
use objc2::{MainThreadMarker, rc::Retained, runtime::AnyObject};
use objc2_foundation::{NSArray, NSBundle, NSFileManager, NSMutableArray, NSString, NSURL};

#[cfg(any(target_os = "ios", target_os = "macos", test))]
use objc2_foundation::{NSData, NSDictionary, NSJSONReadingOptions, NSJSONSerialization, NSNumber};

#[cfg(any(target_os = "ios", target_os = "macos"))]
use objc2_foundation::{NSNotification, NSNotificationCenter, NSUserDefaults};

#[cfg(target_os = "ios")]
use objc2::{
    AnyThread, ClassType, DefinedClass, MainThreadOnly, define_class, msg_send,
    runtime::{Bool, NSObjectProtocol, ProtocolObject},
};
#[cfg(target_os = "ios")]
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
#[cfg(target_os = "ios")]
use objc2_foundation::{NSError, NSItemProvider, NSObject};
#[cfg(target_os = "ios")]
use objc2_link_presentation::LPLinkMetadata;
#[cfg(target_os = "ios")]
use objc2_ui_kit::{
    UIActivityItemSource, UIActivityType, UIActivityTypeSaveToCameraRoll, UIActivityViewController,
    UIApplication, UIApplicationDidBecomeActiveNotification, UIDevice, UIUserInterfaceIdiom,
    UIViewController, UIWindowScene,
};

#[cfg(target_os = "macos")]
use std::cell::RefCell;

#[cfg(target_os = "macos")]
use objc2::{
    AnyThread, ClassType, DefinedClass, MainThreadOnly, Message, define_class,
    runtime::{AnyClass, ProtocolObject},
};
#[cfg(target_os = "macos")]
use objc2_app_kit::{
    NSApplication, NSApplicationDidBecomeActiveNotification, NSImage,
    NSPreviewRepresentingActivityItem, NSSharingService, NSSharingServiceDelegate,
    NSSharingServicePicker, NSSharingServicePickerDelegate,
};
#[cfg(target_os = "macos")]
use objc2_foundation::{NSError, NSObject, NSObjectProtocol, NSPoint, NSRect, NSRectEdge, NSSize};

use crate::{
    backend::{Backend, BackendFuture, MediaDone, ShareDone},
    error::{ErrorKind, ShareError},
    files,
    options::{Rect, ShareParams},
    receive::{SharedMedia, SharedMediaType},
    share::{ShareResult, ShareResultStatus},
};

#[cfg(any(target_os = "ios", target_os = "macos"))]
use crate::{
    inbox::Expected,
    opened::{self, INBOX},
};

pub(crate) struct NativeBackend {
    pub(crate) opened: bool,
}

static CANCELS: AtomicU64 = AtomicU64::new(0);

fn fire_on_main(work: impl FnOnce(MainThreadMarker) + Send + 'static) {
    let work = Mutex::new(Some(work));
    let block: RcBlock<dyn Fn()> = RcBlock::new(move || {
        let work = work.lock().unwrap_or_else(PoisonError::into_inner).take();
        if let Some(work) = work {
            // SAFETY: the main operation queue runs its blocks on the main thread.
            work(unsafe { MainThreadMarker::new_unchecked() });
        }
    });
    // SAFETY: the block only touches Send state it owns, which is what a queued block must be.
    unsafe {
        objc2_foundation::NSOperationQueue::mainQueue().addOperationWithBlock(&block);
    }
}

#[cfg(any(target_os = "ios", test))]
fn anchor(origin: Option<Rect>, pad: bool) -> Result<Rect, ShareError> {
    if pad {
        origin.ok_or_else(|| ShareError::new(ErrorKind::InvalidArgument))
    } else {
        Ok(origin.unwrap_or_default())
    }
}

fn source_rect(origin: Rect, bounds: Rect) -> Rect {
    if origin.width > 0.0 && origin.height > 0.0 {
        return origin;
    }
    Rect {
        x: bounds.x + bounds.width / 2.0 - 1.0,
        y: bounds.y + bounds.height / 2.0 - 1.0,
        width: 2.0,
        height: 2.0,
    }
}

#[cfg(any(target_os = "macos", test))]
fn mac_rect(origin: Option<Rect>, bounds: Rect, flipped: bool) -> Rect {
    let rect = source_rect(origin.unwrap_or_default(), bounds);
    if flipped {
        return rect;
    }
    Rect {
        y: bounds.y * 2.0 + bounds.height - rect.y - rect.height,
        ..rect
    }
}

fn share_subject(params: &ShareParams) -> Option<String> {
    params.subject_line().map(str::to_owned)
}

fn stage(params: &ShareParams) -> Result<Vec<PathBuf>, ShareError> {
    if params.files.is_empty() {
        return Ok(Vec::new());
    }
    let root = files::staging_root(&std::env::temp_dir());
    let (_, staged) = files::stage(&root, &params.files, &params.file_name_overrides)?;
    Ok(staged.into_iter().map(|file| file.path).collect())
}

fn file_url(path: &std::path::Path) -> Retained<NSURL> {
    NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()))
}

fn share_items(params: &ShareParams, staged: &[PathBuf]) -> Retained<NSMutableArray> {
    let items = NSMutableArray::new();
    if let Some(text) = params.text.as_deref().filter(|t| !t.is_empty()) {
        // SAFETY: every object is a valid AnyObject; objc2 documents this exact cast as safe.
        let text = unsafe { Retained::cast_unchecked::<AnyObject>(NSString::from_str(text)) };
        items.addObject(&*text);
    }
    if let Some(uri) = params.uri.as_deref().filter(|u| !u.is_empty())
        && let Some(url) = NSURL::URLWithString(&NSString::from_str(uri))
    {
        // SAFETY: every object is a valid AnyObject; objc2 documents this exact cast as safe.
        let url = unsafe { Retained::cast_unchecked::<AnyObject>(url) };
        items.addObject(&*url);
    }
    for path in staged {
        // SAFETY: every object is a valid AnyObject; objc2 documents this exact cast as safe.
        let url = unsafe { Retained::cast_unchecked::<AnyObject>(file_url(path)) };
        items.addObject(&*url);
    }
    items
}

fn refuse_empty(count: usize) -> Result<(), ShareError> {
    if count == 0 {
        Err(ShareError::new(ErrorKind::InvalidArgument))
    } else {
        Ok(())
    }
}

fn info_has(key: &str) -> bool {
    NSBundle::mainBundle()
        .objectForInfoDictionaryKey(&NSString::from_str(key))
        .is_some()
}

const GROUP_ID_KEY: &str = "AppGroupId";
#[cfg(any(target_os = "ios", target_os = "macos"))]
const MEDIA_KEY: &str = "ShareKey";
#[cfg(any(target_os = "ios", target_os = "macos"))]
const MESSAGE_KEY: &str = "ShareMessageKey";

// why: receive_sharing_intent extensions write the array as JSON bytes.
#[cfg(any(target_os = "ios", target_os = "macos", test))]
fn handoff_media(raw: &AnyObject, message: Option<&str>) -> Option<Vec<SharedMedia>> {
    let parsed;
    let array = match raw.downcast_ref::<NSArray>() {
        Some(array) => array,
        None => {
            let data = raw.downcast_ref::<NSData>()?;
            parsed = NSJSONSerialization::JSONObjectWithData_options_error(
                data,
                NSJSONReadingOptions::empty(),
            )
            .ok()?;
            parsed.downcast_ref::<NSArray>()?
        }
    };
    Some(
        (0..array.count())
            .filter_map(|i| {
                array
                    .objectAtIndex(i)
                    .downcast_ref::<NSDictionary>()
                    .and_then(|entry| shared_media(entry, message))
            })
            .collect(),
    )
}

#[cfg(any(target_os = "ios", target_os = "macos", test))]
fn shared_media(entry: &NSDictionary, message: Option<&str>) -> Option<SharedMedia> {
    let kind = media_kind(entry_str(entry, "type").as_deref().unwrap_or("file"));
    let text = matches!(kind, SharedMediaType::Text | SharedMediaType::Url);
    let local = |value: String| match value.strip_prefix("file://") {
        Some(path) if !text => path.to_owned(),
        _ => value,
    };
    let path = entry_str(entry, "path")
        .map(local)
        .filter(|p| !p.is_empty())?;
    Some(SharedMedia {
        thumbnail: entry_str(entry, "thumbnail")
            .map(local)
            .filter(|t| !t.is_empty()),
        duration: entry_u64(entry, "duration"),
        mime_type: entry_str(entry, "mimeType").filter(|m| !m.is_empty()),
        message: entry_str(entry, "message")
            .filter(|m| !m.is_empty())
            .or_else(|| message.map(str::to_owned)),
        kind,
        path,
    })
}

#[cfg(any(target_os = "ios", target_os = "macos", test))]
fn media_kind(value: &str) -> SharedMediaType {
    match value {
        "image" => SharedMediaType::Image,
        "video" => SharedMediaType::Video,
        "text" => SharedMediaType::Text,
        "url" => SharedMediaType::Url,
        _ => SharedMediaType::File,
    }
}

#[cfg(any(target_os = "ios", target_os = "macos", test))]
fn entry_str(entry: &NSDictionary, key: &str) -> Option<String> {
    // SAFETY: every object is a valid AnyObject; objc2 documents this exact cast as safe.
    let key = unsafe { Retained::cast_unchecked::<AnyObject>(NSString::from_str(key)) };
    entry
        .objectForKey(&key)
        .and_then(|value| value.downcast_ref::<NSString>().map(|s| s.to_string()))
}

#[cfg(any(target_os = "ios", target_os = "macos", test))]
fn entry_u64(entry: &NSDictionary, key: &str) -> Option<u64> {
    // SAFETY: every object is a valid AnyObject; objc2 documents this exact cast as safe.
    let key = unsafe { Retained::cast_unchecked::<AnyObject>(NSString::from_str(key)) };
    entry.objectForKey(&key).and_then(|value| {
        value
            .downcast_ref::<NSNumber>()
            .map(|n| n.doubleValue() as u64)
    })
}

#[cfg(any(target_os = "ios", target_os = "macos"))]
fn handoff_defaults() -> Option<Retained<NSUserDefaults>> {
    let bundle = NSBundle::mainBundle();
    let group = bundle
        .objectForInfoDictionaryKey(&NSString::from_str(GROUP_ID_KEY))
        .and_then(|value| value.downcast_ref::<NSString>().map(|s| s.to_string()));
    // why: macOS asks the user before an app opens a group container, so only a named group is read.
    let group = match group {
        Some(group) => group,
        None if cfg!(target_os = "ios") => format!("group.{}", bundle.bundleIdentifier()?),
        None => return None,
    };
    NSUserDefaults::initWithSuiteName(NSUserDefaults::alloc(), Some(&NSString::from_str(&group)))
}

#[cfg(any(target_os = "ios", target_os = "macos"))]
fn read_handoff() -> Vec<SharedMedia> {
    handoff_defaults()
        .map(|defaults| take_handoff(&defaults))
        .unwrap_or_default()
}

#[cfg(any(target_os = "ios", target_os = "macos"))]
fn take_handoff(defaults: &NSUserDefaults) -> Vec<SharedMedia> {
    let Some(raw) = defaults.objectForKey(&NSString::from_str(MEDIA_KEY)) else {
        return Vec::new();
    };
    let message = defaults
        .stringForKey(&NSString::from_str(MESSAGE_KEY))
        .map(|m| m.to_string());
    let Some(media) = handoff_media(&raw, message.as_deref()) else {
        return Vec::new();
    };
    defaults.removeObjectForKey(&NSString::from_str(MEDIA_KEY));
    defaults.removeObjectForKey(&NSString::from_str(MESSAGE_KEY));
    media
}

#[cfg(any(target_os = "ios", target_os = "macos"))]
fn watch_activation() {
    static WATCHING: std::sync::Once = std::sync::Once::new();
    WATCHING.call_once(|| {
        let block: RcBlock<dyn Fn(std::ptr::NonNull<NSNotification>)> =
            RcBlock::new(move |_note: std::ptr::NonNull<NSNotification>| {
                if let Some(waiter) = INBOX.take_waiter() {
                    INBOX.push(read_handoff());
                    let _ = INBOX.wait(waiter);
                }
            });
        #[cfg(target_os = "ios")]
        // SAFETY: a constant the framework exports.
        let name = unsafe { UIApplicationDidBecomeActiveNotification };
        #[cfg(target_os = "macos")]
        // SAFETY: a constant the framework exports.
        let name = unsafe { NSApplicationDidBecomeActiveNotification };
        // SAFETY: the block owns no state at all, so it is sendable, and the observer lasts
        // as long as the process.
        let token = unsafe {
            NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(
                Some(name),
                None,
                None,
                &block,
            )
        };
        std::mem::forget(token);
    });
}

#[cfg(target_os = "ios")]
fn root_view_controller(mtm: MainThreadMarker) -> Option<Retained<UIViewController>> {
    let app = UIApplication::sharedApplication(mtm);
    for scene in app.connectedScenes().iter() {
        let Ok(scene) = scene.downcast::<UIWindowScene>() else {
            continue;
        };
        let Some(window) = scene.keyWindow() else {
            continue;
        };
        if let Some(root) = window.rootViewController() {
            return Some(root);
        }
    }
    None
}

#[cfg(target_os = "ios")]
fn top_of(root: Retained<UIViewController>) -> Retained<UIViewController> {
    let mut top = root;
    while let Some(presented) = top.presentedViewController() {
        top = presented;
    }
    top
}

#[cfg(target_os = "ios")]
fn chain_settled(root: &Retained<UIViewController>) -> bool {
    let mut current = Retained::clone(root);
    loop {
        if current.isBeingPresented() || current.isBeingDismissed() {
            return false;
        }
        match current.presentedViewController() {
            Some(next) => current = next,
            None => return true,
        }
    }
}

#[cfg(target_os = "ios")]
fn dismiss_activity(mtm: MainThreadMarker) {
    let Some(mut current) = root_view_controller(mtm) else {
        return;
    };
    while let Some(presented) = current.presentedViewController() {
        if presented.isKindOfClass(UIActivityViewController::class()) {
            current.dismissViewControllerAnimated_completion(true, None);
            return;
        }
        current = presented;
    }
}

#[cfg(target_os = "ios")]
unsafe fn activity_answer(
    activity: *mut UIActivityType,
    completed: Bool,
    error: *mut NSError,
) -> Result<ShareResult, ShareError> {
    // SAFETY: UIKit passes null or a valid NSError, and we read it once, here.
    if !error.is_null() {
        let status = unsafe { (*error).code() } as i64;
        return Err(ShareError::new(ErrorKind::Backend).with_status(status));
    }
    if completed.as_bool() {
        // SAFETY: UIKit passes null or a valid activity name, and we read it once, here.
        let raw = if activity.is_null() {
            String::new()
        } else {
            unsafe { (*activity).to_string() }
        };
        Ok(ShareResult {
            raw,
            status: ShareResultStatus::Success,
        })
    } else {
        Ok(ShareResult {
            raw: String::new(),
            status: ShareResultStatus::Dismissed,
        })
    }
}

#[cfg(target_os = "ios")]
struct SourceIvars {
    item: Retained<AnyObject>,
    subject: Retained<NSString>,
    title: Option<Retained<NSString>>,
    thumbnail: Option<Retained<NSURL>>,
}

#[cfg(target_os = "ios")]
define_class!(
    #[unsafe(super(NSObject))]
    #[ivars = SourceIvars]
    struct ItemSource;

    unsafe impl NSObjectProtocol for ItemSource {}

    unsafe impl UIActivityItemSource for ItemSource {
        #[unsafe(method_id(activityViewControllerPlaceholderItem:))]
        fn placeholder(&self, _sheet: &UIActivityViewController) -> Retained<AnyObject> {
            self.ivars().item.clone()
        }

        #[unsafe(method_id(activityViewController:itemForActivityType:))]
        fn item(
            &self,
            _sheet: &UIActivityViewController,
            _activity: Option<&UIActivityType>,
        ) -> Option<Retained<AnyObject>> {
            Some(self.ivars().item.clone())
        }

        #[unsafe(method_id(activityViewController:subjectForActivityType:))]
        fn subject(
            &self,
            _sheet: &UIActivityViewController,
            _activity: Option<&UIActivityType>,
        ) -> Retained<NSString> {
            self.ivars().subject.clone()
        }
    }

    impl ItemSource {
        #[unsafe(method_id(activityViewControllerLinkMetadata:))]
        fn link_metadata(
            &self,
            _sheet: &UIActivityViewController,
        ) -> Option<Retained<LPLinkMetadata>> {
            let ivars = self.ivars();
            if ivars.title.is_none() && ivars.thumbnail.is_none() {
                return None;
            }
            // SAFETY: a new metadata object, filled before anything else sees it.
            unsafe {
                let metadata = LPLinkMetadata::new();
                metadata.setTitle(ivars.title.as_deref());
                if let Some(url) = ivars.thumbnail.as_deref() {
                    let provider =
                        NSItemProvider::initWithContentsOfURL(NSItemProvider::alloc(), Some(url));
                    metadata.setImageProvider(provider.as_deref());
                }
                Some(metadata)
            }
        }
    }
);

#[cfg(target_os = "ios")]
fn describe_first_item(params: &ShareParams, items: &NSMutableArray) {
    let subject = share_subject(params);
    let title = params.title.as_deref().filter(|title| !title.is_empty());
    let thumbnail = params.thumbnail_path();
    if subject.is_none() && thumbnail.is_none() {
        return;
    }
    let source = ItemSource::alloc().set_ivars(SourceIvars {
        item: items.objectAtIndex(0),
        subject: NSString::from_str(subject.as_deref().unwrap_or_default()),
        title: title.map(NSString::from_str),
        thumbnail: thumbnail.map(|path| file_url(&path)),
    });
    // SAFETY: NSObject's init on an allocated instance with its ivars set cannot fail.
    let source: Retained<ItemSource> = unsafe { msg_send![super(source), init] };
    let _: &ProtocolObject<dyn UIActivityItemSource> = ProtocolObject::from_ref(&*source);
    // SAFETY: the array takes any object, and index 0 exists because the list is not empty.
    unsafe { items.replaceObjectAtIndex_withObject(0, &source) };
}

#[cfg(target_os = "ios")]
fn present(params: &ShareParams, staged: &[PathBuf], done: ShareDone, mtm: MainThreadMarker) {
    let pad = UIDevice::currentDevice(mtm).userInterfaceIdiom() == UIUserInterfaceIdiom::Pad;
    let origin = match anchor(params.share_position_origin, pad) {
        Ok(origin) => origin,
        Err(error) => {
            done(Err(error));
            return;
        }
    };
    let Some(root) = root_view_controller(mtm) else {
        done(Err(ShareError::new(ErrorKind::NotAvailable)));
        return;
    };
    if !chain_settled(&root) {
        done(Err(ShareError::new(ErrorKind::NotAvailable)));
        return;
    }
    let presenter = top_of(root);
    let items = share_items(params, staged);
    if let Err(error) = refuse_empty(items.count()) {
        done(Err(error));
        return;
    }
    describe_first_item(params, &items);
    // SAFETY: the array holds NSString, NSURL and item source objects, which the sheet accepts.
    let sheet = unsafe {
        UIActivityViewController::initWithActivityItems_applicationActivities(
            UIActivityViewController::alloc(mtm),
            items.as_super(),
            None,
        )
    };
    // why: iOS kills an app that saves a photo without this usage description.
    if !info_has("NSPhotoLibraryAddUsageDescription") {
        // SAFETY: a constant UIKit exports.
        let excluded = NSArray::from_slice(&[unsafe { UIActivityTypeSaveToCameraRoll }]);
        sheet.setExcludedActivityTypes(Some(&excluded));
    }
    if pad {
        match (sheet.popoverPresentationController(), presenter.view()) {
            (Some(popover), Some(view)) => {
                popover.setSourceView(Some(&*view));
                let bounds = view.bounds();
                let rect = source_rect(
                    origin,
                    Rect {
                        x: bounds.origin.x,
                        y: bounds.origin.y,
                        width: bounds.size.width,
                        height: bounds.size.height,
                    },
                );
                popover.setSourceRect(CGRect::new(
                    CGPoint::new(rect.x, rect.y),
                    CGSize::new(rect.width, rect.height),
                ));
            }
            _ => {
                done(Err(ShareError::new(ErrorKind::NotAvailable)));
                return;
            }
        }
    }
    let done = Mutex::new(Some(done));
    let handler: RcBlock<dyn Fn(*mut UIActivityType, Bool, *mut NSArray, *mut NSError)> =
        RcBlock::new(
            move |activity: *mut UIActivityType,
                  completed: Bool,
                  _items: *mut NSArray,
                  error: *mut NSError| {
                let done = done.lock().unwrap_or_else(PoisonError::into_inner).take();
                let Some(done) = done else {
                    return;
                };
                // SAFETY: UIKit's completion passes null-or-valid pointers, once, on the main
                // thread.
                done(unsafe { activity_answer(activity, completed, error) });
            },
        );
    // SAFETY: the pointer is our RcBlock and stays alive across the call; the sheet copies the
    // block.
    unsafe {
        let handler = (&*handler as *const block2::Block<_>).cast_mut();
        sheet.setCompletionWithItemsHandler(handler);
    }
    presenter.presentViewController_animated_completion(sheet.as_super(), true, None);
}

#[cfg(target_os = "macos")]
struct Ivars {
    id: u64,
    subject: Option<String>,
    picker: RefCell<Option<Retained<NSSharingServicePicker>>>,
    done: RefCell<Option<ShareDone>>,
    chosen: RefCell<String>,
}

#[cfg(target_os = "macos")]
define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Ivars]
    struct PickerDelegate;

    unsafe impl NSObjectProtocol for PickerDelegate {}

    unsafe impl NSSharingServicePickerDelegate for PickerDelegate {
        #[unsafe(method(sharingServicePicker:didChooseSharingService:))]
        fn did_choose(&self, _picker: &NSSharingServicePicker, service: Option<&NSSharingService>) {
            let Some(service) = service else {
                self.answer(Ok(ShareResult {
                    raw: String::new(),
                    status: ShareResultStatus::Dismissed,
                }));
                return;
            };
            self.ivars().chosen.replace(service.title().to_string());
            let id = self.ivars().id;
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_secs(60));
                fire_on_main(move |_| {
                    let delegate = sheet_slot().clone();
                    if let Some(delegate) = delegate.filter(|d| d.ivars().id == id) {
                        delegate.shared();
                    }
                });
            });
        }

        #[unsafe(method_id(sharingServicePicker:delegateForSharingService:))]
        fn delegate_for(
            &self,
            _picker: &NSSharingServicePicker,
            service: &NSSharingService,
        ) -> Option<Retained<ProtocolObject<dyn NSSharingServiceDelegate>>> {
            if let Some(subject) = self.ivars().subject.as_deref() {
                service.setSubject(Some(&NSString::from_str(subject)));
            }
            Some(ProtocolObject::from_retained(self.retain()))
        }
    }

    unsafe impl NSSharingServiceDelegate for PickerDelegate {
        #[unsafe(method(sharingService:didShareItems:))]
        fn did_share(&self, service: &NSSharingService, _items: &NSArray) {
            self.ivars().chosen.replace(service.title().to_string());
            self.shared();
        }

        #[unsafe(method(sharingService:didFailToShareItems:error:))]
        fn did_fail(&self, _service: &NSSharingService, _items: &NSArray, error: &NSError) {
            self.answer(failed_share(
                &error.domain().to_string(),
                error.code() as i64,
            ));
        }
    }
);

// why: NSCocoaErrorDomain 3072 is NSUserCancelledError.
#[cfg(any(target_os = "macos", test))]
fn failed_share(domain: &str, code: i64) -> Result<ShareResult, ShareError> {
    if domain == "NSCocoaErrorDomain" && code == 3072 {
        return Ok(ShareResult {
            raw: String::new(),
            status: ShareResultStatus::Dismissed,
        });
    }
    Err(ShareError::new(ErrorKind::Backend).with_status(code))
}

// SAFETY: AppKit calls the delegate only on the main thread, and this bridge touches its ivars
// only there; other threads only move the reference.
#[cfg(target_os = "macos")]
unsafe impl Send for PickerDelegate {}

// SAFETY: as above.
#[cfg(target_os = "macos")]
unsafe impl Sync for PickerDelegate {}

#[cfg(target_os = "macos")]
impl PickerDelegate {
    fn new(subject: Option<String>, done: ShareDone, mtm: MainThreadMarker) -> Retained<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let this = Self::alloc(mtm).set_ivars(Ivars {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            subject,
            picker: RefCell::new(None),
            done: RefCell::new(Some(done)),
            chosen: RefCell::new(String::new()),
        });
        // SAFETY: NSObject's init on an allocated instance with its ivars set cannot fail.
        unsafe { objc2::msg_send![super(this), init] }
    }

    fn answer(&self, answer: Result<ShareResult, ShareError>) {
        let done = self.ivars().done.borrow_mut().take();
        if let Some(done) = done {
            done(answer);
        }
    }

    fn shared(&self) {
        let raw = self.ivars().chosen.borrow().clone();
        self.answer(Ok(ShareResult {
            raw,
            status: ShareResultStatus::Success,
        }));
    }
}

#[cfg(target_os = "macos")]
static SHEET: Mutex<Option<Retained<PickerDelegate>>> = Mutex::new(None);

#[cfg(target_os = "macos")]
fn sheet_slot() -> std::sync::MutexGuard<'static, Option<Retained<PickerDelegate>>> {
    SHEET.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(target_os = "macos")]
fn describe_first_item(params: &ShareParams, items: &NSMutableArray) {
    let Some(path) = params.thumbnail_path() else {
        return;
    };
    // why: the preview item exists from macOS 13.
    if AnyClass::get(c"NSPreviewRepresentingActivityItem").is_none() {
        return;
    }
    let image = NSImage::initWithContentsOfFile(
        NSImage::alloc(),
        &NSString::from_str(&path.to_string_lossy()),
    );
    let title = params.title.as_deref().map(NSString::from_str);
    let item = items.objectAtIndex(0);
    // SAFETY: the wrapped item is the NSString or NSURL the picker would have taken.
    let preview = unsafe {
        NSPreviewRepresentingActivityItem::initWithItem_title_image_icon(
            NSPreviewRepresentingActivityItem::alloc(),
            &item,
            title.as_deref(),
            image.as_deref(),
            None,
        )
    };
    // SAFETY: the array takes any object, and index 0 exists because the list is not empty.
    unsafe { items.replaceObjectAtIndex_withObject(0, &preview) };
}

#[cfg(target_os = "macos")]
fn present(params: &ShareParams, staged: &[PathBuf], done: ShareDone, mtm: MainThreadMarker) {
    let app = NSApplication::sharedApplication(mtm);
    let window = app
        .keyWindow()
        .or_else(|| app.mainWindow())
        .or_else(|| app.windows().iter().find(|window| window.isVisible()));
    let Some(view) = window.and_then(|window| window.contentView()) else {
        done(Err(ShareError::new(ErrorKind::NotAvailable)));
        return;
    };
    let items = share_items(params, staged);
    if let Err(error) = refuse_empty(items.count()) {
        done(Err(error));
        return;
    }
    describe_first_item(params, &items);
    let delegate = PickerDelegate::new(share_subject(params), done, mtm);
    // SAFETY: the array holds NSString, NSURL and preview objects, which the picker accepts.
    let picker = unsafe {
        NSSharingServicePicker::initWithItems(NSSharingServicePicker::alloc(), items.as_super())
    };
    picker.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    delegate.ivars().picker.replace(Some(picker.clone()));
    // why: the chosen service reports to its delegate after the picker closes.
    *sheet_slot() = Some(delegate);
    let bounds = view.bounds();
    let flipped = view.isFlipped();
    let rect = mac_rect(
        params.share_position_origin,
        Rect {
            x: bounds.origin.x,
            y: bounds.origin.y,
            width: bounds.size.width,
            height: bounds.size.height,
        },
        flipped,
    );
    picker.showRelativeToRect_ofView_preferredEdge(
        NSRect::new(
            NSPoint::new(rect.x, rect.y),
            NSSize::new(rect.width, rect.height),
        ),
        &view,
        if flipped {
            NSRectEdge::MaxY
        } else {
            NSRectEdge::MinY
        },
    );
}

#[cfg(any(target_os = "ios", target_os = "macos"))]
fn start_sheet(params: ShareParams, done: ShareDone) -> Result<(), ShareError> {
    let cancels = CANCELS.load(Ordering::SeqCst);
    std::thread::Builder::new()
        .spawn(move || match stage(&params) {
            Ok(staged) => fire_on_main(move |mtm| {
                if CANCELS.load(Ordering::SeqCst) == cancels {
                    present(&params, &staged, done, mtm);
                }
            }),
            Err(error) => done(Err(error)),
        })
        .map_err(|_| ShareError::new(ErrorKind::Backend))
        .map(|_| ())
}

impl Backend for NativeBackend {
    fn is_available(&self) -> BackendFuture<'_, Result<bool, ShareError>> {
        let available = cfg!(any(target_os = "ios", target_os = "macos"));
        Box::pin(ready(Ok(available)))
    }

    fn can_receive(&self) -> BackendFuture<'_, Result<bool, ShareError>> {
        let declared = cfg!(any(target_os = "ios", target_os = "macos"))
            && (info_has("CFBundleDocumentTypes") || info_has(GROUP_ID_KEY));
        Box::pin(ready(Ok(declared)))
    }

    fn start_share(&self, params: &ShareParams, done: ShareDone) -> Result<(), ShareError> {
        #[cfg(any(target_os = "ios", target_os = "macos"))]
        return start_sheet(params.clone(), done);
        #[cfg(not(any(target_os = "ios", target_os = "macos")))]
        {
            let _ = (params, done);
            Err(ShareError::new(ErrorKind::NotAvailable))
        }
    }

    fn cancel_share(&self) {
        CANCELS.fetch_add(1, Ordering::SeqCst);
        #[cfg(target_os = "ios")]
        fire_on_main(dismiss_activity);
        #[cfg(target_os = "macos")]
        {
            let delegate = sheet_slot().clone();
            if let Some(delegate) = delegate {
                fire_on_main(move |_mtm| {
                    let picker = delegate.ivars().picker.borrow().clone();
                    if let Some(picker) = picker {
                        picker.close();
                    }
                });
            }
        }
    }

    fn get_initial_media(&self) -> BackendFuture<'_, Result<Vec<SharedMedia>, ShareError>> {
        #[cfg(any(target_os = "ios", target_os = "macos"))]
        {
            let opened = self.opened;
            Box::pin(async move {
                INBOX.push(read_handoff());
                Ok(if opened {
                    opened::initial(Expected::Nothing).await
                } else {
                    INBOX.drain()
                })
            })
        }
        #[cfg(not(any(target_os = "ios", target_os = "macos")))]
        Box::pin(ready(Ok(Vec::new())))
    }

    fn start_listen(&self, done: MediaDone) -> Result<(), ShareError> {
        #[cfg(any(target_os = "ios", target_os = "macos"))]
        {
            watch_activation();
            if self.opened {
                opened::watch();
            }
            INBOX.push(read_handoff());
            INBOX.wait(done)
        }
        #[cfg(not(any(target_os = "ios", target_os = "macos")))]
        {
            let _ = (done, self.opened);
            Err(ShareError::new(ErrorKind::NotAvailable))
        }
    }

    fn stop_listen(&self) {
        #[cfg(any(target_os = "ios", target_os = "macos"))]
        opened::stop();
    }

    fn reset(&self) {
        #[cfg(any(target_os = "ios", target_os = "macos"))]
        {
            read_handoff();
            INBOX.drain();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::{staged_name, unique_name};
    use std::collections::HashSet;

    #[test]
    fn ipad_anchor_required() {
        let rect = Rect {
            x: 1.0,
            y: 2.0,
            width: 3.0,
            height: 4.0,
        };
        let error = anchor(None, true).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidArgument);
        assert_eq!(error.code(), "ERR_SHARE_INVALID_ARGUMENT");
        assert_eq!(anchor(Some(rect), true).unwrap(), rect);
        assert_eq!(
            anchor(None, false).unwrap(),
            Rect {
                x: 0.0,
                y: 0.0,
                width: 0.0,
                height: 0.0
            }
        );
        assert_eq!(anchor(Some(rect), false).unwrap(), rect);
    }

    #[test]
    fn a_mac_anchor_counts_from_the_top_as_the_caller_does() {
        let view = Rect {
            x: 0.0,
            y: 0.0,
            width: 400.0,
            height: 600.0,
        };
        let origin = Some(Rect {
            x: 10.0,
            y: 20.0,
            width: 30.0,
            height: 40.0,
        });
        assert_eq!(mac_rect(origin, view, false).y, 540.0);
        assert_eq!(mac_rect(origin, view, true).y, 20.0);
        assert_eq!(mac_rect(None, view, false).y, mac_rect(None, view, true).y);
    }

    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "reads what tests/templates/handoff wrote: see ci.yml"]
    fn what_the_share_extension_wrote_is_read_once() {
        let suite = NSString::from_str("dev.supernsh.share.handoff-test");
        let defaults = NSUserDefaults::initWithSuiteName(NSUserDefaults::alloc(), Some(&suite))
            .expect("the suite");
        let media = take_handoff(&defaults);
        assert_eq!(media.len(), 2);
        assert_eq!(media[0].kind, SharedMediaType::Image);
        assert_eq!(media[0].mime_type.as_deref(), Some("image/png"));
        assert!(
            media[0].path.ends_with("/My photo.png"),
            "{}",
            media[0].path
        );
        assert_eq!(media[1].kind, SharedMediaType::Url);
        assert_eq!(media[1].path, "https://nsh.dev");
        assert!(take_handoff(&defaults).is_empty());
    }

    #[test]
    fn staged_files_take_their_override_names() {
        assert_eq!(staged_name("/a/b/photo.png", None), "photo.png");
        assert_eq!(staged_name("/a/b/photo.png", Some("post.png")), "post.png");
        assert_eq!(staged_name("/a/b/photo.png", Some("  ")), "photo.png");
        assert_eq!(staged_name("/", None), "file");
        let mut used = HashSet::new();
        assert_eq!(unique_name("a.png".to_owned(), &mut used), "a.png");
        assert_eq!(unique_name("a.png".to_owned(), &mut used), "a-2.png");
        assert_eq!(unique_name("b.png".to_owned(), &mut used), "b.png");
    }

    #[test]
    fn an_override_cannot_leave_the_staging_folder() {
        for bad in ["../../escape.txt", "/etc/escape.txt", "a/b/escape.txt"] {
            assert_eq!(
                staged_name("/a/b/photo.png", Some(bad)),
                "escape.txt",
                "{bad}"
            );
        }
    }

    #[test]
    fn the_subject_wins_over_the_title_and_an_empty_one_is_skipped() {
        let both = ShareParams {
            title: Some("Title".to_owned()),
            subject: Some("Subject".to_owned()),
            ..ShareParams::default()
        };
        assert_eq!(share_subject(&both).as_deref(), Some("Subject"));
        let empty_title = ShareParams {
            title: Some(String::new()),
            subject: Some("Subject".to_owned()),
            ..ShareParams::default()
        };
        assert_eq!(share_subject(&empty_title).as_deref(), Some("Subject"));
    }

    #[test]
    fn closing_a_service_window_is_a_dismissal_and_other_errors_fail() {
        let cancelled = failed_share("NSCocoaErrorDomain", 3072).unwrap();
        assert_eq!(cancelled.status, ShareResultStatus::Dismissed);
        let error = failed_share("NSOSStatusErrorDomain", -50).unwrap_err();
        assert_eq!(error.code(), "ERR_SHARE_BACKEND");
        assert_eq!(error.status(), Some(-50));
    }

    #[test]
    fn an_empty_item_list_is_refused_before_any_sheet_exists() {
        assert_eq!(
            refuse_empty(0).unwrap_err().kind(),
            ErrorKind::InvalidArgument
        );
        assert_eq!(
            refuse_empty(0).unwrap_err().code(),
            "ERR_SHARE_INVALID_ARGUMENT"
        );
        assert!(refuse_empty(1).is_ok());

        let bad = ShareParams {
            uri: Some("https://ex ample.com".to_owned()),
            ..Default::default()
        };
        assert_eq!(share_items(&bad, &[]).count(), 0);
        assert_eq!(
            refuse_empty(share_items(&bad, &[]).count())
                .unwrap_err()
                .kind(),
            ErrorKind::InvalidArgument
        );

        let good = ShareParams {
            uri: Some("https://nsh.dev".to_owned()),
            ..Default::default()
        };
        assert_eq!(share_items(&good, &[]).count(), 1);
        let text = ShareParams {
            text: Some("hello".to_owned()),
            ..Default::default()
        };
        assert_eq!(share_items(&text, &[]).count(), 1);
    }

    #[test]
    fn a_zero_sized_anchor_coerces_to_the_centered_fallback() {
        let solid = Rect {
            x: 10.0,
            y: 20.0,
            width: 30.0,
            height: 40.0,
        };
        let view = Rect {
            x: 0.0,
            y: 0.0,
            width: 400.0,
            height: 600.0,
        };
        assert_eq!(source_rect(solid, view), solid);
        assert_eq!(
            source_rect(Rect::default(), view),
            Rect {
                x: 199.0,
                y: 299.0,
                width: 2.0,
                height: 2.0,
            }
        );
        assert_eq!(
            source_rect(
                Rect {
                    x: 5.0,
                    y: 5.0,
                    width: 0.0,
                    height: 9.0,
                },
                view,
            )
            .width,
            2.0
        );
    }

    #[test]
    fn handoff_entries_map_to_shared_media() {
        let ns = |s: &str| NSString::from_str(s);
        // SAFETY: every object is a valid AnyObject; objc2 documents this exact cast as safe.
        let any = |obj: Retained<NSString>| unsafe { Retained::cast_unchecked::<AnyObject>(obj) };
        let path = any(ns("/inbox/clip.mp4"));
        let kind = any(ns("video"));
        let duration =
            // SAFETY: every object is a valid AnyObject; objc2 documents this exact cast as safe.
            unsafe { Retained::cast_unchecked::<AnyObject>(NSNumber::numberWithDouble(4100.0)) };
        let k_path = ns("path");
        let k_type = ns("type");
        let k_duration = ns("duration");
        let typed = NSDictionary::<NSString, AnyObject>::from_slices(
            &[&*k_path, &*k_type, &*k_duration],
            &[&*path, &*kind, &*duration],
        );
        // SAFETY: the generic parameters are compile-time fiction over the same object.
        let entry: Retained<NSDictionary> = unsafe { Retained::cast_unchecked(typed) };
        assert_eq!(
            shared_media(&entry, Some("look at this")),
            Some(SharedMedia {
                path: "/inbox/clip.mp4".to_owned(),
                thumbnail: None,
                duration: Some(4100),
                kind: SharedMediaType::Video,
                mime_type: None,
                message: Some("look at this".to_owned()),
            })
        );

        let typed = NSDictionary::<NSString, AnyObject>::from_slices(&[&*k_type], &[&*kind]);
        // SAFETY: the generic parameters are compile-time fiction over the same object.
        let entry: Retained<NSDictionary> = unsafe { Retained::cast_unchecked(typed) };
        assert!(shared_media(&entry, None).is_none());

        let sticker = any(ns("sticker"));
        let typed = NSDictionary::<NSString, AnyObject>::from_slices(
            &[&*k_path, &*k_type],
            &[&*path, &*sticker],
        );
        // SAFETY: the generic parameters are compile-time fiction over the same object.
        let entry: Retained<NSDictionary> = unsafe { Retained::cast_unchecked(typed) };
        assert_eq!(
            shared_media(&entry, None).map(|m| m.kind),
            Some(SharedMediaType::File)
        );
    }

    #[test]
    fn a_receive_sharing_intent_extension_payload_is_read() {
        let json = br#"[{"path":"file:///group/My Photo.jpg","type":"image","mimeType":"image/jpeg","message":null},{"path":"https://nsh.dev","type":"url"}]"#;
        let data = NSData::with_bytes(json);
        let media = handoff_media(&data, None).unwrap();
        assert_eq!(media.len(), 2);
        assert_eq!(media[0].path, "/group/My Photo.jpg");
        assert_eq!(media[0].kind, SharedMediaType::Image);
        assert_eq!(media[1].path, "https://nsh.dev");
        assert!(handoff_media(&NSData::with_bytes(b"not json"), None).is_none());
    }
}
