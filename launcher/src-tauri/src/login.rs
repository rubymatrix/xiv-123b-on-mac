//! Talking to the server's account pages. Meteor's web server signs in at
//! `account/content/ffxivlogin` and creates accounts at `account/content/signup` (older servers:
//! `login/` and `login_su/create_user.php`); both answer a success with the retail login page's
//! `<x-sqexauth sid="…">` tag holding the 56-hex-digit session id the game is started with. Servers
//! that redirect to `ffxiv://login_success?sessionId=…` instead are understood too.
//!
//! Meteor's sign-up form carries an anti-forgery token tied to a cookie, so sign-up loads the form
//! first and sends both back. Its success page has no session, so a new account then signs in.

fn find_session(text: &str) -> Option<String> {
    for key in ["sessionId=", "sid=\""] {
        let mut rest = text;
        while let Some(i) = rest.find(key) {
            let tail = &rest[i + key.len()..];
            let id: String = tail.chars().take_while(|c| c.is_ascii_hexdigit()).collect();
            if id.len() == 56 {
                return Some(id);
            }
            rest = tail;
        }
    }
    None
}

fn find_error(location: &str, body: &str) -> Option<String> {
    if let Some(i) = location.find("error=") {
        let raw = location[i + 6..].split('&').next().unwrap_or("");
        return Some(percent_decode(raw));
    }
    for marker in [
        "class=\"note\">",
        "class=errorText>",
        "class=\"errorText\">",
        "class=\"errorMessage\">",
    ] {
        if let Some(i) = body.find(marker) {
            let msg = body[i + marker.len()..]
                .split('<')
                .next()
                .unwrap_or("")
                .trim();
            if !msg.is_empty() {
                return Some(msg.to_string());
            }
        }
    }
    None
}

fn percent_decode(s: &str) -> String {
    let b = s.replace('+', " ").into_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) =
                u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or(""), 16)
            {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(20))
        .build()
        .map_err(|e| e.to_string())
}

/// The value of a form's hidden `__RequestVerificationToken` input, if it has one.
fn find_form_token(body: &str) -> Option<String> {
    let i = body.find("name=\"__RequestVerificationToken\"")?;
    let tag_start = body[..i].rfind('<')?;
    let tag = &body[tag_start..body[i..].find('>').map(|e| i + e)?];
    let v = tag.find("value=\"")? + 7;
    let end = tag[v..].find('"')?;
    Some(tag[v..v + end].to_string())
}

/// `name=value` of each Set-Cookie header, joined for a Cookie header.
fn cookies_of(resp: &reqwest::Response) -> String {
    resp.headers()
        .get_all(reqwest::header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .filter_map(|v| v.split(';').next())
        .collect::<Vec<_>>()
        .join("; ")
}

async fn post_with(
    url: &str,
    form: &[(&str, &str)],
    cookie: &str,
    what: &str,
) -> Result<(String, String, reqwest::StatusCode), String> {
    let mut req = client()?.post(url).form(form);
    if !cookie.is_empty() {
        req = req.header(reqwest::header::COOKIE, cookie);
    }
    let resp = req
        .send()
        .await
        .map_err(|e| format!("Could not reach the server: {e}"))?;
    let status = resp.status();
    let location = resp
        .headers()
        .get(reqwest::header::LOCATION)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    let body = resp.text().await.unwrap_or_default();
    if status.is_client_error() || status.is_server_error() {
        return Err(find_error(&location, &body).unwrap_or_else(|| format!("{what} failed ({status}).")));
    }
    Ok((location, body, status))
}

async fn post(url: &str, form: &[(&str, &str)], what: &str) -> Result<String, String> {
    let (location, body, status) = post_with(url, form, "", what).await?;
    if let Some(id) = find_session(&location).or_else(|| find_session(&body)) {
        return Ok(id);
    }
    Err(find_error(&location, &body).unwrap_or_else(|| format!("{what} failed ({status}).")))
}

pub async fn sign_in(login_url: &str, user: &str, password: &str) -> Result<String, String> {
    post(
        login_url,
        &[("username", user), ("password", password), ("login", "1")],
        "Sign-in",
    )
    .await
}

pub async fn sign_up(
    signup_url: &str,
    login_url: &str,
    user: &str,
    password: &str,
    email: &str,
) -> Result<String, String> {
    let page = client()?
        .get(signup_url)
        .send()
        .await
        .map_err(|e| format!("Could not reach the server: {e}"))?;
    let cookie = cookies_of(&page);
    let token = find_form_token(&page.text().await.unwrap_or_default());

    let mut form = vec![
        ("username", user),
        ("password", password),
        ("repeatPassword", password),
        ("email", email),
        ("createUser", "1"),
    ];
    if let Some(t) = token.as_deref() {
        form.push(("__RequestVerificationToken", t));
    }
    let (location, body, _) = post_with(signup_url, &form, &cookie, "Account creation").await?;
    if let Some(id) = find_session(&location).or_else(|| find_session(&body)) {
        return Ok(id);
    }
    if let Some(error) = find_error(&location, &body) {
        return Err(error);
    }
    sign_in(login_url, user, password).await
}

#[cfg(test)]
mod tests {
    use super::*;
    const ID: &str = "0123456789abcdef0123456789abcdef0123456789abcdef01234567";

    #[test]
    fn finds_the_session() {
        assert_eq!(
            find_session(&format!("ffxiv://login_success?sessionId={ID}")).as_deref(),
            Some(ID)
        );
        assert_eq!(
            find_session(&format!("<html><x-sqexauth sid=\"{ID}\" lang=\"en-us\">")).as_deref(),
            Some(ID)
        );
        assert_eq!(find_session("sessionId=abc"), None);
    }

    #[test]
    fn finds_errors() {
        assert_eq!(
            find_error("/login?error=Wrong+password%21", "").as_deref(),
            Some("Wrong password!")
        );
        assert_eq!(
            find_error("", "<p class=errorText>Bad login</p>").as_deref(),
            Some("Bad login")
        );
        assert_eq!(
            find_error("", "<div class=\"note\">Incorrect username or password.</div>").as_deref(),
            Some("Incorrect username or password.")
        );
        // the page shows an empty note before any sign-in
        assert_eq!(find_error("", "<div class=\"note\"></div>"), None);
    }

    #[test]
    fn finds_the_form_token() {
        let page = "<form><input name=\"__RequestVerificationToken\" type=\"hidden\" value=\"CfDJ8abc-_x\" /></form>";
        assert_eq!(find_form_token(page).as_deref(), Some("CfDJ8abc-_x"));
        assert_eq!(find_form_token("<form></form>"), None);
    }
}
