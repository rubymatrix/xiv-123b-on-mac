pub mod client;
pub mod deck;
pub mod disc;
pub mod download;
pub mod driver;
pub mod launch;
pub mod login;
pub mod manifest;
pub mod news;
pub mod patcher;
pub mod selfupdate;
pub mod settings;
pub mod testenv;
pub mod zipatch;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State, WebviewUrl, WebviewWindowBuilder};

use manifest::{Manifest, Server};
use patcher::{InstallState, Progress};
use settings::Settings;

/// A sign-in the server's login page reported.
#[derive(Clone)]
struct Session {
    server: String,
    id: String,
}

struct AppState {
    settings: Mutex<Settings>,
    session: Mutex<Option<Session>>,
    manifest: Mutex<Result<Manifest, String>>,
    update: Mutex<Option<Arc<AtomicBool>>>,
    progress: Arc<Mutex<Progress>>,
    client: reqwest::Client,
}

#[derive(Serialize)]
struct UpdateInfo {
    count: usize,
    bytes: u64,
}

#[derive(Serialize)]
struct Status {
    settings: Settings,
    platform: &'static str,
    install: Option<InstallState>,
    servers: Vec<Server>,
    latest_version: Option<String>,
    manifest_error: Option<String>,
    update: Option<UpdateInfo>,
    updating: bool,
    /// The server signed in to, if any.
    signed_in: Option<String>,
}

#[derive(Clone, Serialize)]
struct Finished {
    ok: bool,
    error: Option<String>,
}

/// The launcher's own folders: the OS's, or under XIV_LAUNCHER_HOME in a test (testenv.rs).
fn dir(
    app: &AppHandle,
    test: &str,
    os: fn(&tauri::path::PathResolver<tauri::Wry>) -> tauri::Result<PathBuf>,
) -> Result<PathBuf, String> {
    match testenv::home() {
        Some(h) => Ok(h.join(test)),
        None => os(app.path()).map_err(|e| e.to_string()),
    }
}

fn config_dir(app: &AppHandle) -> Result<PathBuf, String> {
    dir(app, "config", |p| p.app_config_dir())
}

fn data_dir(app: &AppHandle) -> Result<PathBuf, String> {
    dir(app, "data", |p| p.app_data_dir())
}

fn cache_dir(app: &AppHandle) -> Result<PathBuf, String> {
    dir(app, "cache", |p| p.app_cache_dir())
}

fn log_dir(app: &AppHandle) -> Result<PathBuf, String> {
    dir(app, "logs", |p| p.app_log_dir())
}

fn settings_path(app: &AppHandle) -> Result<PathBuf, String> {
    Ok(config_dir(app)?.join("settings.json"))
}

fn platform() -> &'static str {
    if cfg!(windows) {
        "windows"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else {
        "linux"
    }
}

fn status(state: &AppState) -> Status {
    let settings = state.settings.lock().unwrap().clone();
    let manifest = state.manifest.lock().unwrap();
    let install = settings.game_dir.as_deref().map(patcher::install_state);

    let mut servers: Vec<Server> = manifest
        .as_ref()
        .map(|m| m.servers.clone())
        .unwrap_or_default();
    servers.iter_mut().for_each(Server::fill_signup);
    for s in &settings.servers {
        if !servers.iter().any(|x| x.name == s.name) {
            servers.push(s.clone());
        }
    }
    let update = match (&*manifest, settings.game_dir.as_deref()) {
        (Ok(m), Some(dir)) if patcher::install_state(dir).is_install => {
            let need = patcher::needed(m, dir);
            Some(UpdateInfo {
                count: need.len(),
                bytes: need.iter().map(|p| p.size).sum(),
            })
        }
        _ => None,
    };
    Status {
        platform: platform(),
        install,
        servers,
        latest_version: manifest.as_ref().ok().map(|m| m.game_version.clone()),
        manifest_error: manifest.as_ref().err().cloned(),
        update,
        updating: state.update.lock().unwrap().is_some(),
        signed_in: state
            .session
            .lock()
            .unwrap()
            .as_ref()
            .map(|s| s.server.clone()),
        settings,
    }
}

/// The bucket holding manifest.json, news.json and the patches. Built in; `XIV_PATCH_SERVER`
/// (at build or run time) points a launcher somewhere else for testing.
/// A test launcher that is offline reaches only a patch server it was given.
fn patch_server() -> Result<String, String> {
    let given = std::env::var("XIV_PATCH_SERVER")
        .ok()
        .or_else(|| option_env!("XIV_PATCH_SERVER").map(str::to_string));
    match given {
        Some(url) => Ok(url),
        None if testenv::offline() => Err("offline: no patch server".into()),
        None => Ok("https://axi.sfo3.digitaloceanspaces.com/ffxiv".to_string()),
    }
}

