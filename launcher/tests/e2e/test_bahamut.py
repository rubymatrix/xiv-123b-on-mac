"""Accounts on a BahamutXIV server: its JSON account API, not web pages.

Signing in and up, its error codes, a rate limit, finding it from a typed
address, signing out on the server, and the session check before Play.
"""

import time

from harness import LauncherTest, fake_game, fake_xivboot, runs
from servers import BahamutServer


def bahamut_entry(server, name='Bahamut test'):
    """A Bahamut server as settings.json lists it."""
    return {
        'name': name,
        'auth': 'bahamut',
        'login_url': server.base,
        'lobby_host': '127.0.0.1'
    }


class BahamutTest(LauncherTest):
    """A launcher with an installed game and a local Bahamut stand-in."""

    def setUpHome(self):
        self.api = self.serve(BahamutServer())
        self.game = fake_game(self.tmp)
        self.program, self.record = fake_xivboot(self.tmp)
        self.home.write_settings({
            'servers': [bahamut_entry(self.api)],
            'game_dir': self.game,
            'xivboot': self.program
        })

    def accounts(self):
        return self.home.settings().get('accounts', [])

    def posts(self, path):
        return [
            r for r in self.api.requests
            if r['method'] == 'POST' and r['path'] == '/api/v1/' + path
        ]


class Accounts(BahamutTest):
    """Adding a Bahamut account through the account form."""

    def test_sign_in_sends_json_and_saves_the_account(self):
        self.d.wait_text('#acct-servers', 'BahamutXIV')
        self.sign_in('tester', 'secret12', server='Bahamut test')
        self.assertEqual(self.posts('sessions')[-1]['body'], {
            'username': 'tester',
            'password': 'secret12'
        })
        [a] = self.accounts()
        self.assertEqual((a['server']['auth'], a['server']['login_url']),
                         ('bahamut', self.api.base))

    def test_wrong_password(self):
        self.sign_in('tester', 'nope', wait=False, server='Bahamut test')
        self.d.wait_text('#acct-error', 'Wrong account name or password.')
        self.assertEqual(self.accounts(), [])

    def test_sign_up_has_no_email_and_signs_in_after(self):
        self.d.wait_shown('#account-form')
        self.d.click('#acct-servers input[value="Bahamut test"]')
        self.d.click('#acct-to-signup')
        self.d.wait_shown('#acct-signup-fields')
        self.assertFalse(self.d.shown('#acct-email'))
        for f, v in (('#acct-user', 'newbie'), ('#acct-password', 'longenough'),
                     ('#acct-repeat', 'longenough')):
            self.d.fill(f, v)
        self.d.click('#acct-save')
        self.d.wait_shown('#ready', timeout=30)
        self.assertEqual(self.api.users['newbie'], 'longenough')
        self.assertEqual(self.posts('accounts')[-1]['body'], {
            'username': 'newbie',
            'password': 'longenough'
        })
        self.assertEqual(self.posts('sessions')[-1]['body']['username'],
                         'newbie')

    def test_sign_up_checks_lengths_before_sending(self):
        self.d.wait_shown('#account-form')
        self.d.click('#acct-servers input[value="Bahamut test"]')
        self.d.click('#acct-to-signup')
        for f, v in (('#acct-user', 'newbie'), ('#acct-password', 'short'),
                     ('#acct-repeat', 'short')):
            self.d.fill(f, v)
        self.d.click('#acct-save')
        self.d.wait_text('#acct-error', '8 to 128 characters')
        self.assertEqual(self.api.requests, [])

    def test_rate_limit_waits_out_retry_after(self):
        self.api.rate_limited = 3
        self.sign_in('tester', 'secret12', wait=False, server='Bahamut test')
        self.d.wait_text('#acct-error', 'Try again in 3 seconds.')
        self.d.wait('$("acct-save").disabled && '
                    '$("acct-save").textContent.startsWith("WAIT")')
        self.d.wait('!$("acct-save").disabled', timeout=10)
        self.d.click('#acct-save')
        self.d.wait_shown('#ready', timeout=30)

    def test_found_by_its_address(self):
        self.d.wait_shown('#account-form')
        self.d.click('#acct-servers input[value="__other"]')
        port = self.api.url.rsplit(':', 1)[1]
        self.d.fill('#acct-address', f'127.0.0.1:{port}')
        self.d.fill('#acct-user', 'tester')
        self.d.fill('#acct-password', 'secret12')
        self.d.click('#acct-save')
        self.d.wait_shown('#ready', timeout=30)
        [a] = self.accounts()
        self.assertEqual((a['server']['auth'], a['server']['login_url']),
                         ('bahamut', f'http://127.0.0.1:{port}/api/v1'))

    def test_sign_out_ends_the_session_on_the_server(self):
        self.sign_in('tester', 'secret12', server='Bahamut test')
        self.assertEqual(len(self.api.sessions), 1)
        self.d.click('#sign-out')
        self.d.wait_shown('#signin-form')
        self.assertEqual(self.api.sessions, {})
        self.assertEqual(self.api.requests[-1]['method'], 'DELETE')


class Play(BahamutTest):
    """The session check right before Play."""

    def play(self):
        self.d.wait("action === 'play' && !$('action').disabled", 30)
        self.d.click('#action', 'PLAY')

    def test_checks_the_session_then_plays(self):
        self.sign_in('tester', 'secret12', server='Bahamut test')
        self.play()
        self.wait_for_run(1)
        check = [r for r in self.api.requests if r['method'] == 'GET'][-1]
        self.assertEqual(check['auth'],
                         'Bearer ' + next(iter(self.api.sessions)))
        self.assertEqual(len(self.posts('sessions')), 1)

    def test_an_ended_session_signs_in_again_with_the_saved_password(self):
        self.sign_in('tester', 'secret12', remember=True,
                     server='Bahamut test')
        self.api.end_sessions()
        self.play()
        self.wait_for_run(1)
        self.assertEqual(len(self.posts('sessions')), 2)

    def test_an_ended_session_without_a_saved_password_asks(self):
        self.sign_in('tester', 'secret12', server='Bahamut test')
        self.api.end_sessions()
        self.play()
        self.d.wait_text('#play-error', 'Your session ended. Sign in again.',
                         30)
        self.assertEqual(runs(self.record), [])

    def wait_for_run(self, n):
        deadline = time.time() + 60
        while len(runs(self.record)) < n:
            if time.time() > deadline:
                raise AssertionError('the client did not start: ' +
                                     self.play_error())
            time.sleep(0.2)
