"""Checks C and Python changes against docs/style.md.

C, C++ and Objective-C go through clang-format (layout, from .clang-format).
C also goes through the kernel's checkpatch.pl. Python goes through pylint
with Google's .pylintrc.

By default only lines changed since the merge base with origin/main are
reported, so older code that predates the style does not fail a change.

    python3 tools/lint.py --setup      # once: install the pinned tools
    python3 tools/lint.py              # check your changes
    python3 tools/lint.py --all host/  # check whole files under host/
"""

import argparse
import hashlib
import os
import re
import shutil
import subprocess
import sys
import time
import urllib.request
import venv

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
TOOLS_DIR = os.path.join(ROOT, 'build', 'lint')
VENV_DIR = os.path.join(TOOLS_DIR, 'venv')
REQUIREMENTS = os.path.join(ROOT, 'tools', 'lint_requirements.txt')

# checkpatch.pl is GPL-2.0, so it is downloaded rather than kept in git.
KERNEL_TAG = 'v6.12'
KERNEL_URLS = (
    'https://git.kernel.org/pub/scm/linux/kernel/git/torvalds/linux.git'
    '/plain/scripts/{name}?h=' + KERNEL_TAG,
    'https://raw.githubusercontent.com/torvalds/linux/' + KERNEL_TAG
    + '/scripts/{name}',
)
CHECKPATCH_FILES = {
    'checkpatch.pl':
        '18ea730514bf67d182aa70020e4a178ceafbbe45da5d41bdb358eb057e96dd51',
    'spelling.txt':
        'edfc6c79164193e509e8f4770b1479790961eb2f040c5865d5305ae5d438c64c',
    'const_structs.checkpatch':
        'e7ccfd007cb45570d8a2960b9f711f3e722647585860923aadc27cc291e065e3',
}
CHECKPATCH_DIR = os.path.join(TOOLS_DIR, 'checkpatch-' + KERNEL_TAG)

C_EXTS = ('.c', '.h', '.inc')
CLANG_FORMAT_EXTS = C_EXTS + ('.cpp', '.cc', '.hpp', '.m', '.mm')
PY_EXTS = ('.py',)
SKIP_DIRS = ('third_party/', 'generated/', 'build/', 'out/', '.claude/')

# checkpatch checks that only make sense inside the kernel tree, or that
# docs/style.md lists as a deliberate difference.
CHECKPATCH_IGNORE = [
    'AVOID_BUG',
    'BIT_MACRO',
    'CAMELCASE',  # Win32, Direct3D and SDL names are not ours to change.
    'COMMIT_MESSAGE',
    'CONSIDER_KSTRTO',
    'CONST_STRUCT',
    'EXPORT_SYMBOL',
    'FILE_PATH_CHANGES',
    'GIT_COMMIT_ID',
    'LINUX_VERSION_CODE',
    'MSLEEP',
    'OOM_MESSAGE',
    'PREFER_ALIGNED',
    'PREFER_DEFINED_ATTRIBUTE_MACRO',
    'PREFER_FALLTHROUGH',
    'PREFER_KERNEL_TYPES',  # We use <stdint.h>.
    'PREFER_PACKED',
    'PREFER_PR_LEVEL',
    'PREFER_PRINTF',
    'PREFER_SCANF',
    'PRINTK_WITHOUT_KERN_LEVEL',
    'SPDX_LICENSE_TAG',
    'SSCANF_TO_KSTRTO',
    'STRCPY',
    'STRLCPY',
    'STRNCPY',
    'USE_NEGATIVE_ERRNO',
    'USLEEP_RANGE',
]

PYLINT_PATH_DISABLE = {}

DIAG_RE = re.compile(r'^(?P<path>[^:\n]+):(?P<line>\d+):(?P<rest>.*)$')


class Finding:
    """One problem the linters reported."""

    def __init__(self, tool, path, line, message):
        self.tool = tool
        self.path = path
        self.line = line
        self.message = message.strip()

    def __str__(self):
        return f'{self.path}:{self.line}: [{self.tool}] {self.message}'