async fn refresh_manifest(state: &AppState) {
    let result = match patch_server() {
        Ok(base) => manifest::fetch(&state.client, &base).await,
        Err(e) => Err(e),
    };
    *state.manifest.lock().unwrap() = result;
}

#[tauri::command]
async fn get_status(state: State<'_, AppState>, refresh: bool) -> Result<Status, String> {
    // The manifest is public (it also lists the servers); patching itself waits for a sign-in.
    if refresh && state.update.lock().unwrap().is_none() {
        refresh_manifest(&state).await;
    }
    Ok(status(&state))
}

#[tauri::command]
async fn save_settings(
    app: AppHandle,
    state: State<'_, AppState>,
    settings: Settings,
) -> Result<Status, String> {
    for s in &settings.servers {
        if s.lobby_host.len() > launch::LOBBY_HOST_MAX {
            return Err(format!(
                "{}: the lobby host name can be at most {} characters",
                s.name,
                launch::LOBBY_HOST_MAX
            ));
        }
    }
    settings.save(&settings_path(&app)?)?;
    *state.settings.lock().unwrap() = settings;
    Ok(status(&state))
}

#[tauri::command]
async fn start_update(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    if state.session.lock().unwrap().is_none() {
        return Err("sign in first".into());
    }
    let settings = state.settings.lock().unwrap().clone();
    let game_dir = settings
        .game_dir
        .clone()
        .ok_or("choose the game folder in Settings first")?;
    if !patcher::install_state(&game_dir).is_install {
        return Err(
            "That folder isn't a FINAL FANTASY XIV install (no ffxivboot.exe or game.ver).".into(),
        );
    }
    let manifest = state.manifest.lock().unwrap().clone()?;
    let patches = patcher::needed(&manifest, &game_dir);
    if patches.is_empty() {
        return Ok(());
    }
    let cache_dir = match settings.patch_cache_dir.clone() {
        Some(d) => d,
        None => cache_dir(&app)?.join("patches"),
    };

    let cancel = Arc::new(AtomicBool::new(false));
    {
        let mut slot = state.update.lock().unwrap();
        if slot.is_some() {
            return Err("an update is already running".into());
        }
        *slot = Some(cancel.clone());
    }
    let job = patcher::Job {
        client: state.client.clone(),
        base_url: patch_server()?,
        game_dir,
        cache_dir,
        keep_patches: settings.keep_patches,
        patches,
        cancel: cancel.clone(),
        progress: state.progress.clone(),
    };

    let progress = state.progress.clone();
    let ticker_app = app.clone();
    let done = Arc::new(AtomicBool::new(false));
    let ticker_done = done.clone();
    tauri::async_runtime::spawn(async move {
        while !ticker_done.load(Ordering::Relaxed) {
            let snapshot = progress.lock().unwrap().clone();
            let _ = ticker_app.emit("update-progress", snapshot);
            tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        }
    });

    tauri::async_runtime::spawn(async move {
        let result = patcher::run(job).await;
        done.store(true, Ordering::Relaxed);
        let state = app.state::<AppState>();
        *state.update.lock().unwrap() = None;
        let cancelled = cancel.load(Ordering::Relaxed);
        let error = match result {
            Ok(()) => None,
            Err(_) if cancelled => Some("Update cancelled.".to_string()),
            Err(e) => Some(e),
        };
        let _ = app.emit("update-progress", state.progress.lock().unwrap().clone());
        let _ = app.emit(
            "update-finished",
            Finished {
                ok: error.is_none(),
                error,
            },
        );
    });
    Ok(())
}

#[tauri::command]
async fn get_news(state: State<'_, AppState>) -> Result<news::News, String> {
    news::fetch(&state.client, &patch_server()?).await
}

#[tauri::command]
fn cancel_update(state: State<'_, AppState>) {
    if let Some(c) = state.update.lock().unwrap().as_ref() {
        c.store(true, Ordering::Relaxed);
    }
}

