//! `manifest.json` at the root of the patch server: what 1.23b is made of and where to sign in.
//!
//! ```json
//! { "game_version": "2012.09.19.0001", "boot_version": "2010.09.18.0000",
//!   "patches": [ { "repo": "game", "version": "2010.09.19.0000",
//!                  "path": "48eca647/patch/D2010.09.19.0000.patch", "size": 444398866,
//!                  "sha256": "…" } ],
//!   "servers": [ { "name": "…", "login_url": "https://…/login/", "lobby_host": "…" } ] }
//! ```
//! Patch paths are relative to the manifest's folder.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Manifest {
    pub game_version: String,
    pub boot_version: String,
    pub patches: Vec<Patch>,
    #[serde(default)]
    pub servers: Vec<Server>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Repo {
    /// ffxivboot and friends; its version is in boot.ver.
    Boot,
    /// The game itself; its version is in game.ver.
    Game,
}

impl Repo {
    pub fn version_file(self) -> &'static str {
        match self {
            Repo::Boot => "boot.ver",
            Repo::Game => "game.ver",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Patch {
    pub repo: Repo,
    pub version: String,
    pub path: String,
    pub size: u64,
    pub sha256: String,
}

/// How a server signs accounts in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Auth {
    /// Meteor's web server: HTML sign-in and sign-up pages (login.rs).
    #[default]
    Meteor,
    /// BahamutXIV's JSON API (bahamut.rs); `login_url` is the API's base, `…/api/v1`.
    Bahamut,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Server {
    pub name: String,
    #[serde(default)]
    pub auth: Auth,
    /// Where accounts sign in (Meteor's web server: `http://host:54993/account/content/ffxivlogin`).
    pub login_url: String,
    /// Where accounts are created (Meteor's web server: `http://host:54993/account/content/signup`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signup_url: Option<String>,
    /// Where the game finds the lobby server; the client has room for 19 characters.
    pub lobby_host: String,
}

impl Server {
    /// Project Meteor keeps account creation beside its sign-in page; fill that in when a server
    /// doesn't say.
    pub fn fill_signup(&mut self) {
        if self.signup_url.is_none() && self.auth == Auth::Meteor {
            if let Some(base) = self.login_url.strip_suffix("account/content/ffxivlogin") {
                self.signup_url = Some(format!("{base}account/content/signup"));
            } else if let Some(base) = self.login_url.strip_suffix("login/") {
                self.signup_url = Some(format!("{base}login_su/create_user.php"));
            }
        }
    }
}

/// The retail patch file names carry their version: `D2010.09.19.0000.patch`.
pub fn version_from_file_name(name: &str) -> Option<String> {
    let v = name.strip_prefix('D')?.strip_suffix(".patch")?;
    let ok = v.len() == 15
        && v.chars().enumerate().all(|(i, c)| {
            if [4, 7, 10].contains(&i) {
                c == '.'
            } else {
                c.is_ascii_digit()
            }
        });
    ok.then(|| v.to_string())
}

pub fn url_join(base: &str, path: &str) -> String {
    format!(
        "{}/{}",
        base.trim_end_matches('/'),
        path.trim_start_matches('/')
    )
}

pub async fn fetch(client: &reqwest::Client, base: &str) -> Result<Manifest, String> {
    let url = url_join(base, "manifest.json");
    let resp = client
        .get(&url)
        .send()
        .await
        .map_err(|e| format!("could not reach the patch server: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!(
            "the patch server answered {} for {url}",
            resp.status()
        ));
    }
    resp.json()
        .await
        .map_err(|e| format!("the patch server's manifest is unreadable: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signup_beside_sign_in() {
        let mut s = Server {
            name: "m".into(),
            auth: Auth::Meteor,
            login_url: "http://h:8000/login/".into(),
            signup_url: None,
            lobby_host: "h".into(),
        };
        s.fill_signup();
        assert_eq!(
            s.signup_url.as_deref(),
            Some("http://h:8000/login_su/create_user.php")
        );
        // a server that says where is left alone; one that isn't Meteor-shaped gets none
        let mut other = Server {
            login_url: "https://h/auth".into(),
            ..s.clone()
        };
        other.signup_url = None;
        other.fill_signup();
        assert_eq!(other.signup_url, None);
    }

    #[test]
    fn joins_and_reads_manifests() {
        assert_eq!(
            url_join("http://h/ffxiv/", "/48eca647/patch/D1.patch"),
            "http://h/ffxiv/48eca647/patch/D1.patch"
        );
        let m: Manifest = serde_json::from_str(
            r#"{"game_version":"2012.09.19.0001","boot_version":"2010.09.18.0000",
                "patches":[{"repo":"game","version":"2012.09.19.0001","path":"p","size":1,"sha256":"00"}]}"#,
        )
        .unwrap();
        assert_eq!(m.patches[0].repo, Repo::Game);
        assert!(m.servers.is_empty());
        assert_eq!(Repo::Boot.version_file(), "boot.ver");
    }

    #[test]
    fn versions() {
        assert_eq!(
            super::version_from_file_name("D2012.09.19.0001.patch").as_deref(),
            Some("2012.09.19.0001")
        );
        assert_eq!(super::version_from_file_name("D2012.09.19.patch"), None);
        assert_eq!(
            super::version_from_file_name("D2012x09.19.0001.patch"),
            None
        );
        assert_eq!(super::version_from_file_name("2012.09.19.0001.patch"), None);
    }
}
