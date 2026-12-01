"""Accounts: adding one (which signs in to its server), saved passwords,
creating an account on the server, switching, editing and removing.

The server is a local stand-in for meteor-web's sign-in and sign-up pages.
"""

import json
import os

from harness import LauncherTest, installed_game, server_entry
from servers import LoginServer, closed_url


class Accounts(LauncherTest):
    """The account form, the switcher and the account panel."""

    def setUpHome(self):
        self.login = self.serve(LoginServer({'tester': 'secret',
                                             'alt': 'other'}))
        self.home.write_settings({
            'servers': [
                server_entry(self.login),
                server_entry(closed_url(), name='Down server')
            ],
            'game_dir': installed_game(self.home.sub('game'))
        })

    def saved_passwords(self):
        path = self.home.sub('secrets.json')
        if not os.path.exists(path):
            return {}
        with open(path, encoding='utf-8') as f:
            return json.load(f)

    def accounts(self):
        return self.home.settings().get('accounts', [])

    def test_adding_signs_in_and_saves_the_account(self):
        self.sign_in('tester', 'secret')
        form = self.login.requests[-1]['form']
        self.assertEqual((form['username'], form['password'], form['login']),
                         ('tester', 'secret', '1'))
        [a] = self.accounts()
        self.assertEqual((a['user'], a['label'], a['server']['name']),
                         ('tester', 'tester', 'Test server'))
        self.assertFalse(a['save_password'])
        self.assertEqual(self.saved_passwords(), {})
        self.assertEqual(self.d.text('#pill-name'), 'tester')
        st = self.d.invoke('get_status', {'refresh': False})
        self.assertEqual(st['signed_in'], a['id'])

    def test_a_saved_password_signs_in_after_a_restart(self):
        self.sign_in('tester', 'secret', remember=True)
        [a] = self.accounts()
        self.assertTrue(a['save_password'])
        self.assertEqual(self.saved_passwords(), {a['id']: 'secret'})
        before = len(self.login.requests)
        self.d = self.app.restart()
        self.d.wait_shown('#ready', timeout=30)
        self.d.wait('$("pill-dot").classList.contains("ok")')
        self.assertEqual(len(self.login.requests), before + 1)

    def test_without_a_saved_password_asks_after_a_restart(self):
        self.sign_in('tester', 'secret')
        self.d = self.app.restart()
        self.d.wait_shown('#signin-form', timeout=30)
        self.d.fill('#password', 'secret')
        self.d.fill('#remember', True)
        self.d.click('#signin')
        self.d.wait_shown('#ready', timeout=30)
        [a] = self.accounts()
        self.assertTrue(a['save_password'])
        self.assertEqual(self.saved_passwords(), {a['id']: 'secret'})

    def test_wrong_password_saves_nothing(self):
        self.sign_in('tester', 'nope', wait=False)
        self.d.wait_text('#acct-error', 'Wrong username or password.')
        # shown as a toast, with the way to the log
        self.d.wait_text('#toasts', 'Wrong username or password.')
        self.assertTrue(self.d.shown('#toasts .toast', 'Open the log'))
        self.assertTrue(self.d.shown('#account-form'))
        self.assertEqual(self.accounts(), [])

    def test_empty_fields(self):
        self.sign_in('', '', wait=False)
        self.d.wait_text('#acct-error', 'Enter your account name and password.')
        self.assertEqual(self.login.requests, [])

    def test_server_down(self):
        self.sign_in('tester', 'secret', wait=False, server='Down server')
        self.d.wait_text('#acct-error', 'Could not reach the server',
                         timeout=30)
        self.assertEqual(self.accounts(), [])

    def test_another_server_by_address(self):
        self.d.wait_shown('#account-form')
        self.d.click('#acct-servers input[value="__other"]')
        port = self.login.url.rsplit(':', 1)[1]
        self.d.fill('#acct-address', f'127.0.0.1:{port}')
        self.d.fill('#acct-user', 'tester')
        self.d.fill('#acct-password', 'secret')
        self.d.click('#acct-save')
        # Meteor's web server signs in at account/content/ffxivlogin
        self.d.wait_text('#acct-error', 'failed', timeout=30)
        self.assertEqual(self.login.requests[-1]['path'],
                         '/account/content/ffxivlogin')
        # the addresses typed by hand win
        self.d.click('#acct-manual summary')
        self.d.fill('#acct-login-url', self.login.url + '/login/')
        self.d.click('#acct-save')
        self.d.wait_shown('#ready', timeout=30)
        [a] = self.accounts()
        self.assertEqual((a['server']['name'], a['server']['lobby_host']),
                         ('127.0.0.1', '127.0.0.1'))

    def test_sign_up(self):
        self.d.wait_shown('#account-form')
        self.d.click('#acct-to-signup')
        self.d.wait_shown('#acct-signup-fields')
        self.d.fill('#acct-user', 'newbie')
        self.d.fill('#acct-password', 'pw1')
        self.d.fill('#acct-repeat', 'pw2')
        self.d.fill('#acct-email', 'newbie@localhost')
        self.d.click('#acct-save')
        self.d.wait_text('#acct-error', 'don’t match')
        self.assertEqual(self.login.requests, [])
        self.d.fill('#acct-repeat', 'pw1')
        self.d.click('#acct-save')
        self.d.wait_shown('#ready', timeout=30)
        self.assertEqual(self.login.users['newbie'], 'pw1')
        form = self.login.requests[-1]['form']
        self.assertEqual((form['email'], form['createUser']),
                         ('newbie@localhost', '1'))
        self.assertEqual([a['user'] for a in self.accounts()], ['newbie'])

    def test_sign_up_name_taken(self):
        self.d.wait_shown('#account-form')
        self.d.click('#acct-to-signup')
        for f, v in (('#acct-user', 'tester'), ('#acct-password', 'x'),
                     ('#acct-repeat', 'x')):
            self.d.fill(f, v)
        self.d.click('#acct-save')
        self.d.wait_text('#acct-error', 'That account name is taken.')
        self.d.click('#acct-to-signup')
        self.d.wait('$("acct-signup-fields").hidden')

    def test_sign_out_then_in_again(self):
        self.sign_in('tester', 'secret', remember=True)
        self.d.click('#sign-out')
        # signed out on purpose: the saved password waits for Log in
        self.d.wait_shown('#signin-form')
        self.assertIsNone(
            self.d.invoke('get_status', {'refresh': False})['signed_in'])
        self.d.fill('#password', 'secret')
        self.d.click('#signin')
        self.d.wait_shown('#ready', timeout=30)

    def add_second(self):
        self.d.click('#account-pill')
        self.d.wait_shown('#account-menu')
        self.d.click('#menu-add')
        self.d.wait_shown('#account-dlg #account-form')
        self.sign_in('alt', 'other')
        self.d.wait('!$("account-dlg").open')

    def test_switching_accounts(self):
        self.sign_in('tester', 'secret')
        self.add_second()
        self.assertEqual(self.d.text('#pill-name'), 'alt')
        first, second = self.accounts()
        self.assertEqual(self.home.settings()['selected'], second['id'])
        self.d.click('#account-pill')
        first_id = first['id']
        self.d.click(f'#menu-list .menu-row[data-id="{first_id}"]')
        self.d.wait('$("pill-name").textContent === "tester"')
        # each account signs in for itself
        self.d.wait_shown('#signin-form')
        self.assertEqual(self.home.settings()['selected'], first['id'])

    def test_rename_and_remove(self):
        self.sign_in('tester', 'secret', remember=True)
        self.d.click('#edit-account')
        self.d.wait_shown('#edit-dlg')
        self.d.fill('#e-label', 'Main')
        self.d.fill('#e-keep', False)
        self.d.click('#e-save')
        self.d.wait('!$("edit-dlg").open')
        self.assertEqual(self.d.text('#pill-name'), 'Main')
        [a] = self.accounts()
        self.assertEqual(a['label'], 'Main')
        self.assertFalse(a['save_password'])
        self.assertEqual(self.saved_passwords(), {})

        self.d.click('#edit-account')
        self.d.click('#e-remove')
        # with no account left, the first run asks for one
        self.d.wait_shown('#fr-account #account-form')
        self.assertEqual(self.accounts(), [])
        self.assertEqual(self.d.dialogs()[-1]['kind'], 'ask')
