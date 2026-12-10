use anyhow::{Context, Result};

pub enum RemoteMedia {
    Image(image::DynamicImage),
    Video,
}

pub fn fetch_remote_media(url: &str, repo_context: Option<(&str, &str)>) -> Result<RemoteMedia> {
    match rui_core::github::client::fetch_remote_media(url, repo_context)? {
        rui_core::github::client::RemoteMedia::Image(bytes) => Ok(RemoteMedia::Image(
            mat::image::decode_image(&bytes).context("Failed to decode remote image")?,
        )),
        rui_core::github::client::RemoteMedia::Video => Ok(RemoteMedia::Video),
    }
}
