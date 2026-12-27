use std::{
    future::{Future, ready},
    path::PathBuf,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
    task::{Context, Poll, Wake, Waker},
    time::Duration,
};

use nsh::{
    activity::{self, ActivityError},
    jni::{
        JNIEnv,
        errors::Result as JniResult,
        objects::{JObject, JString, JValue},
    },
    with_env,
};
use nsh_core::prelude::run_on_main_thread;

use crate::{
    backend::{Backend, BackendFuture, MediaDone, ShareDone},
    error::{ErrorKind, ShareError},
    files::{self, Staged},
    inbox::Expected,
    opened,
    options::{ShareFile, ShareParams},
    receive::SharedMedia,
    share::{ShareResult, ShareResultStatus},
};

const SEND: &str = "android.intent.action.SEND";
const SEND_MULTIPLE: &str = "android.intent.action.SEND_MULTIPLE";
const VIEW: &str = "android.intent.action.VIEW";
const EXTRA_STREAM: &str = "android.intent.extra.STREAM";
const EXTRA_TEXT: &str = "android.intent.extra.TEXT";
const EXTRA_SUBJECT: &str = "android.intent.extra.SUBJECT";
const EXTRA_TITLE: &str = "android.intent.extra.TITLE";
const EXTRA_CHOSEN: &str = "android.intent.extra.CHOSEN_COMPONENT";
const SHARE_MIME_TYPES: &str = "com.longbridge.nsh.SHARE_MIME_TYPES";
const GRANT_READ: i32 = 1;
const UPDATE_CURRENT: i32 = 0x0800_0000;
const MUTABLE: i32 = 0x0200_0000;
const FROM_HISTORY: i32 = 0x0010_0000;
const GET_META_DATA: i32 = 128;

/// `opened`: whether this backend also reads what the system opens the app with. The native
/// module leaves that to TSX's `Application.on`, since NSH has one reader for each.
pub(crate) struct NativeBackend {
    pub(crate) opened: bool,
}

static CANCELS: AtomicU64 = AtomicU64::new(0);
static CHOSEN: Mutex<Option<nsh::receiver::Receiver>> = Mutex::new(None);

#[derive(Clone)]
struct Answer(Arc<Mutex<Option<ShareDone>>>);

impl Answer {
    fn send(&self, answer: Result<ShareResult, ShareError>) {
        let done = self.0.lock().unwrap_or_else(PoisonError::into_inner).take();
        if let Some(done) = done {
            done(answer);
        }
    }

    fn pending(&self) -> bool {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_some()
    }

    fn dismissed(&self) {
        self.send(Ok(ShareResult {
            raw: String::new(),
            status: ShareResultStatus::Dismissed,
        }));
    }
}

fn java<R>(call: impl FnOnce(&mut JNIEnv<'_>) -> JniResult<R>) -> Result<R, ShareError> {
    with_env(call).map_err(|_| ShareError::new(ErrorKind::Backend))
}

fn application<'a>() -> JObject<'a> {
    let context = ndk_context::android_context().context();
    // SAFETY: NSH stores a global reference to the application there, which outlives the
    // process and is never deleted through this handle.
    unsafe { JObject::from_raw(context.cast()) }
}

fn string<'a>(env: &mut JNIEnv<'a>, value: &str) -> JniResult<JObject<'a>> {
    Ok(env.new_string(value)?.into())
}

fn read_string(env: &mut JNIEnv<'_>, value: JObject<'_>) -> JniResult<Option<String>> {
    if value.is_null() {
        return Ok(None);
    }
    let value = JString::from(value);
    let read = env.get_string(&value)?;
    Ok(Some(read.into()))
}

fn call_object<'a>(
    env: &mut JNIEnv<'a>,
    object: &JObject<'_>,
    name: &str,
    signature: &str,
    arguments: &[JValue<'_, '_>],
) -> JniResult<JObject<'a>> {
    env.call_method(object, name, signature, arguments)?.l()
}

