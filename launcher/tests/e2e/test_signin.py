"""Signing in to a server's account pages (a local stand-in for meteor-web).

Also creating an account, a server that is down, and signing out.
"""

from harness import LauncherTest, installed_game, server_entry
from servers import LoginServer, closed_url


class SignIn(LauncherTest):
    """Signing in, signing up and signing out."""

    def setUpHome(self):
        self.login = self.serve(LoginServer({'tester': 'secret'}))
        self.home.write_settings({
            'servers': [
                server_entry(self.login),
                server_entry(closed_url(), name='Down server')
            ],
            'game_dir': installed_game(self.home.sub('game'))
        })

    def test_good_password(self):
        self.sign_in('tester', 'secret')
        self.assertIn('Test server', self.d.text('#account-line'))
        form = self.login.requests[-1]['form']
        self.assertEqual((form['username'], form['password'], form['login']),
                         ('tester', 'secret', '1'))
        self.assertEqual(self.home.settings()['last_server'], 'Test server')
        self.assertIsNone(self.home.settings().get('last_user'))
        # the server can't be changed while signed in
        self.assertTrue(self.d.js('return $("server").disabled'))

    def test_remember_survives_a_restart(self):
        self.sign_in('tester', 'secret', remember=True)
        self.assertEqual(self.home.settings()['last_user'], 'tester')
        self.d = self.app.restart()
        self.d.wait_shown('#signin-form')
        self.assertEqual(self.d.value('#user'), 'tester')
        self.assertTrue(self.d.value('#remember'))

    def test_wrong_password(self):
        self.sign_in('tester', 'nope', wait=False)
        self.d.wait_text('#signin-error', 'Wrong username or password.')
        self.assertTrue(self.d.shown('#signin-form'))
        self.assertFalse(self.d.shown('#ready'))

    def test_empty_fields(self):
        self.sign_in('', '', wait=False)
        self.d.wait_text('#signin-error',
                         'Enter your account name and password.')
        self.assertEqual(self.login.requests, [])

    def test_server_down(self):
        self.d.fill('#server', 'Down server')
        self.sign_in('tester', 'secret', wait=False)
        self.d.wait_text('#signin-error',
                         'Could not reach the server',
                         timeout=30)

    def test_sign_up(self):
        self.d.wait_shown('#signin-form')
        self.d.click('#to-signup')
        self.d.wait_shown('#signup-form')
        self.d.fill('#su-user', 'newbie')
        self.d.fill('#su-password', 'pw1')
        self.d.fill('#su-repeat', 'pw2')
        self.d.fill('#su-email', 'newbie@localhost')
        self.d.click('#signup')
        self.d.wait_text('#signup-error', 'don’t match')
        self.assertEqual(self.login.requests, [])
        self.d.fill('#su-repeat', 'pw1')
        self.d.click('#signup')
        self.d.wait_shown('#ready', timeout=30)
        self.assertEqual(self.login.users['newbie'], 'pw1')
        form = self.login.requests[-1]['form']
        self.assertEqual((form['email'], form['createUser']),
                         ('newbie@localhost', '1'))
        self.assertEqual(self.home.settings()['last_user'], 'newbie')

    def test_sign_up_name_taken(self):
        self.d.wait_shown('#signin-form')
        self.d.click('#to-signup')
        for f, v in (('#su-user', 'tester'), ('#su-password', 'x'),
                     ('#su-repeat', 'x')):
            self.d.fill(f, v)
        self.d.click('#signup')
        self.d.wait_text('#signup-error', 'That account name is taken.')
        self.d.click('#to-signin')
        self.d.wait_shown('#signin-form')

    def test_sign_out(self):
        self.sign_in('tester', 'secret')
        self.d.click('#sign-out')
        self.d.wait_shown('#signin-form')
        self.assertFalse(self.d.js('return $("server").disabled'))
        self.assertIsNone(
            self.d.invoke('get_status', {'refresh': False})['signed_in'])