async fn start_session(
    app: &AppHandle,
    state: &AppState,
    server: String,
    id: String,
    remember: Option<String>,
) -> Result<Status, String> {
    *state.session.lock().unwrap() = Some(Session {
        server: server.clone(),
        id,
    });
    {
        let mut settings = state.settings.lock().unwrap();
        settings.last_server = Some(server);
        settings.last_user = remember;
        let _ = settings.save(&settings_path(app)?);
    }
    refresh_manifest(state).await;
    Ok(status(state))
}

fn server_named(state: &AppState, name: &str) -> Result<Server, String> {
    status(state)
        .servers
        .into_iter()
        .find(|s| s.name == name)
        .ok_or_else(|| "Choose a server.".to_string())
}

#[tauri::command]
async fn sign_in(
    app: AppHandle,
    state: State<'_, AppState>,
    server: String,
    user: String,
    password: String,
    remember: bool,
) -> Result<Status, String> {
    let srv = server_named(&state, &server)?;
    let user = user.trim().to_string();
    if user.is_empty() || password.is_empty() {
        return Err("Enter your account name and password.".into());
    }
    let id = login::sign_in(&srv.login_url, &user, &password).await?;
    start_session(&app, &state, server, id, remember.then_some(user)).await
}

#[tauri::command]
async fn sign_up(
    app: AppHandle,
    state: State<'_, AppState>,
    server: String,
    user: String,
    password: String,
    email: String,
) -> Result<Status, String> {
    let srv = server_named(&state, &server)?;
    let url = srv
        .signup_url
        .clone()
        .ok_or("This server doesn't take new accounts here.")?;
    let user = user.trim().to_string();
    let id = login::sign_up(&url, &user, &password, email.trim()).await?;
    start_session(&app, &state, server, id, Some(user)).await
}

#[tauri::command]
fn sign_out(state: State<'_, AppState>) -> Result<Status, String> {
    if state.update.lock().unwrap().is_some() {
        return Err("wait for the update to finish".into());
    }
    *state.session.lock().unwrap() = None;
    Ok(status(&state))
}

#[tauri::command]
async fn play(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    let session = state
        .session
        .lock()
        .unwrap()
        .clone()
        .ok_or("sign in first")?;
    let st = status(&state);
    if st.updating {
        return Err("wait for the update to finish".into());
    }
    if st.update.as_ref().is_some_and(|u| u.count > 0) {
        return Err("the game needs updating first".into());
    }
    let srv = st
        .servers
        .iter()
        .find(|s| s.name == session.server)
        .cloned()
        .ok_or("that server is gone")?;
    let game_dir = st
        .settings
        .game_dir
        .clone()
        .ok_or("choose the game folder in Settings first")?;
    let log_dir = log_dir(&app)?;
    // macOS: the client chosen in Settings, else the launcher's own, rebuilt first when main's
    // runtime.json has moved on from it
    let xivboot = match (&st.settings.xivboot, cfg!(target_os = "macos")) {
        (Some(p), _) => Some(p.clone()),
        (None, true) => Some(ensure_client(&app, &state, &game_dir, &srv.lobby_host).await?),
        (None, false) => None,
    };
    let wait = launch::start(&launch::Launch {
        game_dir: &game_dir,
        session: &session.id,
        lobby_host: &srv.lobby_host,
        xivboot: xivboot.as_deref(),
        log_dir: &log_dir,
    })?;

    // Out of the way while the game runs; back when it quits.
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.hide();
    }
    std::thread::spawn(move || {
        wait();
        if let Some(window) = app
            .get_webview_window("main")
            .filter(|_| !testenv::hidden())
        {
            let _ = window.show();
            let _ = window.unminimize();
            let _ = window.set_focus();
        }
        let _ = app.emit("game-exited", ());
    });
    Ok(())
}

/// The launcher's own client, built (or rebuilt) when it is missing or older than main's.
async fn ensure_client(
    app: &AppHandle,
    state: &AppState,
    game_dir: &std::path::Path,
    host: &str,
) -> Result<PathBuf, String> {
    let src = client::source();
    let st = client::status(&src, client::fetch_manifest(&state.client).await);
    if st.launcher_too_old {
        return Err("This client needs a newer launcher: update the launcher first.".into());
    }
    if !st.ready {
        let app_dir = data_dir(app)?.join("client");
        let (app2, game_dir, host) = (app.clone(), game_dir.to_path_buf(), host.to_string());
        tauri::async_runtime::spawn_blocking(move || {
            let src = client::source();
            let args = client::BuildArgs {
                game_dir: &game_dir,
                server_host: &host,
                app_dir: &app_dir,
            };
            client::build(&src, &args, &mut |p| {
                let _ = app2.emit("client-progress", p);
            })
        })
        .await
        .map_err(|e| e.to_string())??;
    }
    Ok(client::xivboot(&src))
}