def git(*args):
    return subprocess.run(['git', *args], cwd=ROOT, check=True,
                          capture_output=True, text=True).stdout


def tool_path(name):
    """Returns the pinned tool from build/lint, else the one on PATH."""
    bindir = 'Scripts' if os.name == 'nt' else 'bin'
    local = os.path.join(VENV_DIR, bindir, name)
    if os.path.exists(local):
        return local
    return shutil.which(name)


def sha256_of(path):
    with open(path, 'rb') as f:
        return hashlib.sha256(f.read()).hexdigest()


def setup():
    """Installs pinned clang-format and pylint, and fetches checkpatch."""
    if not os.path.exists(VENV_DIR):
        venv.create(VENV_DIR, with_pip=True)
    bindir = 'Scripts' if os.name == 'nt' else 'bin'
    pip = os.path.join(VENV_DIR, bindir, 'pip')
    subprocess.run([pip, 'install', '-q', '-r', REQUIREMENTS], check=True)

    os.makedirs(CHECKPATCH_DIR, exist_ok=True)
    for name, digest in CHECKPATCH_FILES.items():
        path = os.path.join(CHECKPATCH_DIR, name)
        if os.path.exists(path) and sha256_of(path) == digest:
            continue
        data = download(name)
        if hashlib.sha256(data).hexdigest() != digest:
            raise SystemExit(f'{name}: checksum mismatch, not installed')
        with open(path, 'wb') as f:
            f.write(data)
    print('lint tools ready in', os.path.relpath(TOOLS_DIR, ROOT))


def download(name):
    """Fetches a kernel script, trying each mirror a few times."""
    errors = []
    for attempt in range(3):
        for url in KERNEL_URLS:
            url = url.format(name=name)
            req = urllib.request.Request(
                url, headers={'User-Agent': 'xiv-on-anything-lint'})
            try:
                with urllib.request.urlopen(req, timeout=30) as resp:
                    return resp.read()
            except OSError as e:
                errors.append(f'{url}: {e}')
        time.sleep(5 * (attempt + 1))
    raise SystemExit(f'could not download {name}:\n' + '\n'.join(errors))


def generated_files():
    """Files listed in .clang-format-ignore: written by generators."""
    path = os.path.join(ROOT, '.clang-format-ignore')
    if not os.path.exists(path):
        return set()
    with open(path, encoding='utf-8') as f:
        return {line.strip() for line in f
                if line.strip() and not line.startswith('#')}


GENERATED = generated_files()


def is_ours(path):
    return not path.startswith(SKIP_DIRS) and path not in GENERATED


def in_scope(path, prefixes):
    if not prefixes:
        return True
    return any(path == p or path.startswith(p.rstrip('/') + '/')
               for p in prefixes)


def changed_lines(base, prefixes):
    """Maps each changed file to the set of its added or changed lines.

    Covers commits since the merge base and uncommitted edits. Untracked
    files count as wholly changed (value None).
    """
    merge_base = git('merge-base', base, 'HEAD').strip()
    diff = git('diff', '-U0', '--no-color', '--no-ext-diff',
               '--diff-filter=AM', merge_base)
    changes = {}
    path = None
    for text in diff.splitlines():
        if text.startswith('+++ '):
            path = text[6:] if text.startswith('+++ b/') else None
            if path:
                changes.setdefault(path, set())
            continue
        match = re.match(r'^@@ -\S+ \+(\d+)(?:,(\d+))? @@', text)
        if match and path:
            start = int(match.group(1))
            count = int(match.group(2) or 1)
            changes[path].update(range(start, start + count))
    revs = formatting_revs(merge_base)
    if revs:
        for path, lines in changes.items():
            if lines and is_ours(path):
                changes[path] = lines & authored_lines(path, merge_base, revs)
    for path in git('ls-files', '--others', '--exclude-standard').split():
        changes[path] = None
    return {p: lines for p, lines in changes.items()
            if lines != set() and is_ours(p) and in_scope(p, prefixes)
            and os.path.isfile(os.path.join(ROOT, p))}


