# Windows (x64)

Planned. Not started.

The game is a 32-bit Windows program, but the recompiled client is 64-bit, so it still needs our
runtime on Windows:

- `runtime/portable/plat_win.c`: threads, memory and the fixed guest window on Windows
  (`plat.h`'s interface, as `plat_posix.c` gives it on macOS, iOS and Android)
- a renderer: the Vulkan back end, with the OpenGL one as the fallback ([../renderers.md](../renderers.md))
- a build: clang (llvm-mingw or clang-cl) in a `tools/build_windows.py`
- a launcher installer that builds the client on the player's machine
