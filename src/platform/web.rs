use std::{cell::RefCell, collections::HashMap, future::ready};

use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::{JsFuture, spawn_local};
use web_sys::{
    Blob, Cache, File, FilePropertyBag, HtmlAnchorElement, Navigator, Response, ShareData, Window,
};

use crate::{
    backend::{Backend, BackendFuture, MediaDone, ShareDone},
    error::{ErrorKind, ShareError},
    files,
    options::{ShareFile, ShareParams},
    receive::SharedMedia,
    share::{ShareResult, ShareResultStatus},
};

pub(crate) struct NativeBackend;

const CACHE: &str = "nsh-share-target";
const FOLDER: &str = "share-target-files/";
const PENDING: &str = "share-target-files/pending.json";

type Prepared = (String, String, Option<String>);

thread_local! {
    static PREPARED: RefCell<HashMap<Prepared, File>> = RefCell::default();
}

fn has_share(navigator: &Navigator) -> bool {
    js_sys::Reflect::get(navigator.as_ref(), &JsValue::from_str("share"))
        .map(|value| !value.is_undefined())
        .unwrap_or(false)
}

fn sheet_available(window: &Window) -> bool {
    has_share(&window.navigator()) && window.is_secure_context()
}

fn takes_files(navigator: &Navigator, data: &ShareData) -> bool {
    let has_can_share = js_sys::Reflect::get(navigator.as_ref(), &JsValue::from_str("canShare"))
        .map(|value| !value.is_undefined())
        .unwrap_or(false);
    has_can_share && navigator.can_share_with_data(data)
}

fn property(value: &JsValue, name: &str) -> JsValue {
    js_sys::Reflect::get(value, &JsValue::from_str(name)).unwrap_or(JsValue::UNDEFINED)
}

fn string(value: &JsValue, name: &str) -> String {
    property(value, name).as_string().unwrap_or_default()
}

fn file_name(params: &ShareParams, index: usize, path: &str) -> String {
    let path = path.split(['?', '#']).next().unwrap_or_default();
    files::staged_name(
        path,
        params.file_name_overrides.get(index).map(String::as_str),
    )
}

fn fallback_result() -> ShareResult {
    ShareResult {
        raw: String::new(),
        status: ShareResultStatus::Unavailable,
    }
}

fn click_anchor(window: &Window, href: &str, download: Option<&str>) {
    let Some(document) = window.document() else {
        return;
    };
    let Ok(element) = document.create_element("a") else {
        return;
    };
    let Ok(anchor) = element.dyn_into::<HtmlAnchorElement>() else {
        return;
    };
    anchor.set_href(href);
    if let Some(download) = download {
        anchor.set_download(download);
    }
    let attached = document
        .body()
        .is_some_and(|body| body.append_child(&anchor).is_ok());
    anchor.click();
    if attached && let Some(body) = document.body() {
        let _ = body.remove_child(&anchor);
    }
}

fn download_files(window: &Window, params: &ShareParams) -> Result<ShareResult, ShareError> {
    if !params.download_fallback_enabled {
        return Err(ShareError::new(ErrorKind::NotAvailable));
    }
    for (index, file) in params.files.iter().enumerate() {
        click_anchor(
            window,
            &file.path,
            Some(&file_name(params, index, &file.path)),
        );
    }
    Ok(fallback_result())
}

fn mail(window: &Window, params: &ShareParams) -> Result<ShareResult, ShareError> {
    let fields: Vec<String> = [
        ("subject", params.subject_line().map(str::to_owned)),
        ("body", params.body()),
    ]
    .into_iter()
    .filter_map(|(field, value)| {
        let value = String::from(js_sys::encode_uri_component(&value?));
        Some(format!("{field}={value}"))
    })
    .collect();
    if !params.mail_to_fallback_enabled || fields.is_empty() {
        return Err(ShareError::new(ErrorKind::NotAvailable));
    }
    click_anchor(window, &format!("mailto:?{}", fields.join("&")), None);
    Ok(fallback_result())
}

async fn fetch(window: &Window, path: &str) -> Option<Response> {
    JsFuture::from(window.fetch_with_str(path))
        .await
        .ok()?
        .dyn_into()
        .ok()
}

enum Fetched {
    File(File),
    Missing,
    Unreachable,
}

