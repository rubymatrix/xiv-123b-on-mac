# XIV on Anything Launcher

![Launcher](docs/screenshot.webp)

The launcher for FINAL FANTASY XIV 1.23b private servers. It signs in, patches the install, builds
the recompiled client from the player's own game files and starts it. It lives in `launcher/` of
the client's repository, XIV on Anything, and its releases are this repository's releases.

## Goals

1. **Accounts**: each account carries its own server and account name, and can keep its password
   in the system keychain (Keychain, Credential Manager, Secret Service) so Play signs in by itself.
   Switch accounts from the top bar. A new account can be created on its server from the launcher.
   Two kinds of server: Project Meteor (its web server's sign-in pages, `login.rs`) and BahamutXIV
   (its JSON account API, `bahamut.rs`). A typed address is asked which one it is.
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
                login.rs      Meteor's sign-in and sign-up pages
                bahamut.rs    BahamutXIV's account API
                settings.rs   settings.json: accounts, game folder, patch options
                gamecfg.rs    the game's config.sys and config.pad (what ffxivconfig.exe edits),
                              and the data folder (xiv-on-anything) the client shares
                secrets.rs    saved passwords in the system keychain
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
```

## First run

With no game files or no account yet, the launcher shows only the setup: the game files first
(a disc image, or a folder already installed), then the first account. The account step opens as
soon as the install starts, so it is filled in while the game installs. The news and the account
switcher come after both.

## Installing from a disc image

With no install yet, the first run asks for installation media, three ways:

- **Download the installer**: the `.7z` dump from the mirror
  (`https://axi.sfo3.cdn.digitaloceanspaces.com/ffxiv_installer.7z`, 4.9 GB), resumed if it
  stops, deleted once the install works. It is the dump in `KNOWN`, so it is checked like any other.
- **A disc image** the player chooses or drops: a `.7z` dump, an `.iso`, or a `.bin`/`.cue`.
- **A folder** already installed, any version.

For a disc image, the launcher (`src-tauri/src/disc.rs`):

1. checks the file against the known good hashes in `KNOWN` (size, then MD5). An unknown size
   means the wrong file; a known size with another MD5 means a damaged one. Each entry names its
   source. Only the `.7z` archive has a reference so far. An `.iso` or `.bin` with none is checked
   by its contents in step 3;
2. unpacks a `.7z` (pure Rust, no 7-Zip needed) to the launcher's cache folder;
3. reads the image's ISO 9660 file system, or its UDF one (DVD images often have only UDF), into a folder (2048-byte sectors, or raw 2352-byte
   MODE1/MODE2 ones from a `.bin`) and checks it holds `ffxivsetup.exe` and `data/data1.hdr`;
4. runs the client's `tools/xiv_install.py --disc <folder>`, as for a mounted disc, into
   `~/Library/Application Support/xiv-on-anything/FINAL FANTASY XIV`, and points Settings there.

The patches up to 1.23b and the client build then run as for any install. macOS only for now,
like `xiv_install.py`.

## The client

The client is built on the player's machine from their own install. On Play (macOS, when no client
is chosen in Settings), the launcher:

1. reads `runtime.json` from this repository's `main` (at its newest commit, so never stale) and
   the version of the current build (`client/current.json`);
2. when they differ or nothing is built, gets the sources (`client/source`), runs
   `tools/xiv_install.py --no-unpack` (Python packages, the install's launcher programs) and
   `tools/build_posix.py xivboot`, then copies the finished client into `client/builds/<version>`
   and makes it current;
3. starts the current build's `xivboot`.

`min_launcher` in `runtime.json` names the oldest launcher that can build that client: an older
one asks to be updated first. A development (debug) build uses the checkout it was built from and
never fetches into it. `XIV_SOURCE` points at any other checkout. The repository layout is in
`docs/layout.md`.

Linux, the Steam Deck and Windows build the same way once the client builds there. Until then
`client.rs` says so, and the Steam Deck parts in `deck.rs` are stubs.

## Where things go

Every folder is named after the launcher's identifier, `com.ff-on-anything.xiv-on-anything` (ID
below). A launcher that ran under the old `com.joshuat.xiv-launcher` moves those folders once.