fn package_name(env: &mut JNIEnv<'_>) -> JniResult<String> {
    let name = call_object(
        env,
        &application(),
        "getPackageName",
        "()Ljava/lang/String;",
        &[],
    )?;
    Ok(read_string(env, name)?.unwrap_or_default())
}

fn cache_dir(env: &mut JNIEnv<'_>) -> JniResult<PathBuf> {
    let dir = call_object(env, &application(), "getCacheDir", "()Ljava/io/File;", &[])?;
    let path = call_object(env, &dir, "getAbsolutePath", "()Ljava/lang/String;", &[])?;
    Ok(PathBuf::from(read_string(env, path)?.unwrap_or_default()))
}

fn new_intent<'a>(env: &mut JNIEnv<'a>, action: &str) -> JniResult<JObject<'a>> {
    let action = string(env, action)?;
    env.new_object(
        "android/content/Intent",
        "(Ljava/lang/String;)V",
        &[JValue::Object(&action)],
    )
}

fn set_type(env: &mut JNIEnv<'_>, intent: &JObject<'_>, mime: &str) -> JniResult<()> {
    let mime = string(env, mime)?;
    call_object(
        env,
        intent,
        "setType",
        "(Ljava/lang/String;)Landroid/content/Intent;",
        &[JValue::Object(&mime)],
    )?;
    Ok(())
}

fn put_text(env: &mut JNIEnv<'_>, intent: &JObject<'_>, key: &str, value: &str) -> JniResult<()> {
    let key = string(env, key)?;
    let value = string(env, value)?;
    call_object(
        env,
        intent,
        "putExtra",
        "(Ljava/lang/String;Ljava/lang/String;)Landroid/content/Intent;",
        &[JValue::Object(&key), JValue::Object(&value)],
    )?;
    Ok(())
}

fn chooser<'a>(
    env: &mut JNIEnv<'a>,
    send: &JObject<'_>,
    title: Option<&str>,
    sender: &JObject<'_>,
) -> JniResult<JObject<'a>> {
    let title = match title {
        Some(title) => string(env, title)?,
        None => JObject::null(),
    };
    env.call_static_method(
        "android/content/Intent",
        "createChooser",
        "(Landroid/content/Intent;Ljava/lang/CharSequence;Landroid/content/IntentSender;)Landroid/content/Intent;",
        &[
            JValue::Object(send),
            JValue::Object(&title),
            JValue::Object(sender),
        ],
    )?
    .l()
}

