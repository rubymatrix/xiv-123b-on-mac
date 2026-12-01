"""Small made-up inputs for the end-to-end tests.

ZiPatch files, disc images, and the client's sources. Nothing here is from the
game.

zipatch()      a patch file (the retail 1.x format src-tauri/src/zipatch.rs
               reads)
disc_image()   an ISO 9660 image holding what xiv_install.py looks for
               (ffxivsetup.exe, data/data1.hdr)
seven_zip()    a folder packed as .7z (the launcher's own make_7z example: no
               7-Zip needed)
client_repo()  a git repository standing in for xiv-on-anything: runtime.json,
               and tools/xiv_install.py and tools/build_posix.py that record
               their arguments and make a fake xivboot
"""

import hashlib
import json
import os
import shutil
import struct
import subprocess
import zlib

from harness import TAURI, FAKE_XIVBOOT

GAME, BOOT = '48eca647', '2d2a390f'

# --- ZiPatch ------------------------------------------------------------------

MAGIC = b'\x91ZIPATCH\r\n\x1a\n'


def _chunk(tag, body):
    crc = zlib.crc32(tag + body) & 0xFFFFFFFF
    return struct.pack('>I', len(body)) + tag + body + struct.pack('>I', crc)


def _path(p):
    raw = p.encode() + b'\0'
    return struct.pack('>I', len(raw)) + raw


def _etry(path, data=None, compress=True):
    """A whole-file write, or a delete when `data` is None."""
    body = _path(path) + struct.pack('>I', 1)
    if data is None:
        return _chunk(
            b'ETRY', body + b'D\0\0\0' + bytes(40) + b'N\0\0\0' +
            struct.pack('>III', 0, 0, 0))
    stored = zlib.compress(data) if compress else data
    body += b'A\0\0\0' + bytes(20) + hashlib.sha1(data).digest()
    body += (b'Z' if compress else b'N') + b'\0\0\0' + struct.pack(
        '>III', len(stored), 0, len(data)) + stored
    return _chunk(b'ETRY', body)


def zipatch(writes=None, deletes=(), dirs=(), pad=0):
    """A patch: `writes` {path: bytes}, then `deletes`; `dirs` made first.

    `pad` adds an incompressible file of that many bytes (for a download that
    takes a while).
    """
    out = MAGIC + _chunk(b'FHDR', bytes(8))
    for d in dirs:
        out += _chunk(b'ADIR', _path(d))
    for p, data in (writes or {}).items():
        out += _etry(p, data)
    if pad:
        out += _etry('pad.bin', os.urandom(pad), compress=False)
    for p in deletes:
        out += _etry(p, None)
    return out + _chunk(b'APLY', bytes(12))


def patch_path(repo, version):
    return f'{repo}/patch/D{version}.patch'


# --- disc images --------------------------------------------------------------


def _rec(name, lba, length, flags):
    r = bytearray(33 + len(name) + (1 - len(name) % 2))
    r[0] = len(r)
    r[2:6] = struct.pack('<I', lba)
    r[10:14] = struct.pack('<I', length)
    r[25] = flags
    r[32] = len(name)
    r[33:33 + len(name)] = name
    return bytes(r)


