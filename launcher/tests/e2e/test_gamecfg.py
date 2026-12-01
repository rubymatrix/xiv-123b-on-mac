"""Game settings: config.sys and config.pad, what ffxivconfig.exe edits.

Written where the client reads them (the launcher's documents folder in a
test), read back, kept apart from bytes the launcher does not know, and
refused when ffxivconfig would refuse them.
"""

import os
import struct

from harness import LauncherTest, account_entry, installed_game
from servers import LoginServer


class GameSettings(LauncherTest):
    """The Game settings window, from Settings."""

    def setUpHome(self):
        self.login = self.serve(LoginServer())
        self.home.write_settings({
            'game_dir': installed_game(self.home.sub('game')),
            'accounts': [account_entry(self.login)],
            'selected': 'a1'
        })
        self.folder = self.home.sub('documents', 'My Games',
                                    'FINAL FANTASY XIV')

    def open(self):
        self.d.wait_shown('#open-settings')
        self.d.click('#open-settings')
        self.d.wait_shown('#settings')
        self.d.click('#g-tabs [data-tab="video"]')
        self.d.wait_shown('#g-size')

    def field(self, key):
        return f'#gamecfg [data-key="{key}"]'

    def sys_fields(self):
        with open(os.path.join(self.folder, 'config.sys'), 'rb') as f:
            data = f.read()
        return data, struct.unpack_from('<24I', data)

    def test_saves_every_page_and_reads_it_back(self):
        self.open()
        self.d.wait_text('#g-status', 'Not saved yet')
        self.d.fill('#g-size', '3440x1440')
        self.d.fill(self.field('fullscreen'), '1')
        self.d.click('#g-tabs [data-tab="graphics"]')
        self.d.fill(self.field('general_quality'), '9')
        self.d.fill(self.field('shadow'), '4')
        self.d.fill(self.field('fps_limit'), '1')
        self.d.fill(self.field('ambient_occlusion'), True)
        self.d.fill(self.field('hardware_cursor'), False)
        self.d.fill(self.field('screenshot_dir'), 'C:\\Shots')
        self.d.click('#g-tabs [data-tab="sound"]')
        self.d.fill(self.field('sound_in_background'), True)
        self.d.click('#g-tabs [data-tab="network"]')
        self.d.fill(self.field('port'), '55300')
        self.d.click('#g-tabs [data-tab="gamepad"]')
        self.d.fill(self.field('pad.dead_zone'), '5')
        self.d.fill('#g-pad select[data-slot="14"]', '7')  # Confirm on B
        self.d.click('#s-save')
        self.d.wait('!$("settings").open')

        data, v = self.sys_fields()
        self.assertEqual(len(data), 0x2AC)
        self.assertEqual(v[0], 0x20120419)
        self.assertEqual((v[2], v[4], v[5], v[6]), (55300, 1, 3440, 1440))
        self.assertEqual((v[7], v[11], v[12], v[17]), (9, 4, 1, 1))
        self.assertEqual((v[19], v[20]), (1, 0))
        self.assertEqual(data[0xA0:0xA0 + 16].decode('utf-16-le'),
                         'C:\\Shots')
        with open(os.path.join(self.folder, 'config.pad'), 'rb') as f:
            pad = f.read()
        self.assertEqual(len(pad), 0x148)
        self.assertEqual(struct.unpack_from('<I', pad, 0x28)[0], 5)
        self.assertEqual(pad[0x2C + 14], 7)
        self.assertEqual(pad[0x2C + 13], 7)  # Cancel keeps the preset's B

        self.d = self.app.restart()
        self.open()
        self.d.wait_text('#g-status', 'Read when the game starts')
        self.assertEqual(self.d.value('#g-size'), '3440x1440')
        self.assertEqual(self.d.value(self.field('port')), '55300')
        self.assertEqual(self.d.value('#g-pad select[data-slot="14"]'), '7')

    def test_keeps_bytes_it_does_not_know(self):
        os.makedirs(self.folder, exist_ok=True)
        fields = [0x20120419, 0, 0xD800, 0, 0, 1920, 1080, 7, 4, 0, 1, 2,
                  0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 2, 1]
        raw = bytearray(0x2AC)
        struct.pack_into('<24I', raw, 0, *fields)
        raw += b'tail'
        with open(os.path.join(self.folder, 'config.sys'), 'wb') as f:
            f.write(raw)
        self.open()
        self.assertEqual(self.d.value('#g-size'), '1920x1080')
        self.d.click('#g-tabs [data-tab="graphics"]')
        self.d.fill(self.field('shadow'), '0')
        self.d.click('#s-save')
        self.d.wait('!$("settings").open')
        data, v = self.sys_fields()
        self.assertTrue(data.endswith(b'tail'))
        self.assertEqual((v[5], v[11]), (1920, 0))

    def test_a_bad_port_is_refused(self):
        self.open()
        self.d.click('#g-tabs [data-tab="network"]')
        self.d.fill(self.field('port'), '80')
        self.d.click('#s-save')
        self.d.wait_shown('.toast', 'Invalid port')
        self.assertTrue(self.d.wait('$("settings").open'))
        self.assertFalse(
            os.path.exists(os.path.join(self.folder, 'config.sys')))
