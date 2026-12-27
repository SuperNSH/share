#![cfg_attr(target_arch = "wasm32", allow(dead_code))]

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

use crate::{
    error::{ErrorKind, ShareError},
    options::ShareFile,
    receive::{SharedMedia, SharedMediaType},
};

const MAX_NAME_BYTES: usize = 120;
const KEPT_STAGES: usize = 4;

const TYPES: &[(&str, &str)] = &[
    ("jpg", "image/jpeg"),
    ("jpeg", "image/jpeg"),
    ("png", "image/png"),
    ("gif", "image/gif"),
    ("webp", "image/webp"),
    ("heic", "image/heic"),
    ("heif", "image/heif"),
    ("bmp", "image/bmp"),
    ("svg", "image/svg+xml"),
    ("tif", "image/tiff"),
    ("tiff", "image/tiff"),
    ("mp4", "video/mp4"),
    ("m4v", "video/x-m4v"),
    ("mov", "video/quicktime"),
    ("webm", "video/webm"),
    ("mkv", "video/x-matroska"),
    ("avi", "video/x-msvideo"),
    ("mp3", "audio/mpeg"),
    ("m4a", "audio/mp4"),
    ("wav", "audio/wav"),
    ("ogg", "audio/ogg"),
    ("flac", "audio/flac"),
    ("aac", "audio/aac"),
    ("pdf", "application/pdf"),
    ("txt", "text/plain"),
    ("md", "text/markdown"),
    ("csv", "text/csv"),
    ("html", "text/html"),
    ("htm", "text/html"),
    ("ics", "text/calendar"),
    ("vcf", "text/vcard"),
    ("json", "application/json"),
    ("zip", "application/zip"),
    ("doc", "application/msword"),
    (
        "docx",
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
    ),
    ("xls", "application/vnd.ms-excel"),
    (
        "xlsx",
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
    ),
    ("ppt", "application/vnd.ms-powerpoint"),
    (
        "pptx",
        "application/vnd.openxmlformats-officedocument.presentationml.presentation",
    ),
    ("apk", "application/vnd.android.package-archive"),
];

/// A name is data from elsewhere: only its last segment is kept, so it can never leave a folder.
pub(crate) fn safe_file_name(candidate: &str, fallback: &str) -> String {
    [candidate, fallback]
        .into_iter()
        .map(clean_name)
        .find(|name| !name.is_empty())
        .unwrap_or_else(|| "file".to_owned())
}

fn clean_name(candidate: &str) -> String {
    let last = candidate.rsplit(['/', '\\']).next().unwrap_or_default();
    let replaced: String = last
        .chars()
        .map(|c| if forbidden(c) { '_' } else { c })
        .collect();
    let trimmed = replaced.trim_matches(|c: char| c.is_whitespace() || c == '.');
    let bounded = bound(trimmed);
    if reserved(&bounded) {
        format!("_{bounded}")
    } else {
        bounded
    }
}

fn forbidden(c: char) -> bool {
    c.is_control()
        || matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*')
        || matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

// why: Windows refuses these device names with or without an extension.
fn reserved(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or_default().trim_end();
    let stem = stem.to_ascii_uppercase();
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.as_bytes()[3].is_ascii_digit())
}

fn split_extension(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(dot) if dot > 0 => name.split_at(dot),
        _ => (name, ""),
    }
}

fn bound(name: &str) -> String {
    if name.len() <= MAX_NAME_BYTES {
        return name.to_owned();
    }
    let (stem, extension) = split_extension(name);
    let extension = if extension.len() <= 16 { extension } else { "" };
    let mut end = (MAX_NAME_BYTES - extension.len()).min(stem.len());
    while !stem.is_char_boundary(end) {
        end -= 1;
    }
    let stem = stem[..end].trim_end_matches(|c: char| c.is_whitespace() || c == '.');
    format!("{stem}{extension}")
}

pub(crate) fn staged_name(path: &str, override_name: Option<&str>) -> String {
    let original = safe_file_name(path, "file");
    match override_name {
        Some(name) if !name.is_empty() => safe_file_name(name, &original),
        _ => original,
    }
}

