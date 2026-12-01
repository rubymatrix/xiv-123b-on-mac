"""Installing the game from the player's disc image.

Small generated images (a .7z holding an .iso, a bare .iso, a .bin/.cue),
checked against a hash table the test supplies (XIV_LAUNCHER_DISC_HASHES), then
the stand-in xiv_install.py and the patches up to 1.23b.
"""

import os
import shutil
import tempfile
import time

from fixtures import (GAME, client_repo, disc_image, patch_path, references,
                      seven_zip, zipatch)
from harness import LauncherTest, installed_game, runs, server_entry
from servers import LoginServer, PatchServer

V1 = '2010.09.19.0000'
WRONG = "This doesn't look like a FINAL FANTASY XIV disc image."
DAMAGED = 'Your disc image is damaged or incomplete'


class DiscTest(LauncherTest):

    def launcher_env(self):
        self.files = tempfile.mkdtemp(prefix='xiv-e2e-disc-')
        self.addCleanup(shutil.rmtree, self.files, True)
        self.repo = client_repo(os.path.join(self.files, 'xiv-on-anything'))
        self.patches = PatchServer().start()
        self.patches.file(patch_path(GAME, V1),
                          zipatch({'ffxivgame.exe': b'MZ game'}))
        self.patches.make_manifest()
        self.image = self.make_images()
        return {
            'XIV_PATCH_SERVER': self.patches.url,
            'XIV_LAUNCHER_CLIENT_REPO': self.repo,
            'XIV_LAUNCHER_DISC_HASHES': self.table,
            **self.extra_env()
        }

    def extra_env(self):
        return {}

    def good_7z(self):
        folder = os.path.join(self.files, 'dump')
        os.makedirs(folder, exist_ok=True)
        with open(os.path.join(folder, 'Test Disc (USA).iso'), 'wb') as f:
            f.write(disc_image())
        return seven_zip(folder, os.path.join(self.files, 'Test Disc (USA).7z'))

    def make_images(self):
        image = self.good_7z()
        self.table = references(os.path.join(self.files, 'hashes.json'),
                                [(image, '7z')])
        return image

    def setUpHome(self):
        self.servers.append(self.patches)
        self.login = self.serve(LoginServer())
        self.home.write_settings({'servers': [server_entry(self.login)]})

    def install(self, image):
        self.d.wait_shown('#fr-game', timeout=30)
        self.d.answer('open', image)
        self.d.click('#choose-image')

    def installs(self):
        return runs(self.home.sub('client', 'source', 'install-runs.json'))

    def sign_in_to_patch(self):
        # The account step shows while the game installs.
        self.d.wait_shown('#account-form', timeout=90)
        self.sign_in()


class Good(DiscTest):
    """A good .7z image, and when the install is offered or skipped."""

    def test_good_7z_installs_then_patches(self):
        self.install(self.image)
        self.sign_in_to_patch()
        self.d.wait_text('#status-line', 'The game is up to date.', 90)
        picker = self.d.dialogs()[0]
        self.assertEqual(picker['kind'], 'open')
        self.assertEqual(picker['options']['filters'][0]['extensions'],
                         ['7z', 'iso', 'bin', 'cue'])
        run = self.installs()[-1]
        self.assertTrue(run['done'])
        self.assertEqual(run['disc'], ['data/data1.hdr', 'ffxivsetup.exe'])
        args = run['args']
        self.assertEqual(args[args.index('--install-dir') + 1],
                         self.home.sub('game'))
        self.assertEqual(self.home.settings()['game_dir'],
                         self.home.sub('game'))
        with open(self.home.sub('game', 'game.ver')) as f:
            self.assertEqual(f.read(), V1)
        self.assertFalse(os.path.exists(self.home.sub('cache', 'disc')))

    def test_first_run_offers_install_before_an_account(self):
        self.d.wait_shown('#fr-game', timeout=30)
        self.assertTrue(self.d.shown('#use-folder'))
        self.assertFalse(self.d.shown('#account-form'))
        self.assertFalse(self.d.shown('#home'))

    def test_existing_folder_skips_install(self):
        game = installed_game(self.home.sub('existing'))
        self.d.wait_shown('#fr-game', timeout=30)
        self.d.answer('open', game)
        self.d.click('#use-folder')
        self.d.wait_shown('#account-form', timeout=30)
        self.assertEqual(self.home.settings()['game_dir'], game)


