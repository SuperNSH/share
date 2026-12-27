use nsh_share::{Share, ShareError, ShareParams, ShareResultStatus};

pub async fn send() -> Result<ShareResultStatus, ShareError> {
    let params = ShareParams {
        text: Some("Look at this".to_owned()),
        ..ShareParams::default()
    };
    Ok(Share::new().share(params).await?.status)
}
