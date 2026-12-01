//! BahamutXIV's account API (its `src/auth`, documented in bahamut-launcher's `docs/auth.md`).
//! The base is `<scheme>://host:port/api/v1`, over HTTPS except to this computer.
//!
//!   POST   accounts              {username, password}   201: created, not signed in
//!   POST   sessions              {username, password}   200: {session_id, username, expires_at}
//!   GET    sessions/current      Bearer <session_id>     200 {"valid":true}, 401 {"valid":false}
//!                                                        (ended), anything else unknown
//!   DELETE sessions/<session_id>                         any 2xx; best effort
//!
//! Errors are `{"error": {"code", "message"}}`; a 429 may carry Retry-After.

use std::time::Duration;

use serde::Deserialize;

/// Each request's limit, as Bahamut's own launcher has it.
const TIMEOUT: Duration = Duration::from_secs(10);

pub const NAME_LEN: std::ops::RangeInclusive<usize> = 3..=32;
pub const PASSWORD_LEN: std::ops::RangeInclusive<usize> = 8..=128;

fn client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(TIMEOUT)
        .build()
        .map_err(|e| e.to_string())
}

/// Plain HTTP only to this computer: a password never crosses a network in the clear.
pub fn check_base(base: &str) -> Result<(), String> {
    let url = reqwest::Url::parse(base).map_err(|_| format!("{base} isn't a web address."))?;
    match url.scheme() {
        "https" => Ok(()),
        "http" if is_loopback(url.host_str().unwrap_or("")) => Ok(()),
        _ => Err(format!(
            "{base}: a Bahamut server must use https unless it runs on this computer."
        )),
    }
}

pub fn is_loopback(host: &str) -> bool {
    matches!(host, "localhost" | "[::1]" | "::1") || host.starts_with("127.")
}

fn url(base: &str, path: &str) -> String {
    format!("{}/{path}", base.trim_end_matches('/'))
}

#[derive(Deserialize)]
struct Envelope {
    error: ApiError,
}

#[derive(Deserialize)]
struct ApiError {
    code: String,
    message: Option<String>,
}

/// The message the window shows for an error answer.
fn error_text(status: u16, body: &str, retry_after: Option<u64>) -> String {
    let err = serde_json::from_str::<Envelope>(body).ok().map(|e| e.error);
    match (err.as_ref().map(|e| e.code.as_str()), status) {
        (Some("rate_limited"), _) | (None, 429) => match retry_after {
            Some(s) => format!("Too many tries. Try again in {s} seconds."),
            None => "Too many tries. Try again in a minute.".into(),
        },
        (Some("invalid_credentials"), _) => "Wrong account name or password.".into(),
        (Some("username_taken"), _) => "That account name is taken.".into(),
        (Some("validation_error"), _) => err
            .and_then(|e| e.message)
            .unwrap_or_else(|| "The server didn't accept that account name or password.".into()),
        _ => format!("The server had a problem ({status}). Try again later."),
    }
}

async fn fail(resp: reqwest::Response) -> String {
    let status = resp.status().as_u16();
    let retry = resp
        .headers()
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse().ok());
    let body = resp.text().await.unwrap_or_default();
    error_text(status, &body, retry)
}

fn unreachable(e: reqwest::Error) -> String {
    format!("Could not reach the server: {e}")
}

#[derive(Deserialize)]
struct Session {
    session_id: String,
}