/// Puts the content URIs on the intent with the right to read them.
fn attach(
    env: &mut JNIEnv<'_>,
    send: &JObject<'_>,
    staged: &[Staged],
    stream: bool,
) -> JniResult<Vec<Option<String>>> {
    let list = env.new_object("java/util/ArrayList", "()V", &[])?;
    let mut clip = JObject::null();
    let mut mimes = Vec::with_capacity(staged.len());
    for file in staged {
        let served = activity::content_uri(env, &file.path)
            .ok()
            .flatten()
            .ok_or(nsh::jni::errors::Error::NullPtr(
                "the staged file is not served to other apps",
            ))?;
        let uri = env.new_local_ref(served.uri.as_obj())?;
        mimes.push(file.mime_type.clone().or(Some(served.mime)));
        env.call_method(
            &list,
            "add",
            "(Ljava/lang/Object;)Z",
            &[JValue::Object(&uri)],
        )?;
        if clip.is_null() {
            let label = string(env, "")?;
            clip = env
                .call_static_method(
                    "android/content/ClipData",
                    "newRawUri",
                    "(Ljava/lang/CharSequence;Landroid/net/Uri;)Landroid/content/ClipData;",
                    &[JValue::Object(&label), JValue::Object(&uri)],
                )?
                .l()?;
        } else {
            let item = env.new_object(
                "android/content/ClipData$Item",
                "(Landroid/net/Uri;)V",
                &[JValue::Object(&uri)],
            )?;
            env.call_method(
                &clip,
                "addItem",
                "(Landroid/content/ClipData$Item;)V",
                &[JValue::Object(&item)],
            )?;
        }
    }
    if staged.is_empty() {
        return Ok(mimes);
    }
    env.call_method(
        send,
        "setClipData",
        "(Landroid/content/ClipData;)V",
        &[JValue::Object(&clip)],
    )?;
    call_object(
        env,
        send,
        "addFlags",
        "(I)Landroid/content/Intent;",
        &[JValue::Int(GRANT_READ)],
    )?;
    if !stream {
        return Ok(mimes);
    }
    let key = string(env, EXTRA_STREAM)?;
    if staged.len() == 1 {
        let uri = env
            .call_method(&list, "get", "(I)Ljava/lang/Object;", &[JValue::Int(0)])?
            .l()?;
        call_object(
            env,
            send,
            "putExtra",
            "(Ljava/lang/String;Landroid/os/Parcelable;)Landroid/content/Intent;",
            &[JValue::Object(&key), JValue::Object(&uri)],
        )?;
    } else {
        call_object(
            env,
            send,
            "putParcelableArrayListExtra",
            "(Ljava/lang/String;Ljava/util/ArrayList;)Landroid/content/Intent;",
            &[JValue::Object(&key), JValue::Object(&list)],
        )?;
    }
    Ok(mimes)
}

/// The intent sender through which the chooser says which app was picked.
fn chosen_sender<'a>(
    env: &mut JNIEnv<'a>,
    answer: Answer,
    generation: u64,
) -> JniResult<JObject<'a>> {
    let package = package_name(env)?;
    let action = format!(
        "{package}.NSH_SHARE_CHOSEN.{}.{generation}",
        std::process::id()
    );
    let receiver = nsh::receiver::register(
        env,
        &action,
        move |env: &mut JNIEnv<'_>, intent: &JObject<'_>| {
            let key = string(env, EXTRA_CHOSEN)?;
            let component = call_object(
                env,
                intent,
                "getParcelableExtra",
                "(Ljava/lang/String;)Landroid/os/Parcelable;",
                &[JValue::Object(&key)],
            )?;
            let raw = if component.is_null() {
                String::new()
            } else {
                let name = call_object(
                    env,
                    &component,
                    "flattenToShortString",
                    "()Ljava/lang/String;",
                    &[],
                )?;
                read_string(env, name)?.unwrap_or_default()
            };
            answer.send(Ok(ShareResult {
                raw,
                status: ShareResultStatus::Success,
            }));
            Ok(())
        },
    )?;
    *CHOSEN.lock().unwrap_or_else(PoisonError::into_inner) = Some(receiver);
    let intent = new_intent(env, &action)?;
    let package = string(env, &package)?;
    call_object(
        env,
        &intent,
        "setPackage",
        "(Ljava/lang/String;)Landroid/content/Intent;",
        &[JValue::Object(&package)],
    )?;
    let sdk = env
        .get_static_field("android/os/Build$VERSION", "SDK_INT", "I")?
        .i()?;
    let flags = if sdk >= 31 {
        UPDATE_CURRENT | MUTABLE
    } else {
        UPDATE_CURRENT
    };
    let pending = env
        .call_static_method(
            "android/app/PendingIntent",
            "getBroadcast",
            "(Landroid/content/Context;ILandroid/content/Intent;I)Landroid/app/PendingIntent;",
            &[
                JValue::Object(&application()),
                JValue::Int(0),
                JValue::Object(&intent),
                JValue::Int(flags),
            ],
        )?
        .l()?;
    call_object(
        env,
        &pending,
        "getIntentSender",
        "()Landroid/content/IntentSender;",
        &[],
    )
}

struct Unpark(std::thread::Thread);

impl Wake for Unpark {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }
}

