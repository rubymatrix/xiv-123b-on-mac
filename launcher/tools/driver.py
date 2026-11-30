#!/usr/bin/env python3
"""Drives the launcher's window through its test driver, with no mouse.

The driver is src-tauri/src/driver.rs. Start a debug build with the driver's
port:

    XIV_LAUNCHER_DRIVER=47420 src-tauri/target/debug/xiv-launcher

then, from another terminal (XIV_LAUNCHER_DRIVER or --port names the same
port):

    python3 tools/driver.py eval 'return document.title'
        the body of an async function
    python3 tools/driver.py text [selector]
        the visible text (of the page, or one element)
    python3 tools/driver.py click <selector> [--text <t>]
        clicks the first shown match (with that text)
    python3 tools/driver.py fill <selector> <value>
        sets an input's value, as typing would
    python3 tools/driver.py wait <selector> [--text <t>] [--timeout s]
        until one is shown
    python3 tools/driver.py list <selector>
        each match's tag, id, classes, text, shown (200 at most)

Prints the value as JSON (text: as plain text) and exits 1 when the page threw
or timed out.
"""

import argparse
import json
import os
import socket
import sys
import time

# Helpers every request gets: matches by selector and, optionally, text;
# whether one is shown.
PRELUDE = (
    '\n'
    'const shown = (el) => !!el && el.getClientRects().length > 0'
    ' && getComputedStyle(el).visibility !== \'hidden\';\n'
    'const find = (sel, text) => [...document.querySelectorAll(sel)]'
    '.filter((el) => text == null || el.textContent.includes(text));\n'
    'const visible = (sel, text) => find(sel, text).filter(shown);\n')


def request(port, js, timeout=200):
    with socket.create_connection(('127.0.0.1', port), timeout=timeout) as s:
        s.sendall((json.dumps({'js': PRELUDE + js}) + '\n').encode())
        data = b''
        while not data.endswith(b'\n'):
            chunk = s.recv(65536)
            if not chunk:
                break
            data += chunk
    return json.loads(data.decode() or '{"ok": false, "error": "no answer"}')


def main():
    ap = argparse.ArgumentParser(
        description=__doc__,
        formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument('--port',
                    type=int,
                    default=int(os.environ.get('XIV_LAUNCHER_DRIVER', '47420')))
    sub = ap.add_subparsers(dest='cmd', required=True)
    sub.add_parser('eval').add_argument('js')
    t = sub.add_parser('text')
    t.add_argument('selector', nargs='?', default='body')
    c = sub.add_parser('click')
    c.add_argument('selector')
    c.add_argument('--text')
    f = sub.add_parser('fill')
    f.add_argument('selector')
    f.add_argument('value')
    w = sub.add_parser('wait')
    w.add_argument('selector')
    w.add_argument('--text')
    w.add_argument('--timeout', type=float, default=30)
    sub.add_parser('list').add_argument('selector')
    a = ap.parse_args()

    q = json.dumps
    if a.cmd == 'eval':
        js = a.js
    elif a.cmd == 'text':
        js = (f'const el = document.querySelector({q(a.selector)}); '
              f'if (!el) throw new Error("no {a.selector}"); '
              'return el.innerText;')
    elif a.cmd == 'click':
        js = (
            f'const el = visible({q(a.selector)}, {q(a.text)})[0]; '
            'if (!el) throw new Error("nothing shown matches"); '
            'el.scrollIntoView({block: "center"}); el.click(); '
            'return el.innerText.trim().slice(0, 80);'
        )
    elif a.cmd == 'fill':
        js = (
            f'const el = document.querySelector({q(a.selector)}); '
            'if (!el) throw new Error("no such field"); '
            f'el.focus(); el.value = {q(a.value)}; '
            'el.dispatchEvent(new Event("input", {bubbles: true})); '
            'el.dispatchEvent(new Event("change", {bubbles: true})); '
            'return true;'
        )
    elif a.cmd == 'list':
        js = (
            f'return find({q(a.selector)}).slice(0, 200).map((el) => ('
            '{tag: el.tagName.toLowerCase(), id: el.id, '
            'cls: String(el.className || ""), '
            'text: (el.textContent || "").trim().replace(/\\s+/g, " ")'
            '.slice(0, 80), shown: shown(el)}));'
        )
    else:  # wait
        deadline = time.time() + a.timeout
        js = f'return visible({q(a.selector)}, {q(a.text)}).length > 0;'
        while True:
            r = request(a.port, js)
            if not r.get('ok') or r.get('value') or time.time() > deadline:
                break
            time.sleep(0.25)
        if r.get('ok') and not r.get('value'):
            r = {'ok': False, 'error': f'not shown after {a.timeout:g} s'}
        return finish(a, r)
    return finish(a, request(a.port, js))


def finish(a, r):
    if not r.get('ok'):
        print('error: ' + r.get('error', '?'), file=sys.stderr)
        return 1
    v = r.get('value')
    print(v if a.cmd == 'text' and isinstance(v, str) else json.
          dumps(v, indent=1, ensure_ascii=False))
    return 0


if __name__ == '__main__':
    sys.exit(main())
