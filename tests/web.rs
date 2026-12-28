#![cfg(target_arch = "wasm32")]

use nsh_share::{
    ReceiveSharingIntent, Share, ShareFile, ShareParams, ShareResultStatus, SharedMediaType,
};
use wasm_bindgen::prelude::*;
use wasm_bindgen_test::{wasm_bindgen_test, wasm_bindgen_test_configure};

wasm_bindgen_test_configure!(run_in_browser);

#[wasm_bindgen(inline_js = r#"
let shared = [];
let clicks = [];
let fetches = 0;
export function install(outcome) {
  shared = [];
  clicks = [];
  fetches = 0;
  const share = outcome === "missing" ? undefined : async (data) => {
    shared.push(data);
    if (outcome !== "ok") throw new DOMException("refused", outcome);
  };
  Object.defineProperty(navigator, "share", { value: share, configurable: true });
  Object.defineProperty(navigator, "canShare", { value: () => true, configurable: true });
  window.fetch = async (path) => {
    fetches += 1;
    return String(path).includes("missing")
      ? new Response("<h1>Not found</h1>", { status: 404, headers: { "content-type": "text/html" } })
      : new Response("bytes", { headers: { "content-type": "image/png" } });
  };
  if (!window.__clicks) {
    window.__clicks = true;
    document.addEventListener("click", (event) => {
      const link = event.target;
      if (link && link.tagName === "A") {
        clicks.push(link.download + "|" + link.getAttribute("href"));
        event.preventDefault();
      }
    }, true);
  }
}
export function summary() {
  return shared.map((data) => [
    data.title ?? "",
    data.text ?? "",
    data.url ?? "",
    (data.files ?? []).map((file) => file.name + ":" + file.type).join(","),
  ].join("|")).join(";");
}
export function clicked() {
  return clicks.join(";");
}
export function fetched() {
  return fetches;
}
export async function leave_share(pending) {
  const cache = await caches.open("nsh-share-target");
  await cache.put("share-target-files/pending.json", new Response(pending));
}
export function manifest(text) {
  if (!document.querySelector("link[rel=manifest]")) {
    const link = document.createElement("link");
    link.rel = "manifest";
    link.href = "manifest.webmanifest";
    document.head.append(link);
  }
  window.fetch = async () => new Response(text);
}
"#)]
extern "C" {
    fn install(outcome: &str);
    fn summary() -> String;
    fn clicked() -> String;
    fn fetched() -> u32;
    async fn leave_share(pending: &str);
    fn manifest(text: &str);
}

fn files(path: &str) -> ShareParams {
    ShareParams {
        files: vec![ShareFile {
            path: path.to_owned(),
            mime_type: None,
        }],
        ..ShareParams::default()
    }
}

fn text(value: &str) -> ShareParams {
    ShareParams {
        text: Some(value.to_owned()),
        ..ShareParams::default()
    }
}

#[wasm_bindgen_test]
async fn an_error_page_is_never_shared_as_the_file() {
    install("ok");
    let error = Share::new().share(files("missing.pdf")).await.unwrap_err();
    assert_eq!(error.code(), "ERR_SHARE_FILE_NOT_FOUND");
    assert_eq!(summary(), "");
    assert_eq!(clicked(), "");
}

#[wasm_bindgen_test]
async fn a_file_without_a_mime_type_takes_the_one_the_server_sent() {
    install("ok");
    let result = Share::new().share(files("img/photo.png")).await.unwrap();
    assert_eq!(result.status, ShareResultStatus::Success);
    assert_eq!(summary(), "|||photo.png:image/png");
}

#[wasm_bindgen_test]
async fn a_lost_user_gesture_downloads_the_files() {
    install("NotAllowedError");
    let result = Share::new().share(files("img/photo.png")).await.unwrap();
    assert_eq!(result.status, ShareResultStatus::Unavailable);
    assert!(clicked().starts_with("photo.png|"), "{}", clicked());
}

#[wasm_bindgen_test]
async fn files_download_where_the_browser_cannot_share() {
    install("missing");
    let result = Share::new().share(files("img/photo.png")).await.unwrap();
    assert_eq!(result.status, ShareResultStatus::Unavailable);
    assert!(clicked().starts_with("photo.png|"), "{}", clicked());
}

#[wasm_bindgen_test]
async fn text_opens_mail_where_the_browser_cannot_share() {
    install("missing");
    let result = Share::new().share(text("a b")).await.unwrap();
    assert_eq!(result.status, ShareResultStatus::Unavailable);
    assert_eq!(clicked(), "|mailto:?body=a%20b");
}

#[wasm_bindgen_test]
async fn mail_fallback_can_be_turned_off() {
    install("missing");
    let params = ShareParams {
        mail_to_fallback_enabled: false,
        ..text("a b")
    };
    let error = Share::new().share(params).await.unwrap_err();
    assert_eq!(error.code(), "ERR_SHARE_NOT_AVAILABLE");
    assert_eq!(clicked(), "");
}

#[wasm_bindgen_test]
async fn prepared_files_are_not_fetched_again() {
    install("ok");
    let share = Share::new();
    let params = files("img/prepared.png");
    share.prepare(&params.files).await.unwrap();
    assert_eq!(fetched(), 1);
    share.share(params).await.unwrap();
    assert_eq!(fetched(), 1);
    assert_eq!(summary(), "|||prepared.png:image/png");
}

#[wasm_bindgen_test]
async fn what_the_service_worker_left_is_the_initial_media() {
    leave_share(
        r#"{"title":"","text":"Look","url":"https://nsh.dev","files":[
            {"path":"share-target-files/0/a.png","type":"image/png"},
            {"path":"../outside","type":"image/png"}]}"#,
    )
    .await;
    let media = ReceiveSharingIntent::new()
        .get_initial_media()
        .await
        .unwrap();
    assert_eq!(media.len(), 1);
    assert_eq!(media[0].path, "share-target-files/0/a.png");
    assert_eq!(media[0].kind, SharedMediaType::Image);
    assert_eq!(media[0].message.as_deref(), Some("Look\nhttps://nsh.dev"));
}

#[wasm_bindgen_test]
async fn a_manifest_with_a_share_target_can_receive() {
    let receive = ReceiveSharingIntent::new();
    manifest(r#"{"name":"app"}"#);
    assert!(!receive.can_receive().await.unwrap());
    manifest(r#"{"share_target":{"action":"./share-target"}}"#);
    assert!(receive.can_receive().await.unwrap());
}
