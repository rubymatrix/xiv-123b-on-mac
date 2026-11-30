//! The launcher updating itself from the client repository's releases, with Tauri's updater.
//! .github/workflows/launcher-release.yml publishes them. The latest release's latest.json names
//! the build for each platform, signed with the release key (tauri.conf.json's
//! plugins.updater.pubkey holds its public half). Nothing unsigned is installed.
//!
//!   macOS    XIV-on-Anything-macos-arm64.app.tar.gz replaces the running app
//!   Windows  XIV-on-Anything-windows-x64-setup.exe runs (passive), and the launcher quits for it
//!   Linux    XIV-on-Anything-linux-x86_64.AppImage replaces the running AppImage
//!
//! Only a bundled release build updates itself, not `cargo tauri dev`.

use tauri::AppHandle;
use tauri_plugin_updater::UpdaterExt;

/// The latest release's version when it is newer than this launcher, else None (also in a
/// development run, or when GitHub cannot be reached).
pub async fn check(app: &AppHandle) -> Option<String> {
    if cfg!(debug_assertions) || crate::testenv::offline() {
        return None;
    }
    let update = app.updater().ok()?.check().await.ok()??;
    Some(update.version.trim_start_matches('v').to_string())
}

/// Downloads the latest release, checks its signature and installs it. On Windows the installer
/// takes over and the launcher quits; elsewhere the caller restarts into the new one.
pub async fn install(app: &AppHandle, progress: impl Fn(String)) -> Result<(), String> {
    let update = app
        .updater()
        .map_err(|e| e.to_string())?
        .check()
        .await
        .map_err(|e| format!("looking for the update: {e}"))?
        .ok_or("there is no newer launcher")?;
    progress(format!(
        "Downloading XIV on Anything {}…",
        update.version.trim_start_matches('v')
    ));
    let (mut got, mut shown) = (0u64, 0u64);
    update
        .download_and_install(
            |chunk, total| {
                got += chunk as u64;
                if got - shown >= 1 << 20 {
                    shown = got;
                    progress(match total {
                        Some(t) => format!("Downloading… {} of {} MB", got >> 20, t >> 20),
                        None => format!("Downloading… {} MB", got >> 20),
                    });
                }
            },
            || progress("Installing…".into()),
        )
        .await
        .map_err(|e| format!("updating the launcher: {e}"))
}
