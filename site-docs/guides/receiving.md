---
title: Receiving shares
summary: Read what other apps share into yours on iOS and Android, and wire up the host side.
---

## The two calls

`getInitialMedia` returns what launched the app, or an empty list. `receive` waits for the next item. It takes one waiter at a time, so call it again after each item.

```tsx
import { ReceiveSharingIntent, type SharedMedia } from "nsh-share";

const receive = new ReceiveSharingIntent();

export async function watchShares(handle: (media: SharedMedia) => void) {
  try {
    (await receive.getInitialMedia()).forEach(handle);
    for (;;) handle(await receive.receive());
  } catch (error: unknown) {
    return error;
  }
}
```

```rust
use nsh_share::{ReceiveSharingIntent, ShareError, SharedMedia};

pub async fn watch_shares(handle: impl Fn(SharedMedia)) -> Result<(), ShareError> {
    let receive = ReceiveSharingIntent::new();
    for media in receive.get_initial_media().await? {
        handle(media);
    }
    loop {
        handle(receive.receive().await?);
    }
}
```

On macOS, Windows, Linux and the web, `receive` fails with `ERR_SHARE_NOT_AVAILABLE` and the initial list is empty.

Each item has a `path`, a `kind` (`image`, `video`, `text`, `file` or `url`), and optional `thumbnail`, `duration`, `mimeType` and `message`. `reset` clears the initial list.

## Android

List the types your app accepts under `fileTypes` in `nsh.json`. When NSH packages the app, it adds `SEND` and `SEND_MULTIPLE` intent filters for their `mimeTypes`.

```json
{
  "fileTypes": [
    { "name": "Images", "extensions": ["png", "jpg"], "mimeTypes": ["image/png", "image/jpeg"] },
    { "name": "Text", "extensions": ["txt"], "mimeTypes": ["text/plain"] }
  ]
}
```

Each entry needs a `name` and `extensions`. The same list also tells desktop systems that your app opens these files. See the [NSH docs](https://nsh.dev).

The crate only reads the activity's current intent (`getIntent()`). A share that arrives while the app is running reaches `receive` only if the activity passes the new intent to `setIntent`. Without that, expect only the share that launched the app.

## iOS

You write and build the share extension. List the built `.appex` under `ios.extensions` in `nsh.json`, and NSH copies it into the app and signs it. Paths are relative to `nsh.json`, and `simulatorPath` is the simulator build.

```json
{
  "ios": {
    "entitlements": {
      "com.apple.security.application-groups": ["group.com.example.app"]
    },
    "extensions": [
      {
        "path": "ios/device/Share.appex",
        "simulatorPath": "ios/simulator/Share.appex",
        "entitlements": {
          "com.apple.security.application-groups": ["group.com.example.app"]
        }
      }
    ]
  }
}
```

Replace `com.example.app` with your app's `id`. On a device, the provisioning profiles must grant the App Group. See the [NSH docs](https://nsh.dev) for signing.

The crate reads what the extension leaves in the App Group's `UserDefaults`.

- The group is the `AppGroupId` value in `Info.plist`, or `group.` followed by the bundle id.
- The key `ShareKey` holds an array of dictionaries. Each has `path`, and optionally `type`, `thumbnail`, `duration`, `mimeType` and `message`.
- The key `ShareMessageKey` holds a message used for entries that have none.

The crate removes both keys after reading them. While the app runs, it reads them again each time the app becomes active, once `receive` has been called.