def formatting_revs(merge_base):
    """Formatting-only commits since the merge base.

    They are listed in .git-blame-ignore-revs. Lines that only they touched
    are not counted as changed, so a reformat does not flag old code.
    """
    path = os.path.join(ROOT, '.git-blame-ignore-revs')
    if not os.path.exists(path):
        return set()
    with open(path, encoding='utf-8') as f:
        listed = {line.split()[0] for line in f
                  if line.strip() and not line.startswith('#')}
    return listed & set(git('rev-list', merge_base + '..HEAD').split())


def authored_lines(path, merge_base, revs):
    """Lines of a working-tree file last changed after the merge base.

    git blame skips the formatting commits, so a line only they touched
    is blamed on the commit before them.
    """
    new = set(git('rev-list', merge_base + '..HEAD').split()) - revs
    new.add('0' * 40)
    out = git('blame', '--porcelain', '--ignore-revs-file',
              os.path.join(ROOT, '.git-blame-ignore-revs'), '--', path)
    lines = set()
    for text in out.splitlines():
        match = re.match(r'^([0-9a-f]{40}) \d+ (\d+)', text)
        if match and match.group(1) in new:
            lines.add(int(match.group(2)))
    return lines


def all_files(prefixes):
    files = git('ls-files', '--cached', '--others',
                '--exclude-standard').split()
    return {p: None for p in files
            if is_ours(p) and in_scope(p, prefixes)
            and os.path.isfile(os.path.join(ROOT, p))}


def line_ranges(lines):
    """Turns {3, 4, 5, 9} into [(3, 5), (9, 9)]."""
    ranges = []
    for n in sorted(lines):
        if ranges and n == ranges[-1][1] + 1:
            ranges[-1] = (ranges[-1][0], n)
        else:
            ranges.append((n, n))
    return ranges


def parse(tool, output, keep):
    """Collects path:line diagnostics that land on lines being checked."""
    findings = []
    for text in output.splitlines():
        match = DIAG_RE.match(text)
        if not match:
            continue
        path = os.path.relpath(os.path.join(ROOT, match.group('path')), ROOT)
        line = int(match.group('line'))
        lines = keep.get(path, ())
        if lines is None or line in lines:
            findings.append(Finding(tool, path, line, match.group('rest')))
    return findings


def run(cmd):
    proc = subprocess.run(cmd, cwd=ROOT, capture_output=True, text=True,
                          check=False)
    return proc.stdout + proc.stderr


def run_clang_format(files, fix):
    exe = tool_path('clang-format')
    if not exe:
        raise SystemExit('clang-format not found: run tools/lint.py --setup')
    findings = []
    for path, lines in files.items():
        cmd = [exe, '--style=file']
        if lines is not None:
            cmd += [f'--lines={a}:{b}' for a, b in line_ranges(lines)]
        if fix:
            subprocess.run(cmd + ['-i', path], cwd=ROOT, check=True)
            continue
        out = run(cmd + ['--dry-run', path])
        for f in parse('clang-format', out, {path: lines}):
            f.message = 'layout differs from .clang-format'
            findings.append(f)
    return findings


def run_checkpatch(files):
    script = os.path.join(CHECKPATCH_DIR, 'checkpatch.pl')
    if not os.path.exists(script):
        raise SystemExit('checkpatch.pl missing: run tools/lint.py --setup')
    findings = []
    for path, lines in files.items():
        out = run(['perl', script, '--no-tree', '--terse', '--show-types',
                   '--no-summary', '--color=never',
                   '--ignore=' + ','.join(CHECKPATCH_IGNORE),
                   '--file', path])
        if 'Usage:' in out:
            raise SystemExit('checkpatch.pl failed:\n' + out)
        findings += parse('checkpatch', out, {path: lines})
    return findings


