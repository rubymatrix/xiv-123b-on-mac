# XIV on Anything Launcher

![Launcher](docs/screenshot.webp)

The launcher for FINAL FANTASY XIV 1.23b private servers. It signs in, patches the install, builds
the recompiled client from the player's own game files and starts it. The client itself, XIV on
Anything, lives in the public [xiv-on-anything](https://github.com/on-anything/xiv-on-anything)
repository; launcher releases are published there too.

## Goals

1. **Sign in**: log in to a private server, or create an account there.
2. **Patch**: download the retail patches the install is missing and apply them (ZiPatch), with
   rollback when a patch fails partway.
3. **Build the client**: translate and compile `ffxivgame.exe` into a native client on the player's
   machine, and rebuild it when the client's sources move on. Nothing from the game leaves the
   player's machine.
4. **Play** on macOS (Apple silicon), Windows, and Linux and the Steam Deck. Windows runs
   `ffxivgame.exe` itself; macOS runs the recompiled client. Linux and the Steam Deck wait on the
   Linux client.
5. **Update itself** from the latest release.

## Layout

```
src-tauri/    the Tauri app (Rust)
                lib.rs        commands the window calls, app state
                login.rs      the server's login page, sign-up
                manifest.rs   the patch server's manifest.json (patches and servers)
                download.rs   patch downloads
                patcher.rs    patching an install; zipatch.rs the ZiPatch reader; rollback.rs
                news.rs       the news panel
                launch.rs     starting the game with a session (Windows: ffxivgame.exe; macOS: xivboot)
                client.rs     building the recompiled client (runtime.json, below)
                disc.rs       installing from the player's disc image (hash check, 7z, ISO/BIN)
                selfupdate.rs the launcher updating itself (Tauri's updater)
                deck.rs       Steam Deck: Game Mode detection, Add to Steam (stubs)
              tauri.conf.json, plus tauri.{macos,windows,linux}.conf.json per platform
ui/           the launcher's window (HTML/JS/CSS)
publish/      the news published beside the patches; upload-news.sh, upload-patches.sh send them
tools/        release.sh (tags a release); linux/ (the AppImage build and its Docker image);
              driver.py (drives a debug launcher's window: src-tauri/src/driver.rs)
tests/e2e/    end-to-end tests through the real window (tests/e2e/README.md)
.github/      workflows/release.yml (builds and publishes a release)
```

## Installing from a disc image

With no install yet, the player chooses or drops their own disc image: a `.7z` dump, an `.iso`,
or a `.bin`/`.cue`. The launcher (`src-tauri/src/disc.rs`) never downloads the game. It:

1. checks the file against the known good hashes in `KNOWN` (size, then MD5). A size no reference
   has is the wrong file; a matching size with another MD5 is a damaged one. Each entry names its
   source. Only the `.7z` archive has a reference so far; an `.iso` or `.bin` with no reference is
   checked by its contents in step 3;
2. unpacks a `.7z` (pure Rust, no 7-Zip needed) to the launcher's cache folder;
3. reads the image's ISO 9660 file system into a folder (2048-byte sectors, or raw 2352-byte
   MODE1/MODE2 ones from a `.bin`) and checks it holds `ffxivsetup.exe` and `data/data1.hdr`;
4. runs the client's `tools/xiv_install.py --disc <folder>`, as for a mounted disc, into
   `~/Library/Application Support/FFXIV1_0/FINAL FANTASY XIV`, and points Settings there.

The patches up to 1.23b and the client build then run as for any install. macOS only for now,
like `xiv_install.py`.

## The client

The client is built on the player's machine from their own install. On Play (macOS, when no client
is chosen in Settings), the launcher:

1. reads `runtime.json` from xiv-on-anything's `main` (at its newest commit, so never stale) and
   the stamp beside the built client (`build/runtime.json`);
2. when they differ or nothing is built, gets the sources (`~/Library/Application Support/FFXIV1_0/source`,
   the same folder the client's `install.sh` uses), runs `tools/xiv_install.py --no-unpack` (Python
   packages, the install's launcher programs) and `tools/build_posix.py xivboot`, then stamps the
   build;
3. starts `build/xivboot`.

`min_launcher` in `runtime.json` names the oldest launcher that can build that client: an older
one asks to be updated first. A development (debug) build uses an `xiv-recomp` checkout beside
this one when there is one, and never fetches into it. `XIV_SOURCE` points at any other checkout.
The client's repository layout is in its `docs/layout.md`.

Linux, the Steam Deck and Windows build the same way once the client builds there. Until then
`client.rs` says so, and the Steam Deck parts in `deck.rs` are stubs.

## Building

Needs Rust and the Tauri CLI (`cargo install tauri-cli --version "^2"`).

```sh
cd src-tauri
cargo tauri dev     # run it
cargo build         # just compile
cargo test
```

The end-to-end tests drive a debug launcher's window against local servers (`tests/e2e/README.md`):

```sh
python3 tests/e2e/run.py --build
```

`cargo tauri build` makes updater artifacts too, so it needs the updater key in
`TAURI_SIGNING_PRIVATE_KEY`. Without it:

```sh
cargo tauri build --config '{"bundle":{"createUpdaterArtifacts":false}}'
```

The Linux AppImage builds in Docker (any host):

```sh
docker build --platform linux/amd64 -t xiv-launcher-linux tools/linux
docker run --rm --platform linux/amd64 -v "$PWD":/src -w /src xiv-launcher-linux tools/linux/appimage.sh
```

`XIV_PATCH_SERVER` (at build or run time) points the launcher at another patch server.

## Releasing

Bump `version` in `src-tauri/tauri.conf.json` and `src-tauri/Cargo.toml`, commit, then:

```sh
tools/release.sh
```

It tags the commit `v<version>` and pushes the tag. `.github/workflows/release.yml` then builds
macOS (Apple silicon), Windows and Linux and publishes them as a release of
[xiv-on-anything](https://github.com/on-anything/xiv-on-anything/releases): the Mac zip, the
Windows installer, the Linux AppImage, and what Tauri's updater reads (`latest.json`, signed with
the updater key). Installed launchers update themselves from it. Only a tag runs the workflow.

The workflow needs three secrets in this repository: `XIV_PUBLIC_TOKEN` (a fine-grained token with
Contents: read and write on xiv-on-anything), and `TAURI_SIGNING_PRIVATE_KEY` /
`TAURI_SIGNING_PRIVATE_KEY_PASSWORD` (the updater key, from `cargo tauri signer generate`; put its
public half in `plugins.updater.pubkey` in `tauri.conf.json`). Without the key no update can be
published that installed launchers accept: keep a copy safe.

Any other release on xiv-on-anything must be a pre-release, or launchers take it for an update.
