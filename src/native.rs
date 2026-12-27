use nsh_core::prelude::*;

use crate::{
    ReceiveSharingIntent, Rect, Share, ShareError, ShareFile, ShareParams, SharedMedia, files,
};

#[derive(JsObject, Clone, Debug, Default)]
pub struct NativeShareParams {
    pub title: Option<String>,
    pub text: Option<String>,
    pub subject: Option<String>,
    pub uri: Option<String>,
    pub files: Option<Vec<NativeShareFile>>,
    pub file_name_overrides: Option<Vec<String>>,
    pub share_position_origin: Option<NativeRect>,
    pub preview_thumbnail: Option<String>,
    pub mail_to_fallback_enabled: Option<bool>,
    pub download_fallback_enabled: Option<bool>,
}

#[derive(JsObject, Clone, Debug, Default)]
pub struct NativeShareFile {
    pub path: String,
    pub mime_type: Option<String>,
}

#[derive(JsObject, Clone, Debug, Default)]
pub struct NativeRect {
    pub x: Option<f64>,
    pub y: Option<f64>,
    pub width: Option<f64>,
    pub height: Option<f64>,
}

#[derive(JsObject, Clone, Debug, Default)]
pub struct NativeShareResult {
    pub raw: String,
    pub status: String,
}

#[derive(JsObject, Clone, Debug, Default)]
pub struct NativeSharedMedia {
    pub path: String,
    pub thumbnail: Option<String>,
    pub duration: Option<u64>,
    pub kind: String,
    pub mime_type: Option<String>,
    pub message: Option<String>,
}

#[class]
pub struct NativeShare {
    share: Share,
    receive: ReceiveSharingIntent,
}

#[class]
impl NativeShare {
    pub fn new() -> NativeShare {
        NativeShare {
            share: Share::new(),
            receive: ReceiveSharingIntent::handoff(),
        }
    }

    pub async fn is_available(this: Instance<Self>) -> Result<bool, JsError> {
        let share = this.with(|native| native.share.clone());
        share.is_available().await.map_err(into_js)
    }

    pub async fn share(
        this: Instance<Self>,
        params: Option<NativeShareParams>,
    ) -> Result<NativeShareResult, JsError> {
        let share = this.with(|native| native.share.clone());
        let params = to_share_params(params.unwrap_or_default());
        let answer = share.share(params).await.map_err(into_js)?;
        Ok(native_result(answer))
    }

    pub async fn share_uri(
        this: Instance<Self>,
        uri: String,
        title: Option<String>,
    ) -> Result<NativeShareResult, JsError> {
        let share = this.with(|native| native.share.clone());
        let answer = share.share_uri(uri, title).await.map_err(into_js)?;
        Ok(native_result(answer))
    }

    pub async fn share_files(
        this: Instance<Self>,
        files: Vec<NativeShareFile>,
        text: Option<String>,
        origin: Option<NativeRect>,
    ) -> Result<NativeShareResult, JsError> {
        let share = this.with(|native| native.share.clone());
        let answer = share
            .share_files(
                files.into_iter().map(share_file).collect(),
                text,
                native_rect(origin),
            )
            .await
            .map_err(into_js)?;
        Ok(native_result(answer))
    }

    pub async fn get_initial_media(
        this: Instance<Self>,
    ) -> Result<Vec<NativeSharedMedia>, JsError> {
        let receive = this.with(|native| native.receive.clone());
        let media = receive.get_initial_media().await.map_err(into_js)?;
        Ok(media.into_iter().map(native_media).collect())
    }

    pub async fn receive(this: Instance<Self>) -> Result<NativeSharedMedia, JsError> {
        let receive = this.with(|native| native.receive.clone());
        let media = receive.receive().await.map_err(into_js)?;
        Ok(native_media(media))
    }

    pub async fn can_receive(this: Instance<Self>) -> Result<bool, JsError> {
        let receive = this.with(|native| native.receive.clone());
        receive.can_receive().await.map_err(into_js)
    }

    pub async fn prepare(this: Instance<Self>, files: Vec<NativeShareFile>) -> Result<(), JsError> {
        let share = this.with(|native| native.share.clone());
        let files: Vec<ShareFile> = files.into_iter().map(share_file).collect();
        share.prepare(&files).await.map_err(into_js)
    }

    /// Resolves the waiting share as dismissed and closes its sheet where the platform can.
    pub fn cancel(&self) -> bool {
        self.share.cancel()
    }

    /// Ends the waiting receive.
    pub fn stop(&self) -> bool {
        self.receive.stop()
    }

    pub fn reset(&self) {
        self.receive.reset();
    }

    /// What the launch announces the app was opened with: `none`, `text` or `files`.
    pub async fn expects_share(this: Instance<Self>) -> Result<String, JsError> {
        let _ = this;
        Ok(crate::platform::launch_expectation()
            .await
            .as_str()
            .to_owned())
    }

    /// The media items for files the system opened the app with.
    pub fn describe(&self, paths: Vec<String>) -> Vec<NativeSharedMedia> {
        paths
            .iter()
            .map(|path| native_media(files::describe_file(path)))
            .collect()
    }
}

