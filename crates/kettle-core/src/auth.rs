//! Signing in: QR code or password, with every Steam Guard method.
//!
//! The password is encrypted with a one-time key from Steam before it leaves
//! the machine and is never stored. Only the resulting refresh token is.

use crate::webapi;
use anyhow::{Context, Result, anyhow, bail};
use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use num_bigint_dig::BigUint;
use protobuf::{EnumOrUnknown, Message, MessageField};
use reqwest::Client;
use rsa::{Pkcs1v15Encrypt, RsaPublicKey};
use serde::{Deserialize, Serialize};
use std::time::Duration;
use steam_vent_proto_steam::steammessages_auth_steamclient::*;

const SERVICE: &str = "IAuthenticationService";
/// How long to keep a sign-in open while waiting for approval.
const SIGN_IN_WINDOW: Duration = Duration::from_secs(5 * 60);

/// What is needed to sign in again without a password.
#[derive(Clone, Serialize, Deserialize)]
pub struct Credentials {
    pub account: String,
    pub refresh_token: String,
}

impl std::fmt::Debug for Credentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Credentials").finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Guard {
    EmailCode,
    AppCode,
    /// Approve the sign-in in the Steam mobile app.
    AppApproval,
    /// Follow the link in an email.
    EmailApproval,
}

impl Guard {
    pub fn needs_code(self) -> bool {
        matches!(self, Guard::EmailCode | Guard::AppCode)
    }

    fn from_proto(kind: EAuthSessionGuardType) -> Option<Self> {
        match kind {
            EAuthSessionGuardType::k_EAuthSessionGuardType_EmailCode => Some(Guard::EmailCode),
            EAuthSessionGuardType::k_EAuthSessionGuardType_DeviceCode => Some(Guard::AppCode),
            EAuthSessionGuardType::k_EAuthSessionGuardType_DeviceConfirmation => {
                Some(Guard::AppApproval)
            }
            EAuthSessionGuardType::k_EAuthSessionGuardType_EmailConfirmation => {
                Some(Guard::EmailApproval)
            }
            _ => None,
        }
    }
}

/// A sign-in that Steam has accepted but not yet approved.
#[derive(Clone)]
pub struct PendingSignIn {
    http: Client,
    client_id: u64,
    request_id: Vec<u8>,
    interval: Duration,
    steam_id: Option<u64>,
    pub guards: Vec<Guard>,
    /// The link to show as a QR code. Steam replaces it regularly.
    pub qr_link: Option<String>,
}

pub enum Progress {
    Waiting,
    /// The QR link changed.
    NewQrLink(String),
    Done(Credentials),
}

pub async fn begin_qr(http: &Client) -> Result<PendingSignIn> {
    let request = CAuthentication_BeginAuthSessionViaQR_Request {
        device_friendly_name: Some(device_name()),
        platform_type: Some(EnumOrUnknown::new(
            EAuthTokenPlatformType::k_EAuthTokenPlatformType_SteamClient,
        )),
        device_details: MessageField::some(device_details()),
        website_id: Some("Client".into()),
        ..Default::default()
    };
    let response: CAuthentication_BeginAuthSessionViaQR_Response =
        call(http, "BeginAuthSessionViaQR", request).await?;
    let link = response.challenge_url().to_owned();
    if link.is_empty() {
        bail!("Steam did not return a QR code");
    }
    Ok(PendingSignIn {
        http: http.clone(),
        client_id: response.client_id(),
        request_id: response.request_id().to_vec(),
        interval: interval(response.interval()),
        steam_id: None,
        guards: vec![Guard::AppApproval],
        qr_link: Some(link),
    })
}

pub async fn begin_password(http: &Client, account: &str, password: &str) -> Result<PendingSignIn> {
    let key: CAuthentication_GetPasswordRSAPublicKey_Response = webapi::get(
        http,
        &format!("{SERVICE}/GetPasswordRSAPublicKey"),
        CAuthentication_GetPasswordRSAPublicKey_Request {
            account_name: Some(account.into()),
            ..Default::default()
        },
    )
    .await
    .map_err(explain)?;
    let number = |hex: &str| BigUint::parse_bytes(hex.as_bytes(), 16);
    let public_key = number(key.publickey_mod())
        .zip(number(key.publickey_exp()))
        .and_then(|(modulus, exponent)| RsaPublicKey::new(modulus, exponent).ok())
        .context("Steam returned an invalid encryption key")?;
    let encrypted = public_key.encrypt(
        &mut rand::thread_rng(),
        Pkcs1v15Encrypt,
        password.as_bytes(),
    )?;

    let request = CAuthentication_BeginAuthSessionViaCredentials_Request {
        device_friendly_name: Some(device_name()),
        account_name: Some(account.into()),
        encrypted_password: Some(BASE64_STANDARD.encode(encrypted)),
        encryption_timestamp: Some(key.timestamp()),
        remember_login: Some(true),
        platform_type: Some(EnumOrUnknown::new(
            EAuthTokenPlatformType::k_EAuthTokenPlatformType_SteamClient,
        )),
        website_id: Some("Client".into()),
        device_details: MessageField::some(device_details()),
        ..Default::default()
    };
    let response: CAuthentication_BeginAuthSessionViaCredentials_Response =
        call(http, "BeginAuthSessionViaCredentials", request).await?;
    Ok(PendingSignIn {
        http: http.clone(),
        client_id: response.client_id(),
        request_id: response.request_id().to_vec(),
        interval: interval(response.interval()),
        steam_id: Some(response.steamid()),
        guards: response
            .allowed_confirmations
            .iter()
            .filter_map(|c| Guard::from_proto(c.confirmation_type()))
            .collect(),
        qr_link: None,
    })
}

