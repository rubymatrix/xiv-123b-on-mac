"""The client rebuild check before Play.

runtime.json from a local stand-in for xiv-on-anything's main against the stamp
beside the built client, with stand-ins for xiv_install.py and build_posix.py
that make a fake xivboot.
"""

import json
import os
import tempfile
import time

from fixtures import (GAME, bump_client, client_repo, patch_path, runtime_json,
                      zipatch)
from harness import LauncherTest, fake_game, runs, server_entry
from servers import LoginServer, PatchServer

V1 = '2010.09.19.0000'


class ClientTest(LauncherTest):
    online = True

    def launcher_env(self):
        self.repo = client_repo(os.path.join(self.app_tmp(), 'xiv-on-anything'))
        self.patches = PatchServer().start()
        self.patches.file(patch_path(GAME, V1),
                          zipatch({'ffxivgame.exe': b'MZ game'}))
        self.patches.file('runtime.json', runtime_json('0.1.0'))
        self.patches.make_manifest()
        env = {
            'XIV_PATCH_SERVER': self.patches.url,
            'XIV_LAUNCHER_CLIENT_REPO': self.repo,
            **self.extra_env()
        }
        if self.online:
            env['XIV_LAUNCHER_RUNTIME_URL'] = self.patches.url + '/runtime.json'
        return env

    def app_tmp(self):
        self._repo_tmp = tempfile.mkdtemp(prefix='xiv-e2e-repo-')
        self.addCleanup(__import__('shutil').rmtree, self._repo_tmp, True)
        return self._repo_tmp

    def extra_env(self):
        return {}

    def setUpHome(self):
        self.servers.append(self.patches)
        self.login = self.serve(LoginServer())
        self.game = fake_game(self.tmp, game=V1)
        self.home.write_settings({
            'servers': [server_entry(self.login)],
            'game_dir': self.game
        })

    def src(self, *p):
        return self.home.sub('client', 'source', *p)

    def builds(self):
        return runs(self.src('build-runs.json'))

    def current(self):
        path = self.home.sub('client', 'current.json')
        if not os.path.exists(path):
            return None
        with open(path, encoding='utf-8') as f:
            return json.load(f)['version']

    def played(self):
        # the client records each run beside itself: in the build Play runs
        version = self.current()
        if version is None:
            return []
        return runs(
            self.home.sub('client', 'builds', version, 'xivboot-run.json'))

    def play(self, expect_runs):
        self.d.wait("action === 'play' && !$('action').disabled", 30)
        self.d.click('#action', 'PLAY')
        deadline = time.time() + 60
        while len(self.played()) < expect_runs:
            if time.time() > deadline:
                raise AssertionError('the client did not start: ' +
                                     self.play_error())
            time.sleep(0.2)
        self.d.wait("action === 'play' && !$('action').disabled", 30)

    def stamp(self):
        with open(self.src('build', 'runtime.json')) as f:
            return json.load(f)['version']


class Builds(ClientTest):
    """Building a missing or outdated client before Play."""

    def test_missing_client_is_built_then_matches(self):
        st = self.d.invoke('client_status')
        self.assertEqual((st['ready'], st['latest'], st['built']),
                         (False, '0.1.0', None))
        self.sign_in()
        self.play(1)
        self.assertEqual(len(self.builds()), 1)
        build = self.builds()[0]
        self.assertEqual(
            build[:3],
            ['xivboot', '--exe',
             os.path.join(self.game, 'ffxivgame.exe')])
        self.assertIn('--login-host', build)
        install = runs(self.src('install-runs.json'))[0]['args']
        self.assertIn('--no-unpack', install)
        self.assertEqual(install[install.index('--app-dir') + 1],
                         self.home.sub('data', 'client', 'app'))
        self.assertEqual(self.stamp(), '0.1.0')
        self.assertEqual(self.current(), '0.1.0')
        self.assertEqual(os.listdir(self.home.sub('client', 'builds')),
                         ['0.1.0'])
        self.assertTrue(self.d.invoke('client_status')['ready'])
        # it matches main now: the next Play builds nothing
        self.play(2)
        self.assertEqual(len(self.builds()), 1)

    def test_main_moved_on_rebuilds(self):
        self.sign_in()
        self.play(1)
        bump_client(self.repo, '0.2.0')
        self.patches.file('runtime.json', runtime_json('0.2.0'))
        st = self.d.invoke('client_status')
        self.assertEqual((st['ready'], st['built'], st['latest']),
                         (False, '0.1.0', '0.2.0'))
        # the new build is a new folder: its first run
        self.play(1)
        self.assertEqual(len(self.builds()), 2)
        self.assertEqual(self.stamp(), '0.2.0')
        self.assertEqual(os.listdir(self.home.sub('client', 'builds')),
                         ['0.2.0'])

    def test_a_failed_rebuild_still_plays_the_last_good_client(self):
        self.sign_in()
        self.play(1)
        bump_client(self.repo, '0.2.0')
        self.patches.file('runtime.json', runtime_json('0.2.0'))
        with open(self.src('FAIL_BUILD'), 'w', encoding='utf-8') as f:
            f.write('fail')
        self.play(2)
        self.assertEqual(len(self.builds()), 2)
        self.assertEqual(self.current(), '0.1.0')
        self.d.wait_text('#play-error', 'The client update failed', 30)


class TooNew(ClientTest):

    def test_min_launcher_too_new(self):
        self.patches.file('runtime.json',
                          runtime_json('0.3.0', min_launcher='99.0.0'))
        self.assertTrue(self.d.invoke('client_status')['launcher_too_old'])
        self.sign_in()
        self.d.wait("action === 'play'", 30)
        self.d.click('#action', 'PLAY')
        self.d.wait_text('#play-error', 'needs a newer launcher', 30)
        self.assertEqual(self.builds(), [])


class BuildFails(ClientTest):

    def extra_env(self):
        return {'FAKE_BUILD_FAIL': '1'}

    def test_a_failed_build_says_why(self):
        self.sign_in()
        self.d.wait("action === 'play'", 30)
        self.d.click('#action', 'PLAY')
        self.d.wait_text('#play-error', 'failed on purpose', 60)
        self.assertEqual(self.played(), [])


class Offline(ClientTest):
    """The client check with no runtime.json to fetch."""
    online = False

    def test_offline_uses_the_sources_own_version(self):
        self.assertIsNone(self.d.invoke('client_status')
                          ['latest'])  # no sources yet, no network
        self.sign_in()
        self.play(1)
        st = self.d.invoke('client_status')
        self.assertEqual((st['ready'], st['latest'], st['built']),
                         (True, '0.1.0', '0.1.0'))
        self.play(2)
        self.assertEqual(len(self.builds()), 1)
        self.assertFalse(
            [r for r in self.patches.requests if r['path'] == '/runtime.json'])
