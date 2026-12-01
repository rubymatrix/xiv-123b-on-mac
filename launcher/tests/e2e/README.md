# End-to-end tests

The launcher driven as a person uses it: each test starts a launcher, clicks and types in its window
through the test driver (`src-tauri/src/driver.rs`), and checks what the window shows, what the
launcher saved and what it sent to the local servers. The Rust unit tests (`cargo test`) cover the
parts underneath.

```sh
python3 tests/e2e/run.py --build              # build the debug launcher, make-manifest and make_7z, then run
python3 tests/e2e/run.py                      # run again without building
python3 tests/e2e/run.py -k Disc -v           # some of them
python3 tests/e2e/run.py --target ios-sim     # not wired yet: every test is skipped
python3 tests/e2e/run.py --target android     # not wired yet: every test is skipped
```

The desktop target runs `src-tauri/target/debug/xiv-launcher`. The window's files are built into the
binary, so a change under `ui/` needs `--build`. The launcher has no iOS or Android app yet; those
targets are there so the harness has a place for them.

`tools/driver.py` drives a launcher by hand: start it with `XIV_LAUNCHER_DRIVER=<port>`, then
`python3 tools/driver.py --port <port> text`, `click <selector>`, `fill`, `wait`, `eval`.

## Nothing real is touched

- `XIV_LAUNCHER_HOME`: each launcher keeps its config, data, logs, cache (patches, disc work), the
  client's sources (`source/`) and the game it installs (`game/`) in a temporary folder of its own.
- `XIV_LAUNCHER_OFFLINE`: the launcher asks nothing of the internet: no `runtime.json` from GitHub,
  no update check, and no built-in patch server. A local `XIV_PATCH_SERVER` still works.
- `XIV_LAUNCHER_HIDDEN`: the window stays off the screen and out of the Dock (`XIV_E2E_SHOW=1` to
  watch it).
- Servers are local (`servers.py`): a stand-in for meteor-web's sign-in and sign-up pages, and a
  static patch server with tiny generated ZiPatch files (`fixtures.py`), a manifest made by the
  launcher's own `make-manifest`, `news.json` and `runtime.json`. A server that is down is a closed
  local port.
- The client's sources are a local git repository (`XIV_LAUNCHER_CLIENT_REPO`) whose
  `tools/xiv_install.py` and `tools/build_posix.py` record their arguments and make a fake xivboot;
  `runtime.json` comes from the patch server (`XIV_LAUNCHER_RUNTIME_URL`).
- Disc images are generated (a few sectors of ISO 9660 holding `ffxivsetup.exe` and
  `data/data1.hdr`, packed with the `make_7z` example), checked against a table the test writes
  (`XIV_LAUNCHER_DISC_HASHES`).
- Native dialogs (the file picker, questions) and links leaving for the browser are stand-ins a
  test answers (`Driver.answer`) and reads (`Driver.dialogs`).
- Play runs a stand-in xivboot (`fake_xivboot`) that records its arguments and environment.

All of these are read only by debug builds; a release launcher ignores them. `XIV_E2E_KEEP=1` keeps
each test's folders for a look afterwards.

## What is covered

| Area | Tests |
|---|---|
| Start: the first run (game files, then an account), listed and own servers, an older launcher's remembered sign-in becoming an account | test_home |
| Accounts: adding one signs in, wrong password, empty fields, server down, a server by address, a saved password across a restart, typing it after a restart, sign out, switching, rename, remove | test_signin |
| Sign-up from the account form: passwords that differ, a taken name, a new account | test_signin |
| BahamutXIV: sign in and up over its JSON API (no e-mail, lengths checked first), its error codes, a rate limit's wait, found from a typed address, sign-out on the server, the session check before Play (signing in again with a saved password, or asking) | test_bahamut |
| Patching: up to date, applies game and boot patches (writes, deletes), keep patches, a dropped download resumed, a damaged patch refused, Cancel then carry on (no patch fetched twice, the partial one resumed) | test_patch |
| The manifest from `make-manifest` | test_patch |
| Disc image install: good `.7z`, bare `.iso`, `.bin`/`.cue`, another file, a damaged image, an archive that won't unpack, Cancel; then the patches | test_disc |
| Client rebuild check: missing then built, matches main, main moved on, `min_launcher` too new, a failed build, offline | test_client |
| Play: session, lobby and tick handed to xivboot, the log, a non-zero exit, a missing client, a missing ffxivgame.exe | test_play |
| News: banners, headlines, web links only, next banner, no news, no news file | test_news |
| Settings: every row by typing or Browse…, saved, survives a restart, resets, Cancel, a lobby host too long, an incomplete server row | test_settings |
| Launcher self-update check (offline: skipped cleanly) | test_home |
| Steam Deck stubs: platform detection, Add to Steam | test_deck |

## Not covered yet

- **Rollback and stopping at an older version**: not built yet.
- **Dropping a disc image on the window**: a native drag-and-drop no script can make; the file
  picker path is covered.
- **The launcher's own update** past the check: release builds only, and it needs a signed release.
- **The real client build and install** (`xiv_install.py`, `build_posix.py`): stand-ins run in
  their place. The real ones take minutes and the player's own game.
- **A real disc image**: the generated ones are tiny; a full-size dump's hash is in
  `disc::KNOWN`, and its inner ISO hashes are not sourced yet.
- **Windows, Linux and the Steam Deck**: the launcher's Linux and Windows parts are stubs until
  the client builds there. iOS and Android: no app yet.
