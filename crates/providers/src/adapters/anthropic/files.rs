//! Claude keeps a chat's images and PDFs as files, so a request names each one instead of
//! carrying it again. A file is uploaded once and expires a day later.

use super::{AnthropicAdapter, OAUTH_BETA_HEADERS};
use crate::{FailureKind, ProviderError, adapters::Secret, adapters::shared};
use base64::Engine as _;
use futures_util::{StreamExt as _, TryStreamExt as _};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use std::{
    collections::HashMap,
    sync::{Mutex, PoisonError},
    time::{Duration, SystemTime},
};
use tokio_util::sync::CancellationToken;

const LIFETIME: Duration = Duration::from_secs(24 * 60 * 60);
/// A file is not named in its last hour, so it cannot expire under a request.
const REUSED_FOR: Duration = Duration::from_secs(23 * 60 * 60);
const PARALLEL_UPLOADS: usize = 4;

/// The digest of an attachment's base64 text.
type Digest256 = [u8; 32];

/// Files this adapter has uploaded, by content.
#[derive(Default)]
pub(super) struct UploadedFiles(Mutex<HashMap<Digest256, (String, SystemTime)>>);

impl UploadedFiles {
    fn get(&self, digest: &Digest256) -> Option<String> {
        let files = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let (id, uploaded) = files.get(digest)?;
        (uploaded.elapsed().ok()? < REUSED_FOR).then(|| id.clone())
    }

    fn insert(&self, digest: Digest256, id: String) {
        let mut files = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        files.retain(|_, (_, uploaded)| uploaded.elapsed().is_ok_and(|age| age < REUSED_FOR));
        files.insert(digest, (id, SystemTime::now()));
    }

    /// A file deleted early, or uploaded under another account, is forgotten and the request
    /// retried, which uploads it again. Any other error passes through.
    pub(super) fn forget_missing(&self, error: ProviderError) -> ProviderError {
        let ProviderError::HttpResponse {
            status: 404,
            message: Some(message),
            ..
        } = &error
        else {
            return error;
        };
        if !message.contains("file_") {
            return error;
        }
        let mut files = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        files.retain(|_, (id, _)| !message.contains(id.as_str()));
        ProviderError::with_source(FailureKind::Transient, error)
    }
}

/// The inline images and documents of a request, including those inside tool results.
fn inline_sources(body: &mut Value) -> Vec<&mut Value> {
    let mut blocks = Vec::new();
    let messages = body.get_mut("messages").and_then(Value::as_array_mut);
    for message in messages.into_iter().flatten() {
        let content = message.get_mut("content").and_then(Value::as_array_mut);
        for block in content.into_iter().flatten() {
            if block["type"] == "tool_result" {
                let content = block.get_mut("content").and_then(Value::as_array_mut);
                blocks.extend(content.into_iter().flatten());
            } else {
                blocks.push(block);
            }
        }
    }
    blocks
        .into_iter()
        .filter_map(|block| block.get_mut("source"))
        .filter(|source| source["type"] == "base64")
        .collect()
}

fn digest(source: &Value) -> Digest256 {
    Sha256::digest(source["data"].as_str().unwrap_or_default()).into()
}

impl AnthropicAdapter {
    /// Replaces the request's inline attachments with file references, uploading the ones not
    /// yet sent.
    pub(super) async fn name_files(
        &self,
        body: &mut Value,
        secret: &Secret,
        cancellation: &CancellationToken,
    ) -> Result<(), ProviderError> {
        let mut sources = inline_sources(body);
        let digests: Vec<_> = sources.iter().map(|source| digest(source)).collect();
        // This request keeps its own IDs: another chat may forget a shared one meanwhile.
        let mut named = HashMap::new();
        let mut missing: HashMap<Digest256, &Value> = HashMap::new();
        for (digest, source) in digests.iter().zip(&sources) {
            match self.files.get(digest) {
                Some(id) => {
                    named.insert(*digest, id);
                }
                None => {
                    missing.insert(*digest, source);
                }
            }
        }
        // Made before the stream, which cannot prove a closure over borrowed sources is `Send`.
        let uploads: Vec<_> = missing
            .into_iter()
            .map(|(digest, source)| async move {
                let id = self.upload(source, secret, cancellation).await?;
                self.files.insert(digest, id.clone());
                Ok::<_, ProviderError>((digest, id))
            })
            .collect();
        let uploaded: Vec<(Digest256, String)> = futures_util::stream::iter(uploads)
            .buffer_unordered(PARALLEL_UPLOADS)
            .try_collect()
            .await?;
        named.extend(uploaded);
        for (digest, source) in digests.iter().zip(&mut sources) {
            let id = named.get(digest).ok_or(ProviderError::InvalidRequest)?;
            **source = json!({"type":"file", "file_id":id});
        }
        Ok(())
    }

