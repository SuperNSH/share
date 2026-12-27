---
title: Overview & Installation
summary: Share text, links and files out of a Native Shell app, and receive shares on iOS and Android.
---

## What it is

`nsh-share` does two things. It hands text, a link or files to the platform's share sheet, and on iOS and Android it reads what other apps share into yours. The outbound names follow Flutter's `share_plus`. The inbound design follows `receive_sharing_intent`.

A share resolves with a status of `success`, `dismissed` or `unavailable`, or fails with a stable error code. Dismissing the sheet is a result, not an error.

## Installation

For a TSX app:

```bash
nsh add nsh-share
```

For a Rust app:

```bash
cargo add nsh-share
```

TSX imports come from `nsh-share`, `nsh-share/rust` and `nsh-share/memory`.

## Quick start

```tsx
import { signal, Text, View } from "nsh";
import { asShareError, Share } from "nsh-share";

const share = new Share();
const status = signal("ready");

export function ShareButton() {
  const send = () => {
    share.share({ text: "Look at this" }).then(
      (result) => status.set(result.status),
      (error: unknown) => status.set(asShareError(error).code),
    );
  };

  return (
    <View class="flex-1 gap-3 p-4">
      <Text>{status()}</Text>
      <Text role="button" onPress={send}>Share</Text>
    </View>
  );
}
```

```rust
use nsh_share::{Share, ShareError, ShareParams, ShareResultStatus};

pub async fn send() -> Result<ShareResultStatus, ShareError> {
    let params = ShareParams {
        text: Some("Look at this".to_owned()),
        ..ShareParams::default()
    };
    Ok(Share::new().share(params).await?.status)
}
```

## Platform support

| Platform | Share through | Status you get back | Receive |
| --- | --- | --- | --- |
| iOS | `UIActivityViewController` | `success` or `dismissed` | Yes, needs a share extension |
| macOS | `NSSharingServicePicker` | `success` or `dismissed` | No |
| Android | System chooser | Always `unavailable` | Yes, needs `fileTypes` in `nsh.json` |
| Windows | Windows share UI | `success` or `dismissed` | No |
| Web | Web Share API in a secure context | `success`, `dismissed`, or `unavailable` after a download | No |
| Linux | A `mailto:` link opened with `xdg-open` | `unavailable` | No |

## Limits

- Send text or a link, not both, if you need the same result everywhere. Android and Windows drop the text when a link is set. On Android with files, the link is the one dropped.
- On Linux there is no share sheet. Files are not attached, and a share with only files fails with `ERR_SHARE_NOT_AVAILABLE`.
- On Android, a share that arrives while the app is running may not reach `receive`. See [Receiving shares](/share/latest/docs/guides/receiving/).
- On iPad, `sharePositionOrigin` is required. Without it the call fails with `ERR_SHARE_INVALID_ARGUMENT`.
- `previewThumbnail` is accepted and no platform reads it.
- The platform code compiles in CI but has not run on a real device or browser.

See the [parity notes](https://github.com/SuperNSH/share/blob/master/docs/parity.md) for the mapping to the reference libraries.