def run_own_checks(files):
    """Rules from the kernel guide that checkpatch no longer enforces.

    checkpatch accepts // comments and, on whole files, long lines. The
    guide asks for /* */ and 80 columns, with long strings exempt.
    """
    findings = []
    for path, lines in files.items():
        with open(os.path.join(ROOT, path), encoding='utf-8',
                  errors='replace') as f:
            text = f.read().splitlines()
        for n, line in enumerate(text, 1):
            if lines is not None and n not in lines:
                continue
            code = re.sub(r'"(\\.|[^"\\])*"', '""', line)
            if '//' in code and '://' not in code:
                findings.append(Finding('style', path, n,
                                        'use /* */ comments, not //'))
            width = len(line.expandtabs(8))
            if width > 80 and '"' not in line:
                findings.append(Finding('style', path, n,
                                        f'line is {width} columns, max 80'))
    return findings


def run_pylint(files):
    exe = tool_path('pylint')
    if not exe:
        raise SystemExit('pylint not found: run tools/lint.py --setup')
    groups = {}
    for path in files:
        disable = ()
        for prefix, checks in PYLINT_PATH_DISABLE.items():
            if path.startswith(prefix):
                disable = tuple(checks)
        groups.setdefault(disable, []).append(path)
    findings = []
    for disable, paths in groups.items():
        cmd = [exe, '--rcfile', os.path.join(ROOT, '.pylintrc'),
               '--score=n', '--reports=n', '--jobs=1',
               '--msg-template={path}:{line}: {symbol}: {msg}']
        if disable:
            cmd.append('--disable=' + ','.join(disable))
        proc = subprocess.run(cmd + paths, cwd=ROOT, capture_output=True,
                              text=True, check=False)
        # Bit 1 is a fatal error, bit 32 a usage error: pylint did not run.
        if proc.returncode & 33:
            raise SystemExit('pylint failed:\n' + proc.stdout + proc.stderr)
        findings += parse('pylint', proc.stdout, files)
    return findings


def main():
    parser = argparse.ArgumentParser(
        description='Check changes against docs/style.md.')
    parser.add_argument('paths', nargs='*',
                        help='limit the check to these files or folders')
    parser.add_argument('--base', default='origin/main',
                        help='compare against this ref (default origin/main)')
    parser.add_argument('--all', action='store_true',
                        help='check whole files, not just changed lines')
    parser.add_argument('--fix', action='store_true',
                        help='let clang-format rewrite the checked lines')
    parser.add_argument('--setup', action='store_true',
                        help='install the pinned tools into build/lint')
    args = parser.parse_args()

    if args.setup:
        setup()
        return 0

    prefixes = [os.path.relpath(os.path.abspath(p), ROOT)
                for p in args.paths]
    if args.all:
        files = all_files(prefixes)
    else:
        files = changed_lines(args.base, prefixes)

    def pick(exts):
        return {p: l for p, l in files.items() if p.endswith(exts)}

    c_like = pick(CLANG_FORMAT_EXTS)
    c_only = pick(C_EXTS)
    python = pick(PY_EXTS)
    findings = run_clang_format(c_like, args.fix)
    findings += run_checkpatch(c_only)
    findings += run_own_checks(c_only)
    findings += run_pylint(python)

    findings = sorted({str(f): f for f in findings}.values(),
                      key=lambda f: (f.path, f.line, f.tool))
    for f in findings:
        print(f)

    scope = 'whole files' if args.all else 'changed lines'
    print(f'Checked {scope}:')
    print(f'  C/C++/ObjC layout (clang-format): {len(c_like)} file(s)')
    print(f'  C rules (checkpatch, comments, 80 columns): '
          f'{len(c_only)} file(s)')
    print(f'  Python (pylint): {len(python)} file(s)')
    if findings:
        print(f'{len(findings)} problem(s). See docs/style.md.')
        return 1
    print('No problems.')
    return 0


if __name__ == '__main__':
    sys.exit(main())
