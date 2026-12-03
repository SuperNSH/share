use std::future::ready;

use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::{JsFuture, spawn_local};
use web_sys::{File, FilePropertyBag, HtmlAnchorElement, Navigator, Response, ShareData, Window};

use crate::{
    backend::{Backend, BackendFuture, MediaDone, ShareDone},
    error::{ErrorKind, ShareError},
    options::ShareParams,
    receive::SharedMedia,
    share::{ShareResult, ShareResultStatus},
};

pub(crate) struct NativeBackend;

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

fn rejection_name(error: &JsValue) -> String {
    js_sys::Reflect::get(error, &JsValue::from_str("name"))
        .ok()
        .and_then(|name| name.as_string())
        .unwrap_or_default()
}

fn file_name(params: &ShareParams, index: usize, path: &str) -> String {
    params
        .file_name_overrides
        .get(index)
        .cloned()
        .unwrap_or_else(|| {
            path.rsplit('/')
                .next()
                .filter(|segment| !segment.is_empty())
                .unwrap_or(path)
                .to_owned()
        })
}

fn fallback_result() -> ShareResult {
    ShareResult {
        raw: String::new(),
        status: ShareResultStatus::Unavailable,
    }
}

fn click_anchor(window: &Window, href: &str, download: &str) {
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
    anchor.set_download(download);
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
        click_anchor(window, &file.path, &file_name(params, index, &file.path));
    }
    Ok(fallback_result())
}

async fn stage_file(path: &str, name: &str, mime: &str) -> Option<File> {
    let window = web_sys::window()?;
    let response = JsFuture::from(window.fetch_with_str(path))
        .await
        .ok()?
        .dyn_into::<Response>()
        .ok()?;
    let promise = response.array_buffer().ok()?;
    let buffer = JsFuture::from(promise).await.ok()?;
    let bag = FilePropertyBag::new();
    bag.set_type(mime);
    let bits = js_sys::Array::of1(&buffer);
    File::new_with_buffer_source_sequence_and_options(&JsValue::from(bits), name, &bag).ok()
}

async fn stage_files(params: &ShareParams) -> Option<js_sys::Array> {
    let staged = js_sys::Array::new();
    for (index, file) in params.files.iter().enumerate() {
        let name = file_name(params, index, &file.path);
        let mime = file
            .mime_type
            .as_deref()
            .unwrap_or("application/octet-stream");
        staged.push(&JsValue::from(stage_file(&file.path, &name, mime).await?));
    }
    Some(staged)
}

async fn await_sheet(navigator: &Navigator, data: ShareData) -> Result<ShareResult, ShareError> {
    match JsFuture::from(navigator.share_with_data(&data)).await {
        Ok(_) => Ok(ShareResult {
            raw: String::new(),
            status: ShareResultStatus::Success,
        }),
        Err(error) => match rejection_name(&error).as_str() {
            "AbortError" => Ok(ShareResult {
                raw: String::new(),
                status: ShareResultStatus::Dismissed,
            }),
            _ => Err(ShareError::new(ErrorKind::Backend)),
        },
    }
}

async fn run_share(window: &Window, params: &ShareParams) -> Result<ShareResult, ShareError> {
    let navigator = window.navigator();
    let data = ShareData::new();
    if let Some(title) = params.subject.as_deref().or(params.title.as_deref()) {
        data.set_title(title);
    }
    if let Some(text) = params.text.as_deref() {
        data.set_text(text);
    }
    if let Some(uri) = params.uri.as_deref() {
        data.set_url(uri);
    }
    if params.files.is_empty() {
        return await_sheet(&navigator, data).await;
    }
    let Some(files) = stage_files(params).await else {
        return download_files(window, params);
    };
    data.set_files(&JsValue::from(files));
    if takes_files(&navigator, &data) {
        await_sheet(&navigator, data).await
    } else {
        download_files(window, params)
    }
}

impl Backend for NativeBackend {
    fn is_available(&self) -> BackendFuture<'_, Result<bool, ShareError>> {
        Box::pin(ready(Ok::<bool, ShareError>(
            web_sys::window().is_some_and(|window| sheet_available(&window)),
        )))
    }

    fn can_receive(&self) -> BackendFuture<'_, Result<bool, ShareError>> {
        Box::pin(ready(Ok::<bool, ShareError>(false)))
    }

    fn start_share(&self, params: &ShareParams, done: ShareDone) -> Result<(), ShareError> {
        let Some(window) = web_sys::window() else {
            return Err(ShareError::new(ErrorKind::NotAvailable));
        };
        if !sheet_available(&window) {
            return Err(ShareError::new(ErrorKind::NotAvailable));
        }
        let params = params.clone();
        spawn_local(async move {
            done(run_share(&window, &params).await);
        });
        Ok(())
    }

    fn cancel_share(&self) {}

    fn get_initial_media(&self) -> BackendFuture<'_, Result<Vec<SharedMedia>, ShareError>> {
        Box::pin(ready(Ok::<Vec<SharedMedia>, ShareError>(Vec::new())))
    }

    fn start_listen(&self, _done: MediaDone) -> Result<(), ShareError> {
        Err(ShareError::new(ErrorKind::NotAvailable))
    }

    fn stop_listen(&self) {}
}
