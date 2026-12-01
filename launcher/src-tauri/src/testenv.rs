//! Settings only debug builds read, so the end-to-end tests (tests/e2e) never see or change a
//! real setup and never reach the internet. A release build ignores every one of them.
//!
//!   XIV_LAUNCHER_HOME      a folder for everything the launcher keeps: config/, data/, logs/,
//!                          cache/, the client's sources (source/) and the game (game/)
//!   XIV_LAUNCHER_OFFLINE   ask nothing of the internet: no runtime.json from GitHub, no launcher
//!                          update check, no built-in patch server (a local XIV_PATCH_SERVER still works)
//!   XIV_LAUNCHER_HIDDEN    the window stays off the screen and out of the Dock
//!   XIV_LAUNCHER_DRIVER    the test driver's port (driver.rs)
//!   XIV_LAUNCHER_RUNTIME_URL   where runtime.json is read instead of xiv-on-anything's main
//!   XIV_LAUNCHER_CLIENT_REPO   the git repository the client's sources are cloned from
//!   XIV_LAUNCHER_DISC_HASHES   a JSON file of disc references in place of disc::KNOWN
//!   XIV_LAUNCHER_NO_AUTOBUILD  no client build before Play (lib.rs start_client_build)

use std::path::PathBuf;

/// A test setting's value: set and not empty, in a debug build.
pub fn setting(var: &str) -> Option<String> {
    if !cfg!(debug_assertions) {
        return None;
    }
    std::env::var(var).ok().filter(|v| !v.is_empty())
}

pub fn home() -> Option<PathBuf> {
    setting("XIV_LAUNCHER_HOME").map(PathBuf::from)
}

pub fn offline() -> bool {
    setting("XIV_LAUNCHER_OFFLINE").is_some()
}

pub fn hidden() -> bool {
    setting("XIV_LAUNCHER_HIDDEN").is_some()
}

pub fn no_autobuild() -> bool {
    setting("XIV_LAUNCHER_NO_AUTOBUILD").is_some()
}
