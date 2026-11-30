# macOS (Apple silicon)

Needs a Mac with Apple silicon (M1 or later), your FINAL FANTASY XIV disc or an image of it, and
the address of a 1.23b server.

## Install

Mount the disc, then paste into Terminal, with your server in place of `<host>`:

```bash
curl -fsSL https://raw.githubusercontent.com/ff-on-anything/xiv-on-anything/main/install.sh | bash -s -- --server <host>
```

It copies the game off the disc, rebuilds it for your Mac, and puts **FINAL FANTASY XIV.app** in
Applications. The first start patches the game to 1.23b from your server. Options and fixes:
[Installing](../install.md).

## Build it yourself

```bash
python3 -m venv .venv && .venv/bin/pip install capstone pefile pycryptodome
.venv/bin/python tools/build_posix.py translate --exe /path/to/ffxivgame.exe
.venv/bin/python tools/build_posix.py xivboot   --exe /path/to/ffxivgame.exe
```

That makes `build/xivboot` and `build/FINAL FANTASY XIV.app`. Signing in and other options:
[Building by hand](../building.md).

`XIV_GFX=vulkan` builds the Vulkan back end on MoltenVK instead of Metal
(`brew install molten-vk vulkan-loader vulkan-headers glslang`): the quickest way to work on the
renderer Android and Linux use.