/// One disc install at a time.
static INSTALLING: AtomicBool = AtomicBool::new(false);

/// Installs the game from the player's disc image, then points Settings at it. The patches and the
/// client build follow as for any install.
#[tauri::command]
async fn install_from_disc(
    app: AppHandle,
    state: State<'_, AppState>,
    image: String,
    server: String,
) -> Result<Status, String> {
    // Comes before sign-in: the client is built for the server picked in the top bar.
    let server = state
        .session
        .lock()
        .unwrap()
        .as_ref()
        .map_or(server, |s| s.server.clone());
    let host = server_named(&state, &server)?.lobby_host;
    if state.update.lock().unwrap().is_some() {
        return Err("wait for the update to finish".into());
    }
    if INSTALLING.swap(true, Ordering::SeqCst) {
        return Err("an install is already running".into());
    }
    disc::CANCEL.store(false, Ordering::SeqCst);
    let install_dir = disc::default_install_dir().ok_or("no home folder")?;
    let work_dir = cache_dir(&app)?.join("disc");
    let app_dir = data_dir(&app)?.join("client");
    let emitter = app.clone();
    let dir = install_dir.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        let args = disc::InstallArgs {
            image: std::path::Path::new(&image),
            install_dir: &dir,
            work_dir: &work_dir,
            server_host: &host,
            app_dir: &app_dir,
        };
        disc::install(&args, &mut |p| {
            let _ = emitter.emit("install-progress", p);
        })
    })
    .await
    .map_err(|e| e.to_string());
    INSTALLING.store(false, Ordering::SeqCst);
    result??;

    let mut settings = state.settings.lock().unwrap().clone();
    settings.game_dir = Some(install_dir);
    settings.save(&settings_path(&app)?)?;
    *state.settings.lock().unwrap() = settings;
    Ok(status(&state))
}

#[tauri::command]
fn cancel_install() {
    disc::CANCEL.store(true, Ordering::SeqCst);
}

#[tauri::command]
async fn client_status(state: State<'_, AppState>) -> Result<client::Status, String> {
    Ok(client::status(
        &client::source(),
        client::fetch_manifest(&state.client).await,
    ))
}

#[tauri::command]
fn platform_info() -> deck::Platform {
    deck::platform()
}

#[tauri::command]
fn add_to_steam() -> Result<(), String> {
    deck::add_to_steam()
}

/// A newer launcher's version, if there is one.
#[tauri::command]
async fn launcher_update(app: AppHandle) -> Result<Option<String>, String> {
    Ok(selfupdate::check(&app).await)
}

#[tauri::command]
async fn install_launcher_update(app: AppHandle) -> Result<(), String> {
    let emitter = app.clone();
    selfupdate::install(&app, move |msg| {
        let _ = emitter.emit("launcher-update-progress", msg);
    })
    .await?;
    app.restart()
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .setup(|app| {
            let settings = Settings::load(&settings_path(app.handle())?);
            app.manage(AppState {
                settings: Mutex::new(settings),
                session: Mutex::new(None),
                manifest: Mutex::new(Err("not checked yet".into())),
                update: Mutex::new(None),
                progress: Arc::new(Mutex::new(Progress::default())),
                client: reqwest::Client::builder()
                    .user_agent(concat!("xiv-launcher/", env!("CARGO_PKG_VERSION")))
                    .connect_timeout(std::time::Duration::from_secs(15))
                    .build()?,
            });
            // a test's launcher stays off the screen and out of the Dock (testenv.rs)
            #[cfg(target_os = "macos")]
            if testenv::hidden() {
                app.set_activation_policy(tauri::ActivationPolicy::Accessory);
            }
            WebviewWindowBuilder::new(app, "main", WebviewUrl::default())
                .visible(!testenv::hidden())
                .title("FINAL FANTASY XIV Launcher")
                // The retail launcher's size.
                .inner_size(1280.0, 720.0)
                .resizable(false)
                .build()?;
            driver::start(app.handle());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_status,
            get_news,
            save_settings,
            start_update,
            cancel_update,
            sign_in,
            sign_up,
            sign_out,
            play,
            client_status,
            install_from_disc,
            cancel_install,
            driver::driver_result,
            platform_info,
            add_to_steam,
            launcher_update,
            install_launcher_update
        ])
        .run(tauri::generate_context!())
        .expect("error while running the launcher");
}
