//! NetEase Cloud Music Open Platform lookup.
//!
//! The client follows the request model used by the official `@music163/ncm-cli@0.1.7`:
//!
//! * Every call signs `appId`, `signType=RSA_SHA256`, `timestamp` (milliseconds), `device`
//!   (compact JSON), `bizContent` (compact JSON) and, where required, `accessToken`.
//! * The signing string is all parameters (except `sign`) sorted by key and joined as
//!   `key=raw_value&…` **without** URL encoding, signed with RSA PKCS#1 v1.5 + SHA-256 and
//!   base64-encoded into `sign`.
//! * Queries are `GET` requests with URL-encoded query values; `oauth2/login/anonymous` is a
//!   JSON `POST`.
//!
//! Song search requires a *user* access token: an anonymous token can create and poll login
//! QR codes, but search answers `code: 301` ("用户未授权当前接口") until the user scans the
//! QR code with the NetEase Cloud Music app. [`start_qr_login_with`] / [`poll_qr_login_with`]
//! implement that login, and [`NeteaseSession`] stores the resulting token in
//! `netease-session.json` next to `settings.json`.

use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use ring::rand::{SecureRandom as _, SystemRandom};
use ring::signature::{RSA_PKCS1_SHA256, RsaKeyPair};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::musicbrainz::{LookupOutcome, percent_encode};
use crate::settings::config_dir;
use crate::tags::{CoverArt, detect_image_mime};

/// Default Open Platform origin. The documented path is served over HTTPS as well; using
/// HTTPS keeps the access token out of plaintext HTTP.
pub const API_BASE: &str = "https://openapi.music.163.com";
pub const SEARCH_PATH: &str = "/openapi/music/basic/search/song/get/v3";
pub const SONG_DETAIL_PATH: &str = "/openapi/music/basic/song/detail/get/v2";
pub const ANONYMOUS_LOGIN_PATH: &str = "/openapi/music/basic/oauth2/login/anonymous";
pub const QR_CREATE_PATH: &str = "/openapi/music/basic/user/oauth2/qrcodekey/get/v2";
pub const QR_POLL_PATH: &str = "/openapi/music/basic/oauth2/device/login/qrcode/get";

pub const LYRIC_PATH: &str = "/openapi/music/basic/song/lyric/get/v2";

/// Headers expected by the Open Platform (matching the official CLI).
pub const USER_AGENT: &str = "ncm-0.1.7";
const REFERER: &str = "https://music.163.com/";
const APP_VERSION: &str = "0.1.7";
const SIGN_TYPE: &str = "RSA_SHA256";

/// Number of NetEase candidates requested per page (`bizContent.limit`).
#[cfg_attr(not(test), allow(dead_code))]
pub const SEARCH_PAGE_SIZE: u32 = 10;
const MAX_JSON_BYTES: usize = 4 * 1024 * 1024;
const MAX_COVER_BYTES: usize = 12 * 1024 * 1024;
/// User tokens are valid for about 24 hours; refresh slightly early.
const TOKEN_EXPIRY_MARGIN_MS: u64 = 60_000;
const DEFAULT_TOKEN_LIFETIME_SECS: u64 = 86_400;

/// Errors surfaced by the NetEase client. The UI maps the variants to localized messages.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NeteaseError {
    /// The request needs a user token (missing/expired token, HTTP code 2509, or code 301).
    LoginRequired,
    /// The app itself is not allowed to call the endpoint (code 300).
    NotAuthorized(String),
    /// Any other business error returned in the JSON `code` field.
    Api { code: i64, message: String },
    /// Missing or malformed AppID / PrivateKey.
    InvalidConfig(String),
    /// The service returned something that could not be understood.
    InvalidResponse(String),
    /// Transport or HTTP-level failure.
    Network(String),
    /// The search succeeded but returned no usable song.
    NoMatch(String),
}

impl std::fmt::Display for NeteaseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::LoginRequired => write!(f, "Sign in to NetEase Cloud Music first."),
            Self::NotAuthorized(message) => {
                write!(
                    f,
                    "This NetEase app is not authorized for the search API: {message}"
                )
            }
            Self::Api { code, message } => write!(f, "NetEase API error {code}: {message}"),
            Self::InvalidConfig(message) => write!(f, "{message}"),
            Self::InvalidResponse(message) => write!(f, "Unexpected NetEase response: {message}"),
            Self::Network(message) => write!(f, "Network error contacting NetEase: {message}"),
            Self::NoMatch(message) => write!(f, "{message}"),
        }
    }
}

impl std::error::Error for NeteaseError {}

/// One selectable song returned by a NetEase search. Cover art and optional song-detail
/// enrichment are fetched only after the user chooses the candidate.
#[derive(Clone, Debug, PartialEq)]
pub struct NeteaseCandidate {
    pub outcome: LookupOutcome,
    cover_url: Option<String>,
    detail_song_id: Option<String>,
    /// Song ID accepted by the open-platform lyric endpoint (present whenever the search
    /// response carries a usable ID, even if a cover URL is already available).
    song_id: Option<String>,
    /// Track duration in seconds converted from the search result's millisecond field.
    duration_secs: Option<f64>,
}

impl NeteaseCandidate {
    /// Mutable access to the metadata outcome, used by the UI to apply Simplified/Traditional
    /// Chinese conversion before showing or resolving the candidate.
    #[allow(dead_code)]
    pub fn outcome_mut(&mut self) -> &mut LookupOutcome {
        &mut self.outcome
    }

    pub fn song_id(&self) -> Option<&str> {
        self.song_id.as_deref()
    }
}

/// One page of NetEase search results. `total` is the service's overall `recordCount` (or a
/// `total` / `songCount` field when present), used to build pagination controls.
#[derive(Clone, Debug, PartialEq)]
pub struct NeteaseSearchPage {
    pub candidates: Vec<NeteaseCandidate>,
    pub total: usize,
    pub offset: u32,
    pub limit: u32,
}

/// Builds a candidate without network-only fields for deterministic UI tests.
#[cfg(test)]
pub(crate) fn test_candidate(outcome: LookupOutcome) -> NeteaseCandidate {
    NeteaseCandidate {
        outcome,
        cover_url: None,
        detail_song_id: None,
        song_id: None,
        duration_secs: None,
    }
}

/// Persisted NetEase session (`%APPDATA%\tag-tune\netease-session.json`).
///
/// The device ID is kept across runs (the platform expects `ncmcli_` + 24 lowercase hex
/// characters). `access_token` is a user token obtained by QR login; `app_id` binds the token
/// to the credentials that created it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NeteaseSession {
    pub app_id: String,
    pub device_id: String,
    pub access_token: String,
    pub refresh_token: String,
    /// Unix epoch milliseconds at which the user token expires.
    pub expires_at_ms: u64,
    pub user_session: bool,
}

impl NeteaseSession {
    #[cfg_attr(test, allow(dead_code))]
    pub fn load() -> Self {
        let path = Self::path();
        match Self::load_from(&path) {
            Ok(session) => session,
            Err(err) => {
                if path.exists() {
                    eprintln!("tag-tune: could not read NetEase session: {err}");
                }
                Self::default()
            }
        }
    }

    pub fn load_from(path: &Path) -> Result<Self, String> {
        let text = fs::read_to_string(path).map_err(|err| format!("{}: {err}", path.display()))?;
        let text = text.trim_start_matches('\u{feff}');
        serde_json::from_str(text).map_err(|err| format!("{}: {err}", path.display()))
    }

    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|err| format!("{}: {err}", parent.display()))?;
        }
        let json = serde_json::to_string_pretty(self).map_err(|err| err.to_string())?;
        fs::write(path, format!("{json}\n")).map_err(|err| format!("{}: {err}", path.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
        }
        Ok(())
    }

    #[cfg_attr(test, allow(dead_code))]
    pub fn path() -> PathBuf {
        config_dir().join("netease-session.json")
    }

    /// Returns `true` when the session holds a non-expired user token for `app_id`.
    pub fn is_valid_for(&self, app_id: &str, now_ms: u64) -> bool {
        self.user_session
            && !self.access_token.trim().is_empty()
            && self.app_id == app_id.trim()
            && self.expires_at_ms > now_ms.saturating_add(TOKEN_EXPIRY_MARGIN_MS)
    }

    /// Makes sure the session has a well-formed device ID, generating one when needed.
    /// Returns `true` when a new ID was generated.
    pub fn ensure_device_id(&mut self) -> bool {
        if valid_device_id(&self.device_id) {
            return false;
        }
        self.device_id = generate_device_id();
        true
    }

    /// Drops the user token but keeps the device ID.
    pub fn clear_user_token(&mut self) {
        self.access_token.clear();
        self.refresh_token.clear();
        self.expires_at_ms = 0;
        self.user_session = false;
    }
}

/// Credentials and device identity used for one authenticated request.
struct SignedRequest<'a> {
    app_id: &'a str,
    private_key: &'a str,
    device_id: &'a str,
    access_token: Option<&'a str>,
    timestamp_ms: u64,
}

/// Result of creating a login QR code.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QrLogin {
    pub url: String,
    pub uni_key: String,
    pub anonymous_token: String,
}

/// Tokens returned after the user confirms the QR login.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NeteaseTokens {
    pub access_token: String,
    pub refresh_token: String,
    pub expires_at_ms: u64,
}

/// State of a QR login poll.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QrPoll {
    /// Status 801: waiting for the user to scan the code.
    Waiting,
    /// Status 802: scanned, waiting for confirmation in the app.
    Scanned,
    /// Status 800: the QR code expired; create a new one.
    Expired,
    /// Status 803: confirmed, tokens are ready.
    Confirmed(NeteaseTokens),
}

/// Current Unix time in milliseconds.
pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

/// The exact string that gets signed: keys sorted, raw values, no URL encoding, no `sign`.
pub fn signing_string(params: &BTreeMap<&str, String>) -> String {
    params
        .iter()
        .filter(|(key, _)| **key != "sign")
        .map(|(key, value)| format!("{key}={value}"))
        .collect::<Vec<_>>()
        .join("&")
}

/// Decodes a PrivateKey supplied as raw base64 PKCS#8 DER, a PEM block, or a string with
/// literal `\n` escapes. Returns the DER bytes.
pub fn decode_private_key(input: &str) -> Result<Vec<u8>, NeteaseError> {
    let mut text = input.trim().replace("\\r", "").replace("\\n", "\n");
    if text.is_empty() {
        return Err(NeteaseError::InvalidConfig(
            "Enter the NetEase PrivateKey in Settings.".into(),
        ));
    }
    if text.contains("BEGIN RSA PRIVATE KEY") {
        return Err(NeteaseError::InvalidConfig(
            "The NetEase PrivateKey must be a PKCS#8 key (BEGIN PRIVATE KEY / base64 PKCS#8 DER)."
                .into(),
        ));
    }
    if let Some(begin) = text.find("-----BEGIN") {
        // Strip the first PEM header (up to and including its line) and everything from the
        // matching END marker on. This works for both multi-line and compact PEM blocks.
        let after_begin = text[begin..]
            .find("-----")
            .map(|offset| begin + offset + 5)
            .unwrap_or(begin);
        let rest = &text[after_begin..];
        let body_start = if let Some(dashes) = rest.find("-----") {
            &rest[dashes + 5..]
        } else {
            rest
        };
        text = match body_start.find("-----END") {
            Some(end) => body_start[..end].to_string(),
            None => body_start.to_string(),
        };
    }
    let compact: String = text.chars().filter(|ch| !ch.is_whitespace()).collect();
    if compact.is_empty() {
        return Err(NeteaseError::InvalidConfig(
            "The NetEase PrivateKey is empty.".into(),
        ));
    }
    BASE64.decode(compact.as_bytes()).map_err(|_| {
        NeteaseError::InvalidConfig(
            "The NetEase PrivateKey is not valid base64. Paste the PKCS#8 key exactly as generated."
                .into(),
        )
    })
}

fn rsa_key_pair(private_key: &str) -> Result<RsaKeyPair, NeteaseError> {
    let der = decode_private_key(private_key)?;
    RsaKeyPair::from_pkcs8(&der).map_err(|_| {
        NeteaseError::InvalidConfig("The NetEase PrivateKey is not a valid PKCS#8 RSA key.".into())
    })
}

fn rsa_sign_base64(data: &[u8], key: &RsaKeyPair) -> Result<String, NeteaseError> {
    let mut signature = vec![0u8; key.public().modulus_len()];
    key.sign(
        &RSA_PKCS1_SHA256,
        &SystemRandom::new(),
        data,
        &mut signature,
    )
    .map_err(|_| NeteaseError::InvalidConfig("Could not sign the NetEase request.".into()))?;
    Ok(BASE64.encode(signature))
}

/// Signs `data` with RSA PKCS#1 v1.5 + SHA-256 and returns the base64 signature.
#[cfg(test)]
pub fn rsa_sign_base64_with_key(data: &[u8], private_key: &str) -> Result<String, NeteaseError> {
    rsa_sign_base64(data, &rsa_key_pair(private_key)?)
}

/// Validates that `private_key` can be decoded and used for signing.
pub fn validate_private_key(private_key: &str) -> Result<(), NeteaseError> {
    rsa_key_pair(private_key).map(|_| ())
}

fn valid_device_id(id: &str) -> bool {
    id.strip_prefix("ncmcli_").is_some_and(|hex| {
        hex.len() == 24
            && hex
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    })
}

/// Generates `ncmcli_` + 24 lowercase hex characters (12 random bytes).
pub fn generate_device_id() -> String {
    let mut bytes = [0u8; 12];
    let _ = SystemRandom::new().fill(&mut bytes);
    let mut id = String::with_capacity("ncmcli_".len() + 24);
    id.push_str("ncmcli_");
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(id, "{byte:02x}");
    }
    id
}

fn platform_model() -> String {
    let os = match std::env::consts::OS {
        "windows" => "Windows",
        "macos" => "macOS",
        "linux" => "Linux",
        other => other,
    };
    let arch = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        "x86" => "x86",
        other => other,
    };
    format!("{os}_{arch}_cli")
}

fn device_json(device_id: &str) -> String {
    json!({
        "deviceType": "openapi",
        "os": "ncmcli",
        "appVer": APP_VERSION,
        "channel": "ncmcli",
        "model": platform_model(),
        "brand": "ncmcli",
        "osVer": "10.0",
        "clientIp": "127.0.0.1",
        "deviceId": device_id,
    })
    .to_string()
}

