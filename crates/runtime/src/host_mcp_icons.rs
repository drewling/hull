//! A host MCP server's own icon, loaded for the Settings list.

use std::time::Duration;

use base64::Engine as _;
use hull_mcp::{Icon, IconTheme};

use crate::web_fetch::network::{pinned_https_client, resolve_global_host};
use crate::{Runtime, RuntimeError};

const MAX_ICON_BYTES: usize = 256 * 1024;
const ICON_DEADLINE: Duration = Duration::from_secs(5);

/// One server's icon for light and dark backgrounds, as image bytes the caller must check.
pub struct HostMcpIcon {
    pub server: String,
    pub light: Vec<u8>,
    pub dark: Vec<u8>,
}

impl Runtime {
    /// The icons connected host servers declare, as an embedded image or a public HTTPS address.
    /// A server whose icon cannot be loaded is left out.
    ///
    /// # Errors
    /// Returns an error if Runtime is shutting down or the session list is unavailable.
    pub async fn host_mcp_icons(&self) -> Result<Vec<HostMcpIcon>, RuntimeError> {
        let _operation = self.begin_public_operation()?;
        let declared: Vec<_> = self
            .inner
            .host_mcp
            .read()
            .map_err(|_| RuntimeError::StoreWorkerFailed)?
            .sessions
            .iter()
            .filter(|session| !session.icons().is_empty())
            .map(|session| (session.key().server().to_owned(), session.icons().to_vec()))
            .collect();
        let loads = declared.into_iter().map(|(server, icons)| async move {
            let light = pick(&icons, IconTheme::Light)?;
            let dark = pick(&icons, IconTheme::Dark)?;
            let light_bytes = load(&light.src).await?;
            let dark_bytes = if dark.src == light.src {
                light_bytes.clone()
            } else {
                load(&dark.src).await?
            };
            Some(HostMcpIcon {
                server,
                light: light_bytes,
                dark: dark_bytes,
            })
        });
        Ok(futures_util::future::join_all(loads)
            .await
            .into_iter()
            .flatten()
            .collect())
    }
}

/// The icon drawn for this background, else one for any background, else the first.
fn pick(icons: &[Icon], theme: IconTheme) -> Option<&Icon> {
    icons
        .iter()
        .find(|icon| icon.theme == Some(theme.clone()))
        .or_else(|| icons.iter().find(|icon| icon.theme.is_none()))
        .or_else(|| icons.first())
}

/// The server chose `source`, so only an inline image or a public HTTPS host is read.
async fn load(source: &str) -> Option<Vec<u8>> {
    if let Some(data) = source.strip_prefix("data:") {
        let (_, encoded) = data.split_once(";base64,")?;
        if encoded.len() > MAX_ICON_BYTES / 3 * 4 + 4 {
            return None;
        }
        return base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .ok();
    }
    let url = reqwest::Url::parse(source).ok().filter(|url| {
        url.scheme() == "https" && url.username().is_empty() && url.password().is_none()
    })?;
    tokio::time::timeout(ICON_DEADLINE, fetch(url)).await.ok()?
}

async fn fetch(url: reqwest::Url) -> Option<Vec<u8>> {
    let host = url.host_str()?.to_owned();
    let addresses = resolve_global_host(&host).await.ok()?;
    let client = pinned_https_client(&host, &addresses).ok()?;
    let mut response = client.get(url).send().await.ok()?;
    if !response.status().is_success() {
        return None;
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        body.extend_from_slice(&chunk);
        if body.len() > MAX_ICON_BYTES {
            return None;
        }
    }
    Some(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_server_chosen_address_is_only_read_when_inline_or_public() {
        assert_eq!(
            load("data:image/png;base64,aGk=").await,
            Some(b"hi".to_vec())
        );
        for source in [
            "file:///etc/hosts",
            "http://example.com/icon.png",
            "https://127.0.0.1/icon.png",
            "https://user:secret@example.com/icon.png",
        ] {
            assert_eq!(load(source).await, None, "{source}");
        }
    }
}