def disc_image(files=None):
    """An ISO 9660 image (2048-byte sectors) of {name: bytes}.

    It holds the root files and one folder, data/. Default: what a FINAL
    FANTASY XIV disc's setup looks for, tiny.
    """
    files = files or {
        'FFXIVSETUP.EXE': b'MZ setup',
        'DATA/DATA1.HDR': b'ISc(' + bytes(60)
    }
    root = {k: v for k, v in files.items() if '/' not in k}
    data = {
        k.split('/', 1)[1]: v for k, v in files.items() if k.startswith('DATA/')
    }
    sector = 2048
    lba = 20  # 16 PVD, 17 terminator, 18 root, 19 DATA, 20+ file bodies
    bodies, placed = [], {}
    for name, body in list(
            root.items()) + [('DATA/' + k, v) for k, v in data.items()]:
        placed[name] = (lba, len(body))
        bodies.append((lba, body))
        lba += max(1, -(-len(body) // sector))
    img = bytearray(lba * sector)
    pvd = bytearray(sector)
    pvd[0] = 1
    pvd[1:6] = b'CD001'
    rootrec = _rec(b'\0', 18, sector, 2)
    pvd[156:156 + len(rootrec)] = rootrec
    img[16 * sector:17 * sector] = pvd
    img[17 * sector] = 255
    img[17 * sector + 1:17 * sector + 6] = b'CD001'

    def directory(at, self_lba, parent_lba, entries):
        recs = [
            _rec(b'\0', self_lba, sector, 2),
            _rec(b'\1', parent_lba, sector, 2)
        ] + entries
        off = at * sector
        for r in recs:
            img[off:off + len(r)] = r
            off += len(r)

    directory(18, 18, 18,
              [_rec((n + ';1').encode(), *placed[n], 0) for n in root] +
              [_rec(b'DATA', 19, sector, 2)])
    directory(
        19, 19, 18,
        [_rec((n + ';1').encode(), *placed['DATA/' + n], 0) for n in data])
    for at, body in bodies:
        img[at * sector:at * sector + len(body)] = body
    return bytes(img)


def seven_zip(folder, out):
    """Packs `folder` into `out` with the launcher's make_7z example.

    The example is built by run.py --build.
    """
    tool = os.path.join(TAURI, 'target', 'debug', 'examples', 'make_7z')
    if not os.path.isfile(tool):
        raise AssertionError(f'no {tool}: run with --build')
    subprocess.run([tool, folder, out], check=True, capture_output=True)
    return out


def md5(path):
    h = hashlib.md5()
    with open(path, 'rb') as f:
        for block in iter(lambda: f.read(1 << 20), b''):
            h.update(block)
    return h.hexdigest()


def references(path, entries):
    """A disc hash table (XIV_LAUNCHER_DISC_HASHES) of (file, kind) pairs.

    Returns its path.
    """
    table = [{
        'title': 'Test disc ' + os.path.basename(f),
        'kind': kind,
        'size': os.path.getsize(f),
        'md5': md5(f),
        'source': 'generated by the test'
    } for f, kind in entries]
    with open(path, 'w') as fh:
        json.dump(table, fh)
    return path


# --- the client's sources -----------------------------------------------------

# tools/xiv_install.py: records its arguments, makes .venv/bin/python, and
# with --disc checks the disc and makes an unpatched install in --install-dir.
# FAKE_INSTALL_SLEEP holds it (for Cancel).
FAKE_INSTALL = r'''import json, os, sys, time
root = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
args = sys.argv[1:]
log = os.path.join(root, "install-runs.json")
runs = json.load(open(log)) if os.path.exists(log) else []
entry = {"args": args, "done": False}
if "--disc" in args:
    disc = args[args.index("--disc") + 1]
    entry["disc"] = sorted(os.path.relpath(os.path.join(d, f), disc)
                           for d, _, fs in os.walk(disc) for f in fs)
runs.append(entry)
json.dump(runs, open(log, "w"))
os.makedirs(os.path.join(root, ".venv", "bin"), exist_ok=True)
py = os.path.join(root, ".venv", "bin", "python")
if not os.path.exists(py):
    os.symlink(sys.executable, py)
print("Setting up", flush=True)
time.sleep(float(os.environ.get("FAKE_INSTALL_SLEEP", "0")))
if "--disc" in args:
    if not os.path.exists(os.path.join(disc, "ffxivsetup.exe")):
        sys.exit("no ffxivsetup.exe on the disc")
    inst = args[args.index("--install-dir") + 1]
    os.makedirs(inst, exist_ok=True)
    for f, data in (("ffxivboot.exe", "MZ boot"),
                    ("game.ver", "2010.09.18.0000"),
                    ("boot.ver", "2010.09.18.0000")):
        open(os.path.join(inst, f), "w").write(data)
runs[-1]["done"] = True
json.dump(runs, open(log, "w"))
print("Ready", flush=True)
'''

# tools/build_posix.py: records its arguments, prints XIV_PROGRESS lines, makes
# build/xivboot (the fake one from harness.py). FAKE_BUILD_FAIL, or a FAIL_BUILD
# file in the sources, makes it fail.
FAKE_BUILD = r'''import json, os, shutil, sys
root = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
log = os.path.join(root, "build-runs.json")
runs = json.load(open(log)) if os.path.exists(log) else []
runs.append(sys.argv[1:])
json.dump(runs, open(log, "w"))
if os.environ.get("FAKE_BUILD_FAIL") or os.path.exists(os.path.join(root, "FAIL_BUILD")):
    sys.exit("error: the build failed on purpose")
for step in ("translate", "compile", "link"):
    print("@progress %s 1 1" % step, flush=True)
os.makedirs(os.path.join(root, "build"), exist_ok=True)
shutil.copy(os.path.join(root, "tools", "fake_xivboot.py"), os.path.join(root, "build", "xivboot"))
os.chmod(os.path.join(root, "build", "xivboot"), 0o755)
'''


def git(repo, *args):
    subprocess.run(['git', '-C', repo, *args],
                   check=True,
                   capture_output=True,
                   env=dict(os.environ,
                            GIT_AUTHOR_NAME='e2e',
                            GIT_AUTHOR_EMAIL='e2e@localhost',
                            GIT_COMMITTER_NAME='e2e',
                            GIT_COMMITTER_EMAIL='e2e@localhost'))


def runtime_json(version='0.1.0', min_launcher='0.1.0'):
    return json.dumps({
        'format': 'xiv-runtime/1',
        'version': version,
        'min_launcher': min_launcher
    })


def client_repo(path, version='0.1.0', min_launcher='0.1.0'):
    """The stand-in xiv-on-anything at `path` (branch main)."""
    os.makedirs(os.path.join(path, 'tools'), exist_ok=True)
    for name, text in (('runtime.json', runtime_json(version, min_launcher)),
                       ('tools/xiv_install.py',
                        FAKE_INSTALL), ('tools/build_posix.py', FAKE_BUILD),
                       ('tools/fake_xivboot.py', FAKE_XIVBOOT),
                       ('.gitignore', 'build/\n.venv/\n*-runs.json\n')):
        with open(os.path.join(path, name), 'w') as f:
            f.write(text)
    subprocess.run(['git', 'init', '-q', '-b', 'main', path],
                   check=True,
                   capture_output=True)
    git(path, 'add', '-A')
    git(path, 'commit', '-q', '-m', 'client')
    return path


def bump_client(path, version, min_launcher='0.1.0'):
    with open(os.path.join(path, 'runtime.json'), 'w') as f:
        f.write(runtime_json(version, min_launcher))
    git(path, 'commit', '-q', '-am', 'version ' + version)


def copy(src, dst):
    shutil.copy(src, dst)
    return dst