| What | macOS | Windows | Linux |
|---|---|---|---|
| Settings (`settings.json`) | `~/Library/Application Support/ID` | `%APPDATA%\ID` | `~/.config/ID` |
| Launcher data (`client/`, the app xiv_install.py makes) | `~/Library/Application Support/ID` | `%APPDATA%\ID` | `~/.local/share/ID` |
| Cache (`patches/`, `installer/`, `disc/` work), safe to delete | `~/Library/Caches/ID` | `%LOCALAPPDATA%\ID` | `~/.cache/ID` |
| Logs | `~/Library/Logs/ID` | `%LOCALAPPDATA%\ID\logs` | `~/.local/share/ID/logs` |
| The client: `client/source`, `client/builds/<version>`, `client/current.json`, `client/app` | launcher data | launcher data | launcher data |
| A game installed by the launcher (`game/FINAL FANTASY XIV`) | launcher data | launcher data | launcher data |

Sources the client's own `install.sh` set up (`xiv-on-anything/source`) are used where they are until the
launcher has its own, and a game folder chosen in Settings stays where it is. A development build
uses the checkout it was built from, and `XIV_SOURCE` points at any other.

### Logs

Settings › Logs has **Verbose logging** and **Open logs folder**. Every error shown in the window
has an **Open the log** link under it.

- `launcher.log`: this run, step by step: the folders above, sign-ins (never passwords), installs,
  updates, client builds, Play, and each error. The two runs before are `launcher.1.log` and
  `launcher.2.log`.
- `install.log` and `build.log`: everything the disc install and the client build printed, newest
  only.
- `game.log`: the game's own output, newest run; `game.1.log` is the run before.

Verbose logging adds each patch and other detail to `launcher.log`, and turns on the game's
network logs (`XIV_NETLOG`, `XIV_WINHTTP_LOG`).

### The client folder

- `client/source`: the sources, reset to main on each update. The build runs here and keeps the
  translated C (`generated/`), so the next build only redoes what changed.
- `client/builds/<version>/`: a finished client, `xivboot` and the `runtime.json` it was built
  from. The build is copied here only once it finished, then `current.json` points at it and older
  builds are removed.
- `client/current.json`: the build Play runs. If a rebuild fails, Play still starts the build
  already there and says the update failed.
- `client/app`: the app `xiv_install.py` makes.

## Building

Commands below run from `launcher/`. Needs Rust and the Tauri CLI (`cargo install tauri-cli --version "^2"`).

```sh
cd src-tauri
cargo tauri dev     # run it
cargo build         # compile only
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

It tags the commit `v<version>` and pushes the tag. `.github/workflows/launcher-release.yml` then
builds macOS (Apple silicon), Windows and Linux and publishes them as a release of this repository:
the Mac zip, the Windows installer, the Linux AppImage, and what Tauri's updater reads
(`latest.json`, signed with the updater key). Installed launchers update themselves from it. Only
a tag runs the workflow.

The workflow needs two secrets in this repository, `TAURI_SIGNING_PRIVATE_KEY` and
`TAURI_SIGNING_PRIVATE_KEY_PASSWORD`: the updater key from `cargo tauri signer generate` and its
password. Its public half goes in `plugins.updater.pubkey` in `tauri.conf.json`. Keep a copy of the key safe: without
it, installed launchers accept no update.

Any other release here must be a pre-release, or launchers take it for an update.

For a test build, run the workflow by hand: Actions › Launcher release › Run workflow. It builds
all three without the updater key and keeps them as that run's artifacts for a week. No tag,
release or update is made. A tag build stops at once if the updater key isn't set up.
