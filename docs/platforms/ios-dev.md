# iPad and iPhone port: developer notes

The iOS build is `tools/build_ios.py`, with `platforms/ios/xivboot_ios.c` as the entry point. These
notes began on 2026-11-11, when the port started. Dated sections record what was measured that
day.

The target was an iPad Air with an M-series chip (8 GB of RAM), then an iPhone, against Project
Meteor. One rule held throughout: the game's behaviour is not patched to make the port easier.
Changes go in the runtime and the host.

## Findings on the Mac (2026-11-11)

The iOS build uses the same translated game, the same patched 1.23b folder and the same sign-in as
the Mac, so the Mac build had to work first.

- The stock app failed at patching. The disc's ffxivboot asks ver01.ffxiv.com:54996 for its
  version check, and the runtime sends that to the server. Prod has nothing on 54996, so the
  request times out. The boot then throws a C++ exception the runtime cannot dispatch ("guest SEH
  dispatch is not supported yet") and the process ends. The install stayed at the disc's
  2010.07.10.
- The disc's ffxivboot downloads patches only by BitTorrent, and only torrents whose signature
  matches the certificate in its resource 111. Prod's patch server (Kodama, port 17742) serves
  plain HTTP downloads with no signature, so the stock patcher cannot use it. Support for the
  official patcher on prod (Project-Meteor-Web) is a separate piece of work.
- Kodama's boot check is GET /http/<channel>/<boot version>. Its game check is
  POST /http/<channel>/<game version>/<any id>. The game check always lists all 51 game patches
  with their SHA-1, so filter by version. Both need User-Agent: FFXIV PATCH CLIENT. The game check
  hashes every patch on the server, so call it once and keep the reply.
- `tools/xiv_patch.py` applies the patches without the game's updater. In a 1.x patch, every ETRY
  block that carries data holds the whole new file. Each file is checked against the entry's SHA-1
  before and after it is written. On the disc install this gives boot 2010.09.18.0000 and game
  2012.09.19.0001, and the four programs match the retail 1.23b SHA-256 values in
  `tools/xiv_e2e.sh`.
- Prod's login is not Meteor's PHP page. `tools/xiv_login.py --kodama --server
  http://<host>:17741` posts to /oauth/ffxiv/login/login.send and reads the session id.
- A 2112x1188 first window is larger than a 14 inch MacBook Pro's screen (1512x982 points), and
  the window cannot be resized. The first window is the largest 16:9 size within nine tenths of the
  main display's usable area. Existing installs keep their config.sys; `tools/xiv_config.py
  --resolution WxH` changes it while the game is closed.
- Wanted: a settings window on the Mac for window size, full screen and the rest of config.sys.
  `xiv_config.py` is command line only.

## First device run (iPhone 17 Pro, iOS 27.3, 2026-11-11)

- Built with `XIV_IOS_GUEST_BASE=none` and the team's wildcard development profile, so without the
  extended addressing and increased memory entitlements. iOS placed the 4 GB guest window at
  0x7000000000. The Mac build's fixed 2 TB base would not have worked. A fixed base near
  0x7000000000 is the next thing to try for speed.
- Metal on the A19 Pro: title, character list and world at a steady 60 fps at 1560x720, and 40 to
  50 fps while a zone streams in. The game reached the world and its opening cutscene on prod.
- Memory on the Mac: 656 MB at the character list, 1,294 MB at most in the world. Not yet measured
  in a busy area, nor on the phone.
- Three iOS bugs came up:
  - File names: the phone's storage is case-sensitive, so the runtime matches names ignoring case.
  - Touch: SDL's global mouse position on iOS is the window's.
  - Interface size: the game draws its interface at a fixed pixel size, so the app renders at 720
    lines and scales up to the screen.
- The patched game folder goes onto the phone with `xcrun devicectl device copy to`, into the app's
  data container (12 GB, about 8 minutes over USB). A 64 GB iPad without room for it needs the game
  folder on an external drive, chosen with a folder picker. Not written yet.

## What XI on Anything has for iOS

Read in its source; this port started from it.

- `tools/build_ios.py` builds an .app with Xcode's clang for `arm64-apple-ios17.0`, for the
  simulator and for devices. It signs, installs with `devicectl`, and runs on the simulator with
  `simctl`.
- `third_party/sdl3-ios` is SDL 3.4.16's UIKit tree with a `manifest.json`, vendored by
  `tools/vendor.py sdl3-ios`.
- `host/ios_main.c` is the entry point. `host/touch.c` draws a touch gamepad through SDL's virtual
  gamepad. `host/display_fit.c` sizes the game for the screen and safe area.
- Game files go in the app's Documents folder, shared through Finder and the Files app
  (`UIFileSharingEnabled`). Arguments come from `Documents/run.args`; the log goes to
  `Documents/host64.log`.
- The build asks for `com.apple.developer.kernel.extended-virtual-addressing` and
  `com.apple.developer.kernel.increased-memory-limit`, and drops any the profile does not grant.
- Its guest window on iOS is 2 GB instead of 4 GB, so it might work without extended addressing.
  Its notes say this was not tried on a device.
- Its Metal back end decodes DXT textures to BGRA8 when `supportsBCTextureCompression` is false,
  and skips `displaySyncEnabled`, which iOS does not have.
- Its `docs/ios.md` and `docs/platforms/ios.md` describe all of this.

## What this repo needed for iOS (read in the source, 2026-11-11)

- The game's entry is `host/xivboot.c`. The Mac build is `tools/build_posix.py`, which calls plain
  `clang` with `-mcpu=apple-m1` and ThinLTO. On iOS, `xivboot_ios.c` is the entry and
  `xivboot.c`'s `main` is renamed.
- The guest window is fixed: `-DRT_GUEST_FIXED=0x20000000000ull`, 4 GB plus a guard page.
  `plat_reserve_at` in `runtime/portable/plat_posix.c` places it with an address hint and no
  `MAP_FIXED`. `runtime/portable/gwin.c` fails start-up if the window lands anywhere else.
  `XIV_IOS_GUEST_BASE` sets another base, or `none` for no fixed base.
- Graphics are Direct3D 9 on Metal: `runtime/portable/winapi/d3d9.c`, `d3dx9.c`, `sm_msl.c`
  (shader bytecode to Metal Shading Language) and `gfx9_metal.m`. MetalFX is linked weakly for
  upscaling.
- SDL3 was vendored as the Cocoa tree only (`third_party/sdl3`); the UIKit tree is
  `third_party/sdl3-ios`.
- AppKit is used in `ui_appkit.m`, `webbrowser.m` and `app_icon.m`. The first two are linked only
  into the launcher programs (`EXE_HOST` in `build_posix.py`), which iOS does not need.
  `app_icon.m` is called from `host/xivboot.c`; iOS has `platforms/ios/ios_icon.m`.
- `host/xivboot.c` includes `libproc.h` and `pthread/qos.h` under `__APPLE__`. `libproc.h` is not
  in the iOS SDK.
- The first-run `config.sys` asks for a 2112x1188 window. On iOS, `xivboot_ios.c` takes the size
  from the screen.

### Sign-in

On the Mac, `tools/xiv_login.py` signs in outside the game. It posts the account to the server's
web pages, gets a 56 hex digit session id, and starts `xivboot` with launch arguments from
`tools/xiv_args.py` (Blowfish, keyed to the tick count the host starts the game clock at). An iPad
has no Python, so the app has its own sign-in screen, `platforms/ios/ios_signin.m`:

- It posts the username and password to the 1.23b login page as ffxivlogin.exe does:
  `http://<server>/account/content/ffxivlogin`, served by Meteor-PatchLogin-Server.
- It takes the session id from the `<x-sqexauth sid="...">` tag in the answer. An answer without
  the tag is a refusal, and the page's error message is shown.
- The player enters the server address (host, or host:port). The lobby is the same host unless
  another one is set.
- The page is plain http, so `build_ios.py --login-host <host>` lets App Transport Security allow
  plain http to that host only, besides the local network.

`host/xiv_direct_login.c` is a developer login that skips the title and lobby
(`XIV_DIRECT_LOGIN=<character id>`). Whether Meteor supports that ticket login is not checked.

## Risks, most serious first

1. Memory. The estimate comes from the PC requirements (1.5 GB of RAM plus a 512 MB video card),
   not a measurement. iOS ends an app that passes its memory limit. The increased memory limit
   entitlement, which a paid account can enable, raises the limit on an 8 GB iPad. Texture memory
   matters too: decoding DXT to BGRA8 multiplies it by 4 to 8 on a GPU without BC textures. Check
   `supportsBCTextureCompression` on the device.
2. The guest window address. Without entitlements, iOS put it at 0x7000000000 (above). Whether the
   game needs more than 2 GB of address space has not been checked: read the large-address-aware
   bit in `ffxivgame.exe`'s PE header and watch the top of guest memory on the Mac. Building
   without `RT_GUEST_FIXED` is slower (see `runtime/guest.h`).
3. Shaders. `sm_msl.c` output compiles on the Mac's Metal. Texture formats, depth formats and
   sampler modes differ between the Mac and iOS feature sets, so expect fixes in `gfx9_metal.m`.
4. Speed. An M-series iPad has the Mac's cores and should run about as fast as a MacBook Air. An
   iPhone is slower and gets hot. The guest-wide lock (one guest thread at a time,
   `runtime/guest.h`) is the same on both.
5. Controls and text. The game expects a gamepad, or keyboard and mouse. A paired controller works
   first; touch controls and the on-screen keyboard for chat come from XI on Anything.

## Links

- https://github.com/ff-on-anything/xiv-on-anything and
  https://github.com/ff-on-anything/xi-on-anything
- Meteor's login site and lobby host: the server notes in the FFXIV project on the Windows machine
  (`docs/1.0-SERVER.md`, `ffxiv-server/README.md`).
