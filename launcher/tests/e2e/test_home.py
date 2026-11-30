"""Starting the launcher.

What a fresh one shows, the server list, a remembered account, and its own
update check.
"""

from harness import LauncherTest, installed_game, server_entry
from servers import LoginServer, PatchServer


class Fresh(LauncherTest):
    """What a launcher with an empty home shows."""

    def test_first_run_offers_install_with_the_default_server(self):
        self.d.wait("action === 'install'")
        self.assertFalse(self.d.shown('#signin-form'))
        self.assertTrue(self.d.shown('#use-folder'))
        self.assertFalse(self.d.js('return $("server").disabled'))
        names = self.d.js('return [...$("server").options].map((o) => o.value)')
        self.assertEqual(names, ['Local Project Meteor'])

    def test_offline_news_says_unavailable(self):
        self.d.wait_text('#news-empty', 'News is unavailable right now.')
        self.assertFalse(self.d.shown('#carousel'))

    def test_launcher_update_check_is_skipped_offline(self):
        self.assertIsNone(self.d.invoke('launcher_update'))
        self.assertFalse(self.d.shown('#launcher-update'))


class Servers(LauncherTest):
    """The server list and the remembered account."""

    def launcher_env(self):
        self.login = LoginServer().start()
        self.patches = PatchServer().start()
        self.patches.make_manifest(
            [server_entry(self.login, name='Listed server')])
        return {'XIV_PATCH_SERVER': self.patches.url}

    def setUpHome(self):
        self.home.write_settings({
            'servers': [server_entry(self.login, name='My server')],
            'last_server': 'My server',
            'last_user': 'tester',
            'game_dir': installed_game(self.home.sub('game'))
        })

    def tearDown(self):
        self.login.stop()
        self.patches.stop()

    def test_listed_and_own_servers_and_remembered_account(self):
        self.d.wait('$("server").options.length === 2')
        names = self.d.js('return [...$("server").options].map((o) => o.value)')
        self.assertEqual(names, ['Listed server', 'My server'])
        self.assertEqual(self.d.value('#server'), 'My server')
        self.assertEqual(self.d.value('#user'), 'tester')
        self.assertTrue(self.d.value('#remember'))
        # the manifest was read: the patch server was asked for it
        self.assertTrue(self.patches.gets('manifest.json'))
