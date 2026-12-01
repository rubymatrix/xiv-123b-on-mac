//! Saved passwords, in the system's keychain: Keychain on macOS, Credential Manager on Windows,
//! the Secret Service on Linux. Each is filed under its account's id.
//!
//! A test launcher (testenv.rs) keeps them in `secrets.json` in its own folder instead, so tests
//! never touch the real keychain.

use std::collections::BTreeMap;
use std::path::PathBuf;

use crate::testenv;

const SERVICE: &str = "XIV on Anything Launcher";

fn test_file() -> Option<PathBuf> {
    testenv::home().map(|h| h.join("secrets.json"))
}

fn read_test_file(path: &PathBuf) -> BTreeMap<String, String> {
    std::fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn write_test_file(path: &PathBuf, all: &BTreeMap<String, String>) -> Result<(), String> {
    std::fs::write(path, serde_json::to_vec_pretty(all).unwrap()).map_err(|e| e.to_string())
}

fn entry(id: &str) -> Result<keyring::Entry, String> {
    keyring::Entry::new(SERVICE, id).map_err(|e| format!("the keychain is unavailable: {e}"))
}

pub fn get(id: &str) -> Option<String> {
    if let Some(path) = test_file() {
        return read_test_file(&path).remove(id);
    }
    entry(id).ok()?.get_password().ok()
}

pub fn set(id: &str, password: &str) -> Result<(), String> {
    if let Some(path) = test_file() {
        let mut all = read_test_file(&path);
        all.insert(id.to_string(), password.to_string());
        return write_test_file(&path, &all);
    }
    entry(id)?
        .set_password(password)
        .map_err(|e| format!("could not save the password in the keychain: {e}"))
}

pub fn delete(id: &str) {
    if let Some(path) = test_file() {
        let mut all = read_test_file(&path);
        if all.remove(id).is_some() {
            let _ = write_test_file(&path, &all);
        }
        return;
    }
    if let Ok(e) = entry(id) {
        let _ = e.delete_credential();
    }
}
