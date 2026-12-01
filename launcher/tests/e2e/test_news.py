"""News from the patch server's news.json.

Banners, headlines, links (only web links leave, to the browser), and no news
or none to be had.
"""

import json
import unittest

from harness import LauncherTest, account_entry, installed_game
from servers import PatchServer, closed_url


@unittest.skip('news is shelved: SHOW_NEWS in ui/app.js')
class NewsTest(LauncherTest):
    news = None

    def launcher_env(self):
        self.patches = PatchServer().start()
        self.patches.make_manifest()
        if self.news is not None:
            self.patches.file('news.json', json.dumps(self.news))
        self.patches.file('news/one.png', b'\x89PNG\r\n\x1a\n')
        return {'XIV_PATCH_SERVER': self.patches.url}

    def setUpHome(self):
        self.servers.append(self.patches)
        # The news shows on the home view: an installed game and an account.
        self.home.write_settings({
            'game_dir': installed_game(self.home.sub('game')),
            'accounts': [account_entry(closed_url())],
            'selected': 'a1'
        })


class Shown(NewsTest):
    """News that is there: banners, headlines and links."""
    news = {
        'banners': [{
            'image': 'news/one.png',
            'title': 'Maintenance',
            'link': 'https://example.com/maint'
        }, {
            'image': 'news/one.png',
            'title': 'Event'
        }],
        'items': [{
            'date': '2026-11-01',
            'category': 'Update',
            'title': 'Patch notes',
            'link': 'https://example.com/notes'
        }, {
            'date': '2026-10-01',
            'title': 'Not a web link',
            'link': 'ffxiv://elsewhere'
        }]
    }

    def test_banners_headlines_and_links(self):
        self.d.wait_shown('#carousel')
        self.assertEqual(self.d.js('return $("slides").children.length'), 2)
        self.assertEqual(
            self.d.js('return $("slides").querySelector("img").src'),
            self.patches.url + '/news/one.png')
        self.assertTrue(self.d.shown('#next'))
        lines = self.d.js(
            'return [...$("headlines").children].map((li) => '
            'li.innerText.replace(/\\s+/g, " ").trim())')
        self.assertEqual(
            lines,
            ['2026-11-01 [Update]Patch notes', '2026-10-01 Not a web link'])
        self.d.click('#headlines li', 'Patch notes')
        self.d.click('#headlines li', 'Not a web link')
        self.d.click('#slides .slide.on')
        urls = [d['text'] for d in self.d.dialogs() if d['kind'] == 'url']
        self.assertEqual(
            urls, ['https://example.com/notes', 'https://example.com/maint'])
        self.assertFalse(self.d.shown('#news-empty'))
        # the next banner
        self.d.click('#next')
        self.assertEqual(
            self.d.js('return [...$("slides").children]'
                      '.findIndex((s) => s.classList.contains("on"))'), 1)


class Empty(NewsTest):
    news = {}

    def test_no_news_yet(self):
        self.d.wait_text('#news-empty', 'No news yet.')
        self.assertFalse(self.d.shown('#carousel'))


class Missing(NewsTest):

    def test_no_news_file(self):
        self.d.wait_text('#news-empty', 'News is unavailable right now.')