/// Keeps the extension last: a second `photo.png` is `photo-2.png`.
pub(crate) fn unique_name(name: String, used: &mut HashSet<String>) -> String {
    let (stem, extension) = split_extension(&name);
    let mut candidate = name.clone();
    let mut number = 2;
    while !used.insert(candidate.to_lowercase()) {
        candidate = format!("{stem}-{number}{extension}");
        number += 1;
    }
    candidate
}

pub(crate) fn mime_for(name: &str) -> Option<&'static str> {
    let (_, extension) = split_extension(name);
    let extension = extension.strip_prefix('.')?.to_ascii_lowercase();
    TYPES
        .iter()
        .find(|(known, _)| *known == extension)
        .map(|(_, mime)| *mime)
}

pub(crate) fn extension_for(mime: &str) -> Option<&'static str> {
    let mime = mime.to_ascii_lowercase();
    TYPES
        .iter()
        .find(|(_, known)| *known == mime)
        .map(|(extension, _)| *extension)
}

/// A MIME type from a caller or another app, only when it has the shape of one.
pub(crate) fn valid_mime(mime: &str) -> Option<&str> {
    let token = |part: &str| {
        !part.is_empty()
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "!#$&-^_.+*".contains(c))
    };
    let (kind, subtype) = mime.split_once('/')?;
    (mime.len() <= 127 && token(kind) && token(subtype)).then_some(mime)
}

/// One type that covers every file: the type itself, `image/*`, or `*/*`.
pub(crate) fn common_type(mimes: &[Option<String>]) -> String {
    let mut known = mimes
        .iter()
        .map(|mime| mime.as_deref().unwrap_or("application/octet-stream"));
    let Some(first) = known.next() else {
        return "text/plain".to_owned();
    };
    let kind = |mime: &str| mime.split('/').next().unwrap_or_default().to_owned();
    let mut same = true;
    let mut same_kind = true;
    for mime in known {
        same &= mime == first;
        same_kind &= kind(mime) == kind(first);
    }
    if same {
        first.to_owned()
    } else if same_kind {
        format!("{}/*", kind(first))
    } else {
        "*/*".to_owned()
    }
}

pub(crate) fn media_kind(mime: Option<&str>) -> SharedMediaType {
    match mime
        .and_then(|mime| mime.split_once('/'))
        .map(|(kind, _)| kind)
    {
        Some("image") => SharedMediaType::Image,
        Some("video") => SharedMediaType::Video,
        _ => SharedMediaType::File,
    }
}

pub(crate) fn describe_file(path: &str) -> SharedMedia {
    let mime = mime_for(path);
    SharedMedia {
        path: path.to_owned(),
        thumbnail: None,
        duration: None,
        kind: media_kind(mime),
        mime_type: mime.map(str::to_owned),
        message: None,
    }
}

pub(crate) fn describe_text(text: &str, subject: Option<&str>) -> SharedMedia {
    let trimmed = text.trim();
    let link = (trimmed.starts_with("https://") || trimmed.starts_with("http://"))
        && !trimmed.contains(char::is_whitespace);
    let (path, kind) = if link {
        (trimmed, SharedMediaType::Url)
    } else {
        (text, SharedMediaType::Text)
    };
    SharedMedia {
        path: path.to_owned(),
        thumbnail: None,
        duration: None,
        kind,
        mime_type: Some("text/plain".to_owned()),
        message: subject.filter(|s| !s.is_empty()).map(str::to_owned),
    }
}

pub(crate) struct Staged {
    pub path: PathBuf,
    pub mime_type: Option<String>,
}

