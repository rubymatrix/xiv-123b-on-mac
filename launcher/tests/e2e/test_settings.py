"""Settings.

Every row changes (by typing or the stand-in file picker), is saved in
settings.json, survives a restart, and resets.
"""

import os

from harness import LauncherTest, account_entry, fake_game, installed_game
from servers import LoginServer


class Settings(LauncherTest):
    """The settings panel: changing, saving, cancelling and resetting."""

    def setUpHome(self):
        self.login = self.serve(LoginServer())
        self.game = fake_game(self.tmp)
        # The home view, where the gear opens Settings.
        self.home.write_settings({
            'game_dir': installed_game(self.home.sub('first-game')),
            'accounts': [account_entry(self.login)],
            'selected': 'a1'
        })
        self.cache = os.path.join(self.tmp, 'patch-cache')

    def open(self):
        self.d.wait_shown('#open-settings')
        self.d.click('#open-settings')
        self.d.wait_shown('#settings')

    def save(self):
        self.d.click('#s-save')
        self.d.wait('!$("settings").open')

    def test_every_row_changes_survives_a_restart_and_resets(self):
        self.open()
        # Browse… answers with the stand-in picker
        self.d.answer('open', self.game, self.cache)
        self.d.click('[data-pick="s-game-dir"]')
        self.d.wait(f'$("s-game-dir").value === {self.game!r}')
        self.d.click('[data-pick="s-cache-dir"]')
        self.d.wait(f'$("s-cache-dir").value === {self.cache!r}')
        pickers = [d['options'] for d in self.d.dialogs()]
        self.assertEqual([p['directory'] for p in pickers], [True, True])
        self.d.fill('#s-xivboot', '/tmp/xivboot-for-test')
        self.d.fill('#s-keep', True)
        self.save()

        want = {
            'game_dir': self.game,
            'patch_cache_dir': self.cache,
            'xivboot': '/tmp/xivboot-for-test',
            'keep_patches': True
        }
        saved = self.home.settings()
        self.assertEqual({k: saved[k] for k in want}, want)
        # accounts are not the settings panel's to change
        self.assertEqual([a['id'] for a in saved['accounts']], ['a1'])

        self.d = self.app.restart()
        self.open()
        self.assertEqual(self.d.value('#s-game-dir'), self.game)
        self.assertEqual(self.d.value('#s-cache-dir'), self.cache)
        self.assertEqual(self.d.value('#s-xivboot'), '/tmp/xivboot-for-test')
        self.assertTrue(self.d.value('#s-keep'))

        # reset: every row back to empty
        for f in ('#s-game-dir', '#s-cache-dir', '#s-xivboot'):
            self.d.fill(f, '')
        self.d.fill('#s-keep', False)
        self.save()
        saved = self.home.settings()
        self.assertEqual([
            saved['game_dir'], saved['patch_cache_dir'], saved['xivboot'],
            saved['keep_patches']
        ], [None, None, None, False])
        # no game folder: back to the first run, where Settings still opens
        self.d.wait_shown('#fr-settings')

    def test_cancel_keeps_what_was_saved(self):
        self.open()
        self.d.fill('#s-xivboot', '/tmp/not-saved')
        self.d.click('#settings button[value="cancel"]', 'Cancel')
        self.d.wait('!$("settings").open')
        self.assertNotIn('xivboot',
                         {k for k, v in self.home.settings().items() if v})