class Mirror(DiscTest):
    """Downloading the installer from the mirror, then installing it."""

    def extra_env(self):
        with open(self.image, 'rb') as f:
            self.patches.file('ffxiv_installer.7z', f.read())
        # the connection drops once: the download picks up where it stopped
        self.patches.drop_first.add('ffxiv_installer.7z')
        return {
            'XIV_LAUNCHER_MIRROR_URL':
                self.patches.url + '/ffxiv_installer.7z'
        }

    def test_downloads_resumes_then_installs(self):
        self.d.wait_shown('#fr-game', timeout=30)
        self.d.click('#download-installer')
        self.sign_in_to_patch()
        self.d.wait_text('#status-line', 'The game is up to date.', 90)
        gets = self.patches.gets('ffxiv_installer.7z')
        self.assertGreaterEqual(len(gets), 2)
        self.assertIsNotNone(gets[-1]['range'])
        self.assertTrue(self.installs()[-1]['done'])
        self.assertFalse(
            os.path.exists(
                self.home.sub('cache', 'installer', 'ffxiv_installer.7z')))


class BareIso(DiscTest):
    """Installing from a bare .iso image."""

    def make_images(self):
        image = os.path.join(self.files, 'disc.iso')
        with open(image, 'wb') as f:
            f.write(disc_image())
        self.table = references(
            os.path.join(self.files, 'hashes.json'),
            [])  # no reference: read and checked by contents
        return image

    def test_iso_installs(self):
        self.install(self.image)
        self.sign_in_to_patch()
        self.d.wait_text('#status-line', 'The game is up to date.', 90)
        self.assertTrue(self.installs()[-1]['done'])


class BinCue(DiscTest):
    """Installing from a .bin/.cue image."""

    def make_images(self):
        iso = disc_image()
        raw = bytearray()
        for i in range(0, len(iso), 2048):
            sector = bytearray(2352)
            sector[1:11] = b'\xff' * 10
            sector[15] = 1
            sector[16:16 + 2048] = iso[i:i + 2048]
            raw += sector
        with open(os.path.join(self.files, 'disc.bin'), 'wb') as f:
            f.write(raw)
        cue = os.path.join(self.files, 'disc.cue')
        with open(cue, 'w') as f:
            f.write('FILE "disc.bin" BINARY\n  TRACK 01 MODE1/2352\n'
                    '    INDEX 01 00:00:00\n')
        self.table = references(os.path.join(self.files, 'hashes.json'), [])
        return cue

    def test_bin_cue_installs(self):
        self.install(self.image)
        self.sign_in_to_patch()
        self.d.wait_text('#status-line', 'The game is up to date.', 90)
        self.assertEqual(self.installs()[-1]['disc'],
                         ['data/data1.hdr', 'ffxivsetup.exe'])


class WrongHash(DiscTest):
    """Images that do not match the hash table."""

    def test_another_file_is_wrong(self):
        other = os.path.join(self.files, 'other.7z')
        with open(other, 'wb') as f:
            f.write(b'not a disc')
        self.install(other)
        self.d.wait_text('#setup-error', WRONG, 30)
        self.assertEqual(self.installs(), [])
        self.assertTrue(self.d.shown('#fr-game'))

    def test_same_size_other_bytes_is_damaged(self):
        bad = os.path.join(self.files, 'bad.7z')
        data = bytearray(open(self.image, 'rb').read())
        data[len(data) // 2] ^= 0xFF
        with open(bad, 'wb') as f:
            f.write(data)
        self.install(bad)
        self.d.wait_text('#setup-error', DAMAGED, 30)
        self.assertEqual(self.installs(), [])


class DamagedArchive(DiscTest):
    """A .7z image that will not unpack."""

    def make_images(self):
        good = self.good_7z()
        bad = os.path.join(self.files, 'broken.7z')
        data = bytearray(open(good, 'rb').read())
        for i in range(40, len(data) - 40, 7):
            data[i] ^= 0x5A
        with open(bad, 'wb') as f:
            f.write(data)
        # its hash is "known good", so the archive itself is what fails
        self.table = references(os.path.join(self.files, 'hashes.json'),
                                [(bad, '7z')])
        return bad

    def test_an_archive_that_will_not_unpack(self):
        self.install(self.image)
        self.d.wait_text('#setup-error', "couldn't be unpacked", 30)
        self.assertEqual(self.installs(), [])
        self.assertFalse(os.path.exists(self.home.sub('cache', 'disc')))


class Cancel(DiscTest):
    """Cancelling an install while it runs."""

    def extra_env(self):
        return {'FAKE_INSTALL_SLEEP': '30'}

    def test_cancel_while_installing(self):
        self.install(self.image)
        deadline = time.time() + 30
        while not self.installs():
            self.assertLess(time.time(), deadline, 'the install never started')
            time.sleep(0.2)
        self.d.wait_shown('#fr-cancel')
        self.d.click('#fr-cancel')
        self.d.wait_text('#setup-error', 'Cancelled.', 30)
        self.assertFalse(self.installs()[-1]['done'])
        self.assertIsNone(self.home.settings().get('game_dir'))
        self.assertTrue(self.d.shown('#fr-game'))
        self.assertFalse(os.path.exists(self.home.sub('cache', 'disc')))