fn signed_params(
    request: &SignedRequest<'_>,
    biz: Value,
) -> Result<BTreeMap<&'static str, String>, NeteaseError> {
    let app_id = request.app_id.trim();
    if app_id.is_empty() {
        return Err(NeteaseError::InvalidConfig(
            "Enter the NetEase AppID in Settings.".into(),
        ));
    }
    let device_id = if valid_device_id(request.device_id) {
        request.device_id.to_string()
    } else {
        generate_device_id()
    };
    let key_pair = rsa_key_pair(request.private_key)?;

    let mut params: BTreeMap<&'static str, String> = BTreeMap::new();
    params.insert("appId", app_id.to_string());
    params.insert("signType", SIGN_TYPE.to_string());
    params.insert("timestamp", request.timestamp_ms.to_string());
    params.insert("device", device_json(&device_id));
    params.insert("bizContent", biz.to_string());
    if let Some(token) = request
        .access_token
        .filter(|token| !token.trim().is_empty())
    {
        params.insert("accessToken", token.trim().to_string());
    }

    let canonical = signing_string(&params);
    let signature = rsa_sign_base64(canonical.as_bytes(), &key_pair)?;
    params.insert("sign", signature);
    Ok(params)
}

fn query_string(params: &BTreeMap<&str, String>) -> String {
    params
        .iter()
        .map(|(key, value)| format!("{key}={}", percent_encode(value)))
        .collect::<Vec<_>>()
        .join("&")
}

fn http_agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .user_agent(USER_AGENT)
        .timeout_connect(Duration::from_secs(10))
        .timeout_read(Duration::from_secs(25))
        .timeout_write(Duration::from_secs(10))
        .build()
}

fn api_error(code: i64, message: impl Into<String>) -> NeteaseError {
    let message = message.into();
    let trimmed = message.trim();
    let message = if trimmed.is_empty() {
        "unknown error".to_string()
    } else {
        trimmed.to_string()
    };
    match code {
        // 301: the user has not authorized this API (needs a QR-login user session).
        // 2509: accessToken is missing.
        301 | 2509 => NeteaseError::LoginRequired,
        300 => NeteaseError::NotAuthorized(message),
        _ => NeteaseError::Api { code, message },
    }
}

fn response_message(value: &Value) -> String {
    for key in ["message", "msg"] {
        if let Some(message) = value.get(key).and_then(Value::as_str)
            && !message.trim().is_empty()
        {
            return message.trim().to_string();
        }
    }
    String::new()
}

fn ensure_success(value: Value) -> Result<Value, NeteaseError> {
    let Some(code) = value.get("code").and_then(Value::as_i64) else {
        return Err(NeteaseError::InvalidResponse(
            "missing business code".to_string(),
        ));
    };
    if code == 200 {
        Ok(value)
    } else {
        Err(api_error(code, response_message(&value)))
    }
}

fn read_body(response: ureq::Response) -> Result<String, NeteaseError> {
    let mut bytes = Vec::new();
    response
        .into_reader()
        .take(MAX_JSON_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|err| NeteaseError::Network(format!("could not read response: {err}")))?;
    if bytes.len() > MAX_JSON_BYTES {
        return Err(NeteaseError::InvalidResponse(
            "response is too large".to_string(),
        ));
    }
    String::from_utf8(bytes)
        .map_err(|_| NeteaseError::InvalidResponse("response is not valid UTF-8".to_string()))
}

fn handle_transport_error(err: ureq::Error) -> NeteaseError {
    match err {
        ureq::Error::Status(code, response) => {
            // Errors normally arrive as HTTP 200 with a JSON `code`; some gateways still use
            // HTTP status codes. Preserve a JSON business error when there is one.
            if let Ok(body) = read_body(response)
                && let Ok(value) = serde_json::from_str::<Value>(&body)
                && let Some(business_code) = value.get("code").and_then(Value::as_i64)
            {
                return api_error(business_code, response_message(&value));
            }
            NeteaseError::Network(format!("HTTP {code}"))
        }
        ureq::Error::Transport(err) => {
            // `err.to_string()` embeds the full request URL, which contains `accessToken` and
            // `sign`. Keep only the transport kind/message so credentials never reach the UI.
            let mut detail = err.kind().to_string();
            if let Some(message) = err.message() {
                detail.push_str(": ");
                detail.push_str(message);
            }
            NeteaseError::Network(detail)
        }
    }
}

fn parse_json(body: &str) -> Result<Value, NeteaseError> {
    serde_json::from_str(body)
        .map_err(|err| NeteaseError::InvalidResponse(format!("invalid JSON: {err}")))
}

fn get_signed(
    agent: &ureq::Agent,
    base: &str,
    path: &str,
    request: &SignedRequest<'_>,
    biz: Value,
) -> Result<Value, NeteaseError> {
    let params = signed_params(request, biz)?;
    let url = format!(
        "{}{path}?{}",
        base.trim_end_matches('/'),
        query_string(&params)
    );
    let response = agent
        .get(&url)
        .set("User-Agent", USER_AGENT)
        .set("Referer", REFERER)
        .set("Accept", "application/json")
        .call()
        .map_err(handle_transport_error)?;
    ensure_success(parse_json(&read_body(response)?)?)
}

fn post_signed_json(
    agent: &ureq::Agent,
    base: &str,
    path: &str,
    request: &SignedRequest<'_>,
    biz: Value,
) -> Result<Value, NeteaseError> {
    let params = signed_params(request, biz)?;
    let url = format!("{}{path}", base.trim_end_matches('/'));
    let body = serde_json::to_string(&params)
        .map_err(|err| NeteaseError::InvalidResponse(err.to_string()))?;
    let response = agent
        .post(&url)
        .set("User-Agent", USER_AGENT)
        .set("Referer", REFERER)
        .set("Accept", "application/json")
        .set("Content-Type", "application/json")
        .send_string(&body)
        .map_err(handle_transport_error)?;
    ensure_success(parse_json(&read_body(response)?)?)
}

/// Logs in anonymously to obtain the token needed for QR create/poll calls. The token is not
/// enough for song search; it only lets the login flow run.
fn anonymous_login_with(
    agent: &ureq::Agent,
    base: &str,
    app_id: &str,
    private_key: &str,
    device_id: &str,
    timestamp_ms: u64,
) -> Result<(String, u64), NeteaseError> {
    let request = SignedRequest {
        app_id,
        private_key,
        device_id,
        access_token: None,
        timestamp_ms,
    };
    let value = post_signed_json(
        agent,
        base,
        ANONYMOUS_LOGIN_PATH,
        &request,
        json!({ "clientId": app_id.trim() }),
    )?;
    let data = value.get("data").cloned().unwrap_or(Value::Null);
    let token = data
        .get("accessToken")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|token| !token.is_empty())
        .ok_or_else(|| NeteaseError::InvalidResponse("anonymous login returned no token".into()))?
        .to_string();
    let expires_at_ms = expiry_from(data.get("expireTime"), timestamp_ms);
    Ok((token, expires_at_ms))
}

fn expiry_from(expire: Option<&Value>, now: u64) -> u64 {
    let raw = expire.and_then(|value| {
        value.as_u64().or_else(|| {
            value
                .as_str()
                .and_then(|text| text.trim().parse::<u64>().ok())
        })
    });
    match raw {
        // A duration in seconds (the API currently returns 86400).
        Some(seconds) if seconds > 0 && seconds < 10 * 365 * 86_400 => {
            now.saturating_add(seconds.saturating_mul(1000))
        }
        // An absolute Unix timestamp in milliseconds.
        Some(ms) if ms > 1_000_000_000_000 => ms,
        // An absolute Unix timestamp in seconds.
        Some(secs) if secs > 1_000_000_000 => secs.saturating_mul(1000),
        _ => now.saturating_add(DEFAULT_TOKEN_LIFETIME_SECS * 1000),
    }
}

/// Creates a QR login code. The returned [`QrLogin`] contains the URL to render as a QR code
/// and the anonymous token needed when polling.
pub fn start_qr_login(
    app_id: &str,
    private_key: &str,
    device_id: &str,
) -> Result<QrLogin, NeteaseError> {
    start_qr_login_with(
        &http_agent(),
        API_BASE,
        app_id,
        private_key,
        device_id,
        now_ms(),
    )
}

fn start_qr_login_with(
    agent: &ureq::Agent,
    base: &str,
    app_id: &str,
    private_key: &str,
    device_id: &str,
    timestamp_ms: u64,
) -> Result<QrLogin, NeteaseError> {
    // Validate credentials before touching the network so mistakes are reported immediately.
    validate_private_key(private_key)?;
    if app_id.trim().is_empty() {
        return Err(NeteaseError::InvalidConfig(
            "Enter the NetEase AppID in Settings.".into(),
        ));
    }
    let device_id = if valid_device_id(device_id) {
        device_id.to_string()
    } else {
        generate_device_id()
    };
    let (anonymous_token, _) =
        anonymous_login_with(agent, base, app_id, private_key, &device_id, timestamp_ms)?;

    let request = SignedRequest {
        app_id,
        private_key,
        device_id: &device_id,
        access_token: None,
        timestamp_ms: timestamp_ms.saturating_add(1),
    };
    let value = get_signed(
        agent,
        base,
        QR_CREATE_PATH,
        &request,
        json!({ "type": 2, "expiredKey": "300" }),
    )?;
    let data = value.get("data").cloned().unwrap_or(Value::Null);
    let url = data
        .get("qrCodeUrl")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|url| !url.is_empty())
        .ok_or_else(|| NeteaseError::InvalidResponse("QR response has no qrCodeUrl".into()))?
        .to_string();
    let uni_key = data
        .get("uniKey")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|key| !key.is_empty())
        .ok_or_else(|| NeteaseError::InvalidResponse("QR response has no uniKey".into()))?
        .to_string();
    Ok(QrLogin {
        url,
        uni_key,
        anonymous_token,
    })
}

/// Polls the state of a QR login. `anonymous_token` must be the one returned by
/// [`start_qr_login`]; the poll endpoint requires an `accessToken` even while waiting.
pub fn poll_qr_login(
    app_id: &str,
    private_key: &str,
    device_id: &str,
    anonymous_token: &str,
    uni_key: &str,
) -> Result<QrPoll, NeteaseError> {
    poll_qr_login_with(
        &http_agent(),
        API_BASE,
        app_id,
        private_key,
        device_id,
        anonymous_token,
        uni_key,
        now_ms(),
    )
}

#[allow(clippy::too_many_arguments)]
fn poll_qr_login_with(
    agent: &ureq::Agent,
    base: &str,
    app_id: &str,
    private_key: &str,
    device_id: &str,
    anonymous_token: &str,
    uni_key: &str,
    timestamp_ms: u64,
) -> Result<QrPoll, NeteaseError> {
    let request = SignedRequest {
        app_id,
        private_key,
        device_id,
        access_token: Some(anonymous_token),
        timestamp_ms,
    };
    let value = get_signed(
        agent,
        base,
        QR_POLL_PATH,
        &request,
        json!({ "key": uni_key, "clientId": app_id.trim() }),
    )?;
    let data = value.get("data").cloned().unwrap_or(Value::Null);
    let status = data
        .get("status")
        .and_then(Value::as_i64)
        .ok_or_else(|| NeteaseError::InvalidResponse("QR poll response has no status".into()))?;
    match status {
        800 => Ok(QrPoll::Expired),
        801 => Ok(QrPoll::Waiting),
        802 => Ok(QrPoll::Scanned),
        803 => {
            let nested = data.get("accessToken").filter(|token| token.is_object());
            let token_object = nested.unwrap_or(&data);
            let access_token = token_object
                .get("accessToken")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|token| !token.is_empty())
                .ok_or_else(|| {
                    NeteaseError::InvalidResponse("confirmed login returned no accessToken".into())
                })?
                .to_string();
            let refresh_token = token_object
                .get("refreshToken")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string();
            let expires_at_ms = expiry_from(token_object.get("expireTime"), timestamp_ms);
            Ok(QrPoll::Confirmed(NeteaseTokens {
                access_token,
                refresh_token,
                expires_at_ms,
            }))
        }
        other => Err(NeteaseError::InvalidResponse(format!(
            "unknown QR login status {other}"
        ))),
    }
}

/// Searches one page of NetEase Cloud Music results by song title only, without downloading any
/// cover art or extra song details.
///
/// This blocks (network I/O); call it from a background worker.
pub fn search_candidates(
    app_id: &str,
    private_key: &str,
    device_id: &str,
    access_token: &str,
    keyword: &str,
    offset: u32,
    limit: u32,
) -> Result<NeteaseSearchPage, NeteaseError> {
    search_candidates_with(
        &http_agent(),
        API_BASE,
        app_id,
        private_key,
        device_id,
        access_token,
        keyword,
        offset,
        limit,
        now_ms(),
    )
}

#[allow(clippy::too_many_arguments)]
fn search_candidates_with(
    agent: &ureq::Agent,
    base: &str,
    app_id: &str,
    private_key: &str,
    device_id: &str,
    access_token: &str,
    keyword: &str,
    offset: u32,
    limit: u32,
    timestamp_ms: u64,
) -> Result<NeteaseSearchPage, NeteaseError> {
    let keyword = keyword.trim();
    if keyword.is_empty() {
        return Err(NeteaseError::InvalidConfig(
            "Enter the song title before searching.".into(),
        ));
    }
    if access_token.trim().is_empty() {
        return Err(NeteaseError::LoginRequired);
    }
    let limit = limit.max(1);
    let request = SignedRequest {
        app_id,
        private_key,
        device_id,
        access_token: Some(access_token),
        timestamp_ms,
    };
    let value = get_signed(
        agent,
        base,
        SEARCH_PATH,
        &request,
        json!({ "keyword": keyword, "limit": limit, "offset": offset }),
    )?;
    let data = value.get("data").cloned().unwrap_or(Value::Null);
    let total = search_total(&data).unwrap_or(0);
    // The API already ranks by relevance; the title fallback is only used for empty fields.
    let mut candidates = candidates_from_search_value(&data, keyword, "", "")?;
    candidates.truncate(limit as usize);
    Ok(NeteaseSearchPage {
        total: total.max(candidates.len() + offset as usize),
        candidates,
        offset,
        limit,
    })
}

