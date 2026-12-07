use std::sync::OnceLock;

use nsh_core::prelude::*;
use nsh_engine::{Clock, EngineConfig, Root};
use nsh_share::{FakeBackend, ReceiveSharingIntent, Share};
use nsh_testing::Headless;

static FAKE: OnceLock<FakeBackend> = OnceLock::new();

fn fake() -> FakeBackend {
    FAKE.get_or_init(FakeBackend::new).clone()
}

#[component]
pub fn TestApp() -> impl IntoElement {
    rust_app::screen(
        fake(),
        Share::with_backend(std::sync::Arc::new(fake())),
        ReceiveSharingIntent::with_backend(std::sync::Arc::new(fake())),
    )
}

#[test]
fn shares_and_receives_with_the_fake_backend() -> Result<(), String> {
    let backend = fake();
    let config = EngineConfig {
        clock: Clock::manual(std::time::SystemTime::UNIX_EPOCH),
        ..EngineConfig::new(Root::of::<TestApp>())
    };
    let mut app = Headless::start(config).map_err(|e| format!("the engine did not start: {e}"))?;
    app.wait_for("ready")?;

    app.press("id:share").map_err(|e| e.to_string())?;
    app.wait_for("sharing")?;
    app.press("id:dismiss").map_err(|e| e.to_string())?;
    app.wait_for("share dismissed")?;
    assert_eq!(backend.shares_started(), 1);

    app.press("id:receive").map_err(|e| e.to_string())?;
    app.wait_for("waiting for a share")?;
    app.press("id:deliver").map_err(|e| e.to_string())?;
    app.wait_for("received image")?;
    assert_eq!(backend.listens_started(), 1);
    Ok(())
}
