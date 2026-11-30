<a href="https://discord.gg/4vUKPgyvEp"><img src="docs/images/discord_banner_watercolor.webp" alt="XIV on Anything: join the community on Discord"></a>

# XIV on Anything

**The original FINAL FANTASY XIV (1.0, patch 1.23b), running natively on Mac, iPhone, iPad and
Android, with Linux, Steam Deck and Windows next.** It runs the game's own original code, not a
remake or an emulator, rebuilt to run directly on each device with no Wine, Rosetta or Proton in
between.

> [!IMPORTANT]
> **This is not a new or rewritten game client.** XIV on Anything is Square Enix's own client: the
> exact code from your disc, translated to run on new hardware.

You bring your own copy of the game. The installer turns it into a version built for your machine,
right on your machine, and patches it up to 1.23b. Nothing from Square Enix is ever stored or
shared here.

It plays on 1.23b private servers such as
[Project Meteor](https://github.com/Project-Meteor-Server/Project-Meteor-Server).

### Start playing

**Mac (Apple silicon, M1 or later):** mount your FINAL FANTASY XIV disc, open Terminal and paste,
with your server in place of `<host>`:

```bash
curl -fsSL https://raw.githubusercontent.com/ff-on-anything/xiv-on-anything/main/install.sh | bash -s -- --server <host>
```

The [install guide](docs/install.md) walks through it. On other devices, find yours under
[Platforms](#platforms) below.

Questions or stuck? [Join the Discord](https://discord.gg/4vUKPgyvEp).

## Platforms

Find your device, then follow its guide.

| Device | Status | How you get it | Guide |
| --- | --- | --- | --- |
| **Mac** (Apple silicon) | Ready | Installer, or build it yourself | [macOS](docs/platforms/macos.md) |
| **iPhone / iPad** | Experimental | Build on a Mac, install with your Apple account | [iPhone and iPad](docs/platforms/ios.md) |
| **Android** (ARM64) | Experimental, tested on a Pixel 6a | Build on your computer, install with adb | [Android](docs/platforms/android.md) |
| **Linux PC** (x86_64) | Planned | | [Linux](docs/platforms/linux.md) |
| **Steam Deck** | Planned | | [Steam Deck](docs/platforms/steam-deck.md) |
| **Windows PC** (x64) | Planned | | [Windows](docs/platforms/windows.md) |

Every device needs your own FINAL FANTASY XIV (the disc, or a folder patched to 1.23b) and a 1.23b
server to play on. What all platforms share is in [docs/platforms](docs/platforms/README.md).

## Videos

<table>
  <tr>
    <td width="33%">
      <a href="https://www.youtube.com/watch?v=4Xooe423mC0&t=204s"><img src="https://i.ytimg.com/vi/4Xooe423mC0/maxresdefault.jpg" alt="Final Fantasy XIV 1.23b, Project Meteor"></a>
      <br>Final Fantasy XIV 1.23b, Project Meteor
    </td>
    <td width="33%">
      <a href="https://www.youtube.com/watch?v=Mgkrrv3KpSM&t=96s"><img src="https://i.ytimg.com/vi/Mgkrrv3KpSM/maxresdefault.jpg" alt="It Kills with Fire: Ifrit story mode"></a>
      <br>It Kills with Fire: Ifrit story mode
    </td>
    <td width="33%">
      <a href="https://www.youtube.com/watch?v=BzEjkifaPec&t=2s"><img src="https://i.ytimg.com/vi/BzEjkifaPec/maxresdefault.jpg" alt="Bowl of Embers (Hard)"></a>
      <br>Bowl of Embers (Hard)
    </td>
  </tr>
</table>

## How it works

FINAL FANTASY XIV 1.0 was made for 32-bit Windows PCs. Most ways of playing it elsewhere run that
Windows code inside a translator (Wine, Rosetta, Proton) every second you play.

XIV on Anything does the translating once, ahead of time. It reads the game code from your install
and rewrites it as a normal program for your device. Then it runs that program on its own
replacement for the Windows pieces the game expects: graphics, sound, controls and networking.

### For developers

`ffxivgame.exe` (and the launcher programs `ffxivboot.exe`, `ffxivlogin.exe`, `ffxivupdater.exe`)
are statically recompiled from 32-bit x86 to C on the player's machine, from their own install.
The output runs on our own platform layer: Win32, Direct3D 9 on Metal or Vulkan, audio, input and
sockets.

This repo holds the recompiler, its runtime, that platform layer, and `xivboot`, the game host.
Start with [Building](docs/building.md) and the [repository layout](docs/layout.md).

## Documentation

| Guide | What's in it |
| --- | --- |
| [Platform guides](docs/platforms/README.md) | Step by step setup for every device |
| [Installing](docs/install.md) | The Mac installer: install, patch and play |
| [Building](docs/building.md) | Building it yourself |
| [Code style](docs/style.md) | C, Python and Rust standards, comments, `tools/lint.py` |
| [Scripted input](docs/scripted-input.md) | Driving the client from a script, for tests |
| [iPhone and iPad](docs/platforms/ios-dev.md), [Android](docs/platforms/android-dev.md) | Developer notes for each port |
| [Repository layout](docs/layout.md) | What lives where |

## No game files here

This repo holds no Square Enix code or data, and never will. The game is rebuilt on your own
device from your own disc, and none of that is committed.

## Credits

The recompiler and much of the platform layer come from
[XI on Anything](https://github.com/ff-on-anything/xi-on-anything), which does the same for FINAL
FANTASY XI. The iOS and Android ports and the Vulkan back end came in as community pull requests.

## License

MIT (see `LICENSE`). FINAL FANTASY is a registered trademark of Square Enix Holdings Co., Ltd.
This project is not affiliated with or endorsed by Square Enix.
