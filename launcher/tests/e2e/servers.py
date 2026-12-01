"""Local servers for the end-to-end tests, so no test reaches a real one.

LoginServer   meteor-web's account pages as the launcher uses them: POST /login/
              and POST /login_su/create_user.php. A success answers with the
              retail login page's <x-sqexauth sid="..."> tag; a failure with
              meteor-web's errorText paragraph.
PatchServer   a static folder: manifest.json (made by the launcher's own
              make-manifest), news.json, the patches (tiny ZiPatch files from
              zipatch.py), and runtime.json for the client check. It honours
              Range requests, and can drop a download partway or serve slowly.
BahamutServer BahamutXIV's account API under /api/v1: accounts, sessions,
              the session check and sign-out, with its JSON error shape. It
              can answer 429 with Retry-After, and end every session.
closed_url()  a URL nothing listens on, for a server that is down.

Each records the requests it got (`requests`) for the tests to read.
"""

import json
import os
import secrets
import shutil
import subprocess
import tempfile
import threading
import time
import urllib.parse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

from harness import binary, free_port


def closed_url():
    return f'http://127.0.0.1:{free_port()}'


class _Server:
    """A local HTTP server on a free port that records the requests it got."""

    def __init__(self):
        self.requests = []
        self.httpd = None

    @property
    def url(self):
        return f'http://127.0.0.1:{self.httpd.server_address[1]}'

    def handler(self):
        raise NotImplementedError

    def start(self):
        self.httpd = ThreadingHTTPServer(('127.0.0.1', 0), self.handler())
        self.httpd.daemon_threads = True
        threading.Thread(target=self.httpd.serve_forever, daemon=True).start()
        return self

    def stop(self):
        if self.httpd:
            self.httpd.shutdown()
            self.httpd.server_close()
            self.httpd = None


class BahamutServer(_Server):
    """Accounts in `users` ({name: password}); sessions in `sessions`.

    `rate_limited` (seconds) makes the next sign-in or sign-up answer 429.
    `end_sessions()` ends them all, as an expiry would.
    """

    def __init__(self, users=None):
        super().__init__()
        self.users = dict(users or {'tester': 'secret12'})
        self.sessions = {}
        self.rate_limited = 0

    @property
    def base(self):
        return self.url + '/api/v1'

    def end_sessions(self):
        self.sessions.clear()

    def handler(self):
        server = self

        class H(BaseHTTPRequestHandler):
            """Answers the account API."""

            def log_message(self, *a):
                pass

            def answer(self, status, body=None, headers=()):
                data = json.dumps(body).encode() if body is not None else b''
                self.send_response(status)
                for k, v in headers:
                    self.send_header(k, v)
                self.send_header('Content-Type', 'application/json')
                self.send_header('Content-Length', str(len(data)))
                self.end_headers()
                self.wfile.write(data)

            def error(self, status, code, message, headers=()):
                self.answer(status, {
                    'error': {
                        'code': code,
                        'message': message
                    }
                }, headers)

            def record(self, body=None):
                server.requests.append({
                    'method': self.command,
                    'path': self.path,
                    'auth': self.headers.get('Authorization'),
                    'body': body
                })

            # The names BaseHTTPRequestHandler calls.
            def do_POST(self):  # pylint: disable=invalid-name
                n = int(self.headers.get('Content-Length', 0))
                body = json.loads(self.rfile.read(n) or b'{}')
                self.record(body)
                if server.rate_limited:
                    wait = server.rate_limited
                    server.rate_limited = 0
                    return self.error(429, 'rate_limited', 'Slow down',
                                      [('Retry-After', str(wait))])
                user, password = body.get('username'), body.get('password')
                if self.path == '/api/v1/accounts':
                    if user in server.users:
                        return self.error(409, 'username_taken', 'Taken')
                    if len(password or '') < 8:
                        return self.error(400, 'validation_error',
                                          'Password too short')
                    server.users[user] = password
                    return self.answer(201, {
                        'username': user,
                        'created_at': '2026-11-30T00:00:00Z'
                    })
                if self.path == '/api/v1/sessions':
                    if server.users.get(user) != password:
                        return self.error(401, 'invalid_credentials', 'No')
                    sid = secrets.token_hex(28)
                    server.sessions[sid] = user
                    return self.answer(
                        200, {
                            'session_id': sid,
                            'username': user,
                            'expires_at': '2026-12-31T00:00:00Z'
                        })
                return self.error(404, 'not_found', 'No such endpoint')

            def do_GET(self):  # pylint: disable=invalid-name
                self.record()
                if self.path != '/api/v1/sessions/current':
                    return self.error(404, 'not_found', 'No such endpoint')
                token = (self.headers.get('Authorization') or '')[7:]
                if token in server.sessions:
                    return self.answer(200, {'valid': True})
                return self.answer(401, {'valid': False})

            def do_DELETE(self):  # pylint: disable=invalid-name
                self.record()
                server.sessions.pop(self.path.rsplit('/', 1)[-1], None)
                self.answer(204)

        return H


