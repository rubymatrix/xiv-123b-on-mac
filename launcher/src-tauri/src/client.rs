//! The recompiled client (xivboot), built on the player's machine from their own install.
//!
//! The client's sources are XIV on Anything (ff-on-anything/xiv-on-anything). Its `runtime.json` holds
//! the client's own version, raised whenever main changes what a built client does. Before Play
//! the launcher reads main's `runtime.json` and rebuilds when the built version differs or there is
//! none. `min_launcher` names the oldest launcher that can build that version: an older one says to
//! update itself first.
//!
//! The launcher's client folder (`client/` in its data folder):
//!   source/              the sources, reset to main on each update; the build runs here, and
//!                        keeps the translated C (generated/) for the next one
//!   builds/<version>/    one finished client: xivboot and the runtime.json it was built from
//!   current.json         which build Play runs
//!   app/                 the app xiv_install.py makes
//! A build is copied into builds/ only once it finished, so a failed or stopped build leaves the
//! last good client in place. Older builds are removed then. Sources the client's own install.sh
//! set up (`xiv-on-anything/source`) are used where they are, until the launcher has its own.
//!
//! A build, on macOS:
//!   1. the sources: cloned into the source folder, or moved to main's newest commit;
//!   2. `tools/xiv_install.py --no-unpack`: the Python packages (.venv) and the install's launcher
//!      programs (ffxivboot, ffxivupdater, ffxivlogin);
//!   3. `tools/build_posix.py xivboot`: ffxivgame.exe translated, compiled and linked;
//!   4. the finished client copied into builds/ and made current.
//!
//! Linux (and the Steam Deck) and Windows build the same way once the client builds there: until
//! then `build` says so. In a development (debug) build, an `xiv-recomp` checkout beside the
//! launcher's is used when there is one, and is never fetched into: its working tree is the
//! developer's.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::Serialize;

pub const REPO: &str = "https://github.com/ff-on-anything/xiv-on-anything.git";
pub const BRANCH: &str = "main";
/// main's newest commit as a bare SHA. runtime.json at that commit is never stale, where the
/// branch's raw file can be served from a cache for minutes after a push.
const MAIN_SHA_URL: &str =
    "https://api.github.com/repos/ff-on-anything/xiv-on-anything/commits/main";
/// runtime.json at a commit ({} is the SHA), or at the branch when the API cannot be reached
const MANIFEST_AT: &str =
    "https://raw.githubusercontent.com/ff-on-anything/xiv-on-anything/{}/runtime.json";

/// Where the sources are, whether the launcher owns them (fetches into them), and the client
/// folder its builds go to (none for a developer's checkout, which uses its own build/).
pub struct Source {
    pub dir: PathBuf,
    pub owned: bool,
    pub client: Option<PathBuf>,
}

static ROOT: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// The launcher's client folder, set once at start (`client/` in its data folder).
pub fn set_root(dir: PathBuf) {
    let _ = ROOT.set(dir);
}

pub fn client_root() -> Option<PathBuf> {
    if let Some(home) = crate::testenv::home() {
        return Some(home.join("client"));
    }
    ROOT.get().cloned()
}

/// The sources the client's install.sh sets up.
fn shared_dir() -> Option<PathBuf> {
    Some(crate::gamecfg::data_root()?.join("source"))
}

/// `XIV_SOURCE` first, then (in a development build) the checkout the launcher was built from, then
/// the launcher's own folder.
pub fn source() -> Source {
    if let Some(dir) = std::env::var_os("XIV_SOURCE") {
        return Source {
            dir: PathBuf::from(dir),
            owned: false,
            client: None,
        };
    }
    if cfg!(debug_assertions) && crate::testenv::home().is_none() {
        let dev = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        if dev.join("runtime.json").is_file() {
            return Source {
                dir: dev,
                owned: false,
                client: None,
            };
        }
    }
    let Some(root) = client_root() else {
        return Source {
            dir: shared_dir().unwrap_or_else(|| PathBuf::from("xiv-on-anything")),
            owned: true,
            client: None,
        };
    };
    let own = root.join("source");
    let shared = shared_dir().filter(|d| crate::testenv::home().is_none() && d.join(".git").is_dir());
    let dir = match shared {
        Some(shared) if !own.exists() => shared,
        _ => own,
    };
    Source {
        dir,
        owned: true,
        client: Some(root),
    }
}