async fn fetch_file(window: &Window, file: &ShareFile, name: &str) -> Fetched {
    let key = (file.path.clone(), name.to_owned(), file.mime_type.clone());
    if let Some(found) = PREPARED.with_borrow(|prepared| prepared.get(&key).cloned()) {
        return Fetched::File(found);
    }
    let Some(response) = fetch(window, &file.path).await else {
        return Fetched::Unreachable;
    };
    if !response.ok() {
        return Fetched::Missing;
    }
    let Ok(promise) = response.blob() else {
        return Fetched::Unreachable;
    };
    let Some(blob) = JsFuture::from(promise)
        .await
        .ok()
        .and_then(|blob| blob.dyn_into::<Blob>().ok())
    else {
        return Fetched::Unreachable;
    };
    let served = blob.type_();
    let mime = file
        .mime_type
        .as_deref()
        .and_then(files::valid_mime)
        .or(Some(served.as_str()).filter(|served| !served.is_empty()))
        .or_else(|| files::mime_for(name))
        .unwrap_or("application/octet-stream");
    let bag = FilePropertyBag::new();
    bag.set_type(mime);
    let bits = js_sys::Array::of1(&blob);
    match File::new_with_blob_sequence_and_options(&JsValue::from(bits), name, &bag) {
        Ok(file) => Fetched::File(file),
        Err(_) => Fetched::Unreachable,
    }
}

async fn stage_files(
    window: &Window,
    params: &ShareParams,
) -> Result<Option<js_sys::Array>, ShareError> {
    let staged = js_sys::Array::new();
    for (index, file) in params.files.iter().enumerate() {
        let name = file_name(params, index, &file.path);
        match fetch_file(window, file, &name).await {
            Fetched::File(file) => {
                staged.push(&file);
            }
            Fetched::Missing => return Err(ShareError::new(ErrorKind::FileNotFound)),
            Fetched::Unreachable => return Ok(None),
        }
    }
    Ok(Some(staged))
}

async fn await_sheet(
    navigator: &Navigator,
    data: ShareData,
) -> Option<Result<ShareResult, ShareError>> {
    let status = match JsFuture::from(navigator.share_with_data(&data)).await {
        Ok(_) => ShareResultStatus::Success,
        Err(error) => match string(&error, "name").as_str() {
            "AbortError" => ShareResultStatus::Dismissed,
            "NotAllowedError" => return None,
            _ => return Some(Err(ShareError::new(ErrorKind::Backend))),
        },
    };
    Some(Ok(ShareResult {
        raw: String::new(),
        status,
    }))
}

fn refused(fallback: bool) -> ShareError {
    ShareError::new(if fallback {
        ErrorKind::NotAvailable
    } else {
        ErrorKind::Backend
    })
}

async fn run_share(window: &Window, params: &ShareParams) -> Result<ShareResult, ShareError> {
    let navigator = window.navigator();
    let data = ShareData::new();
    if let Some(title) = params.subject_line() {
        data.set_title(title);
    }
    if let Some(text) = params.text.as_deref() {
        data.set_text(text);
    }
    if let Some(uri) = params.uri.as_deref() {
        data.set_url(uri);
    }
    if params.files.is_empty() {
        if !sheet_available(window) {
            return mail(window, params);
        }
        return match await_sheet(&navigator, data).await {
            Some(result) => result,
            None if params.mail_to_fallback_enabled => mail(window, params),
            None => Err(refused(false)),
        };
    }
    let Some(staged) = stage_files(window, params).await? else {
        return download_files(window, params);
    };
    data.set_files(&JsValue::from(staged));
    if !sheet_available(window) || !takes_files(&navigator, &data) {
        return download_files(window, params);
    }
    match await_sheet(&navigator, data).await {
        Some(result) => result,
        None if params.download_fallback_enabled => download_files(window, params),
        None => Err(refused(false)),
    }
}

async fn open_cache(window: &Window) -> Option<Cache> {
    let caches = window.caches().ok()?;
    JsFuture::from(caches.open(CACHE))
        .await
        .ok()?
        .dyn_into()
        .ok()
}

async fn take_pending(window: &Window) -> Option<JsValue> {
    let cache = open_cache(window).await?;
    let response: Response = JsFuture::from(cache.match_with_str(PENDING))
        .await
        .ok()?
        .dyn_into()
        .ok()?;
    let _ = JsFuture::from(cache.delete_with_str(PENDING)).await;
    let text = JsFuture::from(response.text().ok()?).await.ok()?;
    js_sys::JSON::parse(&text.as_string()?).ok()
}

