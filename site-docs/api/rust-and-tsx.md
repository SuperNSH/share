---
title: Rust & TSX API
summary: Public exports of nsh-share in both languages.
---

## Rust exports (`nsh_share`)

- **Sharing:** `Share` with `new`, `with_backend`, `is_available`, `share(params)`, `share_uri` and `share_files`. `ShareParams`, `ShareFile`, `Rect`, `ShareResult`, `ShareResultStatus`.
- **Receiving:** `ReceiveSharingIntent` with `new`, `with_backend`, `get_initial_media`, `receive` and `reset`. `SharedMedia`, `SharedMediaType`.
- **Errors:** `ShareError` (`new`, `with_status`, `kind`, `code`, `message`, `status`), `ErrorKind`.
- **Backends and tests:** `Backend`, `BackendFuture`, `ShareDone`, `MediaDone`, `FakeBackend`.
- **TSX bridge:** `NativeShare`, `NativeShareParams`, `NativeShareFile`, `NativeRect`, `NativeShareResult`, `NativeSharedMedia`.

`ShareParams` fields are `title`, `text`, `subject`, `uri`, `files`, `file_name_overrides`, `share_position_origin`, `preview_thumbnail`, `mail_to_fallback_enabled` (Linux only, on by default) and `download_fallback_enabled` (web only, on by default).

## TSX exports (`"nsh-share"`)

- **Sharing:** `Share`, built with `{ backend? }`, with `isAvailable`, `share`, `shareUri` and `shareFiles`. Types `ShareArgs`, `ShareParams`, `ShareFile`, `Rect`, `ShareResult`, `ShareResultStatus`.
- **Receiving:** `ReceiveSharingIntent` with `getInitialMedia`, `receive` and `reset`. Types `SharedMedia`, `SharedMediaType`.
- **Errors:** `ShareError`, `ShareErrorCode`, `shareError`, `asShareError`.
- **Backends:** `ShareBackend`, `Result2`, `rustBackend` (the default), `memoryBackend` with `MemoryShare` and `MemoryShareConfig`.

## Subpaths

- `nsh-share/rust`: `rustBackend`.
- `nsh-share/memory`: `memoryBackend`.

Sources: [tsx/index.ts](https://github.com/SuperNSH/share/blob/master/tsx/index.ts) and [src/lib.rs](https://github.com/SuperNSH/share/blob/master/src/lib.rs).
