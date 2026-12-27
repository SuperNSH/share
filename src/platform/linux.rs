use std::{
    collections::HashMap,
    env,
    ffi::OsString,
    fs::File,
    future::ready,
    os::{fd::OwnedFd, unix::fs::PermissionsExt},
    path::PathBuf,
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};

use futures_util::StreamExt;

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

const OPENER_BOUND: Duration = Duration::from_secs(10);
const PORTAL_BOUND: Duration = Duration::from_secs(60);
const PORTAL: &str = "org.freedesktop.portal.Desktop";
const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";

pub(crate) struct NativeBackend {
    pub(crate) opened: bool,
}

fn percent_encode(value: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(value.len());
    for &byte in value.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(byte as char);
            }
            _ => {
                out.push('%');
                out.push(HEX[(byte >> 4) as usize] as char);
                out.push(HEX[(byte & 0xf) as usize] as char);
            }
        }
    }
    out
}

fn mailto_url(params: &ShareParams) -> Result<String, ShareError> {
    if !params.mail_to_fallback_enabled {
        return Err(ShareError::new(ErrorKind::NotAvailable));
    }
    let body = params.body();
    if !params.files.is_empty() && body.is_none() {
        return Err(ShareError::new(ErrorKind::NotAvailable));
    }
    let query: Vec<String> = [
        ("subject", params.subject_line()),
        ("body", body.as_deref()),
    ]
    .into_iter()
    .filter_map(|(key, value)| Some(format!("{key}={}", percent_encode(value?))))
    .collect();
    Ok(format!("mailto:?{}", query.join("&")))
}

fn in_path(name: &str) -> bool {
    let Some(paths) = env::var_os("PATH") else {
        return false;
    };
    env::split_paths(&paths).any(|dir| {
        let Ok(metadata) = dir.join(name).metadata() else {
            return false;
        };
        !metadata.is_dir() && (metadata.permissions().mode() & 0o111) != 0
    })
}

fn composed(raw: String) -> Result<ShareResult, ShareError> {
    Ok(ShareResult {
        raw,
        status: ShareResultStatus::Unavailable,
    })
}

// why: xdg-open may stay running for as long as the mail client it started.
fn wait_for_opener(
    command: &mut Command,
    raw: String,
    bound: Duration,
    done: ShareDone,
) -> Result<(), ShareError> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| ShareError::new(ErrorKind::Backend))?;
    let (exited, exit) = mpsc::channel();
    thread::spawn(move || {
        let _ = exited.send(child.wait());
    });
    thread::spawn(move || {
        done(match exit.recv_timeout(bound) {
            Ok(Ok(status)) if status.success() => composed(raw),
            Ok(Ok(status)) => Err(ShareError::new(ErrorKind::Backend)
                .with_status(i64::from(status.code().unwrap_or(-1)))),
            Err(mpsc::RecvTimeoutError::Timeout) => composed(raw),
            _ => Err(ShareError::new(ErrorKind::Backend)),
        });
    });
    Ok(())
}

async fn portal_email(
    subject: Option<String>,
    body: Option<String>,
    attachments: Vec<OwnedFd>,
) -> zbus::Result<u32> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let connection = zbus::Connection::session().await?;
    let token = format!(
        "nsh_share_{}_{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    );
    let sender = connection
        .unique_name()
        .map(|name| name.trim_start_matches(':').replace('.', "_"))
        .unwrap_or_default();
    let rule = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .interface("org.freedesktop.portal.Request")
        .member("Response")
        .path(format!("{PORTAL_PATH}/request/{sender}/{token}"))
        .build()?;
    let mut answers = zbus::MessageStream::for_match_rule(rule, &connection, None).await?;
    let mut options: HashMap<&str, zbus::Variant<'_>> = HashMap::new();
    options.insert("handle_token", zbus::Variant::from(token));
    if let Some(subject) = subject {
        options.insert("subject", zbus::Variant::from(subject));
    }
    if let Some(body) = body {
        options.insert("body", zbus::Variant::from(body));
    }
    let attachments: Vec<zbus::Fd<'_>> = attachments.into_iter().map(zbus::Fd::from).collect();
    options.insert("attachment_fds", zbus::Variant::from(attachments));
    connection
        .call_method(
            Some(PORTAL),
            PORTAL_PATH,
            Some("org.freedesktop.portal.Email"),
            "ComposeEmail",
            &("", options),
        )
        .await?;
    let Some(answer) = answers.next().await else {
        return Err(zbus::Error::Failure("the portal gave no answer".into()));
    };
    let (code, _): (u32, HashMap<String, zbus::OwnedVariant>) = answer?.body().deserialize()?;
    Ok(code)
}

