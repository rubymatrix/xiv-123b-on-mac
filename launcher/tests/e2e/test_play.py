"""Play.

The session handed to a stand-in xivboot (its arguments and environment), its
exit code, and a client or game that is missing.
"""

import os
import time

from fixtures import GAME, patch_path, zipatch
from harness import LauncherTest, fake_game, fake_xivboot, runs, server_entry
from servers import LoginServer, PatchServer

V1 = '2010.09.19.0000'


class PlayTest(LauncherTest):
    has_exe = True
    xivboot = 'fake'

    def launcher_env(self):
        self.patches = PatchServer().start()
        self.patches.file(patch_path(GAME, V1),
                          zipatch({'ffxivgame.exe': b'MZ game'}))
        self.patches.make_manifest()
        return {'XIV_PATCH_SERVER': self.patches.url, **self.extra_env()}

    def extra_env(self):
        return {}

    def setUpHome(self):
        self.servers.append(self.patches)
        self.login = self.serve(LoginServer())
        self.game = fake_game(self.tmp, game=V1, exe=self.has_exe)
        self.program, self.record = fake_xivboot(self.tmp)
        boot = self.program if self.xivboot == 'fake' else os.path.join(
            self.tmp, 'nowhere', 'xivboot')
        self.home.write_settings({
            'servers': [server_entry(self.login, lobby='lobby.test')],
            'game_dir': self.game,
            'xivboot': boot
        })

    def play(self):
        self.sign_in()
        self.d.wait_text('#status-line', 'The game is up to date.', 30)
        self.d.click('#action', 'PLAY')


class Plays(PlayTest):
    """What the client gets when the game starts."""

    def test_session_and_lobby_reach_the_client(self):
        self.play()
        self.d.wait('true', 1)
        deadline = time.time() + 20
        while not runs(self.record) and time.time() < deadline:
            time.sleep(0.2)
        run = runs(self.record)[0]
        self.assertEqual(run['args'],
                         [os.path.join(self.game, 'ffxivgame.exe'), self.game])
        self.assertEqual(run['env']['XIV_LOBBY'], 'lobby.test')
        self.assertEqual(run['env']['XIV_TICK'], '0x10000')
        # the folder the Game settings window writes
        self.assertEqual(run['env']['XIV_DOCUMENTS'],
                         self.home.sub('documents'))
        self.assertTrue(run['env']['XIV_ARGS'].startswith('sqex0002') and
                        run['env']['XIV_ARGS'].endswith('!////'))
        self.assertEqual(os.path.realpath(run['cwd']),
                         os.path.realpath(self.tmp))
        # back when the game quits, ready to play again
        self.d.wait("action === 'play' && !$('action').disabled", 20)
        with open(self.home.sub('logs', 'game.log')) as f:
            self.assertIn('fake xivboot running', f.read())


class ExitCode(PlayTest):

    def extra_env(self):
        return {'FAKE_XIVBOOT_EXIT': '3'}

    def test_a_failed_game_still_returns_to_the_launcher(self):
        self.play()
        self.d.wait("action === 'play' && !$('action').disabled", 20)
        self.assertEqual(len(runs(self.record)), 1)
        self.assertEqual(self.play_error(), '')


class MissingClient(PlayTest):
    xivboot = 'missing'

    def test_says_the_client_is_missing(self):
        self.play()
        self.d.wait_text('#play-error', 'does not exist', 20)
        self.assertEqual(runs(self.record), [])
        self.assertEqual(self.action()['label'], 'PLAY')


class MissingGame(PlayTest):
    has_exe = False

    def test_no_play_without_ffxivgame(self):
        self.sign_in()
        self.d.wait_text('#status-line', 'ffxivgame.exe is missing', 30)
        self.assertFalse(self.action()['enabled'])
