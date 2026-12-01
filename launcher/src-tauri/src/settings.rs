//! What the launcher remembers between runs (settings.json in the app's config folder).
//! Passwords are never stored here: a saved one is in the system keychain (secrets.rs).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::manifest::Server;

/// One way in to a server: the server, its account name, and what to call it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Account {
    /// Stable for the account's life; the keychain entry is filed under it.
    pub id: String,
    pub label: String,
    pub user: String,
    pub server: Server,
    /// Its password is in the keychain, so Play signs in by itself.
    #[serde(default)]
    pub save_password: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// The FINAL FANTASY XIV folder (the one with ffxivboot.exe and game.ver).
    pub game_dir: Option<PathBuf>,
    /// Where patches are downloaded to; the app's cache folder when unset.
    pub patch_cache_dir: Option<PathBuf>,
    /// Keep downloaded patches after they are applied.
    pub keep_patches: bool,
    /// More detail in launcher.log, and the game's network logs in game.log.
    pub verbose_logging: bool,
    /// macOS: the recompiled client, `xivboot` or the .app holding it.
    pub xivboot: Option<PathBuf>,
    /// The client's graphics back end (`client::RENDERERS`); this platform's default when unset.
    pub renderer: Option<String>,
    /// Servers the player added, offered when adding an account beside the patch server's and the
    /// built-in ones. A server on this computer is found from its address (Another server).
    pub servers: Vec<Server>,
    pub accounts: Vec<Account>,
    /// The id of the account the launcher opens on.
    pub selected: Option<String>,
    /// An older launcher's remembered sign-in; it becomes an account (`migrate`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_server: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_user: Option<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            game_dir: default_game_dir(),
            patch_cache_dir: None,
            keep_patches: false,
            verbose_logging: false,
            xivboot: None,
            renderer: None,
            servers: Vec::new(),
            accounts: Vec::new(),
            selected: None,
            last_server: None,
            last_user: None,
        }
    }
}

/// Meteor's web server on this computer: every launcher used to list it. Accounts made on it
/// keep their own copy; the list drops it.
fn local_meteor() -> Server {
    Server {
        name: "Local Project Meteor".into(),
        auth: Default::default(),
        login_url: "http://127.0.0.1:54993/account/content/ffxivlogin".into(),
        signup_url: Some("http://127.0.0.1:54993/account/content/signup".into()),
        lobby_host: "127.0.0.1".into(),
    }
}

/// Servers every launcher offers, after the patch server's and the player's own.
pub fn built_in() -> Vec<Server> {
    if crate::testenv::offline() {
        return Vec::new();
    }
    vec![Server {
        name: "Bahamut".into(),
        auth: crate::manifest::Auth::Bahamut,
        login_url: "https://bahamut.stegall.me/api/v1".into(),
        signup_url: None,
        lobby_host: "bahamut.stegall.me".into(),
    }]
}

/// The local server's sign-in page before Meteor's web server replaced the PHP pages.
const OLD_LOCAL_LOGIN: &str = "http://127.0.0.1:8000/login/";

fn default_game_dir() -> Option<PathBuf> {
    if cfg!(windows) {
        let p = PathBuf::from(r"C:\Program Files (x86)\SquareEnix\FINAL FANTASY XIV");
        p.is_dir().then_some(p)
    } else {
        None
    }
}

/// An id no other account in `taken` has.
pub fn new_account_id(taken: &[Account]) -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    let mut n = nanos as u64;
    loop {
        let id = format!("{n:016x}");
        if !taken.iter().any(|a| a.id == id) {
            return id;
        }
        n = n.wrapping_add(1);
    }
}