fn wait_for<F: Future>(future: F) -> F::Output {
    let waker = Waker::from(Arc::new(Unpark(std::thread::current())));
    let mut context = Context::from_waker(&waker);
    let mut future = std::pin::pin!(future);
    loop {
        if let Poll::Ready(output) = future.as_mut().poll(&mut context) {
            return output;
        }
        std::thread::park();
    }
}

fn run_share(params: &ShareParams, answer: &Answer, cancels: u64) -> Result<(), ShareError> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let cache = java(cache_dir)?;
    let stream = !params.files.is_empty();
    let (sources, overrides): (Vec<ShareFile>, &[String]) = if stream {
        (params.files.clone(), &params.file_name_overrides)
    } else {
        let thumbnail = params.thumbnail_path().map(|path| ShareFile {
            path: path.to_string_lossy().into_owned(),
            mime_type: None,
        });
        (thumbnail.into_iter().collect(), &[])
    };
    let staged = if sources.is_empty() {
        Vec::new()
    } else {
        files::stage(&files::staging_root(&cache), &sources, overrides)?.1
    };
    let generation = NEXT.fetch_add(1, Ordering::Relaxed);
    if CANCELS.load(Ordering::SeqCst) != cancels {
        answer.dismissed();
        return Ok(());
    }
    let started = java(|env| {
        let action = if staged.len() > 1 && stream {
            SEND_MULTIPLE
        } else {
            SEND
        };
        let send = new_intent(env, action)?;
        if let Some(body) = params.body() {
            put_text(env, &send, EXTRA_TEXT, &body)?;
        }
        if let Some(subject) = params.subject_line() {
            put_text(env, &send, EXTRA_SUBJECT, subject)?;
        }
        let title = params.title.as_deref().filter(|title| !title.is_empty());
        if let Some(title) = title {
            put_text(env, &send, EXTRA_TITLE, title)?;
        }
        let mimes = attach(env, &send, &staged, stream)?;
        let mime = if stream {
            files::common_type(&mimes)
        } else {
            "text/plain".to_owned()
        };
        set_type(env, &send, &mime)?;
        let sender = chosen_sender(env, answer.clone(), generation)?;
        let chooser = chooser(env, &send, title, &sender)?;
        Ok(activity::start_for_result(env, &chooser))
    })?;
    match wait_for(started) {
        Ok(_) => {
            // The pick is broadcast apart from the chooser's own result and may trail it.
            if answer.pending() {
                std::thread::sleep(Duration::from_secs(1));
            }
            answer.dismissed();
            Ok(())
        }
        Err(ActivityError::NotStarted | ActivityError::NoActivity(_)) => {
            Err(ShareError::new(ErrorKind::NoActivity))
        }
        Err(ActivityError::NotFound) => Err(ShareError::new(ErrorKind::NotAvailable)),
        Err(_) => Err(ShareError::new(ErrorKind::Backend)),
    }
}

fn can_share() -> JniResult<bool> {
    with_env(|env| {
        let send = new_intent(env, SEND)?;
        set_type(env, &send, "text/plain")?;
        let chooser = chooser(env, &send, None, &JObject::null())?;
        Ok(activity::can_start(env, &chooser))
    })
}

fn declares_types() -> JniResult<bool> {
    with_env(|env| {
        let package = package_name(env)?;
        let manager = call_object(
            env,
            &application(),
            "getPackageManager",
            "()Landroid/content/pm/PackageManager;",
            &[],
        )?;
        let package = string(env, &package)?;
        let info = call_object(
            env,
            &manager,
            "getApplicationInfo",
            "(Ljava/lang/String;I)Landroid/content/pm/ApplicationInfo;",
            &[JValue::Object(&package), JValue::Int(GET_META_DATA)],
        )?;
        let data = env
            .get_field(&info, "metaData", "Landroid/os/Bundle;")?
            .l()?;
        if data.is_null() {
            return Ok(false);
        }
        let key = string(env, SHARE_MIME_TYPES)?;
        let types = call_object(
            env,
            &data,
            "getString",
            "(Ljava/lang/String;)Ljava/lang/String;",
            &[JValue::Object(&key)],
        )?;
        Ok(read_string(env, types)?.is_some_and(|types| !types.trim().is_empty()))
    })
}

