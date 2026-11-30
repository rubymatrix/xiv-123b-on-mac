//! The Steam Deck: where the launcher runs (Game Mode or the desktop) and adding it to Steam.
//!
//! TODO(steam deck): only stubs until the Linux client builds (see client.rs). Then, as XI on
//! Anything's launcher does: full screen and controller first in Game Mode (gilrs for the pad,
//! since WebKitGTK's Gamepad API is often missing), Steam's on-screen keyboard for text fields, and
//! "Add to Steam" writing a non-Steam shortcut (shortcuts.vdf) with the artwork in grid/.

use serde::Serialize;

#[derive(Serialize, Clone)]
pub struct Platform {
    /// "macos", "windows" or "linux"
    pub os: &'static str,
    /// a Steam Deck (or SteamOS) in Game Mode
    pub deck: bool,
    /// started by Steam
    pub steam: bool,
}

fn env_set(name: &str) -> bool {
    std::env::var_os(name).is_some_and(|v| !v.is_empty() && v != "0")
}

pub fn platform() -> Platform {
    let os = if cfg!(target_os = "macos") {
        "macos"
    } else if cfg!(windows) {
        "windows"
    } else {
        "linux"
    };
    // Steam sets SteamDeck=1 on a Deck, and Game Mode runs everything under gamescope
    let gamescope = env_set("GAMESCOPE_WAYLAND_DISPLAY") || env_set("SteamGamepadUI");
    let deck = os == "linux" && (env_set("SteamDeck") || gamescope || env_set("XIV_DECK"));
    let steam = env_set("SteamAppId") || env_set("SteamGameId") || env_set("SteamEnv") || gamescope;
    Platform { os, deck, steam }
}

/// Adds the launcher to Steam as a non-Steam game, so Game Mode lists it.
pub fn add_to_steam() -> Result<(), String> {
    // TODO(steam deck): write the shortcut once the Linux client builds and plays.
    Err("Adding to Steam comes with the Linux client.".into())
}