class LoginServer(_Server):
    """Accounts in `users` ({name: password}); sign-up adds one.

    Every session id is 56 hex digits.
    """

    def __init__(self, users=None):
        super().__init__()
        self.users = dict(users or {'tester': 'secret'})
        self.sessions = {}

    def handler(self):
        server = self

        class H(BaseHTTPRequestHandler):
            """Answers the sign-in and sign-up forms."""

            def log_message(self, *a):
                pass

            def page(self, body):
                data = body.encode()
                self.send_response(200)
                self.send_header('Content-Type', 'text/html')
                self.send_header('Content-Length', str(len(data)))
                self.end_headers()
                self.wfile.write(data)

            # The name BaseHTTPRequestHandler calls.
            def do_POST(self):  # pylint: disable=invalid-name
                n = int(self.headers.get('Content-Length', 0))
                form = {
                    k: v[0] for k, v in urllib.parse.parse_qs(
                        self.rfile.read(n).decode()).items()
                }
                server.requests.append({'path': self.path, 'form': form})
                user, password = form.get('username',
                                          ''), form.get('password', '')
                if self.path.startswith('/login_su/'):
                    if user in server.users:
                        return self.page(
                            '<p class=errorText>That account name is taken.</p>'
                        )
                    if form.get('repeatPassword') != password:
                        return self.page(
                            '<p class=errorText>The passwords do not match.</p>'
                        )
                    server.users[user] = password
                elif self.path.startswith('/login/'):
                    if server.users.get(user) != password:
                        return self.page(
                            '<p class=errorText>Wrong username or password.</p>'
                        )
                else:
                    self.send_error(404)
                    return
                sid = secrets.token_hex(28)
                server.sessions[sid] = user
                self.page(f'<html><x-sqexauth sid="{sid}" lang="en-us" '
                          'region="2" utc="1356916742"></html>')

        return H


class PatchServer(_Server):
    """Serves `root`.

    `drop_first` (a path) cuts that file's first download off partway; `slow`
    (a path: seconds per 64 KB) serves it slowly.
    """

    def __init__(self, root=None):
        super().__init__()
        self.root = root or tempfile.mkdtemp(prefix='xiv-e2e-patches-')
        self.drop_first = set()
        self.slow = {}

    def file(self, rel, data):
        path = os.path.join(self.root, rel)
        os.makedirs(os.path.dirname(path), exist_ok=True)
        with open(path, 'wb' if isinstance(data, bytes) else 'w') as f:
            f.write(data)
        return path

    def make_manifest(self, servers=()):
        """manifest.json for the patches under root.

        The launcher's make-manifest makes it.
        """
        args = [
            binary('make-manifest'), self.root, '--out',
            os.path.join(self.root, 'manifest.json')
        ]
        if servers:
            args += [
                '--servers',
                self.file('servers.json', json.dumps(list(servers)))
            ]
        subprocess.run(args, check=True, capture_output=True)
        with open(os.path.join(self.root, 'manifest.json')) as f:
            return json.load(f)

    def gets(self, rel):
        return [r for r in self.requests if r['path'] == '/' + rel]

    def handler(self):
        server = self

        class H(BaseHTTPRequestHandler):
            """Serves the files under root, with Range requests."""

            def log_message(self, *a):
                pass

            # The name BaseHTTPRequestHandler calls.
            def do_HEAD(self):  # pylint: disable=invalid-name
                rel = urllib.parse.unquote(self.path.split('?')[0]).lstrip('/')
                path = os.path.realpath(os.path.join(server.root, rel))
                if not path.startswith(os.path.realpath(
                        server.root)) or not os.path.isfile(path):
                    self.send_error(404)
                    return
                self.send_response(200)
                self.send_header('Content-Length', str(os.path.getsize(path)))
                self.send_header('Accept-Ranges', 'bytes')
                self.end_headers()

            # The name BaseHTTPRequestHandler calls.
            def do_GET(self):  # pylint: disable=invalid-name
                rel = urllib.parse.unquote(self.path.split('?')[0]).lstrip('/')
                rng = self.headers.get('Range')
                server.requests.append({'path': '/' + rel, 'range': rng})
                path = os.path.realpath(os.path.join(server.root, rel))
                if not path.startswith(os.path.realpath(
                        server.root)) or not os.path.isfile(path):
                    self.send_error(404)
                    return
                with open(path, 'rb') as f:
                    data = f.read()
                start = 0
                if rng and rng.startswith('bytes='):
                    start = int(rng[6:].split('-')[0])
                    if start >= len(data):
                        self.send_response(416)
                        self.send_header('Content-Range',
                                         f'bytes */{len(data)}')
                        self.end_headers()
                        return
                    self.send_response(206)
                    self.send_header(
                        'Content-Range',
                        f'bytes {start}-{len(data) - 1}/{len(data)}')
                else:
                    self.send_response(200)
                body = data[start:]
                self.send_header('Content-Length', str(len(body)))
                self.send_header('Accept-Ranges', 'bytes')
                self.end_headers()
                if rel in server.drop_first:
                    server.drop_first.discard(rel)
                    self.wfile.write(body[:len(body) // 3])
                    self.wfile.flush()
                    self.close_connection = True
                    return
                delay = server.slow.get(rel)
                try:
                    for i in range(0, len(body), 1 << 16):
                        self.wfile.write(body[i:i + (1 << 16)])
                        if delay:
                            time.sleep(delay)
                except (BrokenPipeError, ConnectionResetError):
                    pass

        return H

    def stop(self):
        super().stop()
        shutil.rmtree(self.root, ignore_errors=True)
