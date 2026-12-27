---
title: Sharing content and files
summary: Build a share, handle the answer, and test it without a share sheet.
---

## What a share needs

A share needs non-empty text, a link (`uri`), or at least one file. Files are plain paths. A path that contains `://` or starts with `file:` is refused with `ERR_SHARE_INVALID_ARGUMENT`. Outside the web, a file that does not exist fails with `ERR_SHARE_FILE_NOT_FOUND`.

On the web the path is fetched by the page, so use a same-origin path such as `/report.pdf`. When the browser has Web Share but cannot load or share the files, they are downloaded instead. Set `downloadFallbackEnabled` to `false` to get an error. Without Web Share in a secure context, the call fails with `ERR_SHARE_NOT_AVAILABLE` and nothing is downloaded.

## Share files

```tsx
import { Share } from "nsh-share";

const share = new Share();

export function shareReport(path: string) {
  return share.shareFiles(
    [{ path, mimeType: "application/pdf" }],
    "The report",
    { x: 0, y: 0, width: 1, height: 1 },
  );
}
```

```rust
use nsh_share::{Rect, Share, ShareError, ShareFile, ShareResult};

pub async fn share_report(path: String) -> Result<ShareResult, ShareError> {
    let file = ShareFile {
        path,
        mime_type: Some("application/pdf".to_owned()),
    };
    let origin = Rect {
        x: 0.0,
        y: 0.0,
        width: 1.0,
        height: 1.0,
    };
    Share::new()
        .share_files(vec![file], Some("The report".to_owned()), Some(origin))
        .await
}
```

The third argument anchors the sheet on iPad and macOS. Pass the frame of the button that started the share.

## One sheet at a time

A second share while a sheet is up fails with `ERR_SHARE_IN_PROGRESS`.

## Error codes

| Code | Meaning |
| --- | --- |
| `ERR_SHARE_NOT_AVAILABLE` | No way to show a sheet here |
| `ERR_SHARE_INVALID_ARGUMENT` | Nothing to share, a URI used as a file path, or no anchor on iPad |
| `ERR_SHARE_IN_PROGRESS` | A sheet or a receive call is already running |
| `ERR_SHARE_NO_ACTIVITY` | No screen to show the sheet on |
| `ERR_SHARE_FILE_NOT_FOUND` | A listed file does not exist |
| `ERR_SHARE_BACKEND` | The platform service failed |

## Test without a sheet

The memory backend keeps the share open until the test answers it.

```tsx
import { Share } from "nsh-share";
import { memoryBackend } from "nsh-share/memory";

export function fakeShare() {
  const backend = memoryBackend();
  const share = new Share({ backend });
  const answer = share.share({ text: "Test" });
  backend.deliverShare({ raw: "", status: "dismissed" });
  return answer;
}
```

```rust
use std::{
    future::{Future, poll_fn},
    pin::pin,
    sync::Arc,
};

use nsh_share::{FakeBackend, Share, ShareError, ShareParams, ShareResult, ShareResultStatus};

pub async fn fake_share() -> Result<ShareResult, ShareError> {
    let backend = FakeBackend::new();
    let share = Share::with_backend(Arc::new(backend.clone()));
    let mut answer = pin!(share.share(ShareParams {
        text: Some("Test".to_owned()),
        ..ShareParams::default()
    }));
    poll_fn(|cx| {
        let poll = answer.as_mut().poll(cx);
        if backend.pending_share() {
            backend.deliver_share(Ok(ShareResult {
                raw: String::new(),
                status: ShareResultStatus::Dismissed,
            }));
        }
        poll
    })
    .await
}
```

A Rust share starts when its future is first polled, so the sample answers it after that poll.