fn xdg_email(params: &ShareParams, attachments: &[PathBuf]) -> Command {
    let mut command = Command::new("xdg-email");
    if let Some(subject) = params.subject_line() {
        command.arg("--subject").arg(subject);
    }
    if let Some(body) = params.body() {
        command.arg("--body").arg(body);
    }
    for path in attachments {
        command.arg("--attach").arg(path);
    }
    command
}

fn compose(params: &ShareParams, done: ShareDone) -> Result<(), ShareError> {
    if !params.mail_to_fallback_enabled {
        return Err(ShareError::new(ErrorKind::NotAvailable));
    }
    let params = params.clone();
    thread::Builder::new()
        .name("nsh-share-mail".to_owned())
        .spawn(move || send_mail(&params, done))
        .map(drop)
        .map_err(|_| ShareError::new(ErrorKind::Backend))
}

// why: every user of a Linux machine shares the temporary folder.
fn private_base(
    runtime: Option<OsString>,
    cache: Option<OsString>,
    home: Option<OsString>,
) -> Option<PathBuf> {
    let absolute = |value: Option<OsString>| value.map(PathBuf::from).filter(|p| p.is_absolute());
    absolute(runtime)
        .filter(|folder| folder.is_dir())
        .or_else(|| absolute(cache))
        .or_else(|| absolute(home).map(|home| home.join(".cache")))
}

fn attachment_paths(params: &ShareParams) -> Result<Vec<PathBuf>, ShareError> {
    let renamed = params
        .file_name_overrides
        .iter()
        .any(|name| !name.is_empty());
    if renamed {
        let base = private_base(
            env::var_os("XDG_RUNTIME_DIR"),
            env::var_os("XDG_CACHE_HOME"),
            env::var_os("HOME"),
        )
        .ok_or_else(|| ShareError::new(ErrorKind::Backend))?;
        let root = files::staging_root(&base);
        let (_, staged) = files::stage(&root, &params.files, &params.file_name_overrides)?;
        return Ok(staged.into_iter().map(|file| file.path).collect());
    }
    params
        .files
        .iter()
        .map(|file| {
            std::path::absolute(&file.path).map_err(|_| ShareError::new(ErrorKind::FileNotFound))
        })
        .collect()
}

fn send_mail(params: &ShareParams, done: ShareDone) {
    let opened = attachment_paths(params).and_then(|paths| {
        let files: Result<Vec<OwnedFd>, _> = paths
            .iter()
            .map(|path| File::open(path).map(OwnedFd::from))
            .collect();
        let files = files.map_err(|_| ShareError::new(ErrorKind::FileNotFound))?;
        Ok((paths, files))
    });
    let (paths, attachments) = match opened {
        Ok(opened) => opened,
        Err(error) => return done(Err(error)),
    };
    let subject = params.subject_line().map(str::to_owned);
    let body = params.body();
    let (answered, answer) = mpsc::channel();
    thread::spawn(move || {
        let _ = answered.send(zbus::block_on(portal_email(subject, body, attachments)));
    });
    match answer.recv_timeout(PORTAL_BOUND) {
        Ok(Ok(0)) | Err(mpsc::RecvTimeoutError::Timeout) => done(composed(String::new())),
        Ok(Ok(1)) => done(Ok(ShareResult {
            raw: String::new(),
            status: ShareResultStatus::Dismissed,
        })),
        Ok(Ok(code)) => done(Err(
            ShareError::new(ErrorKind::Backend).with_status(i64::from(code))
        )),
        _ if in_path("xdg-email") => {
            let done = std::sync::Arc::new(std::sync::Mutex::new(Some(done)));
            let again = std::sync::Arc::clone(&done);
            let take = move |answer| {
                let done = again.lock().ok().and_then(|mut done| done.take());
                if let Some(done) = done {
                    done(answer);
                }
            };
            let mut command = xdg_email(params, &paths);
            if let Err(error) =
                wait_for_opener(&mut command, String::new(), OPENER_BOUND, Box::new(take))
                && let Some(done) = done.lock().ok().and_then(|mut done| done.take())
            {
                done(Err(error));
            }
        }
        _ => done(Err(ShareError::new(ErrorKind::NotAvailable))),
    }
}

