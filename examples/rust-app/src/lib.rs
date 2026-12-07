use std::sync::Arc;

use nsh_base::theme;
use nsh_core::element::desktop::window;
use nsh_core::prelude::*;
use nsh_share::{
    FakeBackend, ReceiveSharingIntent, Share, ShareParams, ShareResult, ShareResultStatus,
    SharedMedia, SharedMediaType,
};

#[native_module("rust-app/native")]
fn native(registry: &mut Registry) {
    registry.register::<App>();
}

#[component]
pub fn App() -> impl IntoElement {
    let fake = FakeBackend::new();
    let share = Share::with_backend(Arc::new(fake.clone()));
    let receive = ReceiveSharingIntent::with_backend(Arc::new(fake.clone()));
    window()
        .id("main")
        .content(move || screen(fake.clone(), share.clone(), receive.clone()))
}

pub fn screen(fake: FakeBackend, share: Share, receive: ReceiveSharingIntent) -> impl IntoElement {
    let owner = Owner::current();
    let status = signal("ready".to_owned());
    let share_task = stored(None::<Spawned<()>>);
    let receive_task = stored(None::<Spawned<()>>);

    let on_share = {
        let share = share.clone();
        move || {
            let share = share.clone();
            let task = owner.run(|| {
                spawn(async move {
                    status.set("sharing".to_owned());
                    let params = ShareParams {
                        text: Some("Shared from nsh-share".to_owned()),
                        ..ShareParams::default()
                    };
                    match share.share(params).await {
                        Ok(result) => status.set(format!("share {}", result.status.as_str())),
                        Err(error) => status.set(error.code().to_owned()),
                    }
                })
            });
            drop(share_task.replace(Some(task)));
        }
    };

    let on_dismiss = {
        let fake = fake.clone();
        move || {
            let answer = Ok(ShareResult {
                raw: String::new(),
                status: ShareResultStatus::Dismissed,
            });
            if !fake.deliver_share(answer) {
                status.set("no sheet is up".to_owned());
            }
        }
    };

    let on_receive = {
        let receive = receive.clone();
        move || {
            let receive = receive.clone();
            let task = owner.run(|| {
                spawn(async move {
                    status.set("waiting for a share".to_owned());
                    match receive.receive().await {
                        Ok(media) => status.set(format!("received {}", media.kind.as_str())),
                        Err(error) => status.set(error.code().to_owned()),
                    }
                })
            });
            drop(receive_task.replace(Some(task)));
        }
    };

    let on_deliver = {
        let fake = fake.clone();
        move || {
            let media = SharedMedia {
                path: "/tmp/inbox/photo.png".to_owned(),
                thumbnail: None,
                duration: None,
                kind: SharedMediaType::Image,
                mime_type: Some("image/png".to_owned()),
                message: None,
            };
            if !fake.deliver_media(Ok(media)) {
                status.set("no listener is waiting".to_owned());
            }
        }
    };

    view()
        .flex_1()
        .items_center()
        .justify_center()
        .gap_6()
        .bg(move || theme().background)
        .text_color(move || theme().foreground)
        .child(text("nsh-share"))
        .child(text(move || status.get()))
        .child(button("share", "Share text", on_share))
        .child(button("dismiss", "Dismiss sheet", on_dismiss))
        .child(button("receive", "Receive a share", on_receive))
        .child(button("deliver", "Deliver a share", on_deliver))
}

fn button(
    id: &'static str,
    label: &'static str,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    view()
        .test_id(id)
        .role(AccessibilityRole::Button)
        .label(label)
        .on_press(on_press)
        .child(text(label))
}