    async fn upload(
        &self,
        source: &Value,
        secret: &Secret,
        cancellation: &CancellationToken,
    ) -> Result<String, ProviderError> {
        let media_type = source["media_type"].as_str().unwrap_or_default();
        let extension = media_type.rsplit('/').next().unwrap_or("bin");
        let boundary = format!("hull-{:032x}", uuid::Uuid::now_v7().as_u128());
        let mut form = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"expires_in_seconds\"\r\n\r\n{}\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"attachment.{extension}\"\r\nContent-Type: {media_type}\r\n\r\n",
            LIFETIME.as_secs()
        )
        .into_bytes();
        base64::engine::general_purpose::STANDARD
            .decode_vec(source["data"].as_str().unwrap_or_default(), &mut form)
            .map_err(|_| ProviderError::InvalidRequest)?;
        form.extend(format!("\r\n--{boundary}--\r\n").into_bytes());

        let request = self
            .client
            .get()?
            .post(Self::endpoint_url(&self.base_url, "files", false))
            .header("anthropic-version", "2023-06-01")
            .header(
                "content-type",
                format!("multipart/form-data; boundary={boundary}"),
            )
            .header("authorization", format!("Bearer {}", secret.expose()))
            .header("anthropic-beta", OAUTH_BETA_HEADERS);
        let response =
            shared::send_upload(request, form, || self.client.renew(), cancellation).await?;
        // The sign-in works for messages, so do not send the person to check it.
        if response.status() == reqwest::StatusCode::FORBIDDEN {
            return Err(ProviderError::HttpResponse {
                status: 403,
                message: Some(
                    "Claude would not accept this chat's images or PDFs as files on this account."
                        .to_owned(),
                ),
                source: Box::new(ProviderError::InvalidRequest),
            });
        }
        let response =
            shared::checked_response(response, cancellation, Some(secret.expose())).await?;
        let reply = tokio::select! {
            () = cancellation.cancelled() => return Err(ProviderError::Cancelled),
            reply = response.bytes() => reply
                .map_err(|source| ProviderError::with_source(FailureKind::Transient, source))?,
        };
        serde_json::from_slice::<Value>(&reply)
            .ok()
            .and_then(|reply| reply["id"].as_str().map(str::to_owned))
            .ok_or_else(|| {
                ProviderError::with_source(
                    FailureKind::Transient,
                    std::io::Error::other("the file upload reply had no id"),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CredentialRef, ProviderId, adapters::CredentialSource};
    use std::{
        io::{BufRead as _, BufReader, Read as _, Write as _},
        net::TcpListener,
        sync::Arc,
    };

    struct Key;

    impl CredentialSource for Key {
        fn resolve(&self, _: &CredentialRef) -> Result<Secret, crate::adapters::AuthError> {
            Ok(Secret::new("fixture-key"))
        }
    }

    #[tokio::test]
    async fn each_attachment_is_uploaded_once_and_then_only_named() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind fixture");
        let endpoint = format!("http://{}", listener.local_addr().expect("address"));
        // Three uploads are expected in all: two distinct images, then one forgotten one again.
        let server = std::thread::spawn(move || {
            for upload in 0..3 {
                let (socket, _) = listener.accept().expect("accept");
                let mut reader = BufReader::new(socket);
                let mut length = 0;
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).expect("header");
                    let line = line.to_ascii_lowercase();
                    if let Some(value) = line.strip_prefix("content-length:") {
                        length = value.trim().parse().expect("length");
                    }
                    if line == "\r\n" {
                        break;
                    }
                }
                let mut body = vec![0; length];
                reader.read_exact(&mut body).expect("body");
                // The file goes up as its bytes, not as the request's base64.
                let body = String::from_utf8_lossy(&body);
                assert!(body.contains("\r\n\r\nhi\r\n--") || body.contains("\r\n\r\nyo\r\n--"));
                let reply = format!(r#"{{"id":"file_{upload}"}}"#);
                write!(
                    reader.get_mut(),
                    "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{reply}",
                    reply.len()
                )
                .expect("reply");
            }
        });
        let adapter = AnthropicAdapter::new(ProviderId::from("anthropic"), endpoint, Arc::new(Key));
        let image = |data: &str| json!({"type":"image", "source":{"type":"base64", "media_type":"image/png", "data":data}});
        let request = json!({"messages":[
            {"role":"user", "content":[image("aGk="), image("aGk=")]},
            {"role":"user", "content":[{"type":"tool_result", "content":[image("eW8=")]}]},
        ]});
        let secret = Secret::new("fixture-key");
        let cancellation = CancellationToken::new();
        let send = async || {
            let mut body = request.clone();
            adapter
                .name_files(&mut body, &secret, &cancellation)
                .await
                .expect("named");
            body
        };

        let first = send().await;
        assert!(!first.to_string().contains("base64"));
        assert_eq!(
            first["messages"][0]["content"][0],
            first["messages"][0]["content"][1]
        );
        assert_eq!(send().await, first);

        let gone = first["messages"][0]["content"][0]["source"]["file_id"]
            .as_str()
            .expect("file id");
        let error = adapter.files.forget_missing(ProviderError::HttpResponse {
            status: 404,
            message: Some(format!("File `{gone}` not found.")),
            source: Box::new(ProviderError::InvalidRequest),
        });
        assert_eq!(error.failure_kind(), FailureKind::Transient);
        assert_ne!(send().await, first);
        server.join().expect("exactly three uploads");
    }
}
