# Renderers

The game draws through Direct3D 9. `runtime/portable/winapi/d3d9.c` keeps D3D9's
rules and hands resolved work to a back end behind `runtime/portable/gfx/gfx9.h`.
Shaders arrive as D3D9 bytecode and are translated per back end.

| Back end | File | Shaders | Used on |
| --- | --- | --- | --- |
| Metal | `gfx9_metal.m` | `sm_msl.c` (MSL) | macOS, iOS |
| Vulkan | `gfx9_vulkan.c` | `sm_glsl.c` (GLSL 450, SPIR-V via glslang) | Android, Linux, Windows; MoltenVK for testing |
| OpenGL | `gfx9_gl.c` | `sm_glsl.c` (GLSL 4.10 or ES 3.00) | Linux, Windows, Android without a good Vulkan driver |
| none | `gfx9_null.c` | none | bring-up |

Vulkan is the first choice where it exists. OpenGL covers older GPUs and Android
phones whose Vulkan driver is missing or broken. Both draw the same picture as
Metal: same pixel centres, y orientation and winding (`sm_glsl.h`).

## Building

```bash
XIV_GFX=vulkan .venv/bin/python tools/build_posix.py xivboot --exe ".../ffxivgame.exe"
```

```bash
XIV_GFX=gl .venv/bin/python tools/build_posix.py xivboot --exe ".../ffxivgame.exe"
```

Android: `XIV_GFX=gl python3 tools/build_android.py build` swaps Vulkan for GL ES.

On the Mac, Vulkan runs on MoltenVK and needs a Vulkan loader and glslang
(Homebrew's, or a static glslang in `/usr/local`). OpenGL runs on Apple's GL 4.1
and needs nothing extra.

## The OpenGL back end

- Desktop GL 4.1 core and up, or GL ES 3.0 and up. Newer features are used when
  present: `glClipControl`, buffer storage, base-vertex draws, copy image,
  parallel shader compiles, sRGB decode, BC and RGTC textures.
- A GL thread of its own. The game makes D3D9 calls from several threads; a GL
  context lives on one. Every call becomes a command with copies of what it
  reads, run in order on the GL thread. The game waits only for read-backs,
  `g9_finish`, and when it is two frames ahead.
- Constants, client vertices and indices go through a ring buffer, fenced per
  frame. A draw resends a constant set only when it changed.
- Linked programs are cached on disk as program binaries.
- GL ES lacks BGRA vertex data, so D3DCOLOR inputs are read as RGBA and the
  shader swaps them back (`SM_ATTR_BGRA`). GL ES has no user clip planes.

Settings: `XIV_GL=es` (an ES context on the desktop), `XIV_GL_PROF=1` (frame
rate, draws, GPU time, waits every 600 frames), `XIV_GL_DEBUG=1`,
`XIV_GL_DUMP=<dir>`, `XIV_GL_CACHE=<dir>` (empty: no cache), `XIV_GL_NOBC=1`,
`XIV_GL_RING=map` (no persistent mapping).

Not done: the upscaler, touch controls, the navmesh overlay, the test plugin's
HUD, and sRGB reads of render targets.

## Shader coverage

The corpus is every shader in a 1.23b install:

```bash
python3 tools/debug/extract_shaders.py "../retail/FINAL FANTASY XIV" build/shaders/bin
```

That finds 4,520 (314 vertex, 4,206 pixel; shader models 2 and 3). The output is
Square Enix code: keep it under `build/`.

Each check translates every shader, plus the variants a draw can ask for
(alpha test, shadow and depth samplers, integer inputs, extra varyings):

```bash
tools/sm_glsl_test.sh build/shaders/bin build/shaders/vk --opts
```

```bash
SM_GLSL_DIALECT=gl tools/sm_glsl_test.sh build/shaders/bin build/shaders/gl --opts
```

```bash
SM_GLSL_DIALECT=es tools/sm_glsl_test.sh build/shaders/bin build/shaders/es --opts
```

These compile with glslang. `tests/gfx/sm_gl_compile.c` compiles through the
machine's own GL driver instead:

```bash
build/sm_gl_compile build/shaders/bin --opts
```

## Results (M1 Max, 2026-11-30)

- Translation: 4,520 of 4,520 shaders in all three dialects, 13,246 sources with
  variants. All compile with glslang (Vulkan 1.1, GL 4.10, ES 3.00), and all
  13,246 GL sources compile in Apple's GL 4.1 driver.
- OpenGL in Gridania: 59.5 fps against the game's 60 fps cap, about 820 draws a
  frame, GPU 10.8 ms. The title and the world match the Vulkan back end's frames.
- Vulkan (MoltenVK) in the same place: 60 fps, GPU 8.1 ms a command buffer.