/// The version and folder of the build Play runs, from current.json.
fn current(root: &Path) -> Option<(String, PathBuf)> {
    let text = std::fs::read_to_string(root.join("current.json")).ok()?;
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    let version = v.get("version")?.as_str()?.to_string();
    let dir = root.join("builds").join(folder_name(&version));
    dir.join(boot_name()).is_file().then_some((version, dir))
}

/// A version as a folder name.
fn folder_name(version: &str) -> String {
    version
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn boot_name() -> &'static str {
    if cfg!(windows) {
        "xivboot.exe"
    } else {
        "xivboot"
    }
}

/// Copies the client just built in the sources into builds/<version>, makes it current, and
/// removes the builds before it. Written beside the final name first, so a stopped copy is never
/// taken for a build.
fn publish(src: &Source, root: &Path, version: &str) -> Result<(), String> {
    let io = |e: std::io::Error| format!("could not keep the built client: {e}");
    let builds = root.join("builds");
    let name = folder_name(version);
    let part = builds.join(format!("{name}.partial"));
    let _ = std::fs::remove_dir_all(&part);
    std::fs::create_dir_all(&part).map_err(io)?;
    let built = src.dir.join("build");
    std::fs::copy(built.join(boot_name()), part.join(boot_name())).map_err(io)?;
    std::fs::copy(src.dir.join("runtime.json"), part.join("runtime.json")).map_err(io)?;
    let _ = std::fs::copy(built.join("xivboot.sha256"), part.join("xivboot.sha256"));
    let dest = builds.join(&name);
    let _ = std::fs::remove_dir_all(&dest);
    std::fs::rename(&part, &dest).map_err(io)?;
    let tmp = root.join("current.json.tmp");
    std::fs::write(&tmp, serde_json::json!({ "version": version }).to_string()).map_err(io)?;
    std::fs::rename(&tmp, root.join("current.json")).map_err(io)?;
    for e in std::fs::read_dir(&builds).map_err(io)?.flatten() {
        if e.file_name() != name.as_str() {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
    Ok(())
}

/// The client Play runs: the current build, else one built in the sources (install.sh's, or a
/// developer's).
pub fn xivboot(src: &Source) -> PathBuf {
    if let Some((_, dir)) = src.client.as_deref().and_then(current) {
        return dir.join(boot_name());
    }
    src.dir.join("build").join(boot_name())
}

/// A graphics back end the client can be built with (build_posix.py's XIV_GFX).
#[derive(Serialize, Clone, Debug)]
pub struct Renderer {
    pub id: &'static str,
    pub name: &'static str,
    /// it can be built here now
    pub available: bool,
    /// why not, or what it needs
    pub note: Option<String>,
}

/// The back end a build uses when Settings names none.
pub fn default_renderer() -> &'static str {
    if cfg!(target_os = "macos") {
        "metal"
    } else {
        "vulkan"
    }
}

/// The back ends offered on this platform. Vulkan on the Mac runs on MoltenVK, which with the
/// Vulkan loader and glslang comes from Homebrew.
pub fn renderers() -> Vec<Renderer> {
    let r = |id, name, available: bool, note: Option<&str>| Renderer {
        id,
        name,
        available,
        note: note.map(str::to_string),
    };
    if cfg!(target_os = "macos") {
        let vulkan = moltenvk_ready();
        vec![
            r("metal", "Metal", true, None),
            r(
                "vulkan",
                "Vulkan (MoltenVK)",
                vulkan,
                (!vulkan).then_some(
                    "needs Homebrew's MoltenVK: brew install molten-vk vulkan-loader glslang",
                ),
            ),
            r("gl", "OpenGL", true, None),
        ]
    } else if cfg!(windows) {
        vec![
            r("vulkan", "Vulkan", true, None),
            r("gl", "OpenGL", true, None),
            r("d3d12", "Direct3D 12", false, Some("not in the client yet")),
        ]
    } else {
        vec![
            r("vulkan", "Vulkan", true, None),
            r("gl", "OpenGL", true, None),
        ]
    }
}

fn moltenvk_ready() -> bool {
    ["/opt/homebrew/lib", "/usr/local/lib"].iter().any(|d| {
        let d = Path::new(d);
        d.join("libvulkan.dylib").is_file()
            && d.join("libMoltenVK.dylib").is_file()
            && (d.join("libglslang.dylib").is_file() || d.join("libglslang.a").is_file())
    })
}

/// The renderer a build should use: the one chosen, when this platform can build it.
pub fn renderer(chosen: Option<&str>) -> &'static str {
    renderers()
        .into_iter()
        .find(|r| r.available && Some(r.id) == chosen)
        .map_or(default_renderer(), |r| r.id)
}

