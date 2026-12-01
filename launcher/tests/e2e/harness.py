"""The end-to-end tests' harness.

A launcher started with a home of its own and driven through its test driver
(src-tauri/src/driver.rs).

Nothing here touches a real setup: each launcher gets XIV_LAUNCHER_HOME (its
config, data, logs, cache, the client's sources and the game in a temporary
folder), XIV_LAUNCHER_OFFLINE (nothing from the internet) and
XIV_LAUNCHER_HIDDEN (no window on the screen), and the window's native dialogs
are replaced by stand-ins that answer what a test says. Servers are local:
servers.py.

Targets (XIV_E2E_TARGET, run.py --target):
  desktop   src-tauri/target/debug/xiv-launcher
  ios-sim   not wired yet: the launcher has no iOS app
  android   not wired yet: the launcher has no Android app
"""

import json
import os
import shutil
import socket
import subprocess
import sys
import tempfile
import time
import unittest

ROOT = os.path.dirname(
    os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
TAURI = os.path.join(ROOT, 'src-tauri')
TARGET = os.environ.get('XIV_E2E_TARGET', 'desktop')

# What a test launcher must never inherit from the shell that runs the tests.
SCRUB = ('XIV_PATCH_SERVER', 'XIV_SOURCE', 'XIV_LAUNCHER_RUNTIME_URL',
         'XIV_LAUNCHER_CLIENT_REPO', 'XIV_LAUNCHER_DISC_HASHES', 'XIV_DECK')


def free_port():
    with socket.socket() as s:
        s.bind(('127.0.0.1', 0))
        return s.getsockname()[1]


def binary(name='xiv-launcher'):
    if name == 'xiv-launcher' and os.environ.get('XIV_E2E_BINARY'):
        return os.environ.get('XIV_E2E_BINARY')
    return os.path.join(TAURI, 'target', 'debug', name)


class JsError(AssertionError):
    """The page threw, or the driver could not run the script."""


# Stand-ins for what no driver can click: the dialog plugin's file picker and
# questions, the opener (links leave for the browser), alert and confirm. Each
# call is recorded in window.__xivTest.dialogs and answered from
# window.__xivTest.answers (a queue per kind), else a default.
STUBS = (
    '\n'
    'const t = (window.__xivTest ??= { dialogs: [], answers: {} });\n'
    'const next = (kind, fallback) => { const q = t.answers[kind]; '
    'return q && q.length ? q.shift() : fallback; };\n'
    'const d = window.__TAURI__.dialog, o = window.__TAURI__.opener;\n'
    'if (!d.__xivStubbed) {\n'
    "  d.open = async (opt) => { t.dialogs.push({ kind: 'open', "
    "options: opt ?? null }); return next('open', null); };\n"
    "  d.ask = async (m, opt) => { t.dialogs.push({ kind: 'ask', "
    "text: String(m) }); return next('ask', true); };\n"
    "  d.confirm = async (m, opt) => { t.dialogs.push({ kind: 'confirm', "
    "text: String(m) }); return next('confirm', true); };\n"
    "  d.message = async (m, opt) => { t.dialogs.push({ kind: 'message', "
    "text: String(m) }); return next('message', 'Ok'); };\n"
    "  o.openUrl = async (url) => { t.dialogs.push({ kind: 'url', "
    'text: String(url) }); };\n'
    "  window.alert = (m) => { t.dialogs.push({ kind: 'alert', "
    'text: String(m) }); };\n'
    "  window.confirm = (m) => { t.dialogs.push({ kind: 'confirm', "
    "text: String(m) }); return next('confirm', true); };\n"
    '  d.__xivStubbed = true;\n'
    '}\n'
    'return true;\n')

PRELUDE = (
    '\n'
    'const shown = (el) => !!el && el.getClientRects().length > 0'
    " && getComputedStyle(el).visibility !== 'hidden'"
    " && !el.closest('[hidden]');\n"
    'const find = (sel, text) => [...document.querySelectorAll(sel)]'
    '.filter((el) => text == null || el.textContent.includes(text));\n'
    'const visible = (sel, text) => find(sel, text).filter(shown);\n')


class Driver:
    """Runs scripts in one launcher's window through its test driver."""

    def __init__(self, port):
        self.port = port

    def js(self, body, timeout=60):
        """Runs `body` (an async function's body) in the window.

        Returns its return value.
        """
        with socket.create_connection(('127.0.0.1', self.port),
                                      timeout=timeout + 5) as s:
            s.sendall((json.dumps({'js': PRELUDE + body}) + '\n').encode())
            data = b''
            while not data.endswith(b'\n'):
                chunk = s.recv(1 << 16)
                if not chunk:
                    break
                data += chunk
        r = json.loads(data.decode() or '{"ok": false, "error": "no answer"}')
        if not r.get('ok'):
            raise JsError(r.get('error', '?'))
        return r.get('value')

    def ready(self, timeout=30):
        """Waits until the window answers and has its first status.

        Then puts the stand-ins in.
        """
        deadline = time.time() + timeout
        last = None
        while time.time() < deadline:
            try:
                if self.js(
                        'return document.readyState === "complete"'
                        ' && !!window.__TAURI__ && status !== null',
                        timeout=5):
                    self.js(STUBS)
                    return
            except (OSError, JsError, ValueError) as e:
                last = e
            time.sleep(0.25)
        raise AssertionError(
            f'the launcher did not answer on {self.port}: {last}')

    def invoke(self, cmd, args=None, timeout=60):
        """One of the app's commands, as the window calls it."""
        return self.js(
            'return await window.__TAURI__.core.invoke('
            f'{json.dumps(cmd)}, {json.dumps(args or {})});', timeout)

    def text(self, selector='body'):
        return self.js(
            f'const el = document.querySelector({json.dumps(selector)}); '
            'return el ? el.innerText : null;')

    def shown(self, selector, text=None):
        return self.js(
            f'return visible({json.dumps(selector)}, {json.dumps(text)})'
            '.length > 0;')

    def click(self, selector, text=None):
        sel = json.dumps(selector)
        shown_text = json.dumps(text or '')
        return self.js(
            f'const el = visible({sel}, {json.dumps(text)})[0]; '
            'if (!el) throw new Error("nothing shown matches " + '
            f'{sel} + " " + {shown_text}); '
            'el.scrollIntoView({block: "center"}); el.click(); return true;')

    def fill(self, selector, value):
        sel = json.dumps(selector)
        return self.js(
            f'const el = document.querySelector({sel}); '
            f'if (!el) throw new Error("no " + {sel}); '
            'if (el.type === "checkbox" || el.type === "radio") '
            f'el.checked = !!{json.dumps(value)}; '
            f'else el.value = {json.dumps(value)}; '
            'el.dispatchEvent(new Event("input", {bubbles: true})); '
            'el.dispatchEvent(new Event("change", {bubbles: true})); '
            'return true;')

    def value(self, selector):
        return self.js(
            f'const el = document.querySelector({json.dumps(selector)}); '
            'return el.type === "checkbox" ? el.checked : el.value;')

    def wait(self, condition, timeout=20, what=None):
        """Waits until `condition` (a JS expression) is truthy; its value."""
        deadline = time.time() + timeout
        while True:
            v = self.js(f'return ({condition});')
            if v:
                return v
            if time.time() > deadline:
                raise AssertionError(f'not after {timeout:g} s: '
                                     f'{what or condition}\n'
                                     f'  window: {self.snapshot()}')
            time.sleep(0.2)

    def snapshot(self):
        """What the window's panel says, for a failure's message."""
        try:
            return self.js(
                'return ["status-line", "time-line", "bytes-line", '
                '"play-error", "signin-error", "acct-error", "setup-error", '
                '"fr-p-title"]'
                '.map((id) => id + ": " + ($(id)?.innerText || "").trim())'
                '.join(" | ") + " | action: " + action;')
        # A failure message must come out whatever the window does.
        except Exception as e:  # pylint: disable=broad-exception-caught
            return f'(unreadable: {e})'

    def wait_shown(self, selector, text=None, timeout=20):
        return self.wait(
            f'visible({json.dumps(selector)}, {json.dumps(text)}).length > 0',
            timeout, f'{selector} ' + (text or ''))

    def wait_text(self, selector, text, timeout=20):
        return self.wait(
            f'(document.querySelector({json.dumps(selector)})?.innerText'
            f' || "").includes({json.dumps(text)})', timeout,
            f'{selector} says {text!r}')

    def answer(self, kind, *values):
        """Queues answers for the next native dialogs of `kind`.

        `kind` is open, ask, confirm or message.
        """
        self.js(f'const q = (window.__xivTest.answers[{json.dumps(kind)}] '
                f'??= []); q.push(...{json.dumps(list(values))}); '
                'return q.length;')

    def dialogs(self, clear=True):
        """The native dialogs the window asked for since the last call.

        Links it opened count too.
        """
        return self.js('const d = window.__xivTest.dialogs.slice(); ' + (
            'window.__xivTest.dialogs.length = 0; ' if clear else '') +
                       'return d;')


class Home:
    """The launcher's XIV_LAUNCHER_HOME.

    What it keeps, readable and writable by a test.
    """

    def __init__(self, path):
        self.path = path
        os.makedirs(path, exist_ok=True)

    def sub(self, *parts):
        return os.path.join(self.path, *parts)

    @property
    def settings_file(self):
        return self.sub('config', 'settings.json')

    def settings(self):
        with open(self.settings_file) as f:
            return json.load(f)

    def write_settings(self, settings):
        os.makedirs(os.path.dirname(self.settings_file), exist_ok=True)
        with open(self.settings_file, 'w') as f:
            json.dump(settings, f, indent=1)


def installed_game(folder):
    """A game folder the launcher takes as installed.

    It is up to date enough to sign in past.
    """
    os.makedirs(folder, exist_ok=True)
    with open(os.path.join(folder, 'game.ver'), 'w') as f:
        f.write('2010.09.19.0000')
    with open(os.path.join(folder, 'ffxivgame.exe'), 'wb') as f:
        f.write(b'MZ game')
    return folder


def server_entry(login, name='Test server', lobby='127.0.0.1'):
    """A server as settings.json and manifest.json list it.

    It signs in at `login` (a LoginServer, or a URL).
    """
    url = login if isinstance(login, str) else login.url
    return {
        'name': name,
        'login_url': url + '/login/',
        'signup_url': url + '/login_su/create_user.php',
        'lobby_host': lobby
    }


def account_entry(login,
                  user='tester',
                  label=None,
                  server='Test server',
                  account_id='a1',
                  save_password=False):
    """An account as settings.json keeps it."""
    return {
        'id': account_id,
        'label': label or user,
        'user': user,
        'server': server_entry(login, name=server),
        'save_password': save_password
    }


def fake_game(parent,
              game='2010.09.18.0000',
              boot='2010.09.18.0000',
              exe=True,
              name='FINAL FANTASY XIV'):
    """A folder the launcher takes for an install.

    It holds ffxivboot.exe, the version files, and (patched) ffxivgame.exe.
    """
    path = os.path.join(parent, name)
    os.makedirs(path, exist_ok=True)
    for f, data in (('ffxivboot.exe', b'MZ boot'), ('game.ver', game.encode()),
                    ('boot.ver', boot.encode())):
        with open(os.path.join(path, f), 'wb') as fh:
            fh.write(data)
    if exe:
        with open(os.path.join(path, 'ffxivgame.exe'), 'wb') as fh:
            fh.write(b'MZ game')
    return path


# A recompiled client stand-in: records how it was started next to itself
# (xivboot-run.json: arguments, folder, XIV_* environment, appended per run),
# then exits with FAKE_XIVBOOT_EXIT.
FAKE_XIVBOOT = r'''#!/usr/bin/env python3
import json, os, sys, time
record = os.path.join(os.path.dirname(os.path.abspath(__file__)),
                      'xivboot-run.json')
runs = json.load(open(record)) if os.path.exists(record) else []
runs.append({"args": sys.argv[1:], "cwd": os.getcwd(),
             "env": {k: v for k, v in os.environ.items()
                     if k in ("XIV_ARGS", "XIV_TICK", "XIV_LOBBY",
                               "XIV_DOCUMENTS")}})
json.dump(runs, open(record, "w"))
print("fake xivboot running", flush=True)
time.sleep(float(os.environ.get("FAKE_XIVBOOT_STAY", "0.3")))
sys.exit(int(os.environ.get("FAKE_XIVBOOT_EXIT", "0")))
'''


def fake_xivboot(parent):
    """A stand-in xivboot in `parent`; returns (program, record)."""
    program = os.path.join(parent, 'xivboot')
    with open(program, 'w') as f:
        f.write(FAKE_XIVBOOT)
    os.chmod(program, 0o755)
    return program, os.path.join(parent, 'xivboot-run.json')


def runs(record):
    try:
        with open(record) as f:
            return json.load(f)
    except FileNotFoundError:
        return []


class Launcher:
    """One launcher with a fresh home. start() returns its Driver."""

    def __init__(self, env=None):
        if TARGET != 'desktop':
            raise unittest.SkipTest(f'target {TARGET} is not wired yet: '
                                    'the launcher has no app for it')
        self.tmp = tempfile.mkdtemp(prefix='xiv-e2e-')
        self.port = free_port()
        self.home = Home(os.path.join(self.tmp, 'home'))
        # Background client builds only where a test gives a client repo.
        self.env = {
            'XIV_LAUNCHER_OFFLINE': '1',
            'XIV_LAUNCHER_NO_AUTOBUILD': '1',
            **(env or {})
        }
        self.proc = None
        self.log = os.path.join(self.tmp, 'launcher.log')

    def start(self):
        env = dict(os.environ)
        for k in SCRUB:
            env.pop(k, None)
        env.update(XIV_LAUNCHER_HOME=self.home.path,
                   XIV_LAUNCHER_DRIVER=str(self.port),
                   **self.env)
        if not os.environ.get('XIV_E2E_SHOW'):
            env['XIV_LAUNCHER_HIDDEN'] = '1'
        exe = binary()
        if not os.path.isfile(exe):
            raise AssertionError(f'no {exe}: run with --build')
        self.proc = subprocess.Popen([exe],
                                     env=env,
                                     stdout=open(self.log, 'ab'),
                                     stderr=subprocess.STDOUT,
                                     cwd=self.tmp)
        self.driver = Driver(self.port)
        self.driver.ready()
        return self.driver

    def stop(self):
        if self.proc and self.proc.poll() is None:
            self.proc.terminate()
            try:
                self.proc.wait(5)
            except subprocess.TimeoutExpired:
                self.proc.kill()
                self.proc.wait()
        self.proc = None

    def restart(self, env=None):
        self.stop()
        if env is not None:
            self.env = {'XIV_LAUNCHER_OFFLINE': '1', **env}
        return self.start()

    def cleanup(self):
        try:
            self.stop()
        finally:
            if os.environ.get('XIV_E2E_KEEP'):
                print(f'kept {self.tmp}', file=sys.stderr)
            else:
                shutil.rmtree(self.tmp, ignore_errors=True)

    def output(self):
        try:
            with open(self.log, errors='replace') as f:
                return f.read()
        except FileNotFoundError:
            return ''


class LauncherTest(unittest.TestCase):
    """A test with a fresh launcher.

    The launcher is self.app, its driver self.d, its home self.home. Override
    setUpHome to write what it starts with; `env` adds to the launcher's
    environment.
    """

    env = {}

    def setUp(self):
        self.servers = []
        self.app = Launcher(env=self.launcher_env())
        self.home = self.app.home
        self.tmp = self.app.tmp
        self.setUpHome()
        try:
            self.d = self.app.start()
        except Exception as exc:
            out = self.app.output()
            self.app.cleanup()
            self.stop_servers()
            raise AssertionError('the launcher did not start:\n' +
                                 out[-3000:]) from exc
        self.addCleanup(self.stop_servers)
        self.addCleanup(self.app.cleanup)

    def launcher_env(self):
        return dict(self.env)

    # Subclasses across the test files override it, in unittest's style.
    def setUpHome(self):  # pylint: disable=invalid-name
        pass

    def serve(self, server):
        """Starts a local server for this test; stopped after it."""
        self.servers.append(server)
        return server.start()

    def stop_servers(self):
        for s in self.servers:
            s.stop()

    # --- what the window shows ------------------------------------------------

    def status_line(self):
        return (self.d.text('#status-line') or '').strip()

    def play_error(self):
        return (self.d.text('#play-error') or '').strip()

    def action(self):
        return self.d.js(
            'return { kind: action, label: $("action").textContent, '
            'enabled: !$("action").disabled };')

    def sign_in(self,
                user='tester',
                password='secret',
                remember=False,
                wait=True,
                server='Test server'):
        """Adds an account through the account form, which signs it in."""
        self.d.wait_shown('#account-form', timeout=90)
        self.d.click(f'#acct-servers input[value="{server}"]')
        self.d.fill('#acct-user', user)
        self.d.fill('#acct-password', password)
        self.d.fill('#acct-keep', remember)
        self.d.click('#acct-save')
        if wait:
            self.d.wait_shown('#ready', timeout=30)


def needs(condition, why):
    """Skips a test (or class) unless `condition`."""
    return unittest.skipUnless(condition, why)
