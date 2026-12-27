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

impl ShareParams {
    /// The subject a mail takes: the subject, else the title. Empty ones do not count.
    pub(crate) fn subject_line(&self) -> Option<&str> {
        [&self.subject, &self.title]
            .into_iter()
            .filter_map(Option::as_deref)
            .find(|text| !text.is_empty())
    }

    /// The text and the link as one message, for a target that takes a single one.
    pub(crate) fn body(&self) -> Option<String> {
        let parts: Vec<&str> = [&self.text, &self.uri]
            .into_iter()
            .filter_map(Option::as_deref)
            .filter(|text| !text.is_empty())
            .collect();
        (!parts.is_empty()).then(|| parts.join("\n"))
    }

    /// A local picture for the sheet's header; anything else is ignored.
    pub(crate) fn thumbnail_path(&self) -> Option<std::path::PathBuf> {
        let value = self.preview_thumbnail.as_deref()?;
        let path = std::path::PathBuf::from(value.strip_prefix("file://").unwrap_or(value));
        path.is_file().then_some(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_subject_wins_over_the_title_and_empty_ones_are_skipped() {
        let params = |title: &str, subject: &str| ShareParams {
            title: Some(title.to_owned()),
            subject: Some(subject.to_owned()),
            ..ShareParams::default()
        };
        assert_eq!(params("T", "S").subject_line(), Some("S"));
        assert_eq!(params("", "S").subject_line(), Some("S"));
        assert_eq!(params("T", "").subject_line(), Some("T"));
        assert_eq!(params("", "").subject_line(), None);
    }

    #[test]
    fn text_and_link_are_both_kept() {
        let params = ShareParams {
            text: Some("Look".to_owned()),
            uri: Some("https://nsh.dev".to_owned()),
            ..ShareParams::default()
        };
        assert_eq!(params.body().as_deref(), Some("Look\nhttps://nsh.dev"));
        assert_eq!(ShareParams::default().body(), None);
    }
}
