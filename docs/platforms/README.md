# Platforms

How to get XIV on Anything to the title screen on each platform. Every platform needs two things
from you:

- **Your own FINAL FANTASY XIV**: the retail disc (or an image of it), which the installer patches
  up to 1.23b, or a `FINAL FANTASY XIV` folder already at 1.23b with `ffxivgame.exe` in it. The
  game is recompiled from these files on your machine. None of it comes from this repo.
- **A 1.23b server to sign in to**, such as
  [Project Meteor](https://github.com/Project-Meteor-Server/Project-Meteor-Server).

| Platform | Status | How you get it | Guide |
| --- | --- | --- | --- |
| macOS (Apple silicon) | Supported | Installer, or build from source | [macos.md](macos.md) |
| iPhone / iPad | Experimental | Build on a Mac, install with your Apple account | [ios.md](ios.md) |
| Android (ARM64) | Experimental | Build on your computer, install with adb | [android.md](android.md) |
| Linux (x86_64) | Experimental | Build from source | [linux.md](linux.md) |
| Steam Deck | Planned | Linux build, played from Game Mode | [steam-deck.md](steam-deck.md) |
| Windows (x64) | Planned | Build from source | [windows.md](windows.md) |

## Where each port stands

- **macOS**: Metal renderer, the sign-in window, the installer that patches the disc to 1.23b.
- **iOS**: Metal renderer, touch controls, sign-in screen, frame cap from heat and power.
  Developer notes: [ios-dev.md](ios-dev.md).
- **Android**: Vulkan renderer (`gfx9_vulkan.c`, shaders through `sm_glsl.c` and glslang), touch
  controls, sign-in screen. About 24 fps in the world on a Pixel 6a. Developer notes:
  [android-dev.md](android-dev.md).
- **Renderers** for every port: [../renderers.md](../renderers.md). Vulkan and OpenGL cover Linux,
  Windows and Android; every shader in the game translates for both.
- **Linux and Steam Deck**: `tools/build_posix.py` builds on Linux (x86_64 and ARM64) with the
  Vulkan back end, or OpenGL with `XIV_GFX=gl`, against the system's SDL3, Vulkan and glslang.
  It compiles and links; it has not been played on Linux hardware yet. Next: that, then a
  launcher AppImage.
- **Windows**: needs `plat_win.c` (threads, memory, the fixed guest window). The Vulkan and OpenGL
  back ends are ready for it. Not started.

## Common to every build from source

- Python 3 with `capstone`, `pefile` and `pycryptodome`:
  `python3 -m venv .venv && .venv/bin/pip install capstone pefile pycryptodome`.
- The translation (`generated/ffxivgame`) is made once per game build, by
  `tools/build_posix.py translate`. Every platform compiles the same translation.
- `generated/` and `build/` hold code and files derived from the game. They are gitignored. Never
  commit them or share a built binary.