/// A built client's name: its version, and its renderer when that is not the default
/// ("1.4.0+gl"). A different renderer is a different build.
pub fn build_key(version: &str, renderer: &str) -> String {
    if renderer == default_renderer() {
        version.to_string()
    } else {
        format!("{version}+{renderer}")
    }
}

fn stamp_path(src: &Source) -> PathBuf {
    src.dir.join("build").join("runtime.json")
}

/// runtime.json's version and min_launcher.
#[derive(Clone, Debug, PartialEq)]
pub struct Manifest {
    pub version: String,
    pub min_launcher: Option<String>,
}

pub fn parse_manifest(text: &str) -> Option<Manifest> {
    let v: serde_json::Value = serde_json::from_str(text).ok()?;
    Some(Manifest {
        version: v.get("version")?.as_str()?.to_string(),
        min_launcher: v
            .get("min_launcher")
            .and_then(|m| m.as_str())
            .map(str::to_string),
    })
}

fn read_manifest(path: &Path) -> Option<Manifest> {
    parse_manifest(&std::fs::read_to_string(path).ok()?)
}

/// "v1.2.3" or "1.2.3" as numbers; anything after '-' or '+' is left out.
pub fn numbers(v: &str) -> Option<Vec<u64>> {
    let core = v.trim_start_matches('v').split(['-', '+']).next()?;
    core.split('.').map(|n| n.parse().ok()).collect()
}

async fn get_text(client: &reqwest::Client, url: &str, accept: &str) -> Option<String> {
    let r = client
        .get(url)
        .header("Accept", accept)
        .timeout(Duration::from_secs(5))
        .send()
        .await
        .ok()?;
    if !r.status().is_success() {
        return None;
    }
    r.text().await.ok()
}

/// main's runtime.json, or None when GitHub cannot be reached.
pub async fn fetch_manifest(client: &reqwest::Client) -> Option<Manifest> {
    if let Some(url) = crate::testenv::setting("XIV_LAUNCHER_RUNTIME_URL") {
        return parse_manifest(&get_text(client, &url, "*/*").await?);
    }
    if crate::testenv::offline() {
        return None;
    }
    let sha = get_text(client, MAIN_SHA_URL, "application/vnd.github.sha")
        .await
        .map(|s| s.trim().to_string())
        .filter(|s| s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit()));
    let at = sha.as_deref().unwrap_or(BRANCH);
    parse_manifest(&get_text(client, &MANIFEST_AT.replace("{}", at), "*/*").await?)
}