fn pending_media(pending: &JsValue) -> Vec<SharedMedia> {
    let mut body = string(pending, "text");
    let url = string(pending, "url");
    if !body.contains(&url) {
        body = [body, url]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
    }
    let shared = property(pending, "files");
    let mut media: Vec<SharedMedia> = if js_sys::Array::is_array(&shared) {
        js_sys::Array::from(&shared)
            .iter()
            .filter_map(|file| {
                let path = string(&file, "path");
                if !path.starts_with(FOLDER) || path.contains("..") {
                    return None;
                }
                let mut item = files::describe_file(&path);
                if let Some(mime) = files::valid_mime(&string(&file, "type")) {
                    item.kind = files::media_kind(Some(mime));
                    item.mime_type = Some(mime.to_owned());
                }
                Some(item)
            })
            .collect()
    } else {
        Vec::new()
    };
    let title = string(pending, "title");
    if !body.is_empty() {
        if media.is_empty() {
            media.push(files::describe_text(&body, Some(&title)));
        } else {
            for item in &mut media {
                item.message = Some(body.clone());
            }
        }
    }
    media
}

async fn declares_share_target(window: &Window) -> Option<bool> {
    let link = window
        .document()?
        .query_selector("link[rel=manifest]")
        .ok()??;
    let response = fetch(window, &link.get_attribute("href")?).await?;
    if !response.ok() {
        return Some(false);
    }
    let text = JsFuture::from(response.text().ok()?).await.ok()?;
    let manifest = js_sys::JSON::parse(&text.as_string()?).ok()?;
    Some(property(&manifest, "share_target").is_object())
}

impl Backend for NativeBackend {
    fn is_available(&self) -> BackendFuture<'_, Result<bool, ShareError>> {
        Box::pin(ready(Ok::<bool, ShareError>(
            web_sys::window().is_some_and(|window| sheet_available(&window)),
        )))
    }

    fn can_receive(&self) -> BackendFuture<'_, Result<bool, ShareError>> {
        Box::pin(async {
            let Some(window) = web_sys::window() else {
                return Ok(false);
            };
            Ok(declares_share_target(&window).await.unwrap_or(false))
        })
    }

    fn start_share(&self, params: &ShareParams, done: ShareDone) -> Result<(), ShareError> {
        let Some(window) = web_sys::window() else {
            return Err(ShareError::new(ErrorKind::NotAvailable));
        };
        let fallback = if params.files.is_empty() {
            params.mail_to_fallback_enabled
        } else {
            params.download_fallback_enabled
        };
        if !sheet_available(&window) && !fallback {
            return Err(ShareError::new(ErrorKind::NotAvailable));
        }
        let params = params.clone();
        spawn_local(async move {
            done(run_share(&window, &params).await);
        });
        Ok(())
    }

    fn cancel_share(&self) {}

    fn prepare<'a>(&'a self, files: &'a [ShareFile]) -> BackendFuture<'a, Result<(), ShareError>> {
        Box::pin(async move {
            let Some(window) = web_sys::window() else {
                return Err(ShareError::new(ErrorKind::NotAvailable));
            };
            PREPARED.with_borrow_mut(HashMap::clear);
            let params = ShareParams {
                files: files.to_vec(),
                ..ShareParams::default()
            };
            for (index, file) in files.iter().enumerate() {
                let name = file_name(&params, index, &file.path);
                match fetch_file(&window, file, &name).await {
                    Fetched::File(found) => {
                        let key = (file.path.clone(), name, file.mime_type.clone());
                        PREPARED.with_borrow_mut(|prepared| prepared.insert(key, found));
                    }
                    Fetched::Missing => return Err(ShareError::new(ErrorKind::FileNotFound)),
                    Fetched::Unreachable => return Err(ShareError::new(ErrorKind::Backend)),
                }
            }
            Ok(())
        })
    }

    fn get_initial_media(&self) -> BackendFuture<'_, Result<Vec<SharedMedia>, ShareError>> {
        Box::pin(async {
            let Some(window) = web_sys::window() else {
                return Ok(Vec::new());
            };
            Ok(take_pending(&window)
                .await
                .map(|pending| pending_media(&pending))
                .unwrap_or_default())
        })
    }

    fn start_listen(&self, _done: MediaDone) -> Result<(), ShareError> {
        Err(ShareError::new(ErrorKind::NotAvailable))
    }

    fn stop_listen(&self) {}

    fn reset(&self) {
        spawn_local(async {
            if let Some(window) = web_sys::window() {
                let _ = take_pending(&window).await;
            }
        });
    }
}
