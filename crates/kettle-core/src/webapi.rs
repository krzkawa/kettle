//! Calls to Steam's public web API, which speaks protobuf over HTTPS.

use anyhow::{Result, bail};
use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use protobuf::Message;
use reqwest::{Client, RequestBuilder};

const API: &str = "https://api.steampowered.com";

/// Steam answered, but with a failure code.
#[derive(Debug)]
pub struct Refused(pub i32);

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Steam refused the request (code {})", self.0)
    }
}

impl std::error::Error for Refused {}

pub async fn get<R: Message>(http: &Client, method: &str, request: impl Message) -> Result<R> {
    let encoded = BASE64_STANDARD.encode(request.write_to_bytes()?);
    send(
        http.get(format!("{API}/{method}/v1/"))
            .query(&[("input_protobuf_encoded", encoded)]),
    )
    .await
}

pub async fn post<R: Message>(http: &Client, method: &str, request: impl Message) -> Result<R> {
    let encoded = BASE64_STANDARD.encode(request.write_to_bytes()?);
    send(
        http.post(format!("{API}/{method}/v1/"))
            .form(&[("input_protobuf_encoded", encoded)]),
    )
    .await
}

async fn send<R: Message>(request: RequestBuilder) -> Result<R> {
    let response = request.send().await.map_err(reqwest::Error::without_url)?;
    let status = response.status();
    let result = response
        .headers()
        .get("x-eresult")
        .and_then(|v| v.to_str().ok()?.parse::<i32>().ok());
    if let Some(code) = result.filter(|code| *code != 1) {
        return Err(Refused(code).into());
    }
    if !status.is_success() {
        bail!("Steam answered with {status}");
    }
    Ok(R::parse_from_bytes(&response.bytes().await?)?)
}
