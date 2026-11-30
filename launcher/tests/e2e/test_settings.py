"""Settings.

Every row changes (by typing or the stand-in file picker), is saved in
settings.json, survives a restart, and resets.
"""

import os

from harness import LauncherTest, fake_game, server_entry
from servers import LoginServer


class Settings(LauncherTest):
    """The settings panel: changing, saving, cancelling and resetting."""

    def setUpHome(self):
        self.login = self.serve(LoginServer())
        self.home.write_settings(
            {'servers': [server_entry(self.login, name='Old server')]})
        self.game = fake_game(self.tmp)
        self.cache = os.path.join(self.tmp, 'patch-cache')

    def open(self):
        self.d.wait_shown('#open-settings')
        self.d.click('#open-settings')
        self.d.wait_shown('#settings')

    def save(self):
        self.d.click('#s-save')
        self.d.wait('!$("settings").open')

    def rows(self):
        return self.d.js(
            'return [...$("s-servers").querySelectorAll("fieldset")]'
            '.map((f) => Object.fromEntries([...f.querySelectorAll("input")]'
            '.map((i) => [i.dataset.k, i.value])))')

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
        self.d.click('#s-servers .remove')
        self.d.click('#s-add-server')
        for k, v in (('name', 'New server'), ('lobby_host', 'lobby.test'),
                     ('login_url', 'http://127.0.0.1:1/login/')):
            self.d.fill(f'#s-servers fieldset:last-child input[data-k="{k}"]',
                        v)
        self.save()

        want = {
            'game_dir': self.game,
            'patch_cache_dir': self.cache,
            'xivboot': '/tmp/xivboot-for-test',
            'keep_patches': True
        }
        saved = self.home.settings()
        self.assertEqual({k: saved[k] for k in want}, want)
        self.assertEqual([s['name'] for s in saved['servers']], ['New server'])
        self.assertNotIn('signup_url',
                         saved['servers'][0])  # left empty in the row
        self.assertEqual(
            self.d.js('return [...$("server").options].map((o) => o.value)'),
            ['New server'])

        self.d = self.app.restart()
        self.open()
        self.assertEqual(self.d.value('#s-game-dir'), self.game)
        self.assertEqual(self.d.value('#s-cache-dir'), self.cache)
        self.assertEqual(self.d.value('#s-xivboot'), '/tmp/xivboot-for-test')
        self.assertTrue(self.d.value('#s-keep'))
        self.assertEqual(self.rows()[0]['name'], 'New server')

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

    def test_cancel_keeps_what_was_saved(self):
        self.open()
        self.d.fill('#s-xivboot', '/tmp/not-saved')
        self.d.click('#settings button[value="cancel"]', 'Cancel')
        self.d.wait('!$("settings").open')
        self.assertNotIn('xivboot',
                         {k for k, v in self.home.settings().items() if v})

    def test_lobby_host_too_long(self):
        self.open()
        self.d.fill('#s-servers fieldset input[data-k="lobby_host"]',
                    'x' * 30)  # maxlength stops typing, not a script
        self.d.click('#s-save')
        self.d.wait_text('#settings-error', 'at most 19 characters')
        self.assertTrue(self.d.js('return $("settings").open'))

    def test_a_server_row_missing_fields_is_dropped(self):
        self.open()
        self.d.click('#s-add-server')
        self.d.fill('#s-servers fieldset:last-child input[data-k="name"]',
                    'Half a server')
        self.save()
        self.assertEqual([s['name'] for s in self.home.settings()['servers']],
                         ['Old server'])
