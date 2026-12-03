#[derive(PartialEq, Debug, Clone, Copy, Default)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(PartialEq, Debug, Clone, Default)]
pub struct ShareFile {
    pub path: String,
    pub mime_type: Option<String>,
}

#[derive(PartialEq, Debug, Clone)]
pub struct ShareParams {
    pub title: Option<String>,
    pub text: Option<String>,
    pub subject: Option<String>,
    pub uri: Option<String>,
    pub files: Vec<ShareFile>,
    pub file_name_overrides: Vec<String>,
    pub share_position_origin: Option<Rect>,
    pub preview_thumbnail: Option<String>,
    pub mail_to_fallback_enabled: bool,
    pub download_fallback_enabled: bool,
}

impl Default for ShareParams {
    fn default() -> Self {
        Self {
            title: None,
            text: None,
            subject: None,
            uri: None,
            files: Vec::new(),
            file_name_overrides: Vec::new(),
            share_position_origin: None,
            preview_thumbnail: None,
            mail_to_fallback_enabled: true,
            download_fallback_enabled: true,
        }
    }
}