impl Backend for NativeBackend {
    fn is_available(&self) -> BackendFuture<'_, Result<bool, ShareError>> {
        Box::pin(ready(Ok::<bool, ShareError>(in_path("xdg-open"))))
    }

    fn can_receive(&self) -> BackendFuture<'_, Result<bool, ShareError>> {
        Box::pin(ready(Ok(!self.opened || opened::running())))
    }

    fn start_share(&self, params: &ShareParams, done: ShareDone) -> Result<(), ShareError> {
        if !params.files.is_empty() {
            return compose(params, done);
        }
        let url = mailto_url(params)?;
        wait_for_opener(
            Command::new("xdg-open").arg(&url),
            url.clone(),
            OPENER_BOUND,
            done,
        )
    }

    fn cancel_share(&self) {}

    fn get_initial_media(&self) -> BackendFuture<'_, Result<Vec<SharedMedia>, ShareError>> {
        let opened = self.opened;
        Box::pin(async move {
            Ok(if opened {
                opened::initial(Expected::Nothing).await
            } else {
                Vec::new()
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
    use std::{
        collections::HashMap,
        future::Future,
        io::Read,
        os::{fd::AsFd, unix::fs::PermissionsExt},
        process::Command,
        sync::{Arc, Mutex, mpsc},
        time::Duration,
    };

    use super::{
        Backend, ErrorKind, NativeBackend, ShareDone, ShareError, ShareParams, ShareResultStatus,
        attachment_paths, compose, in_path, mailto_url, percent_encode, private_base,
    };
    use crate::{options::ShareFile, share::ShareResult};

    fn run<F: Future>(future: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap()
            .block_on(future)
    }

    #[test]
    fn percent_encode_keeps_unreserved_and_encodes_the_rest() {
        assert_eq!(percent_encode("safe-._~"), "safe-._~");
        assert_eq!(percent_encode("a b&c=d"), "a%20b%26c%3Dd");
        assert_eq!(percent_encode("café"), "caf%C3%A9");
        assert_eq!(percent_encode("line\nbreak"), "line%0Abreak");
    }

    #[test]
    fn mailto_subject_prefers_subject_then_title() {
        let both = ShareParams {
            subject: Some("Report".into()),
            title: Some("Ignored".into()),
            text: Some("Numbers".into()),
            ..ShareParams::default()
        };
        assert_eq!(
            mailto_url(&both).unwrap(),
            "mailto:?subject=Report&body=Numbers"
        );
        let titled = ShareParams {
            title: Some("Notes".into()),
            text: Some("Hello".into()),
            ..ShareParams::default()
        };
        assert_eq!(
            mailto_url(&titled).unwrap(),
            "mailto:?subject=Notes&body=Hello"
        );
    }

    #[test]
    fn mailto_appends_uri_after_text() {
        let with_text = ShareParams {
            text: Some("See this".into()),
            uri: Some("https://example.com/x".into()),
            ..ShareParams::default()
        };
        assert_eq!(
            mailto_url(&with_text).unwrap(),
            "mailto:?body=See%20this%0Ahttps%3A%2F%2Fexample.com%2Fx"
        );
        let uri_only = ShareParams {
            uri: Some("https://example.com/x".into()),
            ..ShareParams::default()
        };
        assert_eq!(
            mailto_url(&uri_only).unwrap(),
            "mailto:?body=https%3A%2F%2Fexample.com%2Fx"
        );
    }

    #[test]
    fn mailto_without_fallback_flag_is_not_available() {
        let params = ShareParams {
            text: Some("Hello".into()),
            mail_to_fallback_enabled: false,
            ..ShareParams::default()
        };
        assert_eq!(
            mailto_url(&params).unwrap_err().kind(),
            ErrorKind::NotAvailable
        );
    }

    #[test]
    fn mailto_of_files_alone_is_not_available() {
        let params = ShareParams {
            files: vec![ShareFile {
                path: "/tmp/photo.png".into(),
                mime_type: Some("image/png".into()),
            }],
            ..ShareParams::default()
        };
        assert_eq!(
            mailto_url(&params).unwrap_err().kind(),
            ErrorKind::NotAvailable
        );
    }

    #[test]
    fn mailto_of_files_with_text_carries_the_text() {
        let params = ShareParams {
            text: Some("The photo".into()),
            files: vec![ShareFile {
                path: "/tmp/photo.png".into(),
                mime_type: None,
            }],
            ..ShareParams::default()
        };
        assert_eq!(mailto_url(&params).unwrap(), "mailto:?body=The%20photo");
    }

    #[test]
    fn start_share_refusals_answer_err_and_never_call_done() {
        let backend = NativeBackend { opened: true };
        let refusals = [
            ShareParams {
                mail_to_fallback_enabled: false,
                text: Some("Hello".into()),
                ..ShareParams::default()
            },
            ShareParams {
                mail_to_fallback_enabled: false,
                files: vec![ShareFile {
                    path: "/tmp/photo.png".into(),
                    mime_type: None,
                }],
                ..ShareParams::default()
            },
        ];
        for params in &refusals {
            let (sent, received) = std::sync::mpsc::channel::<Result<_, ShareError>>();
            let done: ShareDone = Box::new(move |answer| {
                let _ = sent.send(answer);
            });
            let error = backend.start_share(params, done).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::NotAvailable);
            assert!(received.try_recv().is_err());
        }
    }

    #[test]
    fn the_typescript_reader_on_linux_can_receive() {
        let backend = NativeBackend { opened: false };
        assert!(run(backend.can_receive()).unwrap());
    }

    #[test]
    fn receiving_needs_a_running_app_on_linux() {
        let backend = NativeBackend { opened: true };
        assert!(!run(backend.can_receive()).unwrap());
        assert!(run(backend.get_initial_media()).unwrap().is_empty());
        assert_eq!(
            backend.start_listen(Box::new(|_| {})).unwrap_err().kind(),
            ErrorKind::NotAvailable
        );
    }

    fn opened_with(script: &str, bound: Duration) -> Result<ShareResult, ShareError> {
        let (sent, received) = mpsc::channel();
        super::wait_for_opener(
            Command::new("sh").args(["-c", script]),
            "mailto:?body=x".to_owned(),
            bound,
            Box::new(move |answer| {
                let _ = sent.send(answer);
            }),
        )
        .unwrap();
        received.recv_timeout(Duration::from_secs(20)).unwrap()
    }

    #[test]
    fn an_opener_that_fails_is_reported_and_one_that_stays_open_is_left_running() {
        let long = Duration::from_secs(10);
        let opened = opened_with("exit 0", long).unwrap();
        assert_eq!(opened.status, ShareResultStatus::Unavailable);
        assert_eq!(opened.raw, "mailto:?body=x");
        let failed = opened_with("exit 3", long).unwrap_err();
        assert_eq!(failed.code(), "ERR_SHARE_BACKEND");
        assert_eq!(failed.status(), Some(3));
        let still = opened_with("sleep 5", Duration::from_millis(100)).unwrap();
        assert_eq!(still.status, ShareResultStatus::Unavailable);
    }

    #[derive(Clone, Default)]
    struct Portal {
        code: u32,
        seen: Arc<Mutex<Vec<String>>>,
    }

    #[zbus::interface(name = "org.freedesktop.portal.Email")]
    impl Portal {
        async fn compose_email(
            &self,
            _parent_window: String,
            options: HashMap<String, zbus::OwnedVariant>,
            #[zbus(header)] header: zbus::message::Header<'_>,
            #[zbus(connection)] connection: &zbus::Connection,
        ) -> zbus::fdo::Result<zbus::OwnedObjectPath> {
            let failed =
                |error: &dyn std::fmt::Display| zbus::fdo::Error::Failed(error.to_string());
            let text = |key: &str| {
                options
                    .get(key)
                    .and_then(|value| <&str>::try_from(value).ok())
                    .unwrap_or_default()
                    .to_owned()
            };
            let mut seen = vec![text("subject"), text("body")];
            if let Some(value) = options.get("attachment_fds") {
                let array = <&zbus::Array<'_>>::try_from(value).map_err(|error| failed(&error))?;
                for item in array.inner() {
                    if let zbus::Variant::Fd(fd) = item {
                        let fd = fd.as_fd().try_clone_to_owned().map_err(|e| failed(&e))?;
                        let mut content = String::new();
                        std::fs::File::from(fd)
                            .read_to_string(&mut content)
                            .map_err(|error| failed(&error))?;
                        seen.push(content);
                    }
                }
            }
            *self.seen.lock().unwrap() = seen;
            let sender = header.sender().map(ToString::to_string).unwrap_or_default();
            let path = format!(
                "/org/freedesktop/portal/desktop/request/{}/{}",
                sender.trim_start_matches(':').replace('.', "_"),
                text("handle_token")
            );
            connection
                .emit_signal(
                    Some(sender.as_str()),
                    path.as_str(),
                    "org.freedesktop.portal.Request",
                    "Response",
                    &(self.code, HashMap::<String, zbus::Variant<'_>>::new()),
                )
                .await
                .map_err(|error| failed(&error))?;
            zbus::OwnedObjectPath::try_from(path).map_err(|error| failed(&error))
        }
    }

    #[test]
    #[ignore = "claims the portal's name: run under dbus-run-session"]
    fn files_reach_the_mail_portal_as_attachments() {
        let portal = Portal::default();
        let service = zbus::block_on(async {
            zbus::connection::Builder::session()
                .name("org.freedesktop.portal.Desktop")
                .serve_at("/org/freedesktop/portal/desktop", portal.clone())
                .build()
                .await
        })
        .unwrap();
        let file = std::env::temp_dir().join(format!("nsh-share-portal-{}", std::process::id()));
        std::fs::write(&file, "attached bytes").unwrap();
        let params = ShareParams {
            subject: Some("Report".into()),
            text: Some("Numbers".into()),
            files: vec![ShareFile {
                path: file.to_string_lossy().into_owned(),
                mime_type: None,
            }],
            ..ShareParams::default()
        };
        let share = |params: &ShareParams| {
            let (sent, received) = mpsc::channel();
            compose(
                params,
                Box::new(move |answer| {
                    let _ = sent.send(answer);
                }),
            )
            .unwrap();
            received.recv_timeout(Duration::from_secs(30)).unwrap()
        };
        assert_eq!(
            share(&params).unwrap().status,
            ShareResultStatus::Unavailable
        );
        assert_eq!(
            *portal.seen.lock().unwrap(),
            ["Report", "Numbers", "attached bytes"]
        );
        drop(service);
        for (code, expected) in [(1, Ok(ShareResultStatus::Dismissed)), (2, Err(2))] {
            let portal = Portal {
                code,
                ..Portal::default()
            };
            let service = zbus::block_on(async {
                zbus::connection::Builder::session()
                    .name("org.freedesktop.portal.Desktop")
                    .serve_at("/org/freedesktop/portal/desktop", portal)
                    .build()
                    .await
            })
            .unwrap();
            let answer = share(&params)
                .map(|result| result.status)
                .map_err(|error| error.status().unwrap_or_default());
            assert_eq!(answer, expected);
            drop(service);
        }
        std::fs::remove_file(file).unwrap();
    }

    #[test]
    fn renamed_attachments_are_copied_where_only_the_user_can_read() {
        let source = std::env::temp_dir().join(format!("nsh-share-own-{}", std::process::id()));
        std::fs::write(&source, "secret").unwrap();
        let params = ShareParams {
            files: vec![ShareFile {
                path: source.to_string_lossy().into_owned(),
                mime_type: None,
            }],
            file_name_overrides: vec!["renamed.txt".into()],
            ..ShareParams::default()
        };
        let paths = attachment_paths(&params).unwrap();
        let folder = paths[0].parent().unwrap();
        let root = folder.parent().unwrap();
        assert_ne!(root.parent(), Some(std::env::temp_dir().as_path()));
        for private in [folder, root] {
            let mode = private.metadata().unwrap().permissions().mode();
            assert_eq!(mode & 0o077, 0, "{private:?} {mode:o}");
        }
        std::fs::remove_dir_all(folder).unwrap();
        std::fs::remove_file(source).unwrap();
    }

    #[test]
    fn the_copies_never_fall_back_to_the_shared_temporary_folder() {
        let runtime = std::env::temp_dir();
        let value = |text: &str| Some(std::ffi::OsString::from(text));
        assert_eq!(
            private_base(Some(runtime.clone().into()), value("/c"), value("/h")),
            Some(runtime)
        );
        assert_eq!(
            private_base(value("relative"), value("/c"), value("/h")),
            Some("/c".into())
        );
        assert_eq!(
            private_base(value("/nsh-share-missing"), value(""), value("/h")),
            Some("/h/.cache".into())
        );
        assert_eq!(private_base(None, None, None), None);
    }

    #[test]
    fn in_path_finds_only_real_executables() {
        assert!(in_path("sh"));
        assert!(!in_path("nsh-share-no-such-tool"));
    }
}