/// One NetEase Cloud Music song with cleaned LRC lyrics from the open-platform lyric endpoint.
#[derive(Clone, Debug, PartialEq)]
pub struct NeteaseLyric {
    pub song_id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_secs: Option<f64>,
    /// Standard LRC text with NetEase's leading/trailing JSON metadata lines removed.
    pub lyrics: String,
}

fn line_is_json_metadata(line: &str) -> bool {
    let trimmed = line.trim();
    if !(trimmed.starts_with('{') || trimmed.starts_with('[') || trimmed.starts_with('"')) {
        return false;
    }
    matches!(
        serde_json::from_str::<Value>(trimmed),
        Ok(Value::Object(_)) | Ok(Value::Array(_)) | Ok(Value::String(_))
    )
}

/// Removes NetEase's extra-information JSON payloads from the start/end of an LRC string.
///
/// Some NetEase responses wrap the LRC with one or more JSON objects/arrays such as
/// `{"t":0,"c":[{"tx":"作词: ..."}]}` at the beginning and `{"t":...,"c":[...]}` at the end.
/// Only complete JSON metadata lines at the boundaries are removed; ordinary LRC lines
/// (including `[ti:...]` tags and `[mm:ss.xx]` lines) and internal lines are preserved.
pub fn sanitize_netease_lrc(raw: &str) -> String {
    let raw = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    let mut lines: Vec<&str> = raw.lines().collect();
    let mut start = 0;
    while start < lines.len()
        && (lines[start].trim().is_empty() || line_is_json_metadata(lines[start]))
    {
        start += 1;
    }
    let mut end = lines.len();
    while end > start && (lines[end - 1].trim().is_empty() || line_is_json_metadata(lines[end - 1]))
    {
        end -= 1;
    }
    lines.drain(..start);
    lines.truncate(end - start);
    lines.join("\n")
}

fn placeholder_lyric(text: &str) -> bool {
    for line in text.lines() {
        let mut rest = line.trim();
        // Strip leading LRC time tags like `[00:00.00]` / `[00:00]`.
        while let Some(stripped) = rest.strip_prefix('[')
            && let Some(close) = stripped.find(']')
        {
            let inside = &stripped[..close];
            if inside
                .chars()
                .next()
                .is_some_and(|ch| ch.is_ascii_digit() || ch == ':')
            {
                rest = stripped[close + 1..].trim_start();
            } else {
                break;
            }
        }
        if rest.is_empty() {
            continue;
        }
        let compact = rest.trim_end_matches(['。', '~', '.']).trim();
        if !matches!(compact, "暂无歌词" | "純音樂，請欣賞" | "纯音乐，请欣赏") {
            return false;
        }
    }
    true
}

fn lyric_text_from_value(value: &Value) -> Option<String> {
    let payload = value
        .get("data")
        .filter(|data| data.is_object())
        .unwrap_or(value);
    if payload.get("noLyric").and_then(Value::as_bool) == Some(true)
        || payload.get("nolyric").and_then(Value::as_bool) == Some(true)
        || payload.get("uncollected").and_then(Value::as_bool) == Some(true)
        || payload.get("pureMusic").and_then(Value::as_bool) == Some(true)
    {
        return None;
    }
    let raw = payload
        .get("lyric")
        .and_then(Value::as_str)
        .or_else(|| payload.pointer("/lrc/lyric").and_then(Value::as_str))
        .or_else(|| payload.get("txtLyric").and_then(Value::as_str))
        .or_else(|| payload.get("transLyric").and_then(Value::as_str))?;
    let cleaned = sanitize_netease_lrc(raw);
    if cleaned.trim().is_empty() || placeholder_lyric(&cleaned) {
        None
    } else {
        Some(cleaned)
    }
}

#[allow(clippy::too_many_arguments)]
fn search_lyrics_with(
    agent: &ureq::Agent,
    base: &str,
    app_id: &str,
    private_key: &str,
    device_id: &str,
    access_token: &str,
    keyword: &str,
    limit: usize,
    timestamp_ms: u64,
) -> Result<Vec<NeteaseLyric>, NeteaseError> {
    let keyword = keyword.trim();
    if keyword.is_empty() {
        return Err(NeteaseError::InvalidConfig(
            "Enter the song title before searching lyrics.".into(),
        ));
    }
    if access_token.trim().is_empty() {
        return Err(NeteaseError::LoginRequired);
    }
    let limit = limit.max(1);
    let page = search_candidates_with(
        agent,
        base,
        app_id,
        private_key,
        device_id,
        access_token,
        keyword,
        0,
        limit as u32,
        timestamp_ms,
    )?;
    let mut results = Vec::new();
    for (index, candidate) in page.candidates.into_iter().take(limit).enumerate() {
        let Some(song_id) = candidate.song_id().map(str::to_string) else {
            continue;
        };
        let request = SignedRequest {
            app_id,
            private_key,
            device_id,
            access_token: Some(access_token),
            timestamp_ms: timestamp_ms.saturating_add(1 + index as u64),
        };
        let value = match get_signed(
            agent,
            base,
            LYRIC_PATH,
            &request,
            json!({ "songId": song_id }),
        ) {
            Ok(value) => value,
            Err(NeteaseError::LoginRequired) => return Err(NeteaseError::LoginRequired),
            Err(_) => continue,
        };
        let Some(lyrics) = lyric_text_from_value(&value) else {
            continue;
        };
        results.push(NeteaseLyric {
            song_id,
            title: candidate.outcome.title,
            artist: candidate.outcome.artist,
            album: candidate.outcome.album,
            duration_secs: candidate.duration_secs,
            lyrics,
        });
    }
    Ok(results)
}

/// Searches NetEase Cloud Music through the signed open-platform API and fetches LRC lyrics for
/// the top matches. Requires configured AppID/PrivateKey and a QR-login user access token; the
/// returned LRC has NetEase's boundary JSON metadata lines stripped.
///
/// This function blocks (network I/O); call it from a background worker.
#[allow(clippy::too_many_arguments)]
pub fn search_lyrics(
    app_id: &str,
    private_key: &str,
    device_id: &str,
    access_token: &str,
    keyword: &str,
    limit: usize,
) -> Result<Vec<NeteaseLyric>, NeteaseError> {
    search_lyrics_with(
        &http_agent(),
        API_BASE,
        app_id,
        private_key,
        device_id,
        access_token,
        keyword,
        limit,
        now_ms(),
    )
}

/// Extracts the total result count from a NetEase search payload. The live endpoint returns
/// `data.recordCount`; `total` / `songCount` are accepted as fallbacks.
fn search_total(data: &Value) -> Option<usize> {
    ["recordCount", "total", "songCount", "totalCount"]
        .iter()
        .find_map(|key| {
            let value = data.get(*key)?;
            value
                .as_u64()
                .or_else(|| value.as_str().and_then(|text| text.trim().parse().ok()))
                .map(|value| value as usize)
        })
}

/// Enriches and downloads the cover art for one user-selected candidate.
///
/// This blocks (network I/O); call it from a background worker.
pub fn resolve_candidate(
    app_id: &str,
    private_key: &str,
    device_id: &str,
    access_token: &str,
    candidate: &NeteaseCandidate,
) -> Result<LookupOutcome, NeteaseError> {
    resolve_candidate_with(
        &http_agent(),
        API_BASE,
        app_id,
        private_key,
        device_id,
        access_token,
        candidate,
        now_ms(),
    )
}

#[allow(clippy::too_many_arguments)]
fn resolve_candidate_with(
    agent: &ureq::Agent,
    base: &str,
    app_id: &str,
    private_key: &str,
    device_id: &str,
    access_token: &str,
    candidate: &NeteaseCandidate,
    timestamp_ms: u64,
) -> Result<LookupOutcome, NeteaseError> {
    if access_token.trim().is_empty() {
        return Err(NeteaseError::LoginRequired);
    }
    let mut outcome = candidate.outcome.clone();
    let mut cover_url = candidate.cover_url.clone();

    // Search results sometimes only carry the album name. When a usable song ID is present,
    // ask the song-detail endpoint for the cover/publishing metadata; failures are ignored so
    // a search result is never discarded because the optional enrichment failed.
    if cover_url.is_none()
        && let Some(song_id) = candidate.detail_song_id.as_deref()
    {
        let detail_request = SignedRequest {
            app_id,
            private_key,
            device_id,
            access_token: Some(access_token),
            timestamp_ms,
        };
        match fetch_song_detail(agent, base, &detail_request, song_id) {
            Ok(Some(meta)) => {
                if outcome.album.is_empty()
                    && let Some(album) = meta.album
                {
                    outcome.album = album;
                }
                if outcome.artist.is_empty()
                    && let Some(artist) = meta.artist
                {
                    outcome.artist = artist;
                }
                if outcome.album_artist.is_empty() {
                    outcome.album_artist = outcome.artist.clone();
                }
                if outcome.year.is_empty()
                    && let Some(year) = meta.year
                {
                    outcome.year = year;
                }
                cover_url = meta.cover_url;
            }
            Ok(None) => {}
            Err(NeteaseError::LoginRequired) => return Err(NeteaseError::LoginRequired),
            Err(_) => {}
        }
    }

    if let Some(cover_url) = cover_url {
        match fetch_cover(agent, &cover_url) {
            Ok(Some(cover)) => outcome.cover = Some(cover),
            Ok(None) => {}
            Err(err) => outcome.cover_error = Some(err),
        }
    }
    Ok(outcome)
}

/// Rewrites a NetEase image CDN URL to request a 500x500 picker thumbnail (`param=500y500`).
fn thumbnail_url(cover_url: &str) -> String {
    let url = cover_url.trim();
    if let Some(start) = url.find("param=") {
        let end = url[start..]
            .find('&')
            .map(|offset| start + offset)
            .unwrap_or(url.len());
        format!("{}param=500y500{}", &url[..start], &url[end..])
    } else if url.contains('?') {
        format!("{url}&param=500y500")
    } else {
        format!("{url}?param=500y500")
    }
}

const MAX_THUMBNAIL_BYTES: usize = 3 * 1024 * 1024;

fn fetch_thumbnail_with(agent: &ureq::Agent, candidate: &NeteaseCandidate) -> Option<Vec<u8>> {
    let cover_url = candidate.cover_url.as_deref()?;
    let url = thumbnail_url(cover_url);
    let response = agent
        .get(&url)
        .set("User-Agent", USER_AGENT)
        .set("Referer", REFERER)
        .set("Accept", "image/*")
        .call()
        .ok()?;
    let mut bytes = Vec::new();
    response
        .into_reader()
        .take(MAX_THUMBNAIL_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() > MAX_THUMBNAIL_BYTES || detect_image_mime(&bytes).is_none() {
        return None;
    }
    Some(bytes)
}

/// Downloads the 500x500 album-cover thumbnail shown next to a NetEase candidate. Candidates
/// without a cover URL return `None`; their cover is fetched only after selection.
///
/// This function blocks (network I/O); call it from a background worker.
pub fn fetch_thumbnail(candidate: &NeteaseCandidate) -> Option<Vec<u8>> {
    fetch_thumbnail_with(&http_agent(), candidate)
}

/// Test helper returning the first candidate enriched with its cover/details.
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
fn search_song_with(
    agent: &ureq::Agent,
    base: &str,
    app_id: &str,
    private_key: &str,
    device_id: &str,
    access_token: &str,
    title: &str,
    _artist: &str,
    timestamp_ms: u64,
) -> Result<LookupOutcome, NeteaseError> {
    let keyword = title.trim();
    let page = search_candidates_with(
        agent,
        base,
        app_id,
        private_key,
        device_id,
        access_token,
        keyword,
        0,
        SEARCH_PAGE_SIZE,
        timestamp_ms,
    )?;
    let Some(candidate) = page.candidates.first() else {
        return Err(NeteaseError::NoMatch(format!(
            "No NetEase Cloud Music match found for “{keyword}”. Check the spelling and try again."
        )));
    };
    resolve_candidate_with(
        agent,
        base,
        app_id,
        private_key,
        device_id,
        access_token,
        candidate,
        timestamp_ms.saturating_add(1),
    )
}

/// Extra metadata from `song/detail/get/v2` used only when the search hit lacks a cover.
struct SongDetailMeta {
    cover_url: Option<String>,
    album: Option<String>,
    artist: Option<String>,
    year: Option<String>,
}

fn fetch_song_detail(
    agent: &ureq::Agent,
    base: &str,
    request: &SignedRequest<'_>,
    song_id: &str,
) -> Result<Option<SongDetailMeta>, NeteaseError> {
    let value = get_signed(
        agent,
        base,
        SONG_DETAIL_PATH,
        request,
        json!({ "songId": song_id, "withUrl": true, "bitrate": 128, "trialScene": "tui" }),
    )?;
    let data = match value.get("data") {
        Some(Value::Object(map)) => map.clone(),
        Some(Value::Array(items)) => match items.first().and_then(Value::as_object) {
            Some(map) => map.clone(),
            None => return Ok(None),
        },
        _ => return Ok(None),
    };
    let cover_url = string_field(
        &data,
        &[
            "coverImgUrl",
            "cover_img_url",
            "picUrl",
            "pic_url",
            "coverUrl",
            "cover",
            "picture",
        ],
    )
    .and_then(normalize_cover_url);
    let album = string_field(&data, &["albumName", "album_name", "album"]).map(str::to_string);
    let artist = string_field(&data, &["artistName", "artist_name", "artist"]).map(str::to_string);
    let year = ["publishTime", "publish_time"]
        .iter()
        .find_map(|key| data.get(*key))
        .and_then(format_release_date);
    if cover_url.is_none() && album.is_none() && artist.is_none() && year.is_none() {
        return Ok(None);
    }
    Ok(Some(SongDetailMeta {
        cover_url,
        album,
        artist,
        year,
    }))
}

fn fetch_cover(agent: &ureq::Agent, url: &str) -> Result<Option<CoverArt>, String> {
    let response = match agent
        .get(url)
        .set("User-Agent", USER_AGENT)
        .set("Referer", REFERER)
        .set("Accept", "image/*")
        .call()
    {
        Ok(response) => response,
        Err(ureq::Error::Status(404, _)) => return Ok(None),
        Err(ureq::Error::Status(code, _)) => {
            return Err(format!("NetEase cover request failed (HTTP {code})."));
        }
        Err(ureq::Error::Transport(err)) => {
            return Err(format!("Network error fetching NetEase cover: {err}"));
        }
    };
    let mut bytes = Vec::new();
    response
        .into_reader()
        .take(MAX_COVER_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|err| format!("could not read NetEase cover: {err}"))?;
    if bytes.len() > MAX_COVER_BYTES {
        return Err("NetEase cover image is too large.".to_string());
    }
    if detect_image_mime(&bytes).is_none() {
        return Err("NetEase returned an unrecognized cover image.".to_string());
    }
    CoverArt::new(bytes)
        .map(Some)
        .map_err(|err| err.to_string())
}

fn find_song_array(value: &Value) -> Option<&Vec<Value>> {
    let object = value.as_object()?;
    for key in ["songs", "records"] {
        if let Some(array) = object.get(key).and_then(Value::as_array) {
            return Some(array);
        }
    }
    for child in object.values() {
        if child.is_object()
            && let Some(found) = find_song_array(child)
        {
            return Some(found);
        }
    }
    None
}

fn songs_from_data(data: &Value) -> &[Value] {
    if let Some(array) = data.as_array() {
        return array;
    }
    if let Some(array) = data.get("songs").and_then(Value::as_array) {
        return array;
    }
    find_song_array(data).map(Vec::as_slice).unwrap_or(&[])
}

fn string_field<'a>(object: &'a serde_json::Map<String, Value>, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|key| {
        object
            .get(*key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
    })
}