/// A new folder under `root` for one share, deleting all but the last few: the app a share
/// went to may still be reading them after the sheet closes.
pub(crate) fn stage_folder(root: &Path) -> std::io::Result<PathBuf> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    std::fs::create_dir_all(root)?;
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|since| since.as_millis())
        .unwrap_or_default();
    let name = format!(
        "share-{millis:015}-{:010}-{:06}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed) % 1_000_000
    );
    let folder = root.join(&name);
    std::fs::create_dir(&folder)?;
    let mut older: Vec<PathBuf> = std::fs::read_dir(root)?
        .filter_map(Result::ok)
        .filter(|entry| {
            let entry = entry.file_name();
            entry.to_string_lossy().starts_with("share-") && entry != name.as_str()
        })
        .map(|entry| entry.path())
        .collect();
    older.sort();
    let spare = older.len().saturating_sub(KEPT_STAGES - 1);
    for stale in older.into_iter().take(spare) {
        let _ = std::fs::remove_dir_all(stale);
    }
    Ok(folder)
}

fn stage_error(error: std::io::Error) -> ShareError {
    if error.kind() == std::io::ErrorKind::NotFound {
        return ShareError::new(ErrorKind::FileNotFound);
    }
    let status = error.raw_os_error().map(i64::from).unwrap_or_default();
    ShareError::new(ErrorKind::Backend).with_status(status)
}

/// Where one app keeps its staged copies: the temporary folder is shared by every app of a user
/// on some systems.
pub(crate) fn staging_root(base: &Path) -> PathBuf {
    let app = std::env::current_exe()
        .ok()
        .and_then(|exe| {
            exe.file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
        })
        .unwrap_or_default();
    base.join(format!("nsh-share-{}", safe_file_name(&app, "app")))
}