impl Default for NativeShare {
    fn default() -> Self {
        Self::new()
    }
}

fn into_js(error: ShareError) -> JsError {
    JsError::Error(error.message().to_owned()).with_code(error.code())
}

fn share_file(file: NativeShareFile) -> ShareFile {
    ShareFile {
        path: file.path,
        mime_type: file.mime_type,
    }
}

fn native_rect(rect: Option<NativeRect>) -> Option<Rect> {
    let rect = rect?;
    Some(Rect {
        x: rect.x?,
        y: rect.y?,
        width: rect.width?,
        height: rect.height?,
    })
}

fn native_result(result: crate::share::ShareResult) -> NativeShareResult {
    NativeShareResult {
        raw: result.raw,
        status: result.status.as_str().to_owned(),
    }
}

fn native_media(media: SharedMedia) -> NativeSharedMedia {
    NativeSharedMedia {
        path: media.path,
        thumbnail: media.thumbnail,
        duration: media.duration,
        kind: media.kind.as_str().to_owned(),
        mime_type: media.mime_type,
        message: media.message,
    }
}

fn to_share_params(params: NativeShareParams) -> ShareParams {
    ShareParams {
        title: params.title,
        text: params.text,
        subject: params.subject,
        uri: params.uri,
        files: params
            .files
            .map(|files| files.into_iter().map(share_file).collect())
            .unwrap_or_default(),
        file_name_overrides: params.file_name_overrides.unwrap_or_default(),
        share_position_origin: native_rect(params.share_position_origin),
        preview_thumbnail: params.preview_thumbnail,
        mail_to_fallback_enabled: params.mail_to_fallback_enabled.unwrap_or(true),
        download_fallback_enabled: params.download_fallback_enabled.unwrap_or(true),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::{ErrorKind, ShareResultStatus, SharedMediaType};

    #[test]
    fn unset_params_keep_the_defaults_with_the_fallbacks_on() {
        let params = to_share_params(NativeShareParams::default());
        assert_eq!(params, ShareParams::default());
        assert!(params.mail_to_fallback_enabled);
        assert!(params.download_fallback_enabled);
    }

    #[test]
    fn set_params_carry_through() {
        let params = to_share_params(NativeShareParams {
            title: Some("Look".to_owned()),
            text: Some("A photo".to_owned()),
            subject: Some("Friday".to_owned()),
            uri: Some("https://nsh.dev".to_owned()),
            files: Some(vec![NativeShareFile {
                path: "/tmp/a.png".to_owned(),
                mime_type: Some("image/png".to_owned()),
            }]),
            file_name_overrides: Some(vec!["friday.png".to_owned()]),
            share_position_origin: Some(NativeRect {
                x: Some(1.0),
                y: Some(2.0),
                width: Some(3.0),
                height: Some(4.0),
            }),
            preview_thumbnail: Some("https://nsh.dev/a.png".to_owned()),
            mail_to_fallback_enabled: Some(false),
            download_fallback_enabled: None,
        });
        assert_eq!(params.title.as_deref(), Some("Look"));
        assert_eq!(params.files.len(), 1);
        assert_eq!(params.files[0].mime_type.as_deref(), Some("image/png"));
        assert_eq!(params.file_name_overrides, vec!["friday.png".to_owned()]);
        assert_eq!(
            params.share_position_origin,
            Some(Rect {
                x: 1.0,
                y: 2.0,
                width: 3.0,
                height: 4.0
            })
        );
        assert!(!params.mail_to_fallback_enabled);
        assert!(params.download_fallback_enabled);
    }

    #[test]
    fn a_partial_rect_is_dropped_whole() {
        let whole = NativeRect {
            x: Some(1.0),
            y: Some(2.0),
            width: Some(3.0),
            height: Some(4.0),
        };
        assert!(native_rect(Some(whole.clone())).is_some());
        let partial = NativeRect {
            height: None,
            ..whole
        };
        assert!(native_rect(Some(partial)).is_none());
        assert!(native_rect(None).is_none());
    }

    #[test]
    fn an_error_rejects_with_its_stable_code() {
        let error = into_js(ShareError::new(ErrorKind::InProgress));
        assert_eq!(error.code(), Some("ERR_SHARE_IN_PROGRESS"));
        assert_eq!(error.message(), ErrorKind::InProgress.message());
    }

    #[test]
    fn a_result_carries_its_status_name() {
        let result = native_result(crate::share::ShareResult {
            raw: "com.apple.UIKit.activity.Mail".to_owned(),
            status: ShareResultStatus::Success,
        });
        assert_eq!(result.status, "success");
        assert_eq!(result.raw, "com.apple.UIKit.activity.Mail");
    }

    #[test]
    fn every_media_kind_has_the_name_tsx_uses() {
        assert_eq!(SharedMediaType::Image.as_str(), "image");
        assert_eq!(SharedMediaType::Video.as_str(), "video");
        assert_eq!(SharedMediaType::Text.as_str(), "text");
        assert_eq!(SharedMediaType::File.as_str(), "file");
        assert_eq!(SharedMediaType::Url.as_str(), "url");
    }
}