fn names_from(value: Option<&Value>) -> Vec<String> {
    let Some(array) = value.and_then(Value::as_array) else {
        return Vec::new();
    };
    array
        .iter()
        .filter_map(|entry| match entry {
            Value::String(name) => Some(name.trim().to_string()),
            Value::Object(object) => object
                .get("name")
                .and_then(Value::as_str)
                .map(|name| name.trim().to_string()),
            _ => None,
        })
        .filter(|name| !name.is_empty())
        .collect()
}

fn joined_artists(song: &serde_json::Map<String, Value>) -> String {
    let names = ["artists", "ar"]
        .iter()
        .map(|key| names_from(song.get(*key)))
        .find(|names| !names.is_empty())
        .unwrap_or_default();
    names.join(" / ")
}

fn format_number_field(value: Option<&Value>, total: Option<&Value>, allow_slash: bool) -> String {
    let Some(value) = value else {
        return String::new();
    };
    let text = match value {
        Value::String(text) => text.trim().to_string(),
        Value::Number(number) => number.to_string(),
        _ => return String::new(),
    };
    if text.is_empty() || text == "0" || text.eq_ignore_ascii_case("null") {
        return String::new();
    }
    if text.contains('/') {
        return if allow_slash { text } else { String::new() };
    }
    if text.parse::<u32>().is_err() {
        return String::new();
    }
    let total = total.and_then(|value| match value {
        Value::Number(number) => number.as_u64(),
        Value::String(text) => text.trim().parse::<u64>().ok(),
        _ => None,
    });
    match total {
        Some(total) if total > 0 => format!("{text}/{total}"),
        _ => text,
    }
}

fn number_like(value: Option<&Value>) -> Option<&Value> {
    value.filter(|value| value.is_number() || value.as_str().is_some_and(|t| !t.trim().is_empty()))
}

/// Converts a NetEase release timestamp / date string to `YYYY-MM-DD` (China Standard Time).
fn format_release_date(value: &Value) -> Option<String> {
    match value {
        Value::Number(number) => date_from_timestamp(number.as_i64()?),
        Value::String(text) => {
            let text = text.trim();
            if text.is_empty() || text.eq_ignore_ascii_case("null") {
                return None;
            }
            if let Ok(number) = text.parse::<i64>() {
                return date_from_timestamp(number);
            }
            let bytes = text.as_bytes();
            if bytes.len() >= 10 && bytes[4] == b'-' && bytes[7] == b'-' {
                return Some(text[..10].to_string());
            }
            if let Some((year, rest)) = text.split_once('-') {
                let year: i64 = year.parse().ok()?;
                let month: u32 = rest.get(..2)?.parse().ok()?;
                let day: u32 = rest.get(3..5)?.parse().ok()?;
                if (1..=12).contains(&month) && (1..=31).contains(&day) {
                    return Some(format!("{year:04}-{month:02}-{day:02}"));
                }
            }
            if text.len() == 4 && text.chars().all(|ch| ch.is_ascii_digit()) {
                return Some(text.to_string());
            }
            None
        }
        _ => None,
    }
}

fn date_from_timestamp(timestamp: i64) -> Option<String> {
    if timestamp <= 0 {
        return None;
    }
    // NetEase publishes release dates as milliseconds; accept seconds too.
    let millis = if timestamp >= 100_000_000_000 {
        timestamp
    } else {
        timestamp.saturating_mul(1000)
    };
    let seconds = millis.div_euclid(1000) + 8 * 3600;
    let days = seconds.div_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    if !(1000..=9999).contains(&year) {
        return None;
    }
    Some(format!("{year:04}-{month:02}-{day:02}"))
}

/// Howard Hinnant's `civil_from_days`: days since 1970-01-01 → (year, month, day).
fn civil_from_days(days_since_epoch: i64) -> (i64, u32, u32) {
    let z = days_since_epoch + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if month <= 2 { year + 1 } else { year }, month, day)
}

/// Normalizes a cover URL and asks the NetEase image CDN for a 1200 px image.
fn normalize_cover_url(raw: &str) -> Option<String> {
    let raw = raw.trim();
    let normalized = if let Some(rest) = raw.strip_prefix("//") {
        format!("https://{rest}")
    } else {
        raw.to_string()
    };
    if !(normalized.starts_with("https://") || normalized.starts_with("http://")) {
        return None;
    }
    Some(if normalized.contains("param=") {
        normalized
    } else if normalized.contains('?') {
        format!("{normalized}&param=1200y1200")
    } else {
        format!("{normalized}?param=1200y1200")
    })
}

fn search_cover_url(
    song: &serde_json::Map<String, Value>,
    album: Option<&serde_json::Map<String, Value>>,
) -> Option<String> {
    let keys = [
        "coverImgUrl",
        "cover_img_url",
        "picUrl",
        "pic_url",
        "coverUrl",
        "cover",
        "picture",
    ];
    let raw = album
        .and_then(|album| string_field(album, &keys))
        .or_else(|| string_field(song, &keys))?;
    normalize_cover_url(raw)
}

/// Picks the ID accepted by `song/detail/get/v2` (`songId` is the encrypted hex ID in the
/// current API). Legacy search shapes with only a numeric `id` and no `originalId` are skipped.
fn detail_song_id(song: &serde_json::Map<String, Value>) -> Option<String> {
    let direct = ["songId", "encryptedId"]
        .iter()
        .find_map(|key| song.get(*key).and_then(Value::as_str))
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(str::to_string);
    if direct.is_some() {
        return direct;
    }
    let id = song.get("id")?;
    let text = match id {
        Value::String(text) => text.trim().to_string(),
        Value::Number(number) if song.contains_key("originalId") => number.to_string(),
        _ => return None,
    };
    if text.is_empty() {
        return None;
    }
    // Current API songs expose both `originalId` and an encrypted `id`; only use it when the
    // response clearly follows that shape (avoids detail calls for legacy numeric-only IDs).
    let looks_encrypted = text.len() >= 16 && text.chars().all(|ch| ch.is_ascii_hexdigit());
    if song.contains_key("originalId") || looks_encrypted {
        Some(text)
    } else {
        None
    }
}

/// Converts NetEase's millisecond duration (`duration` or `dt`) into positive seconds.
fn duration_secs_from_ms(value: Option<&Value>) -> Option<f64> {
    let millis = match value? {
        Value::Number(number) => number.as_f64()?,
        Value::String(text) => text.trim().parse::<f64>().ok()?,
        _ => return None,
    };
    (millis.is_finite() && millis > 0.0).then(|| millis / 1000.0)
}

fn parse_song(song: &serde_json::Map<String, Value>) -> Option<NeteaseCandidate> {
    let title = string_field(song, &["name", "title"])?;
    let artist = joined_artists(song);
    let album = song
        .get("album")
        .or_else(|| song.get("al"))
        .and_then(Value::as_object);
    let album_name = album
        .and_then(|album| string_field(album, &["name", "title"]))
        .unwrap_or("")
        .to_string();
    let album_artist = album
        .map(|album| {
            let names = names_from(album.get("artists").or_else(|| album.get("ar")));
            names.join(" / ")
        })
        .filter(|names| !names.is_empty())
        .unwrap_or_else(|| artist.clone());

    let release_value = album
        .and_then(|album| {
            [
                "publishTime",
                "publish_time",
                "releaseDate",
                "release_date",
                "year",
            ]
            .iter()
            .find_map(|key| album.get(*key))
        })
        .or_else(|| {
            ["publishTime", "publish_time", "releaseDate", "release_date"]
                .iter()
                .find_map(|key| song.get(*key))
        });
    let year = release_value
        .and_then(format_release_date)
        .unwrap_or_default();

    let track = format_number_field(
        number_like(
            ["trackNumber", "track_number", "trackNo", "no", "track"]
                .iter()
                .find_map(|key| song.get(*key)),
        ),
        number_like(
            ["trackCount", "track_count", "trackTotal", "totalTracks"]
                .iter()
                .find_map(|key| song.get(*key))
                .or_else(|| album.and_then(|album| album.get("trackCount"))),
        ),
        true,
    );
    let disc = format_number_field(
        number_like(
            ["discNumber", "disc_number", "discNo", "disc", "cd"]
                .iter()
                .find_map(|key| song.get(*key)),
        ),
        number_like(
            ["discCount", "disc_count", "discTotal"]
                .iter()
                .find_map(|key| song.get(*key)),
        ),
        true,
    );

    let genre = string_field(song, &["genre"])
        .map(str::to_string)
        .or_else(|| {
            let tags = names_from(song.get("genres").or_else(|| song.get("tags")));
            if tags.is_empty() {
                None
            } else {
                Some(tags.join(" / "))
            }
        })
        .unwrap_or_default();

    let cover_url = search_cover_url(song, album);
    let song_id = detail_song_id(song);
    let detail_song_id = if cover_url.is_none() {
        song_id.clone()
    } else {
        None
    };
    let duration_secs = duration_secs_from_ms(song.get("duration").or_else(|| song.get("dt")));

    Some(NeteaseCandidate {
        detail_song_id,
        song_id,
        duration_secs,
        outcome: LookupOutcome {
            title: title.to_string(),
            artist,
            album: album_name,
            album_artist,
            year,
            genre,
            track,
            disc,
            cover: None,
            cover_error: None,
            score: 100,
        },
        cover_url,
    })
}

/// Parses all usable songs from a search response into selectable candidates, preserving the
/// service's relevance order. Songs marked `visible: false` are kept because they can still be
/// the best metadata match (for example when they are region- or subscription-restricted).
fn candidates_from_search_value(
    data: &Value,
    keyword: &str,
    title: &str,
    artist: &str,
) -> Result<Vec<NeteaseCandidate>, NeteaseError> {
    let songs = songs_from_data(data);
    let candidates: Vec<NeteaseCandidate> = songs
        .iter()
        .filter_map(Value::as_object)
        .filter_map(|song| {
            parse_song(song).map(|mut candidate| {
                if candidate.outcome.title.is_empty() {
                    candidate.outcome.title = title.to_string();
                }
                if candidate.outcome.artist.is_empty() {
                    candidate.outcome.artist = artist.to_string();
                }
                if candidate.outcome.album_artist.is_empty() {
                    candidate.outcome.album_artist = candidate.outcome.artist.clone();
                }
                candidate
            })
        })
        .collect();
    if candidates.is_empty() {
        return Err(NeteaseError::NoMatch(format!(
            "No NetEase Cloud Music match found for “{keyword}”. Check the spelling and try again."
        )));
    }
    Ok(candidates)
}