/// Copies the files into a new folder under `root`, each under a safe and unique name.
pub(crate) fn stage(
    root: &Path,
    files: &[ShareFile],
    overrides: &[String],
) -> Result<(PathBuf, Vec<Staged>), ShareError> {
    let folder = stage_folder(root).map_err(stage_error)?;
    let mut used = HashSet::new();
    let mut staged = Vec::with_capacity(files.len());
    for (index, file) in files.iter().enumerate() {
        let declared = file.mime_type.as_deref().and_then(valid_mime);
        let mut name = staged_name(&file.path, overrides.get(index).map(String::as_str));
        if split_extension(&name).1.is_empty() {
            if let Some(extension) = declared.and_then(extension_for) {
                name = format!("{name}.{extension}");
            }
        }
        let name = unique_name(name, &mut used);
        let path = folder.join(&name);
        std::fs::copy(&file.path, &path).map_err(stage_error)?;
        staged.push(Staged {
            mime_type: declared.or_else(|| mime_for(&name)).map(str::to_owned),
            path,
        });
    }
    Ok((folder, staged))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn is_one_safe_segment(name: &str) -> bool {
        !name.is_empty()
            && name.len() <= MAX_NAME_BYTES + 1
            && !name.contains(['/', '\\', '\0'])
            && !name.starts_with('.')
    }

    #[test]
    fn hostile_names_stay_one_segment_inside_the_folder() {
        for hostile in [
            "../../etc/passwd",
            "..\\..\\windows\\system32\\x.dll",
            "/data/data/app/files/key",
            "C:\\Users\\x\\key",
            "..",
            ".",
            "",
            "   ",
            "a/b/",
            "...hidden",
            "nul\0byte.txt",
            "line\nbreak.txt",
        ] {
            let name = safe_file_name(hostile, "fallback");
            assert!(is_one_safe_segment(&name), "{hostile:?} gave {name:?}");
        }
        assert_eq!(safe_file_name("../../etc/passwd", "f"), "passwd");
        assert_eq!(safe_file_name("..", "photo.png"), "photo.png");
        assert_eq!(safe_file_name("", ""), "file");
        assert_eq!(safe_file_name("..", ".."), "file");
    }

    #[test]
    fn long_names_are_bounded_and_keep_the_extension() {
        for long in [
            format!("{}.png", "a".repeat(5000)),
            format!("{}.png", "é€𝄞".repeat(900)),
        ] {
            let name = safe_file_name(&long, "file");
            assert!(name.len() <= MAX_NAME_BYTES, "{}", name.len());
            assert!(name.ends_with(".png"), "{name}");
        }
        assert!(safe_file_name(&format!("a.{}", "b".repeat(500)), "f").len() <= MAX_NAME_BYTES);
    }

    #[test]
    fn device_names_and_spoofing_characters_are_defused() {
        assert_eq!(safe_file_name("CON", "f"), "_CON");
        assert_eq!(safe_file_name("com1.txt", "f"), "_com1.txt");
        assert_eq!(safe_file_name("company.txt", "f"), "company.txt");
        assert_eq!(safe_file_name("a<b>:c?.txt", "f"), "a_b__c_.txt");
        assert_eq!(safe_file_name("gpj\u{202e}txt.exe", "f"), "gpj_txt.exe");
    }

    #[test]
    fn repeated_names_keep_their_extension() {
        let mut used = HashSet::new();
        assert_eq!(unique_name("a.png".into(), &mut used), "a.png");
        assert_eq!(unique_name("A.png".into(), &mut used), "A-2.png");
        assert_eq!(unique_name("a-2.png".into(), &mut used), "a-2-2.png");
        assert_eq!(unique_name("notes".into(), &mut used), "notes");
        assert_eq!(unique_name("notes".into(), &mut used), "notes-2");
    }

    #[test]
    fn an_empty_override_keeps_the_name() {
        assert_eq!(staged_name("/a/photo.png", Some("")), "photo.png");
        assert_eq!(staged_name("/a/photo.png", Some("..")), "photo.png");
        assert_eq!(staged_name("/a/photo.png", None), "photo.png");
        assert_eq!(staged_name("/a/photo.png", Some("new.png")), "new.png");
    }

    #[test]
    fn staging_copies_inside_the_root_and_keeps_only_a_few_folders() {
        let root = std::env::temp_dir().join(format!("nsh-share-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let source = root.join("source.txt");
        std::fs::write(&source, b"data").unwrap();
        let files = [
            ShareFile {
                path: source.to_string_lossy().into_owned(),
                mime_type: None,
            },
            ShareFile {
                path: source.to_string_lossy().into_owned(),
                mime_type: Some("image/png".into()),
            },
        ];
        let stages = root.join("stages");
        let (folder, staged) = stage(&stages, &files, &["../../escape".into()]).unwrap();
        assert_eq!(staged[0].path, folder.join("escape"));
        assert_eq!(staged[1].path, folder.join("source.txt"));
        assert_eq!(staged[1].mime_type.as_deref(), Some("image/png"));
        assert!(!root.join("escape").exists());
        for _ in 0..8 {
            stage(&stages, &files, &[]).unwrap();
        }
        assert_eq!(std::fs::read_dir(&stages).unwrap().count(), KEPT_STAGES);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn several_files_get_the_narrowest_common_type() {
        let types = |list: &[&str]| {
            common_type(
                &list
                    .iter()
                    .map(|mime| Some((*mime).to_owned()))
                    .collect::<Vec<_>>(),
            )
        };
        assert_eq!(types(&["image/png"]), "image/png");
        assert_eq!(types(&["image/png", "image/jpeg"]), "image/*");
        assert_eq!(types(&["image/png", "text/plain"]), "*/*");
        assert_eq!(types(&[]), "text/plain");
    }

    #[test]
    fn shared_text_and_files_are_described() {
        assert_eq!(describe_file("/c/a.PNG").kind, SharedMediaType::Image);
        assert_eq!(describe_file("/c/a.mov").kind, SharedMediaType::Video);
        assert_eq!(describe_file("/c/a").kind, SharedMediaType::File);
        assert_eq!(
            describe_text(" https://nsh.dev\n", None).path,
            "https://nsh.dev"
        );
        assert_eq!(
            describe_text("see https://nsh.dev", None).kind,
            SharedMediaType::Text
        );
        assert_eq!(describe_text("x", Some("S")).message.as_deref(), Some("S"));
        assert_eq!(valid_mime("image/*"), Some("image/*"));
        assert_eq!(valid_mime("image/png; x=1"), None);
        assert_eq!(valid_mime("nonsense"), None);
    }
}
