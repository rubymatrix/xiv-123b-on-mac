//! Test driver for the launcher window, so a script can drive it with no mouse. In a debug build,
//! `XIV_LAUNCHER_DRIVER=<port>` makes it listen on 127.0.0.1:<port>; tools/driver.py and
//! tests/e2e/harness.py are its clients. Release builds never listen.
//!
//! One request per line, `{"js": "<body of an async function>"}`, run in the main window. The
//! answer is one line: `{"ok": true, "value": <what it returned>}` or `{"ok": false, "error": "..."}`.
//! The page hands the result back through `driver_result`.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::Mutex;
use std::time::Duration;

use tauri::{AppHandle, Manager};

static PENDING: Mutex<Option<HashMap<u64, Sender<String>>>> = Mutex::new(None);
static NEXT: AtomicU64 = AtomicU64::new(1);

/// How long one request may run before the driver answers that it timed out.
const TIMEOUT: Duration = Duration::from_secs(180);

/// The page's answer to request `id`, as JSON text.
#[tauri::command]
pub fn driver_result(id: u64, value: String) {
    if let Some(tx) = PENDING.lock().unwrap().as_mut().and_then(|p| p.remove(&id)) {
        let _ = tx.send(value);
    }
}

/// Listens when XIV_LAUNCHER_DRIVER names a port, in a debug build.
pub fn start(app: &AppHandle) {
    let Some(port) =
        crate::testenv::setting("XIV_LAUNCHER_DRIVER").and_then(|p| p.trim().parse::<u16>().ok())
    else {
        return;
    };
    let listener = match TcpListener::bind(("127.0.0.1", port)) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("[driver] cannot listen on 127.0.0.1:{port}: {e}");
            return;
        }
    };
    eprintln!("[driver] listening on 127.0.0.1:{port}");
    let app = app.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let app = app.clone();
            std::thread::spawn(move || serve(&app, stream));
        }
    });
}

fn serve(app: &AppHandle, stream: TcpStream) {
    let Ok(mut out) = stream.try_clone() else {
        return;
    };
    for line in BufReader::new(stream).lines().map_while(Result::ok) {
        if line.trim().is_empty() {
            continue;
        }
        let answer = match serde_json::from_str::<serde_json::Value>(&line) {
            Ok(req) => match req.get("js").and_then(|j| j.as_str()) {
                Some(js) => run(app, js),
                None => error("a request is {\"js\": \"...\"}"),
            },
            Err(e) => error(&format!("not JSON: {e}")),
        };
        if out
            .write_all(answer.as_bytes())
            .and_then(|_| out.write_all(b"\n"))
            .is_err()
        {
            return;
        }
    }
}

fn error(message: &str) -> String {
    serde_json::json!({ "ok": false, "error": message }).to_string()
}

/// Runs `js` (an async function's body) in the main window and waits for what it returns.
fn run(app: &AppHandle, js: &str) -> String {
    let Some(window) = app.get_webview_window("main") else {
        return error("no main window");
    };
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let (tx, rx) = mpsc::channel();
    PENDING
        .lock()
        .unwrap()
        .get_or_insert_with(HashMap::new)
        .insert(id, tx);
    // A script with a syntax error never runs, so never answers: a guard timer set first answers
    // for it unless the script's first statement clears it. The window's CSP forbids eval, so the
    // page cannot compile the body itself.
    let guard = format!(
        "(window.__xivDriver ??= {{}})[{id}] = setTimeout(() => window.__TAURI__.core.invoke('driver_result', \
         {{ id: {id}, value: JSON.stringify({{ ok: false, error: 'the script did not run: a syntax error?' }}) }}), 2000);"
    );
    let script = format!(
        "clearTimeout(window.__xivDriver[{id}]); delete window.__xivDriver[{id}];\n\
         (async () => {{ let r; try {{ const v = await (async () => {{\n{js}\n}})(); \
         r = {{ ok: true, value: v === undefined ? null : v }}; }} \
         catch (e) {{ r = {{ ok: false, error: String((e && e.stack) || e) }}; }} \
         let text; try {{ text = JSON.stringify(r); }} catch (e) {{ text = JSON.stringify({{ ok: false, error: 'result is not JSON: ' + e }}); }} \
         window.__TAURI__.core.invoke('driver_result', {{ id: {id}, value: text }}); }})();"
    );
    for s in [&guard, &script] {
        if let Err(e) = window.eval(s) {
            PENDING.lock().unwrap().as_mut().map(|p| p.remove(&id));
            return error(&format!("eval failed: {e}"));
        }
    }
    match rx.recv_timeout(TIMEOUT) {
        Ok(text) => text,
        Err(_) => {
            PENDING.lock().unwrap().as_mut().map(|p| p.remove(&id));
            error("timed out")
        }
    }
}