impl PendingSignIn {
    /// Submit a Steam Guard code. A wrong code can simply be retried.
    pub async fn submit_code(&self, guard: Guard, code: &str) -> Result<()> {
        let kind = match guard {
            Guard::EmailCode => EAuthSessionGuardType::k_EAuthSessionGuardType_EmailCode,
            Guard::AppCode => EAuthSessionGuardType::k_EAuthSessionGuardType_DeviceCode,
            _ => bail!("this sign-in is approved without a code"),
        };
        let request = CAuthentication_UpdateAuthSessionWithSteamGuardCode_Request {
            client_id: Some(self.client_id),
            steamid: self.steam_id,
            code: Some(code.trim().to_ascii_uppercase()),
            code_type: Some(EnumOrUnknown::new(kind)),
            ..Default::default()
        };
        let _: CAuthentication_UpdateAuthSessionWithSteamGuardCode_Response =
            call(&self.http, "UpdateAuthSessionWithSteamGuardCode", request).await?;
        Ok(())
    }

    pub async fn poll(&mut self) -> Result<Progress> {
        let request = CAuthentication_PollAuthSessionStatus_Request {
            client_id: Some(self.client_id),
            request_id: Some(self.request_id.clone()),
            ..Default::default()
        };
        let response: CAuthentication_PollAuthSessionStatus_Response =
            call(&self.http, "PollAuthSessionStatus", request).await?;
        if response.has_new_client_id() {
            self.client_id = response.new_client_id();
        }
        if !response.refresh_token().is_empty() {
            return Ok(Progress::Done(Credentials {
                account: response.account_name().to_owned(),
                refresh_token: response.refresh_token().to_owned(),
            }));
        }
        if !response.new_challenge_url().is_empty() {
            let link = response.new_challenge_url().to_owned();
            self.qr_link = Some(link.clone());
            return Ok(Progress::NewQrLink(link));
        }
        Ok(Progress::Waiting)
    }

    /// Wait for approval, reporting each replacement QR link.
    pub async fn wait(mut self, mut on_link: impl FnMut(String)) -> Result<Credentials> {
        tokio::time::timeout(SIGN_IN_WINDOW, async move {
            loop {
                match self.poll().await? {
                    Progress::Done(credentials) => return Ok(credentials),
                    Progress::NewQrLink(link) => on_link(link),
                    Progress::Waiting => {}
                }
                tokio::time::sleep(self.interval).await;
            }
        })
        .await
        .map_err(|_| anyhow!("This sign-in expired. Start again."))?
    }
}

fn interval(seconds: f32) -> Duration {
    Duration::from_secs_f32(if seconds.is_finite() {
        seconds.clamp(1.0, 30.0)
    } else {
        5.0
    })
}

/// Shown in the user's list of authorised devices. Deliberately leaves out the
/// computer's name.
fn device_name() -> String {
    format!("Kettle on {}", crate::Os::current())
}

fn device_details() -> CAuthentication_DeviceDetails {
    CAuthentication_DeviceDetails {
        device_friendly_name: Some(device_name()),
        platform_type: Some(EnumOrUnknown::new(
            EAuthTokenPlatformType::k_EAuthTokenPlatformType_SteamClient,
        )),
        // Steam's EOSType values for Windows 11, macOS and Linux.
        os_type: Some(match crate::Os::current() {
            crate::Os::Windows => 20,
            crate::Os::Macos => -102,
            crate::Os::Linux => -203,
        }),
        ..Default::default()
    }
}

async fn call<R: Message>(http: &Client, method: &str, request: impl Message) -> Result<R> {
    webapi::post(http, &format!("{SERVICE}/{method}"), request)
        .await
        .map_err(explain)
}

/// Steam's result codes, in words someone signing in can act on.
fn explain(error: anyhow::Error) -> anyhow::Error {
    let Some(webapi::Refused(code)) = error.downcast_ref() else {
        return error;
    };
    let text: String = match code {
        5 => "That account name and password don't match.".into(),
        9 | 27 => "This sign-in expired. Start again.".into(),
        20 => "Steam's sign-in service is unavailable. Try again shortly.".into(),
        65 | 88 => "That code isn't right. Check it and try again.".into(),
        71 => "That code has expired. Use the newest one.".into(),
        84 | 87 => "Too many attempts. Wait a while before trying again.".into(),
        code => format!("Steam refused the sign-in (code {code})."),
    };
    anyhow!(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credentials_never_print_their_token() {
        let secret = Credentials {
            account: "someone".into(),
            refresh_token: "hunter2".into(),
        };
        let shown = format!("{secret:?}");
        assert!(!shown.contains("hunter2") && !shown.contains("someone"));
    }

    #[test]
    fn poll_interval_is_always_sane() {
        for bad in [f32::NAN, f32::INFINITY, -4.0, 0.0, 1e9] {
            let wait = interval(bad);
            assert!(wait >= Duration::from_secs(1) && wait <= Duration::from_secs(30));
        }
    }
}
