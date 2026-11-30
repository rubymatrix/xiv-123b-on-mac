# Repository layout

```
recomp/              x86c.py (one function -> C), recomp.py (driver: --all, wraps, coverage)
recomp/meta/         per-build metadata the recompiler reads: ffxivgame, ffxivboot, ffxivlogin,
                     ffxivupdater (<program>.<build>.meta.json), the apply file, extra_entries.json
recomp/discovery/    Ghidra (Java) post-scripts that export the metadata from a Ghidra project
runtime/             guest.h (state, memory, x87/SSE helpers), runtime.c (dispatch, traps, cpuid), sse.h
runtime/portable/    64-bit hosts: plat.h (+ plat_posix.c), gwin (guest window, heap), gthread
                     (threads, lock, guest_call), fiber, vfs (paths, case-insensitive lookup),
                     sampler_posix.c, touch.h (the touch-control shapes a back end draws)
  winapi/            the Win32 the game calls: k32* (kernel32; k32_xiv.c the W forms FFXIV adds,
                     k32_launch.c the launcher programs'), kobj, reg, ole, pe (image loader), thunk
                     (imports -> shims), user32 + input + autoinput + dinput + dsound + xaudio2 (SDL3),
                     ws2 (sockets), winhttp, d3d9 + d3dx9 (the D3D9 front end)
  gfx/               the back ends behind gfx9.h (docs/renderers.md): gfx9_metal.m + sm_msl.c (Metal),
                     gfx9_vulkan.c + sm_glsl.c (Vulkan), gfx9_gl.c + gfx9_gl_api.h (OpenGL and GL ES),
                     gfx9_texconv.h (upload conversions they share), gfx9_null.c; navdraw (the navmesh
                     overlay), upscalers, touch-control drawing
host/                the game host: xivboot.c (the game), xivexe.c (the launcher programs: ffxivboot,
                     ffxivlogin, ffxivupdater); xiv_ui, xiv_native, xiv_probe, xiv_groundsnap,
                     xiv_direct_login, xiv_discord, xiv_misc; xiv_args (the session argument); touch.c
                     (the on-screen gamepad, iOS and Android)
  signin/            the sign-in every screen shares: signin_core (keychain, the login page post),
                     blowfish.c (where there is no CommonCrypto)
platforms/           each port's own code and packaging (guides: docs/platforms/)
  macos/             app_icon.m, mac_signin.m (the sign-in window), ui_appkit.m and webbrowser.m
                     (the launcher programs' dialogs and login page)
  ios/               xivboot_ios.c (entry), ios_signin.m, ios_power.m (the frame cap), ios_icon.m
  android/           xivboot_android.c (entry), app/ (manifest, MainActivity, SignInActivity)
tests/               runtime/ (sse_test.c), gfx/ (shader translator tests, metal_compile.m,
                     sm_gl_compile.c)
tools/               the build: build_posix.py (macOS; Linux to come), build_ios.py, build_android.py
                     with android_deps.py, android_toolchain.py, android_icon.py; thirdparty.py
                     (builds third_party/), vendor.py (refreshes it);
                     lint.py (the style check, docs/style.md);
                     the install: xiv_install.py (disc -> app), xiv_unpack.c, xiv_patch.py,
                     xiv_progress.m; sign-in and running: xiv_login.py, xiv_run.py, xiv_args.py,
                     xiv_config.py, xivrun.sh, xivfg.sh, xivplay.sh; tests: xiv_e2e.sh, sm_test.sh,
                     sm_glsl_test.sh
  debug/             xivdbg.sh and lldb/ (the lldb session and its helpers), xiv_sample.py,
                     xivprobe.py, extract_shaders.py
  input/             scripted input routes (docs/scripted-input.md)
launcher/            the XIV on Anything launcher (Tauri): installs from disc, patches to 1.23b,
                     builds this client on the player's machine, signs in, plays (launcher/README.md)
third_party/         SDL3 (and its UIKit tree, sdl3-ios), stb, unshield
docs/                these guides; images/ (the README's screenshots), platforms/ (one guide per port)
generated/           (gitignored) recompiler output
build/               (gitignored)
```

The launcher (`launcher/`) runs `tools/xiv_install.py`, `tools/build_posix.py`, `tools/build_ios.py` and
`tools/build_android.py` by those paths and reads `runtime.json` from main, so those stay where
they are.