#[derive(Serialize, Clone, Debug)]
pub struct Status {
    pub source: String,
    pub xivboot: String,
    pub has_xivboot: bool,
    /// the client version that is built (its stamp), and the one wanted now
    pub built: Option<String>,
    pub latest: Option<String>,
    /// the wanted client needs a newer launcher than this one
    pub launcher_too_old: bool,
    /// built, and not older than what is wanted
    pub ready: bool,
    /// this platform can build the client yet
    pub buildable: bool,
}

pub fn buildable() -> bool {
    cfg!(all(target_os = "macos", target_arch = "aarch64"))
}

/// The built client against the wanted one. The wanted version is main's runtime.json for the
/// launcher's own sources (their own copy when GitHub cannot be reached), the checkout's for a
/// developer's.
pub fn status(src: &Source, main: Option<Manifest>, renderer: &str) -> Status {
    let local = || read_manifest(&src.dir.join("runtime.json"));
    let wanted = if src.owned {
        main.or_else(local)
    } else {
        local()
    };
    let built = match src.client.as_deref().and_then(current) {
        Some((version, _)) => Some(version),
        None => read_manifest(&stamp_path(src)).map(|m| m.version),
    };
    let boot = xivboot(src);
    let has_xivboot = boot.is_file();
    let launcher_too_old = wanted
        .as_ref()
        .and_then(|m| m.min_launcher.as_deref())
        .is_some_and(|min| {
            let ours = numbers(env!("CARGO_PKG_VERSION"));
            numbers(min).is_some_and(|min| ours.is_some_and(|ours| ours < min))
        });
    let current = wanted.as_ref().map_or(built.is_some(), |m| {
        built.as_deref() == Some(build_key(&m.version, renderer).as_str())
    });
    Status {
        source: src.dir.display().to_string(),
        xivboot: boot.display().to_string(),
        has_xivboot,
        ready: has_xivboot && current,
        built,
        latest: wanted.map(|m| m.version),
        launcher_too_old,
        buildable: buildable(),
    }
}

/// Where a build is, for the window.
#[derive(Serialize, Clone, Default, Debug)]
pub struct Progress {
    pub step: u32,
    pub steps: u32,
    pub label: String,
    /// how far this step is, when it can say
    pub fraction: Option<f32>,
    pub detail: String,
}

/// Runs `cmd`, handing each output line to `on_line`; the last lines make the error.
pub(crate) fn run_streamed(cmd: Command, on_line: &mut dyn FnMut(&str)) -> Result<(), String> {
    run_cancellable(cmd, None, on_line)
}

