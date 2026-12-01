"""Starting the launcher.

What a fresh one shows, the servers offered for a new account, an older
launcher's remembered sign-in, and its own update check.
"""

from harness import LauncherTest, installed_game, server_entry
from servers import LoginServer, PatchServer


class Fresh(LauncherTest):
    """What a launcher with an empty home shows: the first run."""

    def test_first_run_offers_the_game_files_first(self):
        self.d.wait_shown('#fr-game')
        self.assertTrue(self.d.shown('#use-folder'))
        self.assertTrue(self.d.shown('#choose-image'))
        self.assertFalse(self.d.shown('#home'))
        self.assertFalse(self.d.shown('#account-form'))
        self.assertTrue(
            self.d.js('return $("fr-step-game").className === "on"'))

    def test_launcher_update_check_is_skipped_offline(self):
        self.assertIsNone(self.d.invoke('launcher_update'))
        self.assertFalse(self.d.shown('#launcher-update'))


class Servers(LauncherTest):
    """The servers a new account can use, and a remembered sign-in."""

    def launcher_env(self):
        self.login = LoginServer().start()
        self.patches = PatchServer().start()
        self.patches.make_manifest(
            [server_entry(self.login, name='Listed server')])
        return {'XIV_PATCH_SERVER': self.patches.url}

    def tearDown(self):
        self.login.stop()
        self.patches.stop()


class NewAccount(Servers):
    """A new account picks from the listed and the user's own servers."""

    def setUpHome(self):
        self.home.write_settings({
            'servers': [server_entry(self.login, name='My server')],
            'game_dir': installed_game(self.home.sub('game'))
        })

    def test_listed_and_own_servers_are_offered(self):
        self.d.wait_shown('#account-form')
        self.d.wait('$("acct-servers").querySelectorAll("input").length === 3')
        names = self.d.js('return [...$("acct-servers").querySelectorAll('
                          '"input")].map((i) => i.value)')
        self.assertEqual(names, ['Listed server', 'My server', '__other'])
        self.assertTrue(self.d.js('return $("fr-step-game").className === '
                                  '"done" && $("fr-step-account").className '
                                  '=== "on"'))
        # the manifest was read: the patch server was asked for it
        self.assertTrue(self.patches.gets('manifest.json'))


class Remembered(Servers):
    """An older launcher's remembered account name becomes an account."""

    def setUpHome(self):
        self.home.write_settings({
            'servers': [],
            'last_server': 'Listed server',
            'last_user': 'tester',
            'game_dir': installed_game(self.home.sub('game'))
        })

    def test_becomes_an_account(self):
        self.d.wait_shown('#signin-form', timeout=30)
        self.assertEqual(self.d.text('#pill-name'), 'tester')
        self.assertEqual(self.d.text('#pill-server'), 'Listed server')
        saved = self.home.settings()
        self.assertNotIn('last_user', saved)
        self.assertEqual([(a['user'], a['server']['name'])
                          for a in saved['accounts']],
                         [('tester', 'Listed server')])
