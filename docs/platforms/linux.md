# Linux (x86_64)

Planned. Not buildable yet.

What exists: the POSIX platform layer (`runtime/portable/plat_posix.c`), SDL3 for windows, input
and sound, the Vulkan back end (`runtime/portable/gfx/gfx9_vulkan.c`) that Android already
runs, and the OpenGL back end (`gfx9_gl.c`) for GPUs without Vulkan ([../renderers.md](../renderers.md)).

What is missing:

- a Linux target in `tools/build_posix.py`: no `-mcpu=apple-m1`, no Mac frameworks or `.m` files,
  Vulkan and glslang from the system, the guest window at an address Linux leaves free
- `platforms/linux/`: the entry point and the sign-in screen (SDL, as Android's)
- a launcher AppImage that builds the client on the player's machine

Once it builds, this page gets the steps. Steam Deck follows from it: [steam-deck.md](steam-deck.md).