fn launch_intent(env: &mut JNIEnv<'_>) -> JniResult<Expected> {
    let Some(activity) = nsh::presenting_activity(env)? else {
        return Ok(Expected::Nothing);
    };
    let intent = call_object(
        env,
        activity.as_obj(),
        "getIntent",
        "()Landroid/content/Intent;",
        &[],
    )?;
    if intent.is_null() {
        return Ok(Expected::Nothing);
    }
    let flags = env.call_method(&intent, "getFlags", "()I", &[])?.i()?;
    if flags & FROM_HISTORY != 0 {
        return Ok(Expected::Nothing);
    }
    let action = call_object(env, &intent, "getAction", "()Ljava/lang/String;", &[])?;
    let action = read_string(env, action)?.unwrap_or_default();
    let has = |env: &mut JNIEnv<'_>, key: &str| -> JniResult<bool> {
        let key = string(env, key)?;
        env.call_method(
            &intent,
            "hasExtra",
            "(Ljava/lang/String;)Z",
            &[JValue::Object(&key)],
        )?
        .z()
    };
    Ok(match action.as_str() {
        SEND | SEND_MULTIPLE if has(env, EXTRA_STREAM)? => Expected::Files,
        SEND | SEND_MULTIPLE if has(env, EXTRA_TEXT)? => Expected::Text,
        VIEW => {
            let data = call_object(env, &intent, "getData", "()Landroid/net/Uri;", &[])?;
            if data.is_null() {
                return Ok(Expected::Nothing);
            }
            let scheme = call_object(env, &data, "getScheme", "()Ljava/lang/String;", &[])?;
            match read_string(env, scheme)?.as_deref() {
                Some("content") => Expected::Files,
                _ => Expected::Nothing,
            }
        }
        _ => Expected::Nothing,
    })
}

/// What the launching intent announces; the files themselves come from NSH.
pub(crate) async fn launch_expectation() -> Expected {
    if !opened::running() {
        return Expected::Nothing;
    }
    let asked = run_on_main_thread(|| with_env(launch_intent)).await;
    asked.ok().and_then(Result::ok).unwrap_or_default()
}

impl Backend for NativeBackend {
    fn is_available(&self) -> BackendFuture<'_, Result<bool, ShareError>> {
        Box::pin(ready(Ok(can_share().unwrap_or(false))))
    }

    fn can_receive(&self) -> BackendFuture<'_, Result<bool, ShareError>> {
        Box::pin(ready(Ok(declares_types().unwrap_or(false))))
    }

    fn start_share(&self, params: &ShareParams, done: ShareDone) -> Result<(), ShareError> {
        let params = params.clone();
        let cancels = CANCELS.load(Ordering::SeqCst);
        std::thread::Builder::new()
            .name("nsh-share".to_owned())
            .spawn(move || {
                let answer = Answer(Arc::new(Mutex::new(Some(done))));
                if let Err(error) = run_share(&params, &answer, cancels) {
                    answer.send(Err(error));
                }
            })
            .map(drop)
            .map_err(|_| ShareError::new(ErrorKind::Backend))
    }

    fn cancel_share(&self) {
        // why: Android gives an app no way to close another process's chooser.
        CANCELS.fetch_add(1, Ordering::SeqCst);
    }

    fn get_initial_media(&self) -> BackendFuture<'_, Result<Vec<SharedMedia>, ShareError>> {
        let opened = self.opened;
        Box::pin(async move {
            if !opened {
                return Ok(Vec::new());
            }
            Ok(opened::initial(launch_expectation().await).await)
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
