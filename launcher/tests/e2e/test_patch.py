"""Patching from a local patch server.

Tiny ZiPatch files, a manifest made by the launcher's own make-manifest,
downloads cut off and resumed, Cancel and carrying on later.
"""

import os

from fixtures import BOOT, GAME, patch_path, zipatch
from harness import LauncherTest, fake_game, server_entry
from servers import LoginServer, PatchServer

V0, V1, B1, V2 = ('2010.09.18.0000', '2010.09.19.0000', '2010.09.19.0001',
                  '2012.09.19.0001')


class PatchTest(LauncherTest):
    game_version = V0
    keep = False

    def launcher_env(self):
        self.patches = PatchServer().start()
        self.patches.file(
            patch_path(GAME, V1),
            zipatch({
                'ffxivgame.exe': b'MZ game v1',
                'data/a.dat': b'a' * 5000
            },
                    dirs=['data']))
        self.patches.file(patch_path(BOOT, B1),
                          zipatch({'ffxivboot.exe': b'MZ boot v1'}))
        self.patches.file(
            patch_path(GAME, V2),
            zipatch({'data/b.dat': b'b' * 3000},
                    deletes=['data/a.dat'],
                    pad=self.pad()))
        self.manifest = self.patches.make_manifest()
        return {'XIV_PATCH_SERVER': self.patches.url}

    def pad(self):
        return 0

    def setUpHome(self):
        self.login = self.serve(LoginServer())
        self.servers.append(self.patches)
        self.game = fake_game(
            self.tmp,
            game=self.game_version,
            boot=self.game_version if self.game_version != V2 else B1,
            exe=self.game_version != V0)
        self.home.write_settings({
            'servers': [server_entry(self.login)],
            'game_dir': self.game,
            'keep_patches': self.keep
        })

    def read(self, name):
        with open(os.path.join(self.game, name), 'rb') as f:
            return f.read()

    def wait_up_to_date(self, timeout=60):
        self.d.wait_text('#status-line', 'The game is up to date.', timeout)


class UpToDate(PatchTest):
    game_version = V2

    def test_nothing_to_do(self):
        self.sign_in()
        self.wait_up_to_date()
        self.assertEqual(self.action()['label'], 'PLAY')
        self.assertFalse(
            [r for r in self.patches.requests if r['path'].endswith('.patch')])


class Applies(PatchTest):
    """The manifest, and patches applied up to the latest version."""

    def test_manifest_from_make_manifest(self):
        self.assertEqual(self.manifest['game_version'], V2)
        self.assertEqual(self.manifest['boot_version'], B1)
        self.assertEqual([p['version'] for p in self.manifest['patches']],
                         [V1, B1, V2])

    def test_update_required_then_applied(self):
        self.sign_in()  # signing in starts the update by itself
        self.wait_up_to_date()
        self.assertEqual(self.read('game.ver'), V2.encode())
        self.assertEqual(self.read('boot.ver'), B1.encode())
        self.assertEqual(self.read('ffxivgame.exe'), b'MZ game v1')
        self.assertEqual(self.read('ffxivboot.exe'), b'MZ boot v1')
        self.assertEqual(self.read('data/b.dat'), b'b' * 3000)
        self.assertFalse(
            os.path.exists(os.path.join(self.game, 'data', 'a.dat')))
        self.assertEqual(self.action(), {
            'kind': 'play',
            'label': 'PLAY',
            'enabled': True
        })
        # patches are removed once applied
        cache = self.home.sub('cache', 'patches', GAME, 'patch')
        self.assertEqual([f for f in os.listdir(cache) if f.endswith('.patch')]
                         if os.path.isdir(cache) else [], [])


class KeepsPatches(PatchTest):
    keep = True

    def test_keep_patches_leaves_them_in_the_cache(self):
        self.sign_in()
        self.wait_up_to_date()
        cache = self.home.sub('cache', 'patches', GAME, 'patch')
        self.assertEqual(sorted(os.listdir(cache)),
                         [f'D{V1}.patch', f'D{V2}.patch'])


class Dropped(PatchTest):

    def test_a_dropped_download_resumes(self):
        self.patches.drop_first.add(patch_path(GAME, V2))
        self.sign_in()
        self.wait_up_to_date(timeout=90)
        gets = self.patches.gets(patch_path(GAME, V2))
        self.assertEqual(len(gets), 2)
        self.assertIsNone(gets[0]['range'])
        self.assertTrue(gets[1]['range'].startswith('bytes='))
        self.assertEqual(self.read('game.ver'), V2.encode())


class Damaged(PatchTest):
    """A patch that does not match the manifest."""

    def test_a_patch_that_does_not_match_the_manifest_stops(self):
        # same size, other bytes, after the manifest was made
        good = os.path.getsize(
            os.path.join(self.patches.root, patch_path(GAME, V2)))
        path = self.patches.file(
            patch_path(GAME, V2),
            zipatch({'data/b.dat': b'c' * 3000}, deletes=['data/a.dat']))
        self.assertEqual(os.path.getsize(path), good)
        self.sign_in()
        self.d.wait_text('#play-error', 'corrupted in transit', timeout=60)
        self.assertEqual(self.read('game.ver'), V1.encode())
        self.assertEqual(self.action()['label'], 'UPDATE')


class CancelAndResume(PatchTest):
    """Cancelling a patch download and carrying on later."""

    def pad(self):
        return 3 << 20

    def test_cancel_then_carry_on(self):
        self.patches.slow[patch_path(GAME,
                                     V2)] = 0.1  # about 5 s for the last patch
        self.sign_in()
        # the first two patches are in; the last one is coming
        self.d.wait('status && true', 5)
        self.d.wait_text('#status-line', f'Downloading D{V2}.patch', timeout=30)
        self.d.click('#action', 'CANCEL')
        self.d.wait_text('#play-error', 'Update cancelled.', timeout=30)
        self.assertEqual(self.read('game.ver'), V1.encode())
        self.assertEqual(self.read('boot.ver'), B1.encode())
        self.d.wait("action === 'update'")
        part = self.home.sub('cache', 'patches', GAME, 'patch',
                             f'D{V2}.patch.part')
        self.assertTrue(os.path.getsize(part) > 0)

        self.patches.slow.clear()
        self.d.click('#action', 'UPDATE')
        self.wait_up_to_date()
        self.assertEqual(len(self.patches.gets(patch_path(GAME, V1))),
                         1)  # not fetched again
        last = self.patches.gets(patch_path(GAME, V2))[-1]
        self.assertTrue(last['range'] and last['range'].startswith('bytes='))
        self.assertEqual(self.read('game.ver'), V2.encode())
