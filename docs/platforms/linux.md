# Linux (x86_64)

Experimental. `tools/build_posix.py` builds the client on Linux, from your own game, with the
Vulkan back end (`runtime/portable/gfx/gfx9_vulkan.c`). OpenGL (`gfx9_gl.c`) is the fallback for
GPUs without a good Vulkan driver ([../renderers.md](../renderers.md)).

Where it stands (2026-11-30, Debian 13, clang 19, in containers on an M1 Max):

- ARM64 Linux builds, runs and reaches the title screen on Mesa's software Vulkan (llvmpipe).
- x86_64 builds, runs and reaches the title screen the same way, under emulation (Rosetta).
  Not yet tried on x86_64 hardware.
- Not yet played on a Linux machine with a GPU.

## What you need

- An x86_64 CPU.
- A GPU with a Vulkan 1.1 driver (Mesa's RADV or ANV, or NVIDIA's), or OpenGL 4.1.
- Your `FINAL FANTASY XIV` folder at 1.23b, and a 1.23b server to sign in to
  ([README.md](README.md)).

## Build

Packages on Debian 13 or Ubuntu 25.04 and later:

```bash
sudo apt install clang lld llvm python3-venv pkg-config libsdl3-dev libvulkan-dev glslang-dev spirv-tools mesa-vulkan-drivers
```

Other distributions need the same parts: clang and lld, SDL3, the Vulkan loader and headers,
glslang and SPIRV-Tools, and pkg-config.

Then, from the checkout:

```bash
python3 -m venv .venv && .venv/bin/pip install capstone pefile pycryptodome
```

```bash
.venv/bin/python tools/build_posix.py translate --exe "/path/to/FINAL FANTASY XIV/ffxivgame.exe"
```

```bash
.venv/bin/python tools/build_posix.py xivboot --exe "/path/to/FINAL FANTASY XIV/ffxivgame.exe"
```

That makes `build/xivboot`. The first build compiles the whole game and takes a while; later ones
reuse what has not changed.

- `XIV_GFX=gl` builds the OpenGL back end instead of Vulkan. It needs no extra packages.
- `XIV_CPU=<flag>` sets the CPU to build for. The default is baseline `-march=x86-64`. With
  `-march=x86-64-v2` (SSE4.2) the game stalls after its first frame: its job threads wait on
  each other for good. An unoptimized build (`--debug`) with v2 runs. The cause is not found yet,
  so `-march=native` may hit it too.
- `--debug` builds `build/xivboot-dbg` for gdb or lldb.

ARM64 Linux builds the same way, with `-march=armv8.2-a`.

## Play

Sign in and start the game:

```bash
.venv/bin/python tools/xiv_login.py --meteor --server http://<host>:54993 --lobby <host> --user NAME --game "/path/to/FINAL FANTASY XIV"
```

The game's settings, logs and screenshots go in `~/.local/share/xiv-on-anything/Documents`
(`$XDG_DATA_HOME` if set). Vulkan's shader cache goes in `~/.local/share/ffxiv/vulkan`.

## Build in a container

On a Mac, or any machine with Docker, the Linux build can be checked without a Linux box. This uses
Debian 13 for x86_64 (Docker Desktop on Apple silicon runs it through Rosetta).

Make the image once. The Dockerfile is the `apt install` line above, minus `python3-venv` and
`mesa-vulkan-drivers`, plus `python3`:

```bash
printf 'FROM debian:trixie\nRUN apt-get update && apt-get install -y --no-install-recommends clang lld llvm python3 pkg-config libsdl3-dev libvulkan-dev glslang-dev spirv-tools\n' | docker build --platform linux/amd64 -t xiv-linux-build -
```

Build into a folder outside the checkout, so the Mac's `build/` is left alone. The checkout is
mounted read-only, so the translation must exist first (`translate`, on the Mac):

```bash
docker run --rm --platform linux/amd64 -v "$PWD":/src:ro -v "$HOME/xiv-linux-build":/src/build -v "/path/to/FINAL FANTASY XIV":/game:ro -w /src xiv-linux-build python3 tools/build_posix.py xivboot --exe /game/ffxivgame.exe
```

The client ends up in `~/xiv-linux-build/xivboot`.

## Not done

- Why `-march=x86-64-v2` stalls (above). Seen under Rosetta and QEMU, not yet on hardware.
- Not yet played on Linux hardware with a GPU.
- No sign-in window: sign in with `tools/xiv_login.py`, or the launcher once it runs on Linux.
- The launcher's programs (`build_posix.py exe`: ffxivboot, ffxivupdater, ffxivlogin) build on
  macOS only, so patching to 1.23b happens elsewhere for now.
- A launcher AppImage, a desktop file and the window icon.
- `XIV_SAMPLE` (the profiler) reads ARM64 registers only.

Steam Deck follows from this page: [steam-deck.md](steam-deck.md).
