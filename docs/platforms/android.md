# Android

Experimental. ARM64 phones and tablets with Vulkan and a 48-bit address space. Tested on a Pixel
6a (about 24 fps in the world).

Built on your computer (macOS or Windows) from a FINAL FANTASY XIV folder already patched
to 1.23b, then installed over USB with adb.

You need the Android SDK and NDK 27.2 with their CMake and Ninja, and a Java (Android Studio has
all of them), and USB debugging on the phone.

```bash
python3 tools/android_deps.py                                    # SDL3 and glslang, once
python3 tools/build_android.py lib --exe /path/to/ffxivgame.exe
python3 tools/build_android.py apk
python3 tools/build_android.py install
python3 tools/build_android.py push-game --game "/path/to/FINAL FANTASY XIV"
python3 tools/build_android.py run
```

The app opens on a sign-in screen. Touch controls show an on-screen gamepad.
`build_android.py log` prints the app's log.

Developer notes: [android-dev.md](android-dev.md).
