//! Opt-in Google and Zoom accounts.
//!
//! Tokens live in the Keychain, next to the database key. Recording and the
//! local models never call these APIs. The only outbound writes are a Gmail
//! draft, a Google Doc, and a Zoom meeting the user just approved.
//!
//! OAuth redirect URIs (register these on the client):
//! - Google: `http://127.0.0.1:43821/callback`
//! - Zoom:   `http://127.0.0.1:43822/callback`

use rand::RngCore;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::time::Duration;

use base64::engine::general_purpose::{STANDARD as B64, URL_SAFE_NO_PAD};
use base64::Engine;
use security_framework::passwords::{
    delete_generic_password, get_generic_password, set_generic_password,
};
use security_framework_sys::base::errSecItemNotFound;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::calendar::{annotate_url, ExternalLink};
use crate::settings::AppSettings;

const SERVICE: &str = "com.lilnotes";
const GOOGLE_ACCOUNT: &str = "google-oauth";
const ZOOM_ACCOUNT: &str = "zoom-oauth";
const ZOOM_SECRET_ACCOUNT: &str = "zoom-client-secret";
const GOOGLE_PORT: u16 = 43821;
const ZOOM_PORT: u16 = 43822;

const GOOGLE_SCOPES: &str = "openid email https://www.googleapis.com/auth/calendar.events https://www.googleapis.com/auth/gmail.compose https://www.googleapis.com/auth/drive.file https://www.googleapis.com/auth/meetings.space.readonly";

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredToken {
    access_token: String,
    refresh_token: Option<String>,
    expires_at_ms: i64,
    email: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountStatus {
    pub google_connected: bool,
    pub google_email: Option<String>,
    pub zoom_connected: bool,
    pub zoom_email: Option<String>,
    pub google_client_id: Option<String>,
    pub zoom_client_id: Option<String>,
    pub zoom_secret_set: bool,
    pub google_redirect: String,
    pub zoom_redirect: String,
}

pub fn account_status(settings: &AppSettings) -> AccountStatus {
    let google = load_token(GOOGLE_ACCOUNT).ok().flatten();
    let zoom = load_token(ZOOM_ACCOUNT).ok().flatten();
    AccountStatus {
        google_connected: google.is_some(),
        google_email: google.and_then(|t| t.email),
        zoom_connected: zoom.is_some(),
        zoom_email: zoom.and_then(|t| t.email),
        google_client_id: google_client_id(settings),
        zoom_client_id: zoom_client_id(settings),
        zoom_secret_set: load_secret().is_some()
            || option_env!("LILNOTES_ZOOM_CLIENT_SECRET").is_some_and(|s| !s.is_empty()),
        google_redirect: format!("http://127.0.0.1:{GOOGLE_PORT}/callback"),
        zoom_redirect: format!("http://127.0.0.1:{ZOOM_PORT}/callback"),
    }
}

pub fn set_zoom_secret(secret: &str) -> Result<(), String> {
    let secret = secret.trim();
    if secret.is_empty() {
        let _ = delete_generic_password(SERVICE, ZOOM_SECRET_ACCOUNT);
        return Ok(());
    }
    set_generic_password(SERVICE, ZOOM_SECRET_ACCOUNT, secret.as_bytes())
        .map_err(|e| format!("cannot store the Zoom client secret: {e}"))
}

pub fn disconnect(provider: &str) -> Result<(), String> {
    let account = match provider {
        "google" => GOOGLE_ACCOUNT,
        "zoom" => ZOOM_ACCOUNT,
        _ => return Err(format!("unknown account: {provider}")),
    };
    match delete_generic_password(SERVICE, account) {
        Ok(()) => Ok(()),
        Err(e) if e.code() == errSecItemNotFound => Ok(()),
        Err(e) => Err(format!("cannot remove the {provider} token: {e}")),
    }
}

fn google_client_id(settings: &AppSettings) -> Option<String> {
    nonempty(settings.google_client_id.clone())
        .or_else(|| nonempty(option_env!("LILNOTES_GOOGLE_CLIENT_ID").map(str::to_string)))
}

fn zoom_client_id(settings: &AppSettings) -> Option<String> {
    nonempty(settings.zoom_client_id.clone())
        .or_else(|| nonempty(option_env!("LILNOTES_ZOOM_CLIENT_ID").map(str::to_string)))
}

fn load_secret() -> Option<String> {
    get_generic_password(SERVICE, ZOOM_SECRET_ACCOUNT)
        .ok()
        .and_then(|b| String::from_utf8(b).ok())
        .filter(|s| !s.is_empty())
        .or_else(|| nonempty(option_env!("LILNOTES_ZOOM_CLIENT_SECRET").map(str::to_string)))
}

fn nonempty(v: Option<String>) -> Option<String> {
    v.filter(|s| !s.trim().is_empty())
}

fn load_token(account: &str) -> Result<Option<StoredToken>, String> {
    match get_generic_password(SERVICE, account) {
        Ok(bytes) => {
            let token = serde_json::from_slice(&bytes)
                .map_err(|e| format!("stored {account} token is unreadable: {e}"))?;
            Ok(Some(token))
        }
        Err(e) if e.code() == errSecItemNotFound => Ok(None),
        Err(e) => Err(format!("cannot read the {account} token: {e}")),
    }
}

fn save_token(account: &str, token: &StoredToken) -> Result<(), String> {
    let bytes = serde_json::to_vec(token).map_err(|e| e.to_string())?;
    set_generic_password(SERVICE, account, &bytes)
        .map_err(|e| format!("cannot store the {account} token: {e}"))
}

fn pkce() -> (String, String) {
    let mut bytes = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    let verifier = URL_SAFE_NO_PAD.encode(bytes);
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    (verifier, challenge)
}

fn form_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Bind the fixed loopback port, open the browser, and return the auth code.
fn wait_for_code(port: u16, auth_url: &str) -> Result<String, String> {
    let listener = TcpListener::bind(("127.0.0.1", port)).map_err(|e| {
        format!("cannot listen on 127.0.0.1:{port} ({e}). Close whatever is using that port and try again.")
    })?;
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    std::process::Command::new("open")
        .arg(auth_url)
        .spawn()
        .map_err(|e| format!("cannot open the browser: {e}"))?;
    let started = std::time::Instant::now();
    let (mut stream, _) = loop {
        match listener.accept() {
            Ok(pair) => break pair,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                if started.elapsed() > Duration::from_secs(180) {
                    return Err("the sign-in window was not completed".into());
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(e) => return Err(format!("the sign-in window was not completed: {e}")),
        }
    };
    stream.set_read_timeout(Some(Duration::from_secs(10))).ok();
    let mut buf = [0u8; 4096];
    let n = stream.read(&mut buf).unwrap_or(0);
    let req = String::from_utf8_lossy(&buf[..n]);
    let path = req
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .unwrap_or("");
    let code = path
        .split('?')
        .nth(1)
        .and_then(|q| {
            q.split('&').find_map(|pair| {
                let (k, v) = pair.split_once('=')?;
                (k == "code").then(|| form_decode(v))
            })
        })
        .filter(|c| !c.is_empty());
    let body = if code.is_some() {
        "LilNotes is connected. You can close this window."
    } else {
        "LilNotes did not receive a sign-in code. You can close this window."
    };
    let resp = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(resp.as_bytes());
    code.ok_or_else(|| "sign-in was cancelled".into())
}

fn form_decode(s: &str) -> String {
    let s = s.replace('+', " ");
    let bytes = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn connect_google(settings: &AppSettings) -> Result<String, String> {
    let client_id =
        google_client_id(settings).ok_or("Add a Google OAuth client id in Settings first.")?;
    let (verifier, challenge) = pkce();
    let redirect = format!("http://127.0.0.1:{GOOGLE_PORT}/callback");
    let url = format!(
        "https://accounts.google.com/o/oauth2/v2/auth?response_type=code&client_id={}&redirect_uri={}&scope={}&code_challenge={}&code_challenge_method=S256&access_type=offline&prompt=consent",
        form_encode(&client_id),
        form_encode(&redirect),
        form_encode(GOOGLE_SCOPES),
        form_encode(&challenge),
    );
    let code = wait_for_code(GOOGLE_PORT, &url)?;
    let body = format!(
        "grant_type=authorization_code&code={}&client_id={}&redirect_uri={}&code_verifier={}",
        form_encode(&code),
        form_encode(&client_id),
        form_encode(&redirect),
        form_encode(&verifier),
    );
    let token = post_form("https://oauth2.googleapis.com/token", &body, None)?;
    let mut stored = token_from_json(&token)?;
    stored.email = google_email(&stored.access_token).ok();
    save_token(GOOGLE_ACCOUNT, &stored)?;
    Ok(stored.email.unwrap_or_else(|| "Google".into()))
}

pub fn connect_zoom(settings: &AppSettings) -> Result<String, String> {
    let client_id =
        zoom_client_id(settings).ok_or("Add a Zoom OAuth client id in Settings first.")?;
    let secret = load_secret().ok_or("Add a Zoom OAuth client secret in Settings first.")?;
    let (verifier, challenge) = pkce();
    let redirect = format!("http://127.0.0.1:{ZOOM_PORT}/callback");
    let url = format!(
        "https://zoom.us/oauth/authorize?response_type=code&client_id={}&redirect_uri={}&code_challenge={}&code_challenge_method=S256",
        form_encode(&client_id),
        form_encode(&redirect),
        form_encode(&challenge),
    );
    let code = wait_for_code(ZOOM_PORT, &url)?;
    let body = format!(
        "grant_type=authorization_code&code={}&redirect_uri={}&code_verifier={}",
        form_encode(&code),
        form_encode(&redirect),
        form_encode(&verifier),
    );
    let basic = B64.encode(format!("{client_id}:{secret}"));
    let token = post_form(
        "https://zoom.us/oauth/token",
        &body,
        Some(&format!("Basic {basic}")),
    )?;
    let mut stored = token_from_json(&token)?;
    stored.email = zoom_email(&stored.access_token).ok();
    save_token(ZOOM_ACCOUNT, &stored)?;
    Ok(stored.email.unwrap_or_else(|| "Zoom".into()))
}

fn token_from_json(v: &serde_json::Value) -> Result<StoredToken, String> {
    let access = v
        .get("access_token")
        .and_then(|t| t.as_str())
        .ok_or_else(|| {
            v.get("error_description")
                .and_then(|e| e.as_str())
                .unwrap_or("the account server did not return a token")
                .to_string()
        })?
        .to_string();
    let refresh = v
        .get("refresh_token")
        .and_then(|t| t.as_str())
        .map(str::to_string);
    let expires_in = v.get("expires_in").and_then(|n| n.as_i64()).unwrap_or(3600);
    Ok(StoredToken {
        access_token: access,
        refresh_token: refresh,
        expires_at_ms: chrono::Utc::now().timestamp_millis() + expires_in * 1000,
        email: None,
    })
}

fn bearer(account: &str, settings: &AppSettings) -> Result<String, String> {
    let mut token = load_token(account)?.ok_or_else(|| match account {
        GOOGLE_ACCOUNT => "Connect Google in Settings first.".to_string(),
        _ => "Connect Zoom in Settings first.".to_string(),
    })?;
    let now = chrono::Utc::now().timestamp_millis();
    if token.expires_at_ms < now + 60_000 {
        token = refresh(account, &token, settings)?;
    }
    Ok(token.access_token)
}

fn refresh(
    account: &str,
    token: &StoredToken,
    settings: &AppSettings,
) -> Result<StoredToken, String> {
    let refresh_token = token
        .refresh_token
        .clone()
        .ok_or("the account needs to be connected again")?;
    let (url, body, auth) = if account == GOOGLE_ACCOUNT {
        let client_id = google_client_id(settings).ok_or("Google client id is missing")?;
        (
            "https://oauth2.googleapis.com/token",
            format!(
                "grant_type=refresh_token&refresh_token={}&client_id={}",
                form_encode(&refresh_token),
                form_encode(&client_id)
            ),
            None,
        )
    } else {
        let client_id = zoom_client_id(settings).ok_or("Zoom client id is missing")?;
        let secret = load_secret().ok_or("Zoom client secret is missing")?;
        let basic = B64.encode(format!("{client_id}:{secret}"));
        (
            "https://zoom.us/oauth/token",
            format!(
                "grant_type=refresh_token&refresh_token={}",
                form_encode(&refresh_token)
            ),
            Some(format!("Basic {basic}")),
        )
    };
    let json = post_form(url, &body, auth.as_deref())?;
    let mut next = token_from_json(&json)?;
    if next.refresh_token.is_none() {
        next.refresh_token = Some(refresh_token);
    }
    next.email = token.email.clone();
    save_token(account, &next)?;
    Ok(next)
}

fn post_form(
    url: &str,
    body: &str,
    authorization: Option<&str>,
) -> Result<serde_json::Value, String> {
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|e| e.to_string())?;
    let mut req = client
        .post(url)
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body(body.to_string());
    if let Some(auth) = authorization {
        req = req.header("Authorization", auth);
    }
    let resp = req
        .send()
        .map_err(|e| format!("account request failed: {e}"))?;
    let status = resp.status();
    let text = resp.text().unwrap_or_default();
    let json: serde_json::Value = serde_json::from_str(&text).unwrap_or(serde_json::Value::Null);
    if !status.is_success() {
        let msg = json
            .get("error_description")
            .or_else(|| json.get("message"))
            .and_then(|v| v.as_str())
            .unwrap_or(text.as_str());
        return Err(format!("account request failed ({status}): {msg}"));
    }
    Ok(json)
}

fn authed_json(
    method: &str,
    url: &str,
    token: &str,
    body: Option<String>,
) -> Result<serde_json::Value, String> {
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(45))
        .build()
        .map_err(|e| e.to_string())?;
    let mut req = client
        .request(
            method
                .parse::<reqwest::Method>()
                .map_err(|e| e.to_string())?,
            url,
        )
        .header("Authorization", format!("Bearer {token}"));
    if let Some(body) = body {
        req = req.header("Content-Type", "application/json").body(body);
    }
    let resp = req.send().map_err(|e| format!("request failed: {e}"))?;
    let status = resp.status();
    let text = resp.text().unwrap_or_default();
    if !status.is_success() {
        return Err(format!("request failed ({status}): {text}"));
    }
    if text.is_empty() {
        return Ok(serde_json::Value::Null);
    }
    serde_json::from_str(&text).map_err(|e| format!("unexpected response: {e}"))
}

fn google_email(token: &str) -> Result<String, String> {
    let v = authed_json(
        "GET",
        "https://www.googleapis.com/oauth2/v2/userinfo",
        token,
        None,
    )?;
    v.get("email")
        .and_then(|e| e.as_str())
        .map(str::to_string)
        .ok_or_else(|| "Google did not return an email".into())
}

fn zoom_email(token: &str) -> Result<String, String> {
    let v = authed_json("GET", "https://api.zoom.us/v2/users/me", token, None)?;
    v.get("email")
        .and_then(|e| e.as_str())
        .map(str::to_string)
        .ok_or_else(|| "Zoom did not return an email".into())
}

pub fn google_upcoming(settings: &AppSettings) -> Result<Vec<ExternalLink>, String> {
    let Some(token) = load_token(GOOGLE_ACCOUNT)? else {
        return Ok(Vec::new());
    };
    let access = bearer(GOOGLE_ACCOUNT, settings).unwrap_or(token.access_token);
    let min = chrono::Utc::now() - chrono::Duration::hours(6);
    let max = chrono::Utc::now() + chrono::Duration::hours(48);
    let url = format!(
        "https://www.googleapis.com/calendar/v3/calendars/primary/events?singleEvents=true&orderBy=startTime&maxResults=20&timeMin={}&timeMax={}",
        form_encode(&min.to_rfc3339()),
        form_encode(&max.to_rfc3339()),
    );
    let json = authed_json("GET", &url, &access, None)?;
    let mut out = Vec::new();
    for item in json
        .get("items")
        .and_then(|v| v.as_array())
        .into_iter()
        .flatten()
    {
        let start = item
            .pointer("/start/dateTime")
            .and_then(|v| v.as_str())
            .and_then(parse_rfc3339_ms)
            .unwrap_or(0);
        if start == 0 {
            continue;
        }
        let end = item
            .pointer("/end/dateTime")
            .and_then(|v| v.as_str())
            .and_then(parse_rfc3339_ms)
            .unwrap_or(start);
        let mut link = ExternalLink {
            title: item
                .get("summary")
                .and_then(|v| v.as_str())
                .map(str::to_string),
            start_ms: start,
            end_ms: end,
            google_event_id: item.get("id").and_then(|v| v.as_str()).map(str::to_string),
            ..ExternalLink::default()
        };
        if let Some(hangout) = item.get("hangoutLink").and_then(|v| v.as_str()) {
            annotate_url(hangout, &mut link);
        }
        if let Some(uri) = item
            .pointer("/conferenceData/entryPoints/0/uri")
            .and_then(|v| v.as_str())
        {
            annotate_url(uri, &mut link);
        }
        if let Some(people) = item.get("attendees").and_then(|v| v.as_array()) {
            for person in people {
                if let Some(email) = person.get("email").and_then(|v| v.as_str()) {
                    link.attendee_emails.push(email.to_string());
                }
                if let Some(name) = person.get("displayName").and_then(|v| v.as_str()) {
                    link.attendees.push(name.to_string());
                }
            }
        }
        out.push(link);
    }
    Ok(out)
}

pub fn zoom_upcoming(settings: &AppSettings) -> Result<Vec<ExternalLink>, String> {
    let Some(_) = load_token(ZOOM_ACCOUNT)? else {
        return Ok(Vec::new());
    };
    let access = bearer(ZOOM_ACCOUNT, settings)?;
    let json = authed_json(
        "GET",
        "https://api.zoom.us/v2/users/me/meetings?type=upcoming&page_size=20",
        &access,
        None,
    )?;
    let mut out = Vec::new();
    for item in json
        .get("meetings")
        .and_then(|v| v.as_array())
        .into_iter()
        .flatten()
    {
        let start = item
            .get("start_time")
            .and_then(|v| v.as_str())
            .and_then(parse_rfc3339_ms)
            .unwrap_or(0);
        let mut link = ExternalLink {
            title: item
                .get("topic")
                .and_then(|v| v.as_str())
                .map(str::to_string),
            start_ms: start,
            end_ms: start,
            zoom_meeting_id: item
                .get("id")
                .and_then(|v| v.as_i64())
                .map(|n| n.to_string()),
            zoom_uuid: item
                .get("uuid")
                .and_then(|v| v.as_str())
                .map(str::to_string),
            ..ExternalLink::default()
        };
        if let Some(url) = item.get("join_url").and_then(|v| v.as_str()) {
            annotate_url(url, &mut link);
        }
        out.push(link);
    }
    Ok(out)
}

fn parse_rfc3339_ms(s: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(s)
        .ok()
        .map(|t| t.timestamp_millis())
}

/// Zoom cloud-recording transcript. Present only when the host recorded to
/// the cloud. The local FLAC is never uploaded.
pub fn zoom_transcript(
    settings: &AppSettings,
    meeting_id: &str,
) -> Result<Vec<crate::assistant::CloudLine>, String> {
    let access = bearer(ZOOM_ACCOUNT, settings)?;
    let json = authed_json(
        "GET",
        &format!("https://api.zoom.us/v2/meetings/{meeting_id}/recordings"),
        &access,
        None,
    )?;
    let files = json
        .get("recording_files")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let file = files.iter().find(|f| {
        let kind = f
            .get("file_type")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_ascii_uppercase();
        kind == "TRANSCRIPT" || kind == "CC" || kind == "VTT"
    });
    let Some(file) = file else {
        return Err(
            "Zoom has no cloud transcript for this meeting. Cloud recording has to be on.".into(),
        );
    };
    let url = file
        .get("download_url")
        .and_then(|v| v.as_str())
        .ok_or("Zoom did not include a transcript download")?;
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(60))
        .build()
        .map_err(|e| e.to_string())?;
    let text = client
        .get(url)
        .header("Authorization", format!("Bearer {access}"))
        .send()
        .map_err(|e| format!("could not download the Zoom transcript: {e}"))?
        .text()
        .map_err(|e| e.to_string())?;
    let lines = crate::assistant::parse_vtt(&text);
    if lines.is_empty() {
        Err("the Zoom transcript was empty".into())
    } else {
        Ok(lines)
    }
}