/// run_streamed, killing the program when `cancel` is set.
pub(crate) fn run_cancellable(
    mut cmd: Command,
    cancel: Option<&'static AtomicBool>,
    on_line: &mut dyn FnMut(&str),
) -> Result<(), String> {
    let what = format!("{:?}", cmd.get_program());
    crate::logging::tool_line(&format!("$ {cmd:?}"));
    // its own process group, so Cancel stops what it started too (compilers hold its output open)
    #[cfg(unix)]
    if cancel.is_some() {
        std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    }
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("could not run {what}: {e}"))?;
    let stderr = child.stderr.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let child = Arc::new(Mutex::new(child));
    let finished = Arc::new(AtomicBool::new(false));
    if let Some(cancel) = cancel {
        let (child, finished) = (child.clone(), finished.clone());
        std::thread::spawn(move || {
            while !finished.load(Ordering::SeqCst) {
                if cancel.load(Ordering::SeqCst) {
                    let mut child = child.lock().unwrap();
                    #[cfg(unix)]
                    let _ = Command::new("kill")
                        .arg("-KILL")
                        .arg(format!("-{}", child.id()))
                        .status();
                    let _ = child.kill();
                    return;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        });
    }
    let err_lines = std::thread::spawn(move || {
        let mut tail: Vec<String> = Vec::new();
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            crate::logging::tool_line(&line);
            tail.push(line);
            if tail.len() > 20 {
                tail.remove(0);
            }
        }
        tail
    });
    let mut out_tail: Vec<String> = Vec::new();
    for line in BufReader::new(stdout).lines().map_while(Result::ok) {
        crate::logging::tool_line(&line);
        on_line(&line);
        out_tail.push(line);
        if out_tail.len() > 20 {
            out_tail.remove(0);
        }
    }
    // polled, so the lock stays free for the cancel watcher's kill
    let status = loop {
        match child.lock().unwrap().try_wait() {
            Ok(Some(st)) => break Ok(st),
            Ok(None) => {}
            Err(e) => break Err(e.to_string()),
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    finished.store(true, Ordering::SeqCst);
    let status = status?;
    crate::logging::tool_line(&format!("# {what} exited: {status}"));
    let err_tail = err_lines.join().unwrap_or_default();
    if cancel.is_some_and(|c| c.load(Ordering::SeqCst)) {
        return Err("Cancelled.".into());
    }
    if status.success() {
        return Ok(());
    }
    let tail = if err_tail.is_empty() {
        out_tail
    } else {
        err_tail
    };
    Err(format!("{what} failed ({status}):\n{}", tail.join("\n")))
}

/// The sources at main's newest commit (owned) or as they are (a developer's).
pub(crate) fn fetch_sources(
    src: &Source,
    report: &mut dyn FnMut(Progress),
    step: u32,
    steps: u32,
) -> Result<(), String> {
    if !src.owned {
        return Ok(());
    }
    report(Progress {
        step,
        steps,
        label: "Getting the client's sources".into(),
        ..Default::default()
    });
    let git = |args: &[&str]| {
        let mut c = Command::new("git");
        c.args(args);
        c
    };
    if src.dir.join(".git").is_dir() {
        let mut fetch = git(&["fetch", "--depth", "1", "origin", BRANCH]);
        fetch.current_dir(&src.dir);
        run_streamed(fetch, &mut |_| {})?;
        // build/, generated/ and .venv are ignored by git, so they survive the reset
        let mut reset = git(&["reset", "--hard", "FETCH_HEAD"]);
        reset.current_dir(&src.dir);
        run_streamed(reset, &mut |_| {})
    } else {
        if let Some(parent) = src.dir.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let repo =
            crate::testenv::setting("XIV_LAUNCHER_CLIENT_REPO").unwrap_or_else(|| REPO.to_string());
        let mut clone = git(&["clone", "--depth", "1", "--branch", BRANCH, &repo]);
        clone.arg(&src.dir);
        run_streamed(clone, &mut |_| {})
    }
}

/// What the client's build needs from the launcher.
pub struct BuildArgs<'a> {
    /// the FINAL FANTASY XIV folder (ffxivgame.exe at 1.23b)
    pub game_dir: &'a Path,
    /// the lobby server's host: xivboot allows plain http only to it
    pub server_host: &'a str,
    /// where xiv_install.py's app goes (kept out of /Applications: the launcher is the way in)
    pub app_dir: &'a Path,
    /// the graphics back end (`renderer`)
    pub renderer: &'a str,
}

/// Builds xivboot and stamps it. Blocks for as long as the build takes (minutes).
pub fn build(src: &Source, a: &BuildArgs, report: &mut dyn FnMut(Progress)) -> Result<(), String> {
    if !buildable() {
        // TODO(linux, steam deck, windows): build_posix.py builds on macOS only for now. Once the
        // Linux client builds, fetch its toolchain here (XI on Anything's launcher does: zig, the
        // Python wheels and a prebuilt kit) and run the same steps.
        return Err("The recompiled client builds on Apple silicon Macs only, for now.".into());
    }
    const STEPS: u32 = 4;
    let game_exe = a.game_dir.join("ffxivgame.exe");
    if !game_exe.is_file() {
        return Err("ffxivgame.exe is not in the game folder: update the game first.".into());
    }
    fetch_sources(src, report, 1, STEPS)?;
    let wanted = read_manifest(&src.dir.join("runtime.json"))
        .ok_or("the client's sources have no runtime.json")?;

    report(Progress {
        step: 2,
        steps: STEPS,
        label: "Preparing the install's programs".into(),
        ..Default::default()
    });
    std::fs::create_dir_all(a.app_dir).map_err(|e| e.to_string())?;
    let mut install = Command::new("/usr/bin/python3");
    install
        .arg("tools/xiv_install.py")
        .arg("--no-unpack")
        .arg("--install-dir")
        .arg(a.game_dir)
        .arg("--server")
        .arg(a.server_host)
        .arg("--app-dir")
        .arg(a.app_dir)
        .current_dir(&src.dir);
    run_streamed(install, &mut |line| {
        report(Progress {
            step: 2,
            steps: STEPS,
            label: "Preparing the install's programs".into(),
            detail: line.into(),
            ..Default::default()
        });
    })?;

    let label = "Translating and compiling the game (a while: once per client update)";
    report(Progress {
        step: 3,
        steps: STEPS,
        label: label.into(),
        ..Default::default()
    });
    let mut boot = Command::new(src.dir.join(".venv/bin/python"));
    boot.arg("tools/build_posix.py")
        .arg("xivboot")
        .arg("--exe")
        .arg(&game_exe)
        .arg("--login-host")
        .arg(a.server_host)
        .env("XIV_PROGRESS", "1")
        .env("XIV_GFX", a.renderer)
        .current_dir(&src.dir);
    run_streamed(boot, &mut |line| {
        // XIV_PROGRESS: "@progress <phase> <done> <total>"
        let mut p = Progress {
            step: 3,
            steps: STEPS,
            label: label.into(),
            ..Default::default()
        };
        let parts: Vec<&str> = line.trim().split_whitespace().collect();
        if let ["@progress", phase, done, total] = parts[..] {
            if let (Ok(done), Ok(total)) = (done.parse::<f32>(), total.parse::<f32>()) {
                p.fraction = (total > 0.0).then(|| done / total);
                p.detail = phase.to_string();
                report(p);
            }
        }
    })?;
    if !src.dir.join("build").join(boot_name()).is_file() {
        return Err("the build finished without making xivboot".into());
    }

    // Until build_posix.py writes the stamp itself, the launcher writes the version it built
    report(Progress {
        step: 4,
        steps: STEPS,
        label: "Finishing".into(),
        ..Default::default()
    });
    let key = build_key(&wanted.version, a.renderer);
    if read_manifest(&stamp_path(src)).map(|m| m.version) != Some(key.clone()) {
        let stamp = serde_json::json!({ "version": key }).to_string();
        std::fs::write(stamp_path(src), stamp).map_err(|e| e.to_string())?;
    }
    if let Some(root) = &src.client {
        publish(src, root, &key)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_finished_build_becomes_current_and_replaces_the_last() {
        let dir = std::env::temp_dir().join(format!("xiv-client-builds-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let root = dir.join("client");
        let src = Source {
            dir: root.join("source"),
            owned: true,
            client: Some(root.clone()),
        };
        std::fs::create_dir_all(src.dir.join("build")).unwrap();
        // nothing published yet: the sources' own build/
        assert_eq!(xivboot(&src), src.dir.join("build").join(boot_name()));
        for (version, body) in [("0.1.0", "one"), ("0.2.0+abc", "two")] {
            std::fs::write(src.dir.join("build").join(boot_name()), body).unwrap();
            std::fs::write(
                src.dir.join("runtime.json"),
                format!(r#"{{"version":"{version}"}}"#),
            )
            .unwrap();
            publish(&src, &root, version).unwrap();
            let (v, at) = current(&root).unwrap();
            assert_eq!(v, version);
            assert_eq!(xivboot(&src), at.join(boot_name()));
            assert_eq!(std::fs::read_to_string(xivboot(&src)).unwrap(), body);
        }
        let left: Vec<String> = std::fs::read_dir(root.join("builds"))
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(left, vec!["0.2.0_abc".to_string()]);
        // a failed build in the sources leaves the current one alone
        std::fs::remove_file(src.dir.join("build").join(boot_name())).unwrap();
        assert!(xivboot(&src).is_file());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn manifest_reads_version_and_min_launcher() {
        let m = parse_manifest(
            r#"{"format":"xiv-runtime/1","version":"0.3.1","min_launcher":"0.1.1"}"#,
        )
        .unwrap();
        assert_eq!(
            m,
            Manifest {
                version: "0.3.1".into(),
                min_launcher: Some("0.1.1".into())
            }
        );
        assert!(parse_manifest("{}").is_none());
    }

    #[test]
    fn versions_compare_by_number() {
        assert!(numbers("v0.10.0") > numbers("0.9.3"));
        assert_eq!(numbers("v0.2.0-beta"), numbers("0.2.0"));
        assert_eq!(numbers("v0.x"), None);
    }

    #[test]
    fn stamp_against_main() {
        let dir = std::env::temp_dir().join(format!("xiv-client-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("build")).unwrap();
        let src = Source {
            dir: dir.clone(),
            owned: true,
            client: None,
        };
        let d = default_renderer();
        let main = |v: &str, min: &str| {
            Some(Manifest {
                version: v.into(),
                min_launcher: Some(min.into()),
            })
        };

        // nothing built
        assert!(!status(&src, main("0.1.0", "0.0.1"), d).ready);

        std::fs::write(xivboot(&src), "").unwrap();
        std::fs::write(stamp_path(&src), r#"{"version":"0.1.0"}"#).unwrap();
        let s = status(&src, main("0.1.0", "0.0.1"), d);
        assert!(s.ready && !s.launcher_too_old);

        // main moved on: rebuild
        assert!(!status(&src, main("0.1.1", "0.0.1"), d).ready);
        // and needs a newer launcher than any
        assert!(status(&src, main("0.1.1", "999.0.0"), d).launcher_too_old);
        // another renderer is another build
        assert!(!status(&src, main("0.1.0", "0.0.1"), "gl").ready);
        std::fs::write(stamp_path(&src), r#"{"version":"0.1.0+gl"}"#).unwrap();
        assert!(status(&src, main("0.1.0", "0.0.1"), "gl").ready);
        assert!(!status(&src, main("0.1.0", "0.0.1"), d).ready);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn renderer_falls_back_to_the_default() {
        assert_eq!(renderer(None), default_renderer());
        assert_eq!(renderer(Some("gl")), "gl");
        assert_eq!(renderer(Some("d3d12")), default_renderer());
        assert_eq!(renderer(Some("nonsense")), default_renderer());
        assert_eq!(build_key("1.4.0", default_renderer()), "1.4.0");
        assert_eq!(build_key("1.4.0", "gl"), "1.4.0+gl");
        assert_eq!(numbers(&build_key("1.4.0", "gl")), numbers("1.4.0"));
    }

    #[test]
    fn streamed_lines_failures_and_cancel() {
        let mut lines = Vec::new();
        let mut sh = Command::new("/bin/sh");
        sh.args(["-c", "echo one; echo two"]);
        run_streamed(sh, &mut |l| lines.push(l.to_string())).unwrap();
        assert_eq!(lines, ["one", "two"]);

        let mut sh = Command::new("/bin/sh");
        sh.args(["-c", "echo why >&2; exit 3"]);
        let e = run_streamed(sh, &mut |_| {}).unwrap_err();
        assert!(e.contains("why"), "{e}");

        static STOP: AtomicBool = AtomicBool::new(false);
        let mut sh = Command::new("/bin/sh");
        sh.args(["-c", "echo started; sleep 30"]);
        let start = std::time::Instant::now();
        let e = run_cancellable(sh, Some(&STOP), &mut |_| STOP.store(true, Ordering::SeqCst))
            .unwrap_err();
        assert_eq!(e, "Cancelled.");
        assert!(start.elapsed() < Duration::from_secs(10));
    }
}
