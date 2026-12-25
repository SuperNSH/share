# nsh-share

Outbound share of text, URLs, files and images, and inbound share into the app, for [Native Shell](https://nsh.dev) apps in Rust and in TSX. The outbound names follow Flutter's [`share_plus`](https://pub.dev/packages/share_plus); the inbound design follows [`receive_sharing_intent`](https://pub.dev/packages/receive_sharing_intent). Behavior mirrors those references with stable error codes.

What it does:

- Shows the platform share sheet for text, a URI or staged files, and resolves with `success`, `dismissed` or `unavailable`.
- Receives media shared into the app, including the cold-start item that launched it, and the next item while the app runs.
- Runs one share sheet and one receive listener at a time. A second call fails with `ERR_SHARE_IN_PROGRESS` instead of stacking sheets.
- Reports failures with stable codes such as `ERR_SHARE_FILE_NOT_FOUND` or `ERR_SHARE_NO_ACTIVITY`.
- Exposes the native `NativeShare` class through `#[native_module("nsh-share/native")]`, with `Share`, `ReceiveSharingIntent`, `rustBackend` and `memoryBackend` in TSX.

`docs/parity.md` maps every reference API to what it does here. `docs/decisions.md` records why each choice was made.

## Install

In the app's directory:

```sh
nsh add nsh-share
```

Needs NSH 0.11.0 or later.

The TSX imports are `nsh-share`, `nsh-share/rust` and `nsh-share/memory`.

## Try the demo

The demo in `examples/demo` shares text, a link and a file, and receives items, through the memory backend. No sheet or share intent leaves the app. Open it on the web at https://supernsh.github.io/share/, or download a build of the latest `master`:

| Platform | Download |
|---|---|
| macOS (Apple silicon) | [share-demo-macos-arm64.zip](https://github.com/SuperNSH/share/releases/latest/download/share-demo-macos-arm64.zip) |
| macOS (Intel) | [share-demo-macos-x86_64.zip](https://github.com/SuperNSH/share/releases/latest/download/share-demo-macos-x86_64.zip) |
| Linux x86_64 | [share-demo-linux-x86_64.tar.gz](https://github.com/SuperNSH/share/releases/latest/download/share-demo-linux-x86_64.tar.gz) |
| Linux arm64 | [share-demo-linux-arm64.tar.gz](https://github.com/SuperNSH/share/releases/latest/download/share-demo-linux-arm64.tar.gz) |
| Windows x86_64 | [share-demo-windows-x86_64.zip](https://github.com/SuperNSH/share/releases/latest/download/share-demo-windows-x86_64.zip) |
| Windows arm64 | [share-demo-windows-arm64.zip](https://github.com/SuperNSH/share/releases/latest/download/share-demo-windows-arm64.zip) |
| iOS simulator | [share-demo-ios-simulator.zip](https://github.com/SuperNSH/share/releases/latest/download/share-demo-ios-simulator.zip) |
| Android (arm64) | [share-demo-android.apk](https://github.com/SuperNSH/share/releases/latest/download/share-demo-android.apk) |
| Web (static site) | [share-demo-web.tar.gz](https://github.com/SuperNSH/share/releases/latest/download/share-demo-web.tar.gz) |

- **macOS:** the app is signed ad hoc, not notarized, and needs macOS 14 or later. Clear the browser quarantine before opening it: `xattr -dr com.apple.quarantine <the unzipped .app>`.
- **iOS simulator:** an arm64 simulator build, so it needs Xcode with an iOS simulator runtime on an Apple silicon Mac. Unzip and install it on a booted simulator with `xcrun simctl install booted <the unzipped .app>`, or drag the `.app` onto the simulator window.

## Install and use it in Rust

Add the crate to `Cargo.toml`:

```toml
[dependencies]
nsh-share = "0.4"
```

```rust
use nsh_share::{ReceiveSharingIntent, Share, ShareParams};

let share = Share::new();
let result = share
    .share(ShareParams {
        text: Some("Look at this".to_owned()),
        ..ShareParams::default()
    })
    .await?;
println!("{}", result.status.as_str());

let receive = ReceiveSharingIntent::new();
for media in receive.get_initial_media().await? {
    println!("{}: {}", media.kind.as_str(), media.path);
}
```

## Install and use it in TSX

After `nsh add nsh-share`, import as below. From a local checkout instead, add a path dependency in the app's `nsh.json`:

```json
{
  "name": "My app",
  "id": "com.example.app",
  "version": "0.1.0",
  "build": 1,
  "entry": "App.tsx",
  "dependencies": {
    "nsh-share": { "path": "path/to/share" }
  }
}
```

```tsx
import { ReceiveSharingIntent, Share } from "nsh-share";
import { rustBackend } from "nsh-share/rust";

const share = new Share({ backend: rustBackend() });
const result = await share.share({ text: "Look at this" });

const receive = new ReceiveSharingIntent({ backend: rustBackend() });
const initial = await receive.getInitialMedia();
const next = await receive.receive();
```

`examples/demo` is a complete app over the memory backend. `examples/tsx-app` holds the TSX example and `nsh test` suite, and `examples/rust-app` holds the Rust example and headless test.

## Platforms

Outbound share runs on iOS, macOS, Android, Windows, Linux and the web. A target without a bridge answers `ERR_SHARE_NOT_AVAILABLE`. Inbound share exists on iOS and Android only, and needs the app's own share extension or `ACTION_SEND` intent filters; the crate reads what the host delivers. The bridges compile in CI but have not run on a real device or browser, so runtime behavior is unverified.

## Layout

- `src/`: the Rust crate and native module — the facade in `share.rs` and `receive.rs`, error model, fake backend, native bindings, and platform bridges under `src/platform/`.
- `tsx/`: the TypeScript module (`index.ts`, `share.ts`, `receive.ts`, `errors.ts`, `options.ts`, `backend.ts`, `memory.ts`, `rust.ts`).
- `tests/`: Rust integration tests (`share.rs`, `receive.rs`, `errors.rs`).
- `examples/demo/`: NSH demo app packaged for all nine targets.
- `examples/tsx-app/`: TSX example and pure `nsh test` suite.
- `examples/rust-app/`: Rust example and `nsh_testing::Headless` test.
- `docs/`: `brief.md`, `goals.md`, `decisions.md`, `parity.md`.

## What CI does, and what it does not

CI runs on every push to `master` and on pull requests:

- **Format**: `cargo fmt --all -- --check` for the root crate and `examples/rust-app`.
- **Rust** on Linux, macOS and Windows: Clippy with `-D warnings` over all targets and the test suite for `nsh-share` and `examples/rust-app`.
- **Package**: `scripts/publish-crates.sh verify` and `scripts/check-nsh-add.sh`, which installs the packaged `.crate` into a fresh TSX app with `nsh add --path` and builds it.
- **Cross-check** for iOS, the iOS simulator, Android and wasm: Clippy for each target, which compiles each platform's code. The two iOS targets run in the macOS leg of the Rust job.
- **TypeScript**: `nsh check`, `nsh build` with no warnings, and `nsh test` in `examples/tsx-app`, plus `nsh check` in `examples/demo`.
- **Demo**, on `master` only (or manual dispatch with `demo: true`): NSH 0.11.0 is installed with its official installer, `examples/demo` is packaged for macOS, Linux and Windows (x86_64 and arm64), the iOS simulator, Android and web, and the `latest` release is replaced with those nine builds.
- **Pages**, on `master` only: the demo's web build is deployed to GitHub Pages at https://supernsh.github.io/share/.

No bridge has run on a real device, browser or desktop session in CI: runtime behavior of the platform share sheets and intents stays unverified on real hardware. [docs/parity.md](docs/parity.md) tracks the evidence.

## Development

Nothing builds on a developer's machine. Compile, test and package in CI, and read the results with `gh run`. `cargo fmt` is the only local command the repo expects.

## License

MIT, as in [LICENSE](LICENSE).