impl Settings {
    pub fn load(path: &Path) -> Settings {
        let mut settings: Settings = std::fs::read(path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let fresh = local_meteor();
        settings.servers.retain(|s| {
            !(s.name == fresh.name
                && (s.login_url == fresh.login_url || s.login_url == OLD_LOCAL_LOGIN))
        });
        let servers = settings
            .servers
            .iter_mut()
            .chain(settings.accounts.iter_mut().map(|a| &mut a.server));
        for s in servers {
            if s.login_url == OLD_LOCAL_LOGIN {
                s.login_url = fresh.login_url.clone();
                s.signup_url = fresh.signup_url.clone();
            }
            s.fill_signup();
        }
        settings
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        std::fs::write(path, serde_json::to_vec_pretty(self).unwrap()).map_err(|e| e.to_string())
    }

    pub fn account(&self, id: &str) -> Option<&Account> {
        self.accounts.iter().find(|a| a.id == id)
    }

    pub fn selected_account(&self) -> Option<&Account> {
        self.selected.as_deref().and_then(|id| self.account(id))
    }

    /// Turns an older launcher's remembered account name into an account, once its server is
    /// known. Returns whether anything changed.
    pub fn migrate(&mut self, listed: &[Server]) -> bool {
        let (Some(user), Some(name)) = (self.last_user.clone(), self.last_server.clone()) else {
            return false;
        };
        let server = listed
            .iter()
            .chain(&self.servers)
            .find(|s| s.name == name)
            .cloned();
        let Some(server) = server else {
            return false;
        };
        if !self
            .accounts
            .iter()
            .any(|a| a.user == user && a.server.name == name)
        {
            let id = new_account_id(&self.accounts);
            self.accounts.push(Account {
                id: id.clone(),
                label: user.clone(),
                user,
                server,
                save_password: false,
            });
            self.selected.get_or_insert(id);
        }
        self.last_user = None;
        self.last_server = None;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server(name: &str) -> Server {
        Server {
            name: name.into(),
            auth: Default::default(),
            login_url: "http://h/login/".into(),
            signup_url: None,
            lobby_host: "h".into(),
        }
    }

    #[test]
    fn migrates_a_remembered_sign_in_once_its_server_is_known() {
        let mut s = Settings {
            servers: vec![],
            last_server: Some("Listed".into()),
            last_user: Some("tester".into()),
            ..Settings::default()
        };
        assert!(!s.migrate(&[]));
        assert!(s.accounts.is_empty());
        assert!(s.migrate(&[server("Listed")]));
        assert_eq!(s.accounts.len(), 1);
        let a = &s.accounts[0];
        assert_eq!((a.user.as_str(), a.server.name.as_str()), ("tester", "Listed"));
        assert_eq!(s.selected.as_deref(), Some(a.id.as_str()));
        assert_eq!(s.last_user, None);
        assert!(!s.migrate(&[server("Listed")]));
    }

    #[test]
    fn the_old_local_server_leaves_the_list_and_its_accounts_move_to_meteor_web() {
        let dir = std::env::temp_dir().join(format!("xiv-settings-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");
        let old = r#"{"servers":[{"name":"Local Project Meteor","login_url":"http://127.0.0.1:8000/login/","lobby_host":"127.0.0.1"},{"name":"Mine","login_url":"http://h/login/","lobby_host":"h"}],
            "accounts":[{"id":"a","label":"t","user":"t","server":{"name":"Local Project Meteor","login_url":"http://127.0.0.1:8000/login/","lobby_host":"127.0.0.1"}}]}"#;
        std::fs::write(&path, old).unwrap();
        let s = Settings::load(&path);
        assert_eq!(
            s.servers.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
            ["Mine"]
        );
        assert_eq!(s.accounts[0].server, local_meteor());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn old_settings_files_still_load() {
        let old = r#"{"servers":[],"last_server":"A","last_user":"u","game_dir":null}"#;
        let s: Settings = serde_json::from_str(old).unwrap();
        assert!(s.accounts.is_empty());
        assert_eq!(s.last_user.as_deref(), Some("u"));
    }

    #[test]
    fn ids_are_unique() {
        let mut taken = Vec::new();
        for _ in 0..5 {
            let id = new_account_id(&taken);
            assert!(!taken.iter().any(|a: &Account| a.id == id));
            taken.push(Account {
                id,
                label: String::new(),
                user: String::new(),
                server: server("s"),
                save_password: false,
            });
        }
    }
}
