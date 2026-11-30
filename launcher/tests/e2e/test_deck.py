"""The Steam Deck parts, stubs until the Linux client builds.

Platform detection and Add to Steam.
"""

import sys
import unittest

from harness import LauncherTest


class Deck(LauncherTest):
    env = {'XIV_DECK': '1', 'SteamDeck': '1'}

    @unittest.skipUnless(sys.platform == 'darwin', 'checks the macOS answer')
    def test_not_a_deck_on_a_mac(self):
        p = self.d.invoke('platform_info')
        self.assertEqual((p['os'], p['deck']), ('macos', False))

    def test_add_to_steam_is_a_stub(self):
        with self.assertRaises(AssertionError) as e:
            self.d.invoke('add_to_steam')
        self.assertIn('Adding to Steam comes with the Linux client.',
                      str(e.exception))