/// A session id as Bahamut gives it: 56 lowercase hex digits.
fn valid_session(id: &str) -> bool {
    id.len() == 56 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

pub async fn sign_in(base: &str, user: &str, password: &str) -> Result<String, String> {
    check_base(base)?;
    let resp = client()?
        .post(url(base, "sessions"))
        .json(&serde_json::json!({ "username": user, "password": password }))
        .send()
        .await
        .map_err(unreachable)?;
    if !resp.status().is_success() {
        return Err(fail(resp).await);
    }
    let s: Session = resp
        .json()
        .await
        .map_err(|_| "The server's answer to the sign-in was unreadable.".to_string())?;
    if !valid_session(&s.session_id) {
        return Err("The server's session id isn't one the game can use.".into());
    }
    Ok(s.session_id)
}

/// Creates the account, then signs in to it (creating one doesn't).
pub async fn sign_up(base: &str, user: &str, password: &str) -> Result<String, String> {
    check_base(base)?;
    if !NAME_LEN.contains(&user.chars().count()) {
        return Err("The account name must be 3 to 32 characters.".into());
    }
    if !PASSWORD_LEN.contains(&password.chars().count()) {
        return Err("The password must be 8 to 128 characters.".into());
    }
    let resp = client()?
        .post(url(base, "accounts"))
        .json(&serde_json::json!({ "username": user, "password": password }))
        .send()
        .await
        .map_err(unreachable)?;
    if !resp.status().is_success() {
        return Err(fail(resp).await);
    }
    sign_in(base, user, password).await
}

#[derive(Debug, PartialEq)]
pub enum Check {
    Valid,
    /// 401: the server ended it; sign in again.
    Ended,
    /// No answer, or another status: keep it.
    Unknown,
}

pub async fn check(base: &str, session: &str) -> Check {
    let Ok(c) = client() else {
        return Check::Unknown;
    };
    match c
        .get(url(base, "sessions/current"))
        .bearer_auth(session)
        .send()
        .await
    {
        Ok(r) if r.status().is_success() => Check::Valid,
        Ok(r) if r.status() == reqwest::StatusCode::UNAUTHORIZED => Check::Ended,
        _ => Check::Unknown,
    }
}

/// Ends the session on the server; signing out here finishes whatever it answers.
pub async fn sign_out(base: &str, session: &str) {
    if let Ok(c) = client() {
        let _ = c
            .delete(url(base, &format!("sessions/{session}")))
            .send()
            .await;
    }
}

/// Whether a Bahamut account API answers at `base`: its session check, asked without a
/// session, says 401 with `{"valid":false}` (or an error in its shape).
pub async fn answers_at(base: &str) -> bool {
    let Ok(c) = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(4))
        .build()
    else {
        return false;
    };
    let Ok(r) = c.get(url(base, "sessions/current")).send().await else {
        return false;
    };
    if r.status() != reqwest::StatusCode::UNAUTHORIZED {
        return false;
    }
    let body = r.text().await.unwrap_or_default();
    is_check_answer(&body)
}

fn is_check_answer(body: &str) -> bool {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(body) else {
        return false;
    };
    v.get("valid").is_some_and(|x| x.is_boolean()) || serde_json::from_value::<Envelope>(v).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn https_except_this_computer() {
        assert!(check_base("https://bahamut.example/api/v1").is_ok());
        assert!(check_base("http://127.0.0.1:8080/api/v1").is_ok());
        assert!(check_base("http://localhost:8080/api/v1").is_ok());
        assert!(check_base("http://192.168.1.20:8080/api/v1").is_err());
        assert!(check_base("not a url").is_err());
    }

    #[test]
    fn errors_read_as_messages() {
        let env = |code: &str, msg: &str| {
            format!(r#"{{"error":{{"code":"{code}","message":"{msg}"}}}}"#)
        };
        assert_eq!(
            error_text(401, &env("invalid_credentials", "x"), None),
            "Wrong account name or password."
        );
        assert_eq!(
            error_text(409, &env("username_taken", "x"), None),
            "That account name is taken."
        );
        assert_eq!(
            error_text(400, &env("validation_error", "Name too short"), None),
            "Name too short"
        );
        assert_eq!(
            error_text(429, &env("rate_limited", "x"), Some(30)),
            "Too many tries. Try again in 30 seconds."
        );
        assert!(error_text(502, "<html>", None).contains("(502)"));
    }

    #[test]
    fn its_session_check_is_recognised() {
        assert!(is_check_answer(r#"{"valid":false}"#));
        assert!(is_check_answer(r#"{"error":{"code":"invalid_session"}}"#));
        assert!(!is_check_answer("<html>401</html>"));
        assert!(!is_check_answer(r#"{"detail":"no"}"#));
    }

    #[test]
    fn session_ids_are_56_lowercase_hex() {
        assert!(valid_session(&"a1".repeat(28)));
        assert!(!valid_session(&"A1".repeat(28)));
        assert!(!valid_session("abc"));
    }
}
