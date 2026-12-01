pub mod bahamut;
pub mod client;
pub mod deck;
pub mod disc;
pub mod download;
pub mod driver;
pub mod gamecfg;
pub mod launch;
pub mod logging;
pub mod login;
pub mod manifest;
pub mod news;
pub mod patcher;
pub mod secrets;
pub mod selfupdate;
pub mod settings;
pub mod testenv;
pub mod zipatch;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State, WebviewUrl, WebviewWindowBuilder};

use manifest::{Auth, Manifest, Server};
use patcher::{InstallState, Progress};
use settings::{Account, Settings};

/// A sign-in the server's login page reported, for one account.
#[derive(Clone)]
struct Session {
    account: String,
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
    /// The recompiled client is being built.
    building: bool,
    /// The id of the account signed in, if any.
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
    for s in settings.servers.iter().cloned() {
        if !servers.iter().any(|x| x.name == s.name) {
            servers.push(s);
        }
    }
    // the built-in servers come second, after the first one the patch server lists
    let mut at = servers.len().min(1);
    for s in settings::built_in() {
        if !servers.iter().any(|x| x.name == s.name) {
            servers.insert(at, s);
            at += 1;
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
        building: BUILDING.load(Ordering::SeqCst),
        signed_in: state
            .session
            .lock()
            .unwrap()
            .as_ref()
            .map(|s| s.account.clone()),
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
async fn get_status(
    app: AppHandle,
    state: State<'_, AppState>,
    refresh: bool,
) -> Result<Status, String> {
    // The manifest is public (it also lists the servers); patching itself waits for a sign-in.
    if refresh && state.update.lock().unwrap().is_none() {
        refresh_manifest(&state).await;
    }
    let listed = status(&state).servers;
    let mut settings = state.settings.lock().unwrap();
    if settings.migrate(&listed) {
        let _ = settings.save(&settings_path(&app)?);
    }
    drop(settings);
    if refresh {
        start_client_build(&app);
    }
    Ok(status(&state))
}

#[tauri::command]
async fn save_settings(
    app: AppHandle,
    state: State<'_, AppState>,
    mut settings: Settings,
) -> Result<Status, String> {
    for s in &settings.servers {
        check_server(s)?;
    }
    // Accounts change only through their own commands.
    {
        let current = state.settings.lock().unwrap();
        settings.accounts = current.accounts.clone();
        settings.selected = current.selected.clone();
    }
    settings.save(&settings_path(&app)?)?;
    if settings.verbose_logging != logging::verbose() {
        logging::set_verbose(settings.verbose_logging);
        logging::info(format!(
            "verbose logging {}",
            if settings.verbose_logging { "on" } else { "off" }
        ));
    }
    *state.settings.lock().unwrap() = settings;
    start_client_build(&app);
    Ok(status(&state))
}

async fn start_update_inner(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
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
    logging::info(format!(
        "update {}: {} patches, {} bytes, to {}",
        game_dir.display(),
        patches.len(),
        patches.iter().map(|p| p.size).sum::<u64>(),
        manifest.game_version
    ));
    for p in &patches {
        logging::debug(format!("  patch {} ({:?}, {} bytes)", p.path, p.repo, p.size));
    }
    if patches.is_empty() {
        start_client_build(&app);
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
        match &error {
            None => logging::info("update finished"),
            Some(e) => logging::error(format!("update stopped: {e}")),
        }
        if error.is_none() {
            start_client_build(&app);
        }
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

fn check_server(s: &Server) -> Result<(), String> {
    if s.lobby_host.is_empty() || s.lobby_host.len() > launch::LOBBY_HOST_MAX {
        return Err(format!(
            "{}: the lobby host name must be 1 to {} characters.",
            s.name,
            launch::LOBBY_HOST_MAX
        ));
    }
    if s.login_url.trim().is_empty() {
        return Err(format!("{}: the sign-in address is missing.", s.name));
    }
    if s.auth == Auth::Bahamut {
        bahamut::check_base(&s.login_url)?;
    }
    Ok(())
}

fn busy(state: &AppState) -> Result<(), String> {
    if state.update.lock().unwrap().is_some() || INSTALLING.load(Ordering::SeqCst) {
        return Err("Wait for the update to finish.".into());
    }
    Ok(())
}

fn save(app: &AppHandle, state: &AppState, settings: Settings) -> Result<(), String> {
    settings.save(&settings_path(app)?)?;
    *state.settings.lock().unwrap() = settings;
    Ok(())
}

/// A new account, as the account form sends it.
#[derive(serde::Deserialize)]
struct NewAccount {
    label: String,
    server: Server,
    user: String,
    password: String,
    save_password: bool,
    /// Set when the account is to be created on the server, not just signed in to.
    email: Option<String>,
}

/// Adds an account after signing in to it (or creating it), so a wrong password or a server that
/// is down is found before anything is saved. The new account is selected and signed in.
async fn add_account_inner(
    app: AppHandle,
    state: State<'_, AppState>,
    account: NewAccount,
) -> Result<Status, String> {
    let mut server = account.server;
    server.name = server.name.trim().to_string();
    server.login_url = server.login_url.trim().to_string();
    server.lobby_host = server.lobby_host.trim().to_string();
    if server.name.is_empty() {
        server.name = server.lobby_host.clone();
    }
    check_server(&server)?;
    let user = account.user.trim().to_string();
    if user.is_empty() || account.password.is_empty() {
        return Err("Enter your account name and password.".into());
    }
    let base = server.login_url.as_str();
    let session = match (server.auth, account.email.as_deref()) {
        (Auth::Bahamut, Some(_)) => bahamut::sign_up(base, &user, &account.password).await?,
        (Auth::Bahamut, None) => bahamut::sign_in(base, &user, &account.password).await?,
        (Auth::Meteor, Some(email)) => {
            let url = server
                .signup_url
                .clone()
                .ok_or("This server doesn't take new accounts here.")?;
            login::sign_up(&url, base, &user, &account.password, email.trim()).await?
        }
        (Auth::Meteor, None) => login::sign_in(base, &user, &account.password).await?,
    };

    let mut settings = state.settings.lock().unwrap().clone();
    let id = settings::new_account_id(&settings.accounts);
    if account.save_password {
        secrets::set(&id, &account.password)?;
    }
    let label = account.label.trim();
    settings.accounts.push(Account {
        id: id.clone(),
        label: if label.is_empty() { user.clone() } else { label.to_string() },
        user,
        server,
        save_password: account.save_password,
    });
    settings.selected = Some(id.clone());
    save(&app, &state, settings)?;
    *state.session.lock().unwrap() = Some(Session {
        account: id,
        id: session,
    });
    refresh_manifest(&state).await;
    Ok(status(&state))
}

/// Renames an account, or changes whether its password is kept. A new password replaces the
/// saved one.
#[tauri::command]
fn edit_account(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    label: String,
    save_password: bool,
    password: Option<String>,
) -> Result<Status, String> {
    let mut settings = state.settings.lock().unwrap().clone();
    let account = settings
        .accounts
        .iter_mut()
        .find(|a| a.id == id)
        .ok_or("That account is gone.")?;
    let label = label.trim();
    if !label.is_empty() {
        account.label = label.to_string();
    }
    match (save_password, password.filter(|p| !p.is_empty())) {
        (true, Some(p)) => secrets::set(&id, &p)?,
        (true, None) if !account.save_password => {
            return Err("Enter the password to keep.".into())
        }
        (true, None) => {}
        (false, _) => secrets::delete(&id),
    }
    account.save_password = save_password;
    save(&app, &state, settings)?;
    Ok(status(&state))
}

#[tauri::command]
fn remove_account(app: AppHandle, state: State<'_, AppState>, id: String) -> Result<Status, String> {
    busy(&state)?;
    let mut settings = state.settings.lock().unwrap().clone();
    settings.accounts.retain(|a| a.id != id);
    if settings.selected.as_deref() == Some(id.as_str()) {
        settings.selected = settings.accounts.first().map(|a| a.id.clone());
    }
    secrets::delete(&id);
    save(&app, &state, settings)?;
    let mut session = state.session.lock().unwrap();
    if session.as_ref().is_some_and(|s| s.account == id) {
        *session = None;
    }
    drop(session);
    Ok(status(&state))
}

/// Makes another account the one Play uses. Its sign-in starts over.
#[tauri::command]
fn select_account(app: AppHandle, state: State<'_, AppState>, id: String) -> Result<Status, String> {
    busy(&state)?;
    let mut settings = state.settings.lock().unwrap().clone();
    if settings.account(&id).is_none() {
        return Err("That account is gone.".into());
    }
    settings.selected = Some(id.clone());
    save(&app, &state, settings)?;
    let mut session = state.session.lock().unwrap();
    if session.as_ref().is_some_and(|s| s.account != id) {
        *session = None;
    }
    drop(session);
    Ok(status(&state))
}

/// Signs in to the selected account, with the password given or the saved one. With `save`, a
/// password given is kept in the keychain for next time.
async fn sign_in_inner(
    app: AppHandle,
    state: State<'_, AppState>,
    password: Option<String>,
    save_password: bool,
) -> Result<Status, String> {
    let account = state
        .settings
        .lock()
        .unwrap()
        .selected_account()
        .cloned()
        .ok_or("Add an account first.")?;
    let given = password.filter(|p| !p.is_empty());
    let password = match given.clone() {
        Some(p) => p,
        None if account.save_password => {
            secrets::get(&account.id).ok_or("Enter your password: the saved one is gone.")?
        }
        None => return Err("Enter your password.".into()),
    };
    let session = server_sign_in(&account.server, &account.user, &password).await?;
    if let (true, Some(p)) = (save_password, given) {
        secrets::set(&account.id, &p)?;
        let mut settings = state.settings.lock().unwrap().clone();
        if let Some(a) = settings.accounts.iter_mut().find(|a| a.id == account.id) {
            a.save_password = true;
        }
        save(&app, &state, settings)?;
    }
    *state.session.lock().unwrap() = Some(Session {
        account: account.id,
        id: session,
    });
    refresh_manifest(&state).await;
    Ok(status(&state))
}

async fn server_sign_in(server: &Server, user: &str, password: &str) -> Result<String, String> {
    match server.auth {
        Auth::Meteor => login::sign_in(&server.login_url, user, password).await,
        Auth::Bahamut => bahamut::sign_in(&server.login_url, user, password).await,
    }
}

#[tauri::command]
async fn sign_out(state: State<'_, AppState>) -> Result<Status, String> {
    if state.update.lock().unwrap().is_some() {
        return Err("wait for the update to finish".into());
    }
    let ended = state.session.lock().unwrap().take();
    if let Some(s) = ended {
        let server = state
            .settings
            .lock()
            .unwrap()
            .account(&s.account)
            .map(|a| a.server.clone());
        if let Some(server) = server.filter(|sv| sv.auth == Auth::Bahamut) {
            logging::info("sign out: ending the session on the server");
            bahamut::sign_out(&server.login_url, &s.id).await;
        }
    }
    Ok(status(&state))
}

/// A Bahamut session can end on the server (expiry, a sign-in elsewhere). Checked right before
/// Play: an ended one signs in again with the saved password, or asks for it.
async fn fresh_session(state: &AppState, session: Session) -> Result<Session, String> {
    let account = state
        .settings
        .lock()
        .unwrap()
        .account(&session.account)
        .cloned()
        .ok_or("that account is gone")?;
    if account.server.auth != Auth::Bahamut {
        return Ok(session);
    }
    match bahamut::check(&account.server.login_url, &session.id).await {
        bahamut::Check::Valid => return Ok(session),
        bahamut::Check::Unknown => {
            logging::info("session check: no clear answer, playing on");
            return Ok(session);
        }
        bahamut::Check::Ended => logging::info("session check: the server ended it"),
    }
    let password = account
        .save_password
        .then(|| secrets::get(&account.id))
        .flatten();
    let Some(password) = password else {
        *state.session.lock().unwrap() = None;
        return Err("Your session ended. Sign in again.".into());
    };
    let id = bahamut::sign_in(&account.server.login_url, &account.user, &password).await?;
    let fresh = Session {
        account: account.id,
        id,
    };
    *state.session.lock().unwrap() = Some(fresh.clone());
    Ok(fresh)
}

async fn play_inner(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    let session = state
        .session
        .lock()
        .unwrap()
        .clone()
        .ok_or("sign in first")?;
    let session = fresh_session(&state, session).await?;
    let st = status(&state);
    if st.updating {
        return Err("wait for the update to finish".into());
    }
    if st.update.as_ref().is_some_and(|u| u.count > 0) {
        return Err("the game needs updating first".into());
    }
    let srv = st
        .settings
        .account(&session.account)
        .map(|a| a.server.clone())
        .ok_or("that account is gone")?;
    let game_dir = st
        .settings
        .game_dir
        .clone()
        .ok_or("choose the game folder in Settings first")?;
    let log_dir = log_dir(&app)?;
    // macOS: the client chosen in Settings, else the launcher's own, rebuilt first when main's
    // runtime.json has moved on from it
    let xivboot = match (chosen_xivboot(&st.settings), cfg!(target_os = "macos")) {
        (Some(p), _) => Some(p),
        (None, true) => Some(ensure_client(&app, &state, &game_dir, &srv.lobby_host).await?),
        (None, false) => None,
    };
    logging::info(format!(
        "start the game: {} on lobby {}, client {}",
        game_dir.display(),
        srv.lobby_host,
        xivboot
            .as_deref()
            .map_or("ffxivgame.exe".into(), |p| p.display().to_string())
    ));
    let wait = launch::start(&launch::Launch {
        game_dir: &game_dir,
        session: &session.id,
        lobby_host: &srv.lobby_host,
        xivboot: xivboot.as_deref(),
        log_dir: &log_dir,
        verbose: st.settings.verbose_logging,
        documents: gamecfg::documents(None).as_deref(),
    })?;

    // Out of the way while the game runs; back when it quits.
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.hide();
    }
    std::thread::spawn(move || {
        wait();
        logging::info("the game exited: its output is in game.log");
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

/// One client build at a time. Play waits on a build already running.
static BUILD_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
static BUILDING: AtomicBool = AtomicBool::new(false);

/// The lobby host the client is built for: the selected account's, else the first listed server's.
fn build_host(st: &Status) -> String {
    st.settings
        .selected_account()
        .map(|a| a.server.lobby_host.clone())
        .or_else(|| st.servers.first().map(|s| s.lobby_host.clone()))
        .unwrap_or_else(|| "127.0.0.1".into())
}

/// A client chosen in Settings that exists. A missing one is ignored, and the launcher builds its own.
fn chosen_xivboot(settings: &Settings) -> Option<PathBuf> {
    let p = settings.xivboot.as_ref()?;
    let boot = if p.extension().is_some_and(|e| e == "app") {
        p.join("Contents/MacOS/xivboot")
    } else {
        p.clone()
    };
    if boot.is_file() {
        return Some(p.clone());
    }
    logging::info(format!("the client chosen in Settings is gone: {}", p.display()));
    None
}

/// The launcher's own client, built (or rebuilt) when it is missing or older than main's.
async fn ensure_client(
    app: &AppHandle,
    state: &AppState,
    game_dir: &std::path::Path,
    host: &str,
) -> Result<PathBuf, String> {
    let _held = BUILD_LOCK.lock().await;
    let src = client::source();
    let renderer = client::renderer(state.settings.lock().unwrap().renderer.as_deref());
    let st = client::status(&src, client::fetch_manifest(&state.client).await, renderer);
    if st.launcher_too_old {
        return Err("This client needs a newer launcher: update the launcher first.".into());
    }
    logging::info(format!(
        "client {} at {}: {}",
        if src.owned { "owned" } else { "developer's" },
        src.dir.display(),
        if st.ready { "up to date" } else { "needs a build" }
    ));
    if !st.ready {
        let app_dir = data_dir(app)?.join("client").join("app");
        logging::begin_tool("build");
        BUILDING.store(true, Ordering::SeqCst);
        let (app2, game_dir, host) = (app.clone(), game_dir.to_path_buf(), host.to_string());
        let built = tauri::async_runtime::spawn_blocking(move || {
            let src = client::source();
            let args = client::BuildArgs {
                game_dir: &game_dir,
                server_host: &host,
                app_dir: &app_dir,
                renderer,
            };
            client::build(&src, &args, &mut |p| {
                let _ = app2.emit("client-progress", p);
            })
        })
        .await
        .map_err(|e| e.to_string())
        .and_then(|r| r);
        BUILDING.store(false, Ordering::SeqCst);
        logging::end_tool();
        match logging::failed("client build", built) {
            Ok(()) => logging::info("client built"),
            // the last good client still plays: builds go live only once finished
            Err(e) if st.has_xivboot => {
                let old = st.built.as_deref().unwrap_or("the last one");
                logging::info(format!("playing the client already built ({old})"));
                let _ = app.emit(
                    "client-fallback",
                    format!("The client update failed, so the client already built ({old}) started. {e}"),
                );
            }
            Err(e) => return Err(e),
        }
    }
    Ok(client::xivboot(&src))
}

/// Builds the client in the background as soon as the game is at the patch server's version, so
/// it is ready before the first Play: right after an install or an existing folder is chosen
/// when nothing needs patching, else right after the patches. Does nothing when a build is
/// running, the client is current, or this machine cannot build it.
fn start_client_build(app: &AppHandle) {
    if !client::buildable() || testenv::no_autobuild() || BUILDING.load(Ordering::SeqCst) {
        return;
    }
    let state = app.state::<AppState>();
    let st = status(&state);
    if chosen_xivboot(&st.settings).is_some() || st.updating {
        return;
    }
    let Some(game_dir) = st.settings.game_dir.clone() else {
        return;
    };
    let patched = st.update.as_ref().is_some_and(|u| u.count == 0);
    if !patched || !st.install.as_ref().is_some_and(|i| i.has_game_exe) {
        return;
    }
    let host = build_host(&st);
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let state = app.state::<AppState>();
        let result = ensure_client(&app, &state, &game_dir, &host).await;
        let _ = app.emit(
            "client-built",
            Finished {
                ok: result.is_ok(),
                error: result.err(),
            },
        );
    });
}

/// One disc install at a time.
static INSTALLING: AtomicBool = AtomicBool::new(false);

/// Installs the game from the player's disc image, then points Settings at it. The patches and the
/// client build follow as for any install.
async fn install_from_disc_inner(
    app: AppHandle,
    state: State<'_, AppState>,
    image: String,
) -> Result<Status, String> {
    // Often comes before any account: the client is then built for the first listed server.
    let host = build_host(&status(&state));
    if state.update.lock().unwrap().is_some() {
        return Err("wait for the update to finish".into());
    }
    if INSTALLING.swap(true, Ordering::SeqCst) {
        return Err("an install is already running".into());
    }
    disc::CANCEL.store(false, Ordering::SeqCst);
    let install_dir = disc::default_install_dir(&data_dir(&app)?);
    let work_dir = cache_dir(&app)?.join("disc");
    let app_dir = data_dir(&app)?.join("client").join("app");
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
    let renderer = client::renderer(state.settings.lock().unwrap().renderer.as_deref());
    Ok(client::status(
        &client::source(),
        client::fetch_manifest(&state.client).await,
        renderer,
    ))
}

/// The graphics back ends Settings offers on this platform, and the one used when none is chosen.
#[tauri::command]
fn renderers() -> serde_json::Value {
    serde_json::json!({
        "list": client::renderers(),
        "default": client::default_renderer(),
    })
}

#[tauri::command]
fn platform_info() -> deck::Platform {
    deck::platform()
}

/// The game's own Documents folder: on Windows the player's, where ffxivgame.exe keeps it.
fn game_folder(app: &AppHandle) -> Result<PathBuf, String> {
    gamecfg::game_folder(app.path().document_dir().ok())
        .ok_or_else(|| "cannot find the game's settings folder".into())
}

/// The recompiled client can see only its own gamepad, so it can be picked ahead of time.
const RECOMP: bool = !cfg!(windows);

#[tauri::command]
fn get_game_settings(app: AppHandle) -> Result<gamecfg::GameSettings, String> {
    Ok(gamecfg::load(&game_folder(&app)?, RECOMP))
}

#[tauri::command]
fn save_game_settings(
    app: AppHandle,
    config: gamecfg::GameConfig,
) -> Result<gamecfg::GameSettings, String> {
    let folder = game_folder(&app)?;
    gamecfg::save(&folder, &config, RECOMP)?;
    logging::info(format!("game settings saved in {}", folder.display()));
    Ok(gamecfg::load(&folder, RECOMP))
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


// The window's commands that do something worth a record: each logs what it is asked to do and
// any error it hands back.

#[tauri::command]
async fn add_account(
    app: AppHandle,
    state: State<'_, AppState>,
    account: NewAccount,
) -> Result<Status, String> {
    logging::info(format!(
        "add account: {} on {} ({}){}",
        account.user.trim(),
        account.server.name,
        account.server.login_url,
        if account.email.is_some() { ", creating it" } else { "" }
    ));
    logging::failed("add account", add_account_inner(app, state, account).await)
}

#[tauri::command]
async fn sign_in(
    app: AppHandle,
    state: State<'_, AppState>,
    password: Option<String>,
    save_password: bool,
) -> Result<Status, String> {
    let saved = password.as_deref().is_none_or(str::is_empty);
    logging::info(format!(
        "sign in{}",
        if saved { " with the saved password" } else { "" }
    ));
    logging::failed(
        "sign in",
        sign_in_inner(app, state, password, save_password).await,
    )
}

#[tauri::command]
async fn play(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    logging::info("play");
    logging::failed("play", play_inner(app, state).await)
}

#[tauri::command]
async fn install_from_disc(
    app: AppHandle,
    state: State<'_, AppState>,
    image: String,
) -> Result<Status, String> {
    logging::info(format!("install from disc image {image}"));
    logging::begin_tool("install");
    let r = install_from_disc_inner(app, state, image).await;
    logging::end_tool();
    if r.is_ok() {
        logging::info("install finished");
    }
    logging::failed("install", r)
}

#[tauri::command]
async fn start_update(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    logging::info("update");
    logging::failed("update", start_update_inner(app, state).await)
}

/// Where the game's installer can be downloaded from: the same .7z dump disc::KNOWN describes, so
/// the install checks it as it would a player's own copy. A debug build can be pointed elsewhere
/// (XIV_LAUNCHER_MIRROR_URL).
const MIRROR: &str = "https://axi.sfo3.cdn.digitaloceanspaces.com/ffxiv_installer.7z";

fn mirror_url() -> Result<String, String> {
    if let Some(url) = testenv::setting("XIV_LAUNCHER_MIRROR_URL") {
        return Ok(url);
    }
    if testenv::offline() {
        return Err("offline: no mirror".into());
    }
    Ok(MIRROR.into())
}

#[derive(Clone, Serialize)]
struct MirrorProgress {
    done: u64,
    total: u64,
    /// the download is the first of these: the install's own steps follow it
    steps: u32,
}

/// Downloads the game's installer from the mirror (resuming a download stopped earlier), then
/// installs it as install_from_disc does. The download is deleted once the install worked.
#[tauri::command]
async fn install_from_mirror(app: AppHandle, state: State<'_, AppState>) -> Result<Status, String> {
    let url = mirror_url()?;
    logging::info(format!("download the installer from {url}"));
    if state.update.lock().unwrap().is_some() {
        return Err("Wait for the update to finish.".into());
    }
    if INSTALLING.swap(true, Ordering::SeqCst) {
        return Err("an install is already running".into());
    }
    disc::CANCEL.store(false, Ordering::SeqCst);
    let fetched = async {
        let head = state
            .client
            .head(&url)
            .send()
            .await
            .map_err(|e| format!("Could not reach the download server: {e}"))?;
        if !head.status().is_success() {
            return Err(format!("The download server answered {} for {url}", head.status()));
        }
        let total = head
            .headers()
            .get(reqwest::header::CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse::<u64>().ok())
            .filter(|&n| n > 0)
            .ok_or("The download server didn't say how big the installer is.")?;
        let name = url.rsplit('/').next().filter(|n| !n.is_empty()).unwrap_or("installer.7z");
        let dest = cache_dir(&app)?.join("installer").join(name);
        logging::info(format!("installer: {total} bytes to {}", dest.display()));
        let mut last = std::time::Instant::now();
        let emitter = app.clone();
        download::fetch_unchecked(&state.client, &url, &dest, total, &disc::CANCEL, |done| {
            if done == total || last.elapsed().as_millis() >= 250 {
                last = std::time::Instant::now();
                let _ = emitter.emit(
                    "mirror-progress",
                    MirrorProgress {
                        done,
                        total,
                        steps: disc::STEPS + 1,
                    },
                );
            }
        })
        .await
        .map_err(|e| {
            if disc::CANCEL.load(Ordering::SeqCst) {
                "Cancelled.".to_string()
            } else {
                e
            }
        })?;
        Ok(dest)
    }
    .await;
    INSTALLING.store(false, Ordering::SeqCst);
    let dest = logging::failed("download the installer", fetched)?;
    logging::info("installer downloaded");

    logging::begin_tool("install");
    let r = install_from_disc_inner(app, state, dest.to_string_lossy().into_owned()).await;
    logging::end_tool();
    if r.is_ok() {
        logging::info("install finished");
        let _ = std::fs::remove_file(&dest);
    }
    logging::failed("install", r)
}

/// The server at an address the player typed: a Bahamut account API when one answers there
/// (https, or http on this computer, at the address's port or the usual ones), else Meteor's web
/// server and its sign-in page.
#[tauri::command]
async fn find_server(address: String) -> Result<Server, String> {
    let addr = address.trim().trim_end_matches('/').to_string();
    if addr.is_empty() {
        return Err("Type the server's address.".into());
    }
    let (scheme, rest) = match addr.split_once("://") {
        Some((s, r)) => (Some(s.to_ascii_lowercase()), r.to_string()),
        None => (None, addr.clone()),
    };
    let hostport = rest.split('/').next().unwrap_or("").to_string();
    let host = match hostport.strip_prefix('[') {
        Some(v6) => format!("[{}]", v6.split(']').next().unwrap_or("")),
        None => hostport.split(':').next().unwrap_or("").to_string(),
    };
    let port = hostport.rsplit_once(':').map(|(_, p)| p.to_string()).filter(|p| !p.contains(']'));
    let local = bahamut::is_loopback(&host);
    let mut bases = Vec::new();
    let with = |scheme: &str, port: Option<&str>| match port {
        Some(p) => format!("{scheme}://{host}:{p}/api/v1"),
        None => format!("{scheme}://{host}/api/v1"),
    };
    match (scheme.as_deref(), port.as_deref()) {
        (Some(s), p) => bases.push(with(s, p)),
        (None, Some(p)) => {
            bases.push(with("https", Some(p)));
            if local {
                bases.push(with("http", Some(p)));
            }
        }
        (None, None) => {
            bases.push(with("https", None));
            if local {
                bases.push(with("http", Some("8080")));
            }
        }
    }
    for base in bases {
        if bahamut::check_base(&base).is_ok() && bahamut::answers_at(&base).await {
            logging::info(format!("find server {addr}: Bahamut at {base}"));
            return Ok(Server {
                name: host.clone(),
                auth: Auth::Bahamut,
                login_url: base,
                signup_url: None,
                lobby_host: host.trim_matches(['[', ']']).to_string(),
            });
        }
    }
    let web = match (scheme.as_deref(), port.as_deref()) {
        (Some(s), Some(p)) => format!("{s}://{host}:{p}"),
        (Some(s), None) => format!("{s}://{host}"),
        (None, Some(p)) => format!("http://{host}:{p}"),
        (None, None) => format!("http://{host}:54993"),
    };
    logging::info(format!("find server {addr}: no Bahamut API, Meteor's web server at {web}"));
    let mut server = Server {
        name: host.clone(),
        auth: Auth::Meteor,
        login_url: format!("{web}/account/content/ffxivlogin"),
        signup_url: None,
        lobby_host: host.trim_matches(['[', ']']).to_string(),
    };
    server.fill_signup();
    Ok(server)
}

/// Opens the folder of logs in the system's file browser.
#[tauri::command]
fn open_logs(app: AppHandle) -> Result<(), String> {
    use tauri_plugin_opener::OpenerExt;
    let dir = log_dir(&app)?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    logging::info(format!("open logs folder {}", dir.display()));
    app.opener()
        .open_path(dir.to_string_lossy(), None::<&str>)
        .map_err(|e| e.to_string())
}

fn dir_size(dir: &std::path::Path) -> u64 {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| match e.file_type() {
            Ok(t) if t.is_dir() => dir_size(&e.path()),
            _ => e.metadata().map(|m| m.len()).unwrap_or(0),
        })
        .sum()
}

/// What a run stopped partway leaves that nothing can pick up again: a disc install's work
/// folder (the unpacked image, often 10 GB) and a client build being copied into place.
/// Downloads (`.part` files) stay: the next update or installer download resumes them.
fn sweep(app: &AppHandle) {
    let mut gone = Vec::new();
    if let Ok(cache) = cache_dir(app) {
        gone.push(cache.join("disc"));
    }
    if let Some(root) = client::client_root() {
        let builds = root.join("builds");
        for e in std::fs::read_dir(&builds).into_iter().flatten().flatten() {
            if e.file_name().to_string_lossy().ends_with(".partial") {
                gone.push(e.path());
            }
        }
    }
    for d in gone.into_iter().filter(|d| d.exists()) {
        let size = dir_size(&d);
        match std::fs::remove_dir_all(&d) {
            Ok(()) => logging::info(format!(
                "removed what a stopped run left: {} ({:.1} GB)",
                d.display(),
                size as f64 / 1e9
            )),
            Err(e) => logging::error(format!("could not remove {}: {e}", d.display())),
        }
    }
}

/// The launcher's identifier was com.joshuat.xiv-launcher: its folders move to the new one's
/// names once, so settings, the client and downloaded patches carry over.
fn move_old_folders(app: &AppHandle) {
    if testenv::home().is_some() {
        return;
    }
    const OLD: &str = "com.joshuat.xiv-launcher";
    let new = app.config().identifier.clone();
    let p = app.path();
    for d in [p.app_config_dir(), p.app_data_dir(), p.app_cache_dir(), p.app_log_dir()]
        .into_iter()
        .flatten()
    {
        if d.file_name().and_then(|n| n.to_str()) != Some(new.as_str()) {
            continue;
        }
        let old = d.with_file_name(OLD);
        if old.is_dir() && !d.exists() {
            let _ = std::fs::rename(&old, &d);
        }
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .setup(|app| {
            move_old_folders(app.handle());
            let settings = Settings::load(&settings_path(app.handle())?);
            if let Ok(dir) = log_dir(app.handle()) {
                logging::start(&dir, settings.verbose_logging);
            }
            logging::info(format!(
                "XIV on Anything launcher {} on {}{}",
                env!("CARGO_PKG_VERSION"),
                platform(),
                if cfg!(debug_assertions) { " (debug build)" } else { "" }
            ));
            for (what, d) in [
                ("settings", config_dir(app.handle())),
                ("data", data_dir(app.handle())),
                ("cache", cache_dir(app.handle())),
                ("logs", log_dir(app.handle())),
            ] {
                if let Ok(d) = d {
                    logging::info(format!("{what}: {}", d.display()));
                }
            }
            if let Ok(d) = data_dir(app.handle()) {
                client::set_root(d.join("client"));
            }
            sweep(app.handle());
            let src = client::source();
            logging::info(format!("client sources: {}", src.dir.display()));
            logging::info(format!("client Play runs: {}", client::xivboot(&src).display()));
            if let Some(g) = &settings.game_dir {
                logging::info(format!("game: {}", g.display()));
            }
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
            // The page draws the title row and sets the height for each view (ui/app.js,
            // sizeWindow). macOS keeps its window buttons, floated over the page's top bar.
            let win = WebviewWindowBuilder::new(app, "main", WebviewUrl::default())
                .visible(!testenv::hidden())
                .title("XIV on Anything")
                .resizable(false)
                .inner_size(1024.0, 576.0);
            #[cfg(target_os = "macos")]
            let win = win
                .title_bar_style(tauri::TitleBarStyle::Overlay)
                .hidden_title(true)
                .traffic_light_position(tauri::LogicalPosition::new(22.0, 33.0));
            #[cfg(not(target_os = "macos"))]
            let win = win.decorations(false);
            win.build()?;
            driver::start(app.handle());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_status,
            get_news,
            save_settings,
            start_update,
            cancel_update,
            add_account,
            edit_account,
            remove_account,
            select_account,
            sign_in,
            sign_out,
            play,
            open_logs,
            find_server,
            client_status,
            renderers,
            install_from_disc,
            install_from_mirror,
            cancel_install,
            driver::driver_result,
            platform_info,
            add_to_steam,
            get_game_settings,
            save_game_settings,
            launcher_update,
            install_launcher_update
        ])
        .run(tauri::generate_context!())
        .expect("error while running the launcher");
}