/// Google Meet transcript for a meeting code (`abc-defg-hij`). Workspace
/// accounts expose this; a personal Gmail account usually does not.
pub fn meet_transcript(
    settings: &AppSettings,
    code: &str,
) -> Result<Vec<crate::assistant::CloudLine>, String> {
    let access = bearer(GOOGLE_ACCOUNT, settings)?;
    let filter = form_encode(&format!("space.meeting_code=\"{code}\""));
    let listed = authed_json(
        "GET",
        &format!("https://meet.googleapis.com/v2/conferenceRecords?filter={filter}"),
        &access,
        None,
    )
    .map_err(|e| {
        format!(
            "Google Meet did not return a transcript ({e}). Personal Gmail accounts usually have no Meet transcript API; a Workspace account with transcription turned on does."
        )
    })?;
    let record = listed
        .get("conferenceRecords")
        .and_then(|v| v.as_array())
        .and_then(|a| a.first())
        .and_then(|r| r.get("name"))
        .and_then(|n| n.as_str())
        .ok_or("No Google Meet transcript for that meeting code.")?;
    let transcripts = authed_json(
        "GET",
        &format!("https://meet.googleapis.com/v2/{record}/transcripts"),
        &access,
        None,
    )?;
    let transcript = transcripts
        .get("transcripts")
        .and_then(|v| v.as_array())
        .and_then(|a| a.first())
        .and_then(|t| t.get("name"))
        .and_then(|n| n.as_str())
        .ok_or("Google Meet has no transcript document for that call.")?;
    let entries = authed_json(
        "GET",
        &format!("https://meet.googleapis.com/v2/{transcript}/entries"),
        &access,
        None,
    )?;
    let mut lines = Vec::new();
    let mut origin: Option<i64> = None;
    for entry in entries
        .get("transcriptEntries")
        .and_then(|v| v.as_array())
        .into_iter()
        .flatten()
    {
        let text = entry
            .get("text")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        if text.is_empty() {
            continue;
        }
        let start = entry
            .get("startTime")
            .and_then(|v| v.as_str())
            .and_then(parse_rfc3339_ms);
        if origin.is_none() {
            origin = start;
        }
        let start_ms = start
            .zip(origin)
            .map(|(s, o)| (s - o).max(0) as u64)
            .unwrap_or(0);
        let speaker = entry
            .pointer("/participant/displayName")
            .or_else(|| entry.get("participant"))
            .and_then(|v| v.as_str())
            .unwrap_or("Speaker")
            .to_string();
        lines.push(crate::assistant::CloudLine {
            start_ms,
            end_ms: start_ms + 2000,
            speaker,
            text: text.to_string(),
        });
    }
    if lines.is_empty() {
        Err("the Google Meet transcript was empty".into())
    } else {
        Ok(lines)
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PublishedFollowUp {
    pub gmail_draft_id: Option<String>,
    pub doc_url: Option<String>,
    pub zoom_join_url: Option<String>,
    pub calendar_event_id: Option<String>,
}

pub fn publish_follow_up(
    settings: &AppSettings,
    subject: &str,
    body: &str,
    emails: &[String],
    create_doc: bool,
    schedule_zoom: bool,
    start_ms: Option<i64>,
) -> Result<PublishedFollowUp, String> {
    let mut out = PublishedFollowUp {
        gmail_draft_id: None,
        doc_url: None,
        zoom_join_url: None,
        calendar_event_id: None,
    };
    let google = bearer(GOOGLE_ACCOUNT, settings).ok();
    if create_doc {
        let token = google.clone().ok_or("Connect Google to create the Doc.")?;
        out.doc_url = Some(create_doc_file(&token, subject, body)?);
    }
    if let Some(token) = google.clone() {
        if !emails.is_empty() {
            let mut mail = body.to_string();
            if let Some(url) = &out.doc_url {
                mail.push_str("\n\nNotes: ");
                mail.push_str(url);
            }
            out.gmail_draft_id = Some(create_gmail_draft(&token, emails, subject, &mail)?);
        }
    }
    if schedule_zoom {
        let when =
            start_ms.unwrap_or_else(|| chrono::Utc::now().timestamp_millis() + 24 * 60 * 60 * 1000);
        let zoom = bearer(ZOOM_ACCOUNT, settings)?;
        let (id, join) = create_zoom_meeting(&zoom, subject, when)?;
        out.zoom_join_url = Some(join.clone());
        if let Some(token) = google.clone() {
            out.calendar_event_id =
                Some(create_calendar_event(&token, subject, when, &join, emails)?);
        }
        let _ = id;
    }
    if out.gmail_draft_id.is_none() && out.doc_url.is_none() && out.zoom_join_url.is_none() {
        return Err(
            "Nothing was sent. Connect Google for the draft and the Doc, or Zoom to schedule the next call."
                .into(),
        );
    }
    Ok(out)
}

fn create_gmail_draft(
    token: &str,
    emails: &[String],
    subject: &str,
    body: &str,
) -> Result<String, String> {
    let raw_msg = format!(
        "To: {}\r\nSubject: {}\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n{}",
        emails.join(", "),
        subject.replace('\n', " "),
        body
    );
    let raw = URL_SAFE_NO_PAD.encode(raw_msg.as_bytes());
    let payload = serde_json::json!({ "message": { "raw": raw } });
    let v = authed_json(
        "POST",
        "https://gmail.googleapis.com/gmail/v1/users/me/drafts",
        token,
        Some(payload.to_string()),
    )?;
    v.get("id")
        .and_then(|id| id.as_str())
        .map(str::to_string)
        .ok_or_else(|| "Gmail did not return a draft id".into())
}

fn create_doc_file(token: &str, title: &str, body: &str) -> Result<String, String> {
    let boundary = "lilnotes_doc_boundary";
    let meta = serde_json::json!({
        "name": title,
        "mimeType": "application/vnd.google-apps.document"
    });
    let payload = format!(
        "--{boundary}\r\nContent-Type: application/json; charset=utf-8\r\n\r\n{meta}\r\n--{boundary}\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n{body}\r\n--{boundary}--"
    );
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(45))
        .build()
        .map_err(|e| e.to_string())?;
    let resp = client
        .post("https://www.googleapis.com/upload/drive/v3/files?uploadType=multipart")
        .header("Authorization", format!("Bearer {token}"))
        .header(
            "Content-Type",
            format!("multipart/related; boundary={boundary}"),
        )
        .body(payload)
        .send()
        .map_err(|e| format!("could not create the Doc: {e}"))?;
    let status = resp.status();
    let text = resp.text().unwrap_or_default();
    if !status.is_success() {
        return Err(format!("could not create the Doc ({status}): {text}"));
    }
    let v: serde_json::Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    let id = v
        .get("id")
        .and_then(|id| id.as_str())
        .ok_or("Drive did not return a file id")?;
    Ok(format!("https://docs.google.com/document/d/{id}/edit"))
}

fn create_zoom_meeting(
    token: &str,
    topic: &str,
    start_ms: i64,
) -> Result<(String, String), String> {
    let start = chrono::DateTime::from_timestamp_millis(start_ms)
        .unwrap_or_else(chrono::Utc::now)
        .format("%Y-%m-%dT%H:%M:%SZ")
        .to_string();
    let payload = serde_json::json!({
        "topic": topic,
        "type": 2,
        "start_time": start,
        "duration": 30,
        "settings": { "join_before_host": true }
    });
    let v = authed_json(
        "POST",
        "https://api.zoom.us/v2/users/me/meetings",
        token,
        Some(payload.to_string()),
    )?;
    let id = v
        .get("id")
        .and_then(|n| n.as_i64())
        .map(|n| n.to_string())
        .ok_or("Zoom did not return a meeting id")?;
    let join = v
        .get("join_url")
        .and_then(|u| u.as_str())
        .unwrap_or("")
        .to_string();
    Ok((id, join))
}

fn create_calendar_event(
    token: &str,
    title: &str,
    start_ms: i64,
    join_url: &str,
    emails: &[String],
) -> Result<String, String> {
    let start = chrono::DateTime::from_timestamp_millis(start_ms).unwrap_or_else(chrono::Utc::now);
    let end = start + chrono::Duration::minutes(30);
    let attendees: Vec<_> = emails
        .iter()
        .map(|e| serde_json::json!({ "email": e }))
        .collect();
    let payload = serde_json::json!({
        "summary": title,
        "description": join_url,
        "start": { "dateTime": start.to_rfc3339() },
        "end": { "dateTime": end.to_rfc3339() },
        "attendees": attendees
    });
    let v = authed_json(
        "POST",
        "https://www.googleapis.com/calendar/v3/calendars/primary/events",
        token,
        Some(payload.to_string()),
    )?;
    v.get("id")
        .and_then(|id| id.as_str())
        .map(str::to_string)
        .ok_or_else(|| "Calendar did not return an event id".into())
}