/// First-candidate convenience wrapper retained for existing tests and `search_song`.
#[cfg(test)]
fn outcome_from_search_value(
    data: &Value,
    keyword: &str,
    title: &str,
    artist: &str,
) -> Result<NeteaseCandidate, NeteaseError> {
    candidates_from_search_value(data, keyword, title, artist)?
        .into_iter()
        .next()
        .ok_or_else(|| {
            NeteaseError::NoMatch(format!(
                "No NetEase Cloud Music match found for “{keyword}”. Check the spelling and try again."
            ))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::signature::{RSA_PKCS1_2048_8192_SHA256, UnparsedPublicKey};
    use std::io::{ErrorKind, Write};
    use std::net::{TcpListener, TcpStream};
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::thread;
    use std::time::Instant;

    /// Throwaway test-only RSA key (never used outside unit tests).
    const TEST_PRIVATE_KEY: &str = "MIIEvgIBADANBgkqhkiG9w0BAQEFAASCBKgwggSkAgEAAoIBAQCwz6BprSNt9vUFipF0/JbR/IZN6asxTZtajMh0Ix4+HcYMAf6WuKwAYYhyJ3LGN3Y8b593OKgD1F79JqhSm2XdPqCL/RqD+aCMsuhsHp3EOsOOv5QJtycgVdGo3Cyc8KS07rG0gSKetRYjwFixsu27a0u2axKDnQgYnb2R7Tg/oTUTqEGebioFEpvw0Hl2DDUSnHllnsTFHE0R0K4etsF0m/A2D9LrrocVdkRVQkjmOoH45bwnMeleKS8Nm+y4kVZEHl0Otn16yR84K4eTzBiGeKgBc6Jeo5F/WusuYjMldNnHo6Ss9PHSvow0J56yQj5ER1Oitmyf3jc3lrXxmzJdAgMBAAECggEAGw6a4LETI+fP1RpAaiOhPN8k+lVQ0kmrBW9X2ZXqMd1CimHfwNbf02sZg0aQJM8l89etEoSECZn9M0YwKfwH2ZSU4vdHkHyp2f4i3TDOOdI4TOb6U4ZIoYUggXO4DAgzXFDOtu2wC5NwoOX1bLQR90VTH8ZA3g0wyPuSn/sqSWoz1Xxr4RL3ybtEwKLTuiWofRDRYRFLXb+v8idOcvUeeTTGMfroNvJUzLAAneJUKh8OtQk3rVxEia1MMGMK0cXr1gbI//n5y8u9ds6V2kzWvMlUVUaR0nVwpZbRcYOSul2zzA6Unl2ThZCsMpte9zXixif/nZ0R30Ki6lqO+23LzQKBgQDeBFnf1De1t155LiK/3QAJR+DJ/X39t2JXD5rQ7AVuEKIM0eF7VHFwSTe45plW/i8KMdIBFZ+tAzUdRAXG2moKlSmgkgVwhZ5iluKBo+D5jRsDWE7rL1e15hZwL7gT+Q33WLLW2T3ntOyXeo2ADGTWjU1r8a1FLIOOMLFJT6NckwKBgQDL3+XejFd2gaXHH+kDNyVFu73X8eZqAqWS0Zo+CW2erxE1cCZsk600oyCEskENkKnpd8uaBfVUh6DIGh10sluIIVj54hTWY5Qgf8s9aHXAaPAoxIkHt+4frPy54d7tyECkdmJ0NOm2IeY6yWNaFUOWBI4w9gPVEeILqNitpc17TwKBgQCMtpND4txARu0QvuX1VpvMRgs52nk9Ejq41UIZQk4auV4L5AYWRan0MeOoRDdRxJ6JxpPEbjEa1dqXJuLGau4ksO+GPqZF79o3wEvlQLm5UO6bCyBRvVrJBgCYsBXqSsLITyZiN6QdtDTzuQ/v5WsP9NTqIm3gVts2hrQGs/vlEwKBgF/ZDH37Zuc8/o5GL0smsuw83nzWqifuxJ7o0eYWkqXG0oVYC4iCSSz1AEXCdBkHiQpNGrh30qYB+ZH5zR1e+O9gFi+snXVJbYt16TwejzV9YGMaOv4Y9+eGcW6GhUMvIUzwp0rQ0YuiFlZO9dmVI6g0zhCwqI6UkLxAjlXdHGS7AoGBAKdvSbAZw52z+isKwDSNkHk+c2wyOUpRfgNn6GPtf/jp4H9x/VObi0VKmKsGKHFEeQXrSf5g4nwDFMyxMETj3Zr4X+u5jA3EvqPcovbqEuZSDp7N0aslKlygRkAIygBCOFE0RFPt10infLJkr7IbABxdTT82zKtwwfKCpXeT5Olw";
    /// PKCS#1 `RSAPublicKey` DER matching [`TEST_PRIVATE_KEY`] (ring's RSA verifier wants PKCS#1).
    const TEST_PUBLIC_KEY: &str = "MIIBCgKCAQEAsM+gaa0jbfb1BYqRdPyW0fyGTemrMU2bWozIdCMePh3GDAH+lrisAGGIcidyxjd2PG+fdzioA9Re/SaoUptl3T6gi/0ag/mgjLLobB6dxDrDjr+UCbcnIFXRqNwsnPCktO6xtIEinrUWI8BYsbLtu2tLtmsSg50IGJ29ke04P6E1E6hBnm4qBRKb8NB5dgw1Epx5ZZ7ExRxNEdCuHrbBdJvwNg/S666HFXZEVUJI5jqB+OW8JzHpXikvDZvsuJFWRB5dDrZ9eskfOCuHk8wYhnioAXOiXqORf1rrLmIzJXTZx6OkrPTx0r6MNCeeskI+REdTorZsn943N5a18ZsyXQIDAQAB";

    fn test_agent() -> ureq::Agent {
        ureq::AgentBuilder::new()
            .user_agent(USER_AGENT)
            .try_proxy_from_env(false)
            .timeout(Duration::from_secs(5))
            .build()
    }

    fn logo_png() -> Vec<u8> {
        std::fs::read(
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("assets")
                .join("TagTune.png"),
        )
        .unwrap()
    }

    fn parse_query(query: &str) -> BTreeMap<String, String> {
        query
            .split('&')
            .filter(|pair| !pair.is_empty())
            .map(|pair| {
                let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
                (percent_decode(key), percent_decode(value))
            })
            .collect()
    }

    fn percent_decode(input: &str) -> String {
        let bytes = input.as_bytes();
        let mut out = Vec::with_capacity(bytes.len());
        let mut index = 0;
        while index < bytes.len() {
            match bytes[index] {
                b'%' if index + 2 < bytes.len() => {
                    let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).unwrap_or("");
                    let value = u8::from_str_radix(hex, 16).unwrap_or(b'?');
                    out.push(value);
                    index += 3;
                }
                b'+' => {
                    out.push(b' ');
                    index += 1;
                }
                byte => {
                    out.push(byte);
                    index += 1;
                }
            }
        }
        String::from_utf8_lossy(&out).into_owned()
    }

    fn verify_signature(params: &BTreeMap<String, String>) -> bool {
        let Some(signature) = params.get("sign").and_then(|sign| BASE64.decode(sign).ok()) else {
            return false;
        };
        let Ok(public_key) = BASE64.decode(TEST_PUBLIC_KEY) else {
            return false;
        };
        let canonical = params
            .iter()
            .filter(|(key, _)| key.as_str() != "sign")
            .map(|(key, value)| format!("{key}={value}"))
            .collect::<Vec<_>>()
            .join("&");
        UnparsedPublicKey::new(&RSA_PKCS1_2048_8192_SHA256, public_key)
            .verify(canonical.as_bytes(), &signature)
            .is_ok()
    }

    #[test]
    fn signing_string_sorts_keys_and_keeps_raw_values() {
        let mut params: BTreeMap<&str, String> = BTreeMap::new();
        params.insert("timestamp", "1700000000000".into());
        params.insert(
            "bizContent",
            r#"{"keyword":"乌鸦 许嵩","limit":10,"offset":0}"#.into(),
        );
        params.insert("appId", "app-123".into());
        params.insert("signType", "RSA_SHA256".into());
        params.insert("accessToken", "token+with/slash=".into());
        params.insert("sign", "ignored".into());
        assert_eq!(
            signing_string(&params),
            "accessToken=token+with/slash=&appId=app-123&bizContent={\"keyword\":\"乌鸦 许嵩\",\"limit\":10,\"offset\":0}&signType=RSA_SHA256&timestamp=1700000000000"
        );
    }

    #[test]
    fn rsa_signature_verifies_and_rejects_changed_input() {
        let data = b"appId=test&bizContent={\"keyword\":\"song\"}&signType=RSA_SHA256&timestamp=1700000000000";
        let signature = rsa_sign_base64_with_key(data, TEST_PRIVATE_KEY).unwrap();
        assert!(!signature.is_empty());
        let public_key = BASE64.decode(TEST_PUBLIC_KEY).unwrap();
        let signature_bytes = BASE64.decode(signature).unwrap();
        let verifier = UnparsedPublicKey::new(&RSA_PKCS1_2048_8192_SHA256, public_key);
        verifier.verify(data, &signature_bytes).unwrap();
        assert!(
            verifier
                .verify(b"appId=test&timestamp=1", &signature_bytes)
                .is_err()
        );
    }

    #[test]
    fn decode_private_key_accepts_base64_pem_and_escaped_newlines() {
        let der = decode_private_key(TEST_PRIVATE_KEY).unwrap();
        let pem = format!(
            "-----BEGIN PRIVATE KEY-----\n{}\n-----END PRIVATE KEY-----\n",
            TEST_PRIVATE_KEY
                .as_bytes()
                .chunks(64)
                .map(|chunk| std::str::from_utf8(chunk).unwrap())
                .collect::<Vec<_>>()
                .join("\n")
        );
        assert_eq!(decode_private_key(&pem).unwrap(), der);
        let escaped =
            format!("-----BEGIN PRIVATE KEY-----\\n{TEST_PRIVATE_KEY}\\n-----END PRIVATE KEY-----");
        assert_eq!(decode_private_key(&escaped).unwrap(), der);
        assert!(matches!(
            decode_private_key("not base64!!"),
            Err(NeteaseError::InvalidConfig(_))
        ));
        assert!(matches!(
            decode_private_key(
                "-----BEGIN RSA PRIVATE KEY-----\nAAAA\n-----END RSA PRIVATE KEY-----"
            ),
            Err(NeteaseError::InvalidConfig(_))
        ));
        assert!(matches!(
            validate_private_key("AAAA"),
            Err(NeteaseError::InvalidConfig(_))
        ));
    }

    #[test]
    fn formats_release_dates_in_china_time() {
        // 2021-05-14 00:00:00 +08:00 == 2021-05-13 16:00:00 UTC.
        assert_eq!(
            date_from_timestamp(1_620_921_600_000).as_deref(),
            Some("2021-05-14")
        );
        assert_eq!(
            date_from_timestamp(1_620_921_600).as_deref(),
            Some("2021-05-14")
        );
        assert_eq!(
            format_release_date(&json!("2021-05-14")).as_deref(),
            Some("2021-05-14")
        );
        assert_eq!(
            format_release_date(&json!("2021-05-14T00:00:00+08:00")).as_deref(),
            Some("2021-05-14")
        );
        assert_eq!(
            format_release_date(&json!("2021-05-14 00:00:00")).as_deref(),
            Some("2021-05-14")
        );
        assert_eq!(format_release_date(&json!(0)), None);
    }

    #[test]
    fn parses_netease_search_shape_and_keeps_invisible_songs_as_candidates() {
        let data = json!({
            "songs": [
                {
                    "originalId": 1,
                    "encryptedId": "AAAA",
                    "name": "不可播放",
                    "visible": false,
                    "artists": [{"name": "歌手 A"}],
                    "album": {"name": "旧专辑"}
                },
                {
                    "originalId": 2,
                    "encryptedId": "BBBB",
                    "name": "乌鸦",
                    "visible": true,
                    "duration": 263000,
                    "artists": [
                        {"name": "许嵩"},
                        {"name": "Guest"}
                    ],
                    "album": {
                        "name": "呼吸之野",
                        "coverImgUrl": "http://p1.music.126.net/cover.jpg",
                        "publishTime": 1620921600000_i64
                    },
                    "trackNumber": 1,
                    "trackCount": 10,
                    "disc": "1",
                    "genre": "Mandopop"
                }
            ]
        });
        let candidates = candidates_from_search_value(&data, "乌鸦 许嵩", "乌鸦", "许嵩").unwrap();
        // Both songs are kept in relevance order, including the one marked visible: false.
        assert_eq!(candidates.len(), 2);
        assert_eq!(candidates[0].outcome.title, "不可播放");
        assert_eq!(candidates[0].outcome.album, "旧专辑");

        let parsed = &candidates[1];
        assert_eq!(
            parsed.cover_url.as_deref(),
            Some("http://p1.music.126.net/cover.jpg?param=1200y1200")
        );
        let outcome = &parsed.outcome;
        assert_eq!(outcome.title, "乌鸦");
        assert_eq!(outcome.artist, "许嵩 / Guest");
        assert_eq!(outcome.album, "呼吸之野");
        assert_eq!(outcome.album_artist, "许嵩 / Guest");
        assert_eq!(outcome.year, "2021-05-14");
        assert_eq!(outcome.track, "1/10");
        assert_eq!(outcome.disc, "1");
        assert_eq!(outcome.genre, "Mandopop");
        assert!(outcome.cover.is_none());
        assert!(outcome.cover_error.is_none());
    }

    #[test]
    fn converts_netease_millisecond_durations_to_positive_seconds() {
        assert_eq!(duration_secs_from_ms(Some(&json!(204500))), Some(204.5));
        assert_eq!(duration_secs_from_ms(Some(&json!("180000"))), Some(180.0));
        assert_eq!(duration_secs_from_ms(Some(&json!(0))), None);
        assert_eq!(duration_secs_from_ms(Some(&json!(-1000))), None);
        assert_eq!(duration_secs_from_ms(Some(&json!("bad"))), None);
        assert_eq!(duration_secs_from_ms(None), None);
    }

    #[test]
    fn parses_real_netease_records_shape_with_song_level_cover() {
        // Shape returned by the live Open Platform search endpoint (`data.records`, song-level
        // `coverImgUrl`, album object with only id/name, and `visible: false` for restricted songs).
        let data = json!({
            "recordCount": 2,
            "records": [
                {
                    "originalId": 1901371647,
                    "id": "A35745BCDE7CB89FC94A63B81A7D4262",
                    "name": "乌鸦",
                    "visible": false,
                    "artists": [{"name": "许嵩"}],
                    "album": {"originalId": 123, "id": "ALBUM", "name": "呼吸之野"},
                    "coverImgUrl": "http://p1.music.126.net/real-cover.jpg"
                },
                {
                    "originalId": 2,
                    "id": "BBBB",
                    "name": "乌鸦",
                    "visible": true,
                    "artists": [{"name": "其他歌手"}],
                    "album": {"name": "其他专辑"}
                }
            ]
        });
        let candidates = candidates_from_search_value(&data, "乌鸦 许嵩", "乌鸦", "许嵩").unwrap();
        assert_eq!(candidates.len(), 2);
        let first = &candidates[0];
        assert_eq!(first.outcome.title, "乌鸦");
        assert_eq!(first.outcome.artist, "许嵩");
        assert_eq!(first.outcome.album, "呼吸之野");
        assert_eq!(first.outcome.album_artist, "许嵩");
        assert_eq!(
            first.cover_url.as_deref(),
            Some("http://p1.music.126.net/real-cover.jpg?param=1200y1200")
        );
        assert_eq!(
            first.detail_song_id.as_deref(),
            None,
            "a cover URL means no detail call is needed"
        );
        assert_eq!(candidates[1].cover_url, None);
        assert_eq!(
            candidates[1].detail_song_id.as_deref(),
            Some("BBBB"),
            "a candidate without a cover keeps the song ID for detail enrichment"
        );
    }

    #[test]
    fn parses_alternate_song_shapes_and_missing_fields() {
        let data = json!({
            "result": {
                "songs": [
                    {
                        "name": "Song",
                        "ar": [{"name": "Artist A"}, {"name": "Artist B"}],
                        "al": {"name": "Album", "picUrl": "//p2.music.126.net/a.jpg?x=1"},
                        "publishTime": "2020-01-02",
                        "no": 3,
                        "cd": "2"
                    }
                ]
            }
        });
        let parsed = outcome_from_search_value(&data, "Song Artist", "Song", "Artist A").unwrap();
        assert_eq!(
            parsed.cover_url.as_deref(),
            Some("https://p2.music.126.net/a.jpg?x=1&param=1200y1200")
        );
        let outcome = &parsed.outcome;
        assert_eq!(outcome.artist, "Artist A / Artist B");
        assert_eq!(outcome.album, "Album");
        assert_eq!(outcome.album_artist, "Artist A / Artist B");
        assert_eq!(outcome.year, "2020-01-02");
        assert_eq!(outcome.track, "3");
        assert_eq!(outcome.disc, "2");

        let empty = outcome_from_search_value(&json!({"songs": []}), "乌鸦 许嵩", "乌鸦", "许嵩")
            .unwrap_err();
        assert!(matches!(empty, NeteaseError::NoMatch(_)));
        let missing = outcome_from_search_value(
            &json!({"data": {"records": [{"name": "Only Title"}]}}),
            "Only Title",
            "Only Title",
            "",
        )
        .unwrap();
        assert_eq!(missing.outcome.title, "Only Title");
        assert_eq!(missing.outcome.album, "");
        assert_eq!(missing.outcome.album_artist, "");
        assert!(missing.cover_url.is_none());
    }

    // ---- Mock HTTP server -------------------------------------------------------------

    #[derive(Clone, Debug)]
    struct CapturedRequest {
        method: String,
        target: String,
        headers: String,
        body: Vec<u8>,
    }

    impl CapturedRequest {
        fn path(&self) -> &str {
            self.target.split('?').next().unwrap_or("")
        }

        fn query(&self) -> BTreeMap<String, String> {
            self.target
                .split_once('?')
                .map(|(_, query)| parse_query(query))
                .unwrap_or_default()
        }

        fn header(&self, name: &str) -> Option<String> {
            let prefix = format!("{}:", name.to_ascii_lowercase());
            self.headers.lines().find_map(|line| {
                let lower = line.to_ascii_lowercase();
                lower
                    .strip_prefix(&prefix)
                    .map(|value| value.trim().to_string())
            })
        }
    }

    #[derive(Clone)]
    struct MockResponse {
        status: &'static str,
        content_type: &'static str,
        body: Vec<u8>,
    }

    impl MockResponse {
        fn json(body: impl Into<String>) -> Self {
            Self {
                status: "200 OK",
                content_type: "application/json",
                body: body.into().into_bytes(),
            }
        }

        fn png(body: Vec<u8>) -> Self {
            Self {
                status: "200 OK",
                content_type: "image/png",
                body,
            }
        }
    }

    type Responder = Box<dyn Fn(&CapturedRequest) -> MockResponse + Send + Sync>;

    struct MockState {
        requests: Mutex<Vec<CapturedRequest>>,
        responder: Responder,
        stop: AtomicBool,
        handles: Mutex<Vec<thread::JoinHandle<()>>>,
    }

    fn start_mock_server(
        responder: impl Fn(&CapturedRequest) -> MockResponse + Send + Sync + 'static,
    ) -> (String, Arc<MockState>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let addr = listener.local_addr().unwrap();
        let state = Arc::new(MockState {
            requests: Mutex::new(Vec::new()),
            responder: Box::new(responder),
            stop: AtomicBool::new(false),
            handles: Mutex::new(Vec::new()),
        });
        let server_state = Arc::clone(&state);
        let thread = thread::spawn(move || {
            while !server_state.stop.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let state = Arc::clone(&server_state);
                        let handle = thread::spawn(move || {
                            let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
                            let Some(request) = read_request(&mut stream) else {
                                return;
                            };
                            let response = (state.responder)(&request);
                            state.requests.lock().unwrap().push(request);
                            write_response(&mut stream, response);
                        });
                        server_state.handles.lock().unwrap().push(handle);
                    }
                    Err(err) if err.kind() == ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5))
                    }
                    Err(_) => break,
                }
            }
        });
        state.handles.lock().unwrap().push(thread);
        (format!("http://{addr}"), state)
    }

    fn stop_mock_server(state: &Arc<MockState>) {
        state.stop.store(true, Ordering::SeqCst);
        for handle in state.handles.lock().unwrap().drain(..) {
            let _ = handle.join();
        }
    }

    fn read_request(stream: &mut TcpStream) -> Option<CapturedRequest> {
        let mut bytes = Vec::new();
        let mut buf = [0u8; 1024];
        let deadline = Instant::now() + Duration::from_secs(3);
        let header_end = loop {
            if Instant::now() >= deadline {
                return None;
            }
            match stream.read(&mut buf) {
                Ok(0) => return None,
                Ok(n) => {
                    bytes.extend_from_slice(&buf[..n]);
                    if let Some(position) =
                        bytes.windows(4).position(|window| window == b"\r\n\r\n")
                    {
                        break position + 4;
                    }
                }
                Err(_) => return None,
            }
        };
        let head = String::from_utf8_lossy(&bytes[..header_end]).into_owned();
        let mut lines = head.lines();
        let first_line = lines.next().unwrap_or("");
        let mut parts = first_line.split_whitespace();
        let method = parts.next().unwrap_or("").to_string();
        let target = parts.next().unwrap_or("").to_string();
        let headers = head.clone();
        let content_length = head
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.trim()
                    .eq_ignore_ascii_case("content-length")
                    .then(|| value.trim().parse::<usize>().ok())
                    .flatten()
            })
            .unwrap_or(0);
        let mut body = bytes[header_end..].to_vec();
        while body.len() < content_length && Instant::now() < deadline {
            match stream.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => body.extend_from_slice(&buf[..n]),
                Err(_) => break,
            }
        }
        body.truncate(content_length);
        Some(CapturedRequest {
            method,
            target,
            headers,
            body,
        })
    }

    fn write_response(stream: &mut TcpStream, response: MockResponse) {
        let head = format!(
            "HTTP/1.1 {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            response.status,
            response.content_type,
            response.body.len()
        );
        let _ = stream.write_all(head.as_bytes());
        let _ = stream.write_all(&response.body);
        let _ = stream.flush();
    }

    fn assert_common_headers(request: &CapturedRequest) {
        assert_eq!(
            request.header("user-agent").as_deref(),
            Some(USER_AGENT),
            "{:?}",
            request.headers
        );
        assert_eq!(request.header("referer").as_deref(), Some(REFERER));
    }

    fn assert_signed_query(request: &CapturedRequest) -> BTreeMap<String, String> {
        assert_eq!(request.method, "GET");
        let query = request.query();
        assert_eq!(query.get("appId").map(String::as_str), Some("app-test"));
        assert_eq!(
            query.get("signType").map(String::as_str),
            Some("RSA_SHA256")
        );
        assert_eq!(
            query.get("accessToken").map(String::as_str),
            Some("user-token")
        );
        assert_eq!(
            query.get("timestamp").map(String::as_str),
            Some("1700000000123")
        );
        assert!(
            verify_signature(&query),
            "query signature should verify: {query:?}"
        );
        let device: Value = serde_json::from_str(query.get("device").expect("device")).unwrap();
        assert_eq!(device["deviceType"], "openapi");
        assert_eq!(device["os"], "ncmcli");
        assert_eq!(device["appVer"], "0.1.7");
        assert_eq!(device["channel"], "ncmcli");
        assert_eq!(device["brand"], "ncmcli");
        assert_eq!(device["deviceId"], "ncmcli_0123456789abcdef01234567");
        query
    }

    #[test]
    fn search_sends_signed_get_and_downloads_cover() {
        let png = logo_png();
        let (base, server) = start_mock_server({
            let png = png.clone();
            move |request| {
                if request.path() == SEARCH_PATH {
                    MockResponse::json(format!(
                        r#"{{"code":200,"message":"","data":{{"songs":[{{"originalId":1,"name":"乌鸦","visible":true,"artists":[{{"name":"许嵩"}},{{"name":"Guest"}}],"album":{{"name":"呼吸之野","coverImgUrl":"{}/cover.png","publishTime":1620921600000}},"trackNumber":1,"trackCount":10,"disc":"1"}}]}}}}"#,
                        request
                            .header("host")
                            .map(|host| format!("http://{host}"))
                            .unwrap_or_default()
                    ))
                } else if request.path() == "/cover.png" {
                    MockResponse::png(png.clone())
                } else {
                    MockResponse {
                        status: "404 Not Found",
                        content_type: "text/plain",
                        body: b"not found".to_vec(),
                    }
                }
            }
        });
        let result = search_song_with(
            &test_agent(),
            &base,
            "app-test",
            TEST_PRIVATE_KEY,
            "ncmcli_0123456789abcdef01234567",
            "user-token",
            "乌鸦",
            "许嵩",
            1_700_000_000_123,
        );
        stop_mock_server(&server);
        let outcome = result.unwrap();
        assert_eq!(outcome.title, "乌鸦");
        assert_eq!(outcome.artist, "许嵩 / Guest");
        assert_eq!(outcome.album, "呼吸之野");
        assert_eq!(outcome.album_artist, "许嵩 / Guest");
        assert_eq!(outcome.year, "2021-05-14");
        assert_eq!(outcome.track, "1/10");
        assert_eq!(outcome.disc, "1");
        assert!(
            outcome.cover_error.is_none(),
            "cover error: {:?}",
            outcome.cover_error
        );
        let cover = outcome.cover.expect("cover downloaded");
        assert_eq!(cover.mime, "image/png");
        assert_eq!(cover.data, png);

        let requests = server.requests.lock().unwrap();
        assert_eq!(requests.len(), 2, "search + cover: {requests:?}");
        let search = &requests[0];
        assert_common_headers(search);
        let query = assert_signed_query(search);
        let biz: Value =
            serde_json::from_str(query.get("bizContent").expect("bizContent")).unwrap();
        // NetEase search uses the song title only and requests one page of 10 candidates.
        assert_eq!(biz, json!({"keyword": "乌鸦", "limit": 10, "offset": 0}));
        let cover_request = &requests[1];
        assert_eq!(cover_request.method, "GET");
        assert_eq!(cover_request.path(), "/cover.png");
        assert!(
            cover_request.target.contains("param=1200y1200"),
            "{}",
            cover_request.target
        );
        assert_common_headers(cover_request);
    }

    #[test]
    fn search_enriches_cover_from_song_detail_when_search_has_none() {
        let png = logo_png();
        let (base, server) = start_mock_server({
            let png = png.clone();
            move |request| {
                let host = request.header("host").unwrap_or_default();
                if request.path() == SEARCH_PATH {
                    MockResponse::json(
                        r#"{"code":200,"data":{"songs":[{"originalId":2,"id":"A35745BCDE7CB89FC94A63B81A7D4262","name":"乌鸦","visible":true,"artists":[{"name":"许嵩"}],"album":{"name":""}}]}}"#,
                    )
                } else if request.path() == SONG_DETAIL_PATH {
                    MockResponse::json(format!(
                        r#"{{"code":200,"data":{{"name":"乌鸦","artistName":"许嵩","albumName":"呼吸之野","coverImgUrl":"http://{host}/detail-cover.png","publishTime":1620921600000}}}}"#
                    ))
                } else if request.path() == "/detail-cover.png" {
                    MockResponse::png(png.clone())
                } else {
                    MockResponse {
                        status: "404 Not Found",
                        content_type: "text/plain",
                        body: b"not found".to_vec(),
                    }
                }
            }
        });
        let result = search_song_with(
            &test_agent(),
            &base,
            "app-test",
            TEST_PRIVATE_KEY,
            "ncmcli_0123456789abcdef01234567",
            "user-token",
            "乌鸦",
            "许嵩",
            1_700_000_000_123,
        );
        stop_mock_server(&server);
        let outcome = result.unwrap();
        assert_eq!(outcome.title, "乌鸦");
        assert_eq!(outcome.artist, "许嵩");
        assert_eq!(outcome.album, "呼吸之野");
        assert_eq!(outcome.album_artist, "许嵩");
        assert_eq!(outcome.year, "2021-05-14");
        assert!(outcome.cover_error.is_none(), "{:?}", outcome.cover_error);
        assert_eq!(outcome.cover.expect("cover from detail").data, png);

        let requests = server.requests.lock().unwrap();
        assert_eq!(requests.len(), 3, "search + detail + cover: {requests:?}");
        let detail = &requests[1];
        assert_eq!(detail.method, "GET");
        assert_eq!(detail.path(), SONG_DETAIL_PATH);
        assert_common_headers(detail);
        let query = detail.query();
        assert_eq!(
            query.get("accessToken").map(String::as_str),
            Some("user-token")
        );
        assert_eq!(
            query.get("timestamp").map(String::as_str),
            Some("1700000000124")
        );
        assert!(
            verify_signature(&query),
            "detail signature should verify: {query:?}"
        );
        let biz: Value =
            serde_json::from_str(query.get("bizContent").expect("bizContent")).unwrap();
        assert_eq!(biz["songId"], "A35745BCDE7CB89FC94A63B81A7D4262");
        assert!(biz.get("withUrl").is_some());
    }

    #[test]
    fn search_returns_multiple_candidates_and_resolves_only_the_selected_song() {
        let png = logo_png();
        let (base, server) = start_mock_server({
            let png = png.clone();
            move |request| {
                let host = request.header("host").unwrap_or_default();
                if request.path() == SEARCH_PATH {
                    MockResponse::json(format!(
                        r#"{{"code":200,"data":{{"recordCount":7,"records":[
                            {{"originalId":1,"id":"11111111111111111111111111111111","name":"乌鸦 (Live)","visible":true,"artists":[{{"name":"许嵩"}}],"album":{{"name":"Live 专辑","coverImgUrl":"http://{host}/live.png"}}}},
                            {{"originalId":2,"id":"A35745BCDE7CB89FC94A63B81A7D4262","name":"乌鸦","visible":true,"artists":[{{"name":"许嵩"}}],"album":{{"name":""}}}}
                        ]}}}}"#
                    ))
                } else if request.path() == SONG_DETAIL_PATH {
                    MockResponse::json(format!(
                        r#"{{"code":200,"data":{{"albumName":"呼吸之野","artistName":"许嵩","coverImgUrl":"http://{host}/selected.png","publishTime":1620921600000}}}}"#
                    ))
                } else if request.path() == "/selected.png" || request.path() == "/live.png" {
                    MockResponse::png(png.clone())
                } else {
                    MockResponse {
                        status: "404 Not Found",
                        content_type: "text/plain",
                        body: b"not found".to_vec(),
                    }
                }
            }
        });
        let agent = test_agent();
        let page = search_candidates_with(
            &agent,
            &base,
            "app-test",
            TEST_PRIVATE_KEY,
            "ncmcli_0123456789abcdef01234567",
            "user-token",
            "乌鸦",
            0,
            SEARCH_PAGE_SIZE,
            1_700_000_000_000,
        )
        .unwrap();
        // `recordCount` (or `total`) becomes the overall result total used by the pager.
        assert_eq!(page.total, 7);
        assert_eq!(page.offset, 0);
        assert_eq!(page.limit, 10);
        let candidates = page.candidates;
        // Search alone must not download any cover or call the detail endpoint.
        assert_eq!(server.requests.lock().unwrap().len(), 1);
        assert_eq!(candidates.len(), 2);
        assert_eq!(candidates[0].outcome.title, "乌鸦 (Live)");
        assert_eq!(candidates[0].outcome.album, "Live 专辑");
        assert_eq!(candidates[1].outcome.title, "乌鸦");
        assert_eq!(candidates[1].outcome.artist, "许嵩");
        assert_eq!(candidates[1].outcome.album, "");

        // Picker thumbnails use the 500x500 variant; candidates without a cover URL have none.
        let thumbnail = fetch_thumbnail_with(&agent, &candidates[0]).expect("candidate thumbnail");
        assert_eq!(thumbnail, png);
        assert!(fetch_thumbnail_with(&agent, &candidates[1]).is_none());

        // Choosing the second candidate resolves its metadata/cover only.
        let selected = resolve_candidate_with(
            &agent,
            &base,
            "app-test",
            TEST_PRIVATE_KEY,
            "ncmcli_0123456789abcdef01234567",
            "user-token",
            &candidates[1],
            1_700_000_000_001,
        )
        .unwrap();
        assert_eq!(selected.title, "乌鸦");
        assert_eq!(selected.artist, "许嵩");
        assert_eq!(selected.album, "呼吸之野");
        assert_eq!(selected.album_artist, "许嵩");
        assert_eq!(selected.year, "2021-05-14");
        assert_eq!(selected.cover.expect("selected cover").data, png);
        stop_mock_server(&server);

        let requests = server.requests.lock().unwrap();
        assert_eq!(
            requests.len(),
            4,
            "search + thumbnail + detail + selected cover: {requests:?}"
        );
        assert_eq!(requests[0].path(), SEARCH_PATH);
        assert_eq!(requests[1].path(), "/live.png");
        assert!(
            requests[1].target.contains("param=500y500"),
            "{}",
            requests[1].target
        );
        assert_eq!(requests[2].path(), SONG_DETAIL_PATH);
        assert_eq!(requests[3].path(), "/selected.png");
    }

    #[test]
    fn search_next_page_sends_offset_and_limit_and_reports_total() {
        let (base, server) = start_mock_server(|request| {
            if request.path() == SEARCH_PATH {
                MockResponse::json(
                    r#"{"code":200,"data":{"recordCount":321,"records":[
                        {"originalId":11,"id":"11111111111111111111111111111111","name":"乌鸦 (Live)","visible":true,"artists":[{"name":"许嵩"}],"album":{"name":"Live 专辑"}},
                        {"originalId":12,"id":"22222222222222222222222222222222","name":"乌鸦","visible":true,"artists":[{"name":"许嵩"}],"album":{"name":"呼吸之野"},"coverImgUrl":"http://127.0.0.1/cover.jpg"}
                    ]}}"#,
                )
            } else {
                MockResponse {
                    status: "404 Not Found",
                    content_type: "text/plain",
                    body: b"not found".to_vec(),
                }
            }
        });
        let page = search_candidates_with(
            &test_agent(),
            &base,
            "app-test",
            TEST_PRIVATE_KEY,
            "ncmcli_0123456789abcdef01234567",
            "user-token",
            "乌鸦",
            10,
            SEARCH_PAGE_SIZE,
            1_700_000_000_100,
        )
        .unwrap();
        stop_mock_server(&server);
        assert_eq!(page.total, 321);
        assert_eq!(page.offset, 10);
        assert_eq!(page.limit, 10);
        assert_eq!(page.candidates.len(), 2);
        assert_eq!(page.candidates[0].outcome.title, "乌鸦 (Live)");
        assert_eq!(page.candidates[1].outcome.album, "呼吸之野");

        let requests = server.requests.lock().unwrap();
        assert_eq!(requests.len(), 1);
        let query = requests[0].query();
        assert_eq!(
            query.get("timestamp").map(String::as_str),
            Some("1700000000100")
        );
        assert!(verify_signature(&query));
        let biz: Value =
            serde_json::from_str(query.get("bizContent").expect("bizContent")).unwrap();
        assert_eq!(biz, json!({"keyword": "乌鸦", "limit": 10, "offset": 10}));
    }

    #[test]
    fn transport_errors_do_not_expose_signed_url_or_tokens() {
        let err = test_agent()
            .get("http://127.0.0.1:1/openapi/search?accessToken=secret-token&sign=secret-sign")
            .call()
            .unwrap_err();
        match handle_transport_error(err) {
            NeteaseError::Network(detail) => {
                assert!(!detail.contains("secret-token"), "{detail}");
                assert!(!detail.contains("secret-sign"), "{detail}");
                assert!(!detail.contains("http://"), "{detail}");
                assert!(!detail.is_empty(), "transport kind/message should be kept");
            }
            other => panic!("expected a network error, got {other:?}"),
        }
    }

    #[test]
    fn search_maps_login_and_business_errors() {
        for (body, expected) in [
            (
                r#"{"code":301,"message":"用户未授权当前接口"}"#,
                NeteaseError::LoginRequired,
            ),
            (
                r#"{"code":2509,"msg":"缺少accessToken参数"}"#,
                NeteaseError::LoginRequired,
            ),
            (
                r#"{"code":300,"message":"应用未授权当前接口"}"#,
                NeteaseError::NotAuthorized("应用未授权当前接口".into()),
            ),
            (
                r#"{"code":1402,"message":"非法sign参数"}"#,
                NeteaseError::Api {
                    code: 1402,
                    message: "非法sign参数".into(),
                },
            ),
        ] {
            let (base, server) = start_mock_server(move |_| MockResponse::json(body));
            let result = search_song_with(
                &test_agent(),
                &base,
                "app-test",
                TEST_PRIVATE_KEY,
                "ncmcli_0123456789abcdef01234567",
                "user-token",
                "乌鸦",
                "许嵩",
                1_700_000_000_123,
            );
            stop_mock_server(&server);
            assert_eq!(result.unwrap_err(), expected);
        }
    }

    #[test]
    fn strips_json_metadata_from_netease_lrc_boundaries() {
        let raw = "\u{feff}{\"t\":0,\"c\":[{\"tx\":\"作词: 许嵩\"}]}\n\n[ti:乌鸦]\n[00:00.00]第一行\n[00:10.00]第二行\n{\"t\":20,\"c\":[{\"tx\":\"制作人: 许嵩\"}]}\n\"extra\"\n";
        assert_eq!(
            sanitize_netease_lrc(raw),
            "[ti:乌鸦]\n[00:00.00]第一行\n[00:10.00]第二行"
        );
        // Arrays at both ends are metadata too; regular LRC lines are untouched.
        let arrays = "[\"start\"]\n[00:01.00]only line\n[{\"t\":2}]";
        assert_eq!(sanitize_netease_lrc(arrays), "[00:01.00]only line");
        // JSON-looking text in the middle is preserved; only boundaries are stripped.
        let middle = "[00:00.00]a\n{\"t\":5}\n[00:05.00]b";
        assert_eq!(sanitize_netease_lrc(middle), middle);
        // A string containing only JSON metadata becomes empty.
        assert_eq!(sanitize_netease_lrc("{\"t\":0}\n\n[]"), "");
        // Plain LRC without metadata stays intact.
        let plain = "[00:00.00]line";
        assert_eq!(sanitize_netease_lrc(plain), plain);
    }

    #[test]
    fn netease_lyric_values_skip_placeholders_and_strip_metadata() {
        assert_eq!(
            lyric_text_from_value(&json!({
                "code": 200,
                "lrc": {"lyric": "{\"t\":0}\n[00:00.00]hello\n{\"t\":1}"}
            })),
            Some("[00:00.00]hello".to_string())
        );
        assert_eq!(lyric_text_from_value(&json!({"lrc": {"lyric": ""}})), None);
        assert_eq!(
            lyric_text_from_value(&json!({"lrc": {"lyric": "[00:00.00]暂无歌词"}})),
            None
        );
        assert_eq!(
            lyric_text_from_value(&json!({"nolyric": true, "lrc": {"lyric": "[00:00.00]x"}})),
            None
        );
        assert_eq!(
            lyric_text_from_value(&json!({"uncollected": true, "lrc": {"lyric": "[00:00.00]x"}})),
            None
        );
        assert_eq!(
            lyric_text_from_value(&json!({"pureMusic": true, "lrc": {"lyric": "[00:00.00]x"}})),
            None
        );
    }

    #[test]
    fn open_platform_lyrics_use_signed_search_and_clean_netease_lrc() {
        let lyric_body = json!({
            "code": 200,
            "data": {
                "id": 0,
                "lyric": "{\"t\":0,\"c\":[{\"tx\":\"作词: 许嵩\"}]}\n[00:00.00]第一行\n[00:10.00]第二行\n{\"t\":20,\"c\":[{\"tx\":\"制作人: 许嵩\"}]}",
                "noLyric": false,
                "transLyric": null,
                "txtLyric": ""
            }
        })
        .to_string();
        let (base, server) = start_mock_server(move |request| match request.path() {
            SEARCH_PATH => MockResponse::json(
                r#"{"code":200,"message":"","data":{"songs":[{"originalId":1,"songId":"SONG-HEX-1","name":"乌鸦","visible":true,"duration":263000,"artists":[{"name":"许嵩"}],"album":{"name":"呼吸之野"},"trackNumber":1,"trackCount":10}]}}"#,
            ),
            LYRIC_PATH => MockResponse::json(lyric_body.clone()),
            _ => MockResponse {
                status: "404 Not Found",
                content_type: "text/plain",
                body: b"not found".to_vec(),
            },
        });
        let results = search_lyrics_with(
            &test_agent(),
            &base,
            "app-test",
            TEST_PRIVATE_KEY,
            "ncmcli_0123456789abcdef01234567",
            "user-token",
            " 乌鸦 许嵩 ",
            5,
            1_700_000_000_123,
        )
        .unwrap();
        stop_mock_server(&server);

        assert_eq!(results.len(), 1);
        let hit = &results[0];
        assert_eq!(hit.song_id, "SONG-HEX-1");
        assert_eq!(hit.title, "乌鸦");
        assert_eq!(hit.artist, "许嵩");
        assert_eq!(hit.album, "呼吸之野");
        assert_eq!(hit.duration_secs, Some(263.0));
        assert_eq!(hit.lyrics, "[00:00.00]第一行\n[00:10.00]第二行");

        let requests = server.requests.lock().unwrap();
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[0].path(), SEARCH_PATH);
        assert_eq!(requests[1].path(), LYRIC_PATH);
        // Both calls are signed with the user token.
        let search_query = assert_signed_query(&requests[0]);
        let search_biz: Value =
            serde_json::from_str(search_query.get("bizContent").expect("bizContent")).unwrap();
        assert_eq!(search_biz["keyword"], "乌鸦 许嵩");
        assert_eq!(search_biz["limit"], 5);
        assert_eq!(search_biz["offset"], 0);
        assert_common_headers(&requests[0]);

        let lyric_query = requests[1].query();
        assert_eq!(
            lyric_query.get("appId").map(String::as_str),
            Some("app-test")
        );
        assert_eq!(
            lyric_query.get("accessToken").map(String::as_str),
            Some("user-token")
        );
        assert_eq!(
            lyric_query.get("timestamp").map(String::as_str),
            Some("1700000000124")
        );
        assert!(
            verify_signature(&lyric_query),
            "lyric signature should verify: {lyric_query:?}"
        );
        let lyric_biz: Value =
            serde_json::from_str(lyric_query.get("bizContent").expect("bizContent")).unwrap();
        assert_eq!(lyric_biz, json!({ "songId": "SONG-HEX-1" }));
        assert_common_headers(&requests[1]);
    }

    #[test]
    fn open_platform_lyrics_require_token_and_skip_songs_without_lyrics() {
        let (base, server) = start_mock_server(move |request| match request.path() {
            SEARCH_PATH => MockResponse::json(
                r#"{"code":200,"data":{"songs":[{"originalId":1,"songId":"SONG-1","name":"纯音乐","artists":[{"name":"A"}],"album":{"name":"A"}},{"originalId":2,"songId":"SONG-2","name":"无歌词","artists":[{"name":"B"}],"album":{"name":"B"}}]}}"#,
            ),
            LYRIC_PATH => {
                let query = request.query();
                let biz: Value =
                    serde_json::from_str(query.get("bizContent").map(String::as_str).unwrap_or(""))
                        .unwrap_or(Value::Null);
                match biz.get("songId").and_then(Value::as_str) {
                    Some("SONG-1") => {
                        MockResponse::json(r#"{"code":200,"data":{"noLyric":true,"lyric":""}}"#)
                    }
                    _ => MockResponse::json(
                        r#"{"code":200,"data":{"noLyric":false,"lyric":"[00:00.00]暂无歌词"}}"#,
                    ),
                }
            }
            _ => MockResponse {
                status: "404 Not Found",
                content_type: "text/plain",
                body: b"not found".to_vec(),
            },
        });
        let agent = test_agent();
        let err = search_lyrics_with(
            &agent,
            &base,
            "app-test",
            TEST_PRIVATE_KEY,
            "ncmcli_0123456789abcdef01234567",
            "",
            "歌",
            5,
            1_700_000_000_123,
        )
        .unwrap_err();
        assert_eq!(err, NeteaseError::LoginRequired);
        let results = search_lyrics_with(
            &agent,
            &base,
            "app-test",
            TEST_PRIVATE_KEY,
            "ncmcli_0123456789abcdef01234567",
            "user-token",
            "歌",
            5,
            1_700_000_000_123,
        )
        .unwrap();
        stop_mock_server(&server);
        assert!(results.is_empty());
    }

    #[test]
    fn search_requires_token_and_valid_credentials_before_network() {
        let (base, server) = start_mock_server(|_| MockResponse::json("{}"));
        let agent = test_agent();
        let err = search_song_with(
            &agent,
            &base,
            "app-test",
            TEST_PRIVATE_KEY,
            "ncmcli_0123456789abcdef01234567",
            "",
            "t",
            "a",
            1,
        )
        .unwrap_err();
        assert_eq!(err, NeteaseError::LoginRequired);
        let err = search_song_with(
            &agent,
            &base,
            "app-test",
            "not-a-key",
            "ncmcli_0123456789abcdef01234567",
            "token",
            "t",
            "a",
            1,
        )
        .unwrap_err();
        assert!(matches!(err, NeteaseError::InvalidConfig(_)));
        stop_mock_server(&server);
        assert!(server.requests.lock().unwrap().is_empty());
    }

    #[test]
    fn qr_login_flow_posts_anonymous_login_and_polls_until_confirmed() {
        let polls = Arc::new(Mutex::new(0usize));
        let poll_counter = Arc::clone(&polls);
        let (base, server) = start_mock_server(move |request| match request.path() {
            ANONYMOUS_LOGIN_PATH => MockResponse::json(
                r#"{"code":200,"data":{"accessToken":"anon-token","refreshToken":"anon-refresh","expireTime":86400},"message":""}"#,
            ),
            QR_CREATE_PATH => MockResponse::json(
                r#"{"code":200,"data":{"qrCodeUrl":"https://163cn.tv/test","uniKey":"uni-key-1"}}"#,
            ),
            QR_POLL_PATH => {
                let mut count = poll_counter.lock().unwrap();
                *count += 1;
                let body = match *count {
                    1 => {
                        r#"{"code":200,"data":{"accessToken":null,"status":801,"msg":"等待扫码"}}"#
                    }
                    2 => r#"{"code":200,"data":{"accessToken":null,"status":802,"msg":"已扫码"}}"#,
                    _ => {
                        r#"{"code":200,"data":{"status":803,"msg":"登录成功","accessToken":{"accessToken":"user-token","refreshToken":"user-refresh","expireTime":86400}}}"#
                    }
                };
                MockResponse::json(body)
            }
            _ => MockResponse {
                status: "404 Not Found",
                content_type: "text/plain",
                body: b"not found".to_vec(),
            },
        });
        let agent = test_agent();
        let device_id = "ncmcli_0123456789abcdef01234567";
        let login = start_qr_login_with(
            &agent,
            &base,
            "app-test",
            TEST_PRIVATE_KEY,
            device_id,
            1_700_000_000_000,
        )
        .unwrap();
        assert_eq!(login.url, "https://163cn.tv/test");
        assert_eq!(login.uni_key, "uni-key-1");
        assert_eq!(login.anonymous_token, "anon-token");

        let waiting = poll_qr_login_with(
            &agent,
            &base,
            "app-test",
            TEST_PRIVATE_KEY,
            device_id,
            &login.anonymous_token,
            &login.uni_key,
            1_700_000_001_000,
        )
        .unwrap();
        assert_eq!(waiting, QrPoll::Waiting);
        let scanned = poll_qr_login_with(
            &agent,
            &base,
            "app-test",
            TEST_PRIVATE_KEY,
            device_id,
            &login.anonymous_token,
            &login.uni_key,
            1_700_000_003_000,
        )
        .unwrap();
        assert_eq!(scanned, QrPoll::Scanned);
        let confirmed = poll_qr_login_with(
            &agent,
            &base,
            "app-test",
            TEST_PRIVATE_KEY,
            device_id,
            &login.anonymous_token,
            &login.uni_key,
            1_700_000_005_000,
        )
        .unwrap();
        assert_eq!(
            confirmed,
            QrPoll::Confirmed(NeteaseTokens {
                access_token: "user-token".into(),
                refresh_token: "user-refresh".into(),
                expires_at_ms: 1_700_000_005_000 + 86_400_000,
            })
        );
        stop_mock_server(&server);

        let requests = server.requests.lock().unwrap();
        assert_eq!(requests.len(), 5, "login + qr + 3 polls");

        // Anonymous login: signed JSON POST without accessToken.
        let login_request = &requests[0];
        assert_eq!(login_request.method, "POST");
        assert_eq!(login_request.path(), ANONYMOUS_LOGIN_PATH);
        assert!(
            login_request
                .header("content-type")
                .is_some_and(|value| value.starts_with("application/json")),
            "{:?}",
            login_request.headers
        );
        assert_common_headers(login_request);
        let login_body: BTreeMap<String, Value> =
            serde_json::from_slice(&login_request.body).unwrap();
        assert_eq!(
            login_body.get("appId").and_then(Value::as_str),
            Some("app-test")
        );
        assert_eq!(
            login_body.get("signType").and_then(Value::as_str),
            Some("RSA_SHA256")
        );
        assert_eq!(
            login_body.get("bizContent").and_then(Value::as_str),
            Some(r#"{"clientId":"app-test"}"#)
        );
        assert!(!login_body.contains_key("accessToken"));
        let login_flat: BTreeMap<String, String> = login_body
            .iter()
            .filter_map(|(key, value)| value.as_str().map(|text| (key.clone(), text.to_string())))
            .collect();
        assert!(
            verify_signature(&login_flat),
            "login signature should verify: {login_flat:?}"
        );

        // QR create: signed GET without user token.
        let qr_request = &requests[1];
        assert_eq!(qr_request.method, "GET");
        let qr_query = qr_request.query();
        assert!(!qr_query.contains_key("accessToken"));
        assert_eq!(
            qr_query.get("bizContent").map(String::as_str),
            Some(r#"{"type":2,"expiredKey":"300"}"#)
        );
        assert!(verify_signature(&qr_query));

        // Poll: uses the anonymous token, key + clientId in bizContent.
        let poll_request = &requests[2];
        assert_eq!(poll_request.method, "GET");
        let poll_query = poll_request.query();
        assert_eq!(
            poll_query.get("accessToken").map(String::as_str),
            Some("anon-token")
        );
        assert_eq!(
            poll_query.get("bizContent").map(String::as_str),
            Some(r#"{"key":"uni-key-1","clientId":"app-test"}"#)
        );
        assert!(verify_signature(&poll_query));
        assert_eq!(*polls.lock().unwrap(), 3);
    }

    #[test]
    fn qr_login_reports_expired_and_missing_token_as_login_required() {
        let (base, server) = start_mock_server(|request| match request.path() {
            QR_POLL_PATH => {
                MockResponse::json(r#"{"code":200,"data":{"status":800,"msg":"二维码已过期"}}"#)
            }
            _ => MockResponse::json(r#"{"code":2509,"message":"缺少accessToken参数"}"#),
        });
        let agent = test_agent();
        let device_id = "ncmcli_0123456789abcdef01234567";
        let expired = poll_qr_login_with(
            &agent,
            &base,
            "app-test",
            TEST_PRIVATE_KEY,
            device_id,
            "anon-token",
            "uni-key",
            1,
        )
        .unwrap();
        assert_eq!(expired, QrPoll::Expired);
        stop_mock_server(&server);

        let (base, server) = start_mock_server(|_| {
            MockResponse::json(r#"{"code":2509,"message":"缺少accessToken参数"}"#)
        });
        let err = poll_qr_login_with(
            &agent,
            &base,
            "app-test",
            TEST_PRIVATE_KEY,
            device_id,
            "anon-token",
            "uni-key",
            1,
        )
        .unwrap_err();
        stop_mock_server(&server);
        assert_eq!(err, NeteaseError::LoginRequired);
    }

    #[test]
    fn session_roundtrips_and_validates_app_id_and_expiry() {
        let id = std::process::id();
        let path = std::env::temp_dir()
            .join(format!("tag-tune-netease-{id}"))
            .join("netease-session.json");
        let session = NeteaseSession {
            app_id: "app-test".into(),
            device_id: "ncmcli_0123456789abcdef01234567".into(),
            access_token: "user-token".into(),
            refresh_token: "user-refresh".into(),
            expires_at_ms: 2_000_000,
            user_session: true,
        };
        session.save_to(&path).unwrap();
        assert_eq!(NeteaseSession::load_from(&path).unwrap(), session);
        assert!(session.is_valid_for("app-test", 1_000_000));
        assert!(session.is_valid_for(" app-test ", 1_000_000));
        assert!(!session.is_valid_for("other-app", 1_000_000));
        assert!(
            !session.is_valid_for("app-test", 1_950_000),
            "expires within the safety margin"
        );
        assert!(!session.is_valid_for("app-test", 2_000_000));
        let mut anonymous = session.clone();
        anonymous.user_session = false;
        assert!(!anonymous.is_valid_for("app-test", 1_000_000));
        let mut cleared = session.clone();
        cleared.clear_user_token();
        assert!(cleared.access_token.is_empty());
        assert_eq!(cleared.device_id, session.device_id);
        assert_eq!(cleared.refresh_token, "");
        assert_eq!(cleared.expires_at_ms, 0);
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn generates_and_repairs_device_ids() {
        let generated = generate_device_id();
        assert!(valid_device_id(&generated), "{generated}");
        assert_eq!(generated.len(), 31);
        let mut session = NeteaseSession {
            device_id: "bad".into(),
            ..Default::default()
        };
        assert!(session.ensure_device_id());
        assert!(valid_device_id(&session.device_id));
        let existing = session.device_id.clone();
        assert!(!session.ensure_device_id());
        assert_eq!(session.device_id, existing);
    }

    /// Live smoke test for the unauthenticated half of the login flow (anonymous login + QR
    /// creation). Credentials come from the environment so nothing is stored in the repository:
    ///
    /// ```text
    /// $env:TAG_TUNE_NETEASE_APP_ID="..."; $env:TAG_TUNE_NETEASE_PRIVATE_KEY="..."
    /// cargo test netease::tests::live_qr_login_smoke -- --ignored --nocapture
    /// ```
    #[test]
    #[ignore = "requires NetEase credentials and network access"]
    fn live_qr_login_smoke() {
        let app_id = std::env::var("TAG_TUNE_NETEASE_APP_ID").expect("TAG_TUNE_NETEASE_APP_ID");
        let private_key =
            std::env::var("TAG_TUNE_NETEASE_PRIVATE_KEY").expect("TAG_TUNE_NETEASE_PRIVATE_KEY");
        let mut session = NeteaseSession::default();
        session.ensure_device_id();
        let login =
            start_qr_login(&app_id, &private_key, &session.device_id).expect("QR login start");
        assert!(login.url.starts_with("https://"), "url: {}", login.url);
        assert!(!login.uni_key.is_empty());
        let poll = poll_qr_login(
            &app_id,
            &private_key,
            &session.device_id,
            &login.anonymous_token,
            &login.uni_key,
        )
        .expect("QR poll");
        assert!(
            matches!(
                poll,
                QrPoll::Waiting | QrPoll::Scanned | QrPoll::Expired | QrPoll::Confirmed(_)
            ),
            "{poll:?}"
        );
    }

    /// Live search smoke test. Requires environment variables:
    /// `TAG_TUNE_NETEASE_APP_ID`, `TAG_TUNE_NETEASE_PRIVATE_KEY`,
    /// `TAG_TUNE_NETEASE_ACCESS_TOKEN` (from a QR login), and optionally
    /// `TAG_TUNE_NETEASE_DEVICE_ID`.
    #[test]
    #[ignore = "requires NetEase credentials, a user access token and network access"]
    fn live_search_smoke() {
        let app_id = std::env::var("TAG_TUNE_NETEASE_APP_ID").expect("TAG_TUNE_NETEASE_APP_ID");
        let private_key =
            std::env::var("TAG_TUNE_NETEASE_PRIVATE_KEY").expect("TAG_TUNE_NETEASE_PRIVATE_KEY");
        let access_token =
            std::env::var("TAG_TUNE_NETEASE_ACCESS_TOKEN").expect("TAG_TUNE_NETEASE_ACCESS_TOKEN");
        let device_id =
            std::env::var("TAG_TUNE_NETEASE_DEVICE_ID").unwrap_or_else(|_| generate_device_id());
        let page = search_candidates(
            &app_id,
            &private_key,
            &device_id,
            &access_token,
            "乌鸦",
            0,
            SEARCH_PAGE_SIZE,
        )
        .expect("live NetEase candidate search");
        let candidates = page.candidates;
        assert!(!candidates.is_empty(), "no NetEase candidates");
        assert_eq!(candidates.len(), SEARCH_PAGE_SIZE as usize);
        assert!(
            page.total > candidates.len(),
            "expected a larger total: {}",
            page.total
        );
        println!(
            "NetEase page total={} candidates={}:",
            page.total,
            candidates.len()
        );
        for (index, candidate) in candidates.iter().enumerate() {
            let outcome = &candidate.outcome;
            println!(
                "  [{index}] {} — {} | album: {} | year: {} | track: {}",
                outcome.title, outcome.artist, outcome.album, outcome.year, outcome.track
            );
        }
        let chosen_index = candidates
            .iter()
            .position(|candidate| {
                candidate.outcome.title == "乌鸦"
                    && candidate.outcome.artist.contains("许嵩")
                    && candidate.outcome.album.contains("呼吸之野")
            })
            .expect("expected a 乌鸦 / 许嵩 / 呼吸之野 candidate");
        let thumbnail = fetch_thumbnail(&candidates[chosen_index]);
        assert!(
            thumbnail.is_some(),
            "expected a picker thumbnail for the chosen candidate"
        );
        let outcome = resolve_candidate(
            &app_id,
            &private_key,
            &device_id,
            &access_token,
            &candidates[chosen_index],
        )
        .expect("resolve chosen NetEase candidate");
        assert_eq!(outcome.title, "乌鸦");
        assert!(
            outcome.artist.contains("许嵩"),
            "artist: {}",
            outcome.artist
        );
        assert!(
            outcome.album.contains("呼吸之野"),
            "album: {}",
            outcome.album
        );
        assert!(
            outcome.cover.is_some(),
            "cover error: {:?}",
            outcome.cover_error
        );
        let cover = outcome.cover.as_ref().expect("cover");
        println!(
            "Resolved candidate [{chosen_index}]: {} — {} | album: {} | cover: {} ({} bytes)",
            outcome.title,
            outcome.artist,
            outcome.album,
            cover.mime,
            cover.data.len()
        );
    }
}
