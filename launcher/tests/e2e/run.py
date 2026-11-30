#!/usr/bin/env python3
"""Runs the launcher's end-to-end tests (tests/e2e/test_*.py) on a target.

    python3 tests/e2e/run.py [--target desktop|ios-sim|android] [--build]
                             [-k pattern] [-v] [--failfast]

--build builds what the desktop target runs first: the debug launcher,
make-manifest (the patch server's manifests) and the make_7z example (the disc
images). ios-sim and android are not wired yet: the launcher has no app for
them, so their tests are skipped.

Each test starts its own launcher with a home of its own (harness.py), so
nothing here sees or changes your settings, game or client. XIV_E2E_KEEP=1
keeps each home for a look after; XIV_E2E_SHOW=1 shows the windows.
"""

import argparse
import os
import subprocess
import sys
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))


def main():
    ap = argparse.ArgumentParser(
        description=__doc__,
        formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument('--target',
                    default=os.environ.get('XIV_E2E_TARGET', 'desktop'),
                    choices=['desktop', 'ios-sim', 'android'])
    ap.add_argument('--build', action='store_true')
    ap.add_argument('-k',
                    dest='pattern',
                    action='append',
                    help='only tests whose name contains this (repeatable)')
    ap.add_argument('-v', '--verbose', action='store_true')
    ap.add_argument('--failfast', action='store_true')
    a = ap.parse_args()
    os.environ['XIV_E2E_TARGET'] = a.target
    if a.target != 'desktop':
        print(
            f'target {a.target} is not wired yet: the launcher has no app '
            'for it; every test is skipped',
            flush=True)
    if a.build:
        if a.target != 'desktop':
            sys.exit('--build builds the desktop launcher only')
        tauri = os.path.join(os.path.dirname(os.path.dirname(HERE)),
                             'src-tauri')
        for cmd in (['cargo', 'build',
                     '--bins'], ['cargo', 'build', '--example', 'make_7z']):
            print('>', ' '.join(cmd), flush=True)
            subprocess.run(cmd, cwd=tauri, check=True)
    sys.path.insert(0, HERE)
    loader = unittest.TestLoader()
    if a.pattern:
        loader.testNamePatterns = ['*' + p + '*' for p in a.pattern]
    suite = loader.discover(HERE, pattern='test_*.py', top_level_dir=HERE)
    print(f'target {a.target}', flush=True)
    result = unittest.TextTestRunner(verbosity=2 if a.verbose else 1,
                                     failfast=a.failfast).run(suite)
    sys.exit(0 if result.wasSuccessful() else 1)


if __name__ == '__main__':
    main()
