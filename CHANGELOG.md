# Changelog

## [0.6.1] - 2026-12-30

- Require NSH 0.12.0.

## [0.6.0] - 2026-12-28

- **Breaking:** the subject wins over the title, empty values are ignored, and Android, Windows, Linux mail and web mail send the text and the link together.
- **Breaking:** a second listener is refused with `ERR_SHARE_IN_PROGRESS`, sharing a folder is `ERR_SHARE_INVALID_ARGUMENT`, and a missing file on the web is `ERR_SHARE_FILE_NOT_FOUND`.
- **Breaking:** a Rust app that uses this crate to receive must not also call `next_open_files` or `next_open_text`.
- New in Rust and TSX: `cancel`, `prepare`, `canReceive` (`can_receive`) and `stop`.
- New: a share extension for iOS and macOS (`templates/apple`), a Windows share target script for MSIX (`templates/windows`) and a web share target (`templates/web`).
- Receiving works on macOS, on the web, and on Windows as a share target, which needs a package identity.
- Android: the share sheet opens and answers `success`, with the chosen app in `raw`, or `dismissed`. Receiving delivers what NSH hands the app.
- Files are copied under safe names before sharing. A second `a.png` becomes `a-2.png`.
- Linux: files are attached through the mail portal or `xdg-email`, and copies are readable only by the user. A failed opener is `ERR_SHARE_BACKEND` with its exit status.
- macOS: the chosen service reports success, dismissal or failure. iOS: "Save Image" is hidden without `NSPhotoLibraryAddUsageDescription`.
- Web: a refused or missing share sheet falls back to a download or a `mailto:` link.
- A share that the system never answers ends as `unavailable`, after 60 seconds on macOS and 10 minutes elsewhere.

## [0.5.0] - 2026-12-27

- Require NSH 0.11.1.

## [0.4.0] - 2026-12-24

- Require NSH 0.11.0.

## [0.3.0] - 2026-12-18

- Require NSH 0.10.1.

## [0.2.0] - 2026-12-09

- Require NSH 0.9.
- CI run [48341563390](https://github.com/SuperNSH/share/actions/runs/48341563390) passed every Linux, Windows, Android and web job; with GitHub's macOS runners unavailable, the macOS and iOS jobs' commands passed locally on 2026-12-09.

## [0.1.0] - 2026-11-24

- First release on crates.io.
