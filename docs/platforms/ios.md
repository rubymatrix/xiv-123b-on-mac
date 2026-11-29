# iPhone and iPad

Experimental. Built on a Mac with Xcode, from a FINAL FANTASY XIV folder already patched to 1.23b
(install it on the Mac first: [macos.md](macos.md)).

You need Xcode with its iOS platform, an Apple account signed in to Xcode, and the phone or
tablet connected with Developer Mode on.

```bash
.venv/bin/python tools/build_ios.py install --exe /path/to/ffxivgame.exe --login-host <host>
```

That builds the app for the device, signs it with the first matching identity and profile Xcode
has, and installs it. Copy the game folder into the app's Documents with Finder (the app shares
its files). `--login-host` lets the app reach your server's plain http login page.

To try it on a simulator first: `tools/build_ios.py run --exe /path/to/ffxivgame.exe`.

The touch controls show an on-screen gamepad. The frame rate drops
by itself when the device gets hot or the battery is low.

Developer notes: [ios-dev.md](ios-dev.md).
