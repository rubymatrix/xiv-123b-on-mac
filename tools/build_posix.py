"""Build driver for FINAL FANTASY XIV 1.23b ffxivgame.exe (clang).

It builds for the machine it runs on: macOS on Apple silicon, or Linux on
x86-64 or ARM64 (docs/platforms/linux.md).

  python3 tools/build_posix.py meta --exe <ffxivgame.exe> --ghidra <meteor-decomp/build/ghidra>
        export recomp/meta/ffxivgame.1.23b.meta.json from meteor-decomp's Ghidra project
        (recomp/discovery/ExportFFXIV.java, headless, read-only)
  python3 tools/build_posix.py translate --exe <ffxivgame.exe>
        recomp/recomp.py --all into generated/ffxivgame (Square Enix code: gitignored)
  python3 tools/build_posix.py xivboot --exe <ffxivgame.exe> [--run] [-- args...]
        the boot test (host/xivboot.c): the translation plus the portable runtime
  python3 tools/build_posix.py xivboot --exe <ffxivgame.exe> --debug [--opt -O0]
        build/xivboot-dbg for lldb (tools/debug/xivdbg.sh): no LTO, -g on the translation so every
        source line is one /* guest-address: x86 */ instruction; objects in build/xiv-dbg

An object is rebuilt when it is missing, or older than its source or the
newest runtime header. That includes the generated code's objects, since
guest.h holds the Guest layout every translation compiles against.
"""
import argparse
import concurrent.futures
import glob
import hashlib
import json
import os
import platform
import re
import shlex
import subprocess
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import thirdparty  # noqa: E402  (vendored SDL3 and unshield)

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
META = 'recomp/meta/ffxivgame.1.23b.meta.json'
APPLY = 'recomp/meta/ffxivgame.1.23b.apply.json'
# functions the host may replace or watch (recomp.py --wraps; host/xiv_ui.c)
WRAPS = ','.join('ui_%s=%s' % m for m in re.findall(r'^ANIM\((\w+), (0x[0-9a-f]+)\)', open(
    os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), 'host/xiv_ui_wraps.h')).read(), re.M))  # Garlemald Client's code patches, translated in
WRAPS += ',key_repeat=0xd429b0'  # the keyboard's auto-repeat counter, paced in time (xiv_ui.c)
WRAPS += ',pad_repeat=0xd42940'  # the gamepad's auto-repeat counter, paced in time (xiv_ui.c)
WRAPS += ',window_arrange=0x925490'  # Sqwt Window arrange: the talk window's startup placement, centred (xiv_ui.c)
# hot functions run natively (host/xiv_native.c)
WRAPS += ',crt_memcpy=0x9d4600,crt_memmove=0x9d5110,crt_memset=0x9d2110,const_cache_a=0x423b90,const_cache_b=0x423a40,mat4_vec4=0x42ec50'
# the dev ticket login: NetworkModule's ctor and Update (host/xiv_direct_login.c, XIV_DIRECT_LOGIN)
WRAPS += ',net_ctor=0x4e0dc0,net_tick=0x4e30a0,net_session_login=0x4e1eb0'
# remote actors ground snap: ray start 1 above, and the snap log (host/xiv_groundsnap.c, XIV_SNAPLOG)
WRAPS += ',snap_ground=0x660f70,actor_setpos=0x7ce080'
# the client's Lua C++ bindings, watched by the probe (host/xiv_probe.c, XIV_PROBE)
WRAPS += ''.join(',lb_%s=0x%s' % (a, a) for a in re.findall(r'^LB\((\w+),', open(
    os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), 'host/xiv_probe_binds.h')).read(), re.M))
# The test plugin, when checked out at plugins/xivtest: its hooks
# (include/hooks.def) become wraps and its sources join the game's. A Lua
# binding the probe already wraps is chained by the plugin instead. Adding or
# removing the plugin needs a fresh `translate`.
TEST_PLUGIN = 'plugins/xivtest'
TEST_HOOKS = os.path.join(ROOT, TEST_PLUGIN, 'include', 'hooks.def')
HAS_TEST_PLUGIN = os.path.exists(TEST_HOOKS)
if HAS_TEST_PLUGIN:
    _BINDS = {a.lower() for a in re.findall(r',lb_(\w+)=', WRAPS)}
    with open(TEST_HOOKS, encoding='utf-8') as _f:
        _HOOKS = re.findall(r'^XT_HOOK\((\w+), (0x[0-9a-fA-F]+),', _f.read(),
                            re.M)
    WRAPS += ''.join(f',xt_{n}={a}' for n, a in _HOOKS
                     if f'{int(a, 16):x}' not in _BINDS)
GEN = 'generated/ffxivgame'
LINUX = sys.platform.startswith('linux')
# XIV_CPU=<flag> overrides the CPU, e.g. -march=native for a build that
# runs only on this machine.
if os.environ.get('XIV_CPU'):
    CPU = os.environ['XIV_CPU']
elif not LINUX:
    CPU = '-mcpu=apple-m1'
elif platform.machine() in ('aarch64', 'arm64'):
    CPU = '-march=armv8.2-a'
else:
    # Baseline x86-64. With -march=x86-64-v2 the optimized game stalls after
    # its first frame (docs/platforms/linux.md).
    CPU = '-march=x86-64'
JOBS = os.cpu_count() or 4
# every folder of our own headers: the runtime, its Win32 and graphics layers, the game host
INCLUDE_DIRS = ('runtime', 'runtime/portable', 'runtime/portable/winapi', 'runtime/portable/gfx', 'host', 'host/signin')
if HAS_TEST_PLUGIN:
    INCLUDE_DIRS += (TEST_PLUGIN + '/include', TEST_PLUGIN + '/src/core')
# glibc hides POSIX in strict C11, so Linux builds use gnu11
CFLAGS = ([
    '-O2', CPU, '-std=gnu11' if LINUX else '-std=c11', '-g',
    '-DRT_GUEST_WINDOW', '-DRT_GUEST_FIXED=0x20000000000ull',
    '-fno-strict-aliasing'
] + sum((['-I', d] for d in INCLUDE_DIRS), []) + ['-I', GEN])
# speed over build time: these are the game's code
GEN_FLAGS = ['-O3', CPU, '-flto=thin', '-w']
PORTABLE = ['runtime/runtime.c', 'runtime/portable/plat_posix.c', 'runtime/portable/gwin.c',
            'runtime/portable/gthread.c', 'runtime/portable/winapi/thunk.c', 'runtime/portable/winapi/pe.c',
            'runtime/portable/winapi/k32.c', 'runtime/portable/vfs.c',
            'runtime/portable/winapi/kobj.c', 'runtime/portable/winapi/k32_io.c',
            'runtime/portable/winapi/reg.c', 'runtime/portable/winapi/ole.c',
            'runtime/portable/winapi/k32_misc.c', 'runtime/portable/winapi/k32_xiv.c',
            'host/xiv_misc.c', 'runtime/portable/fiber.c', 'host/xiv_ui.c', 'host/xiv_probe.c', 'runtime/portable/sampler_posix.c',
            'host/xiv_native.c', 'host/xiv_direct_login.c', 'host/xiv_groundsnap.c',
            'host/xiv_discord.c',
            'platforms/linux/xivboot_linux.c' if LINUX
            else 'platforms/macos/app_icon.m']
if HAS_TEST_PLUGIN:
    PORTABLE += sorted(
        os.path.relpath(c, ROOT)
        for c in glob.glob(os.path.join(ROOT, TEST_PLUGIN, 'src/core/*.c')))
    PORTABLE.append(TEST_PLUGIN + '/src/hosts/recomp.c')


# Win32 shims on SDL3 (windowing, input, timers, sockets, audio), shared
# with FFXI, and a graphics back end (docs/renderers.md). XIV_GFX picks it:
# metal (the Mac's default), vulkan (Linux's default), gl, or null, which
# draws nothing.
HOST = ['runtime/portable/winapi/' + f for f in (
    'user32.c', 'input.c', 'autoinput.c', 'ws2.c', 'dinput.c', 'dsound.c',
    'd3d9.c', 'd3dx9.c', 'xaudio2.c')]
GFX = os.environ.get('XIV_GFX') or ('vulkan' if LINUX else 'metal')
if GFX not in ('metal', 'vulkan', 'gl', 'null') or (LINUX and GFX == 'metal'):
    raise SystemExit(f'XIV_GFX={GFX}: not a back end for this system')
HOST += ['runtime/portable/gfx/' + f for f in {
    'metal': ('sm_msl.c', 'gfx9_metal.m'),
    'vulkan': ('sm_glsl.c', 'gfx9_vulkan.c'),
    'gl': ('sm_glsl.c', 'gfx9_gl.c'),
    'null': ('gfx9_null.c',),
}[GFX]]


def pkg_config(*args):
    """pkg-config's output as a list, or SystemExit naming the package."""
    try:
        return subprocess.check_output(['pkg-config'] + list(args),
                                       text=True).split()
    except (OSError, subprocess.CalledProcessError):
        joined = ' '.join(args)
        raise SystemExit(f'pkg-config {joined} failed: install its '
                         'development package (docs/platforms/linux.md)'
                         ) from None


def glslang_libs(dirs, cxx):
    """Finds glslang in one of dirs.

    It is a shared library, or a static build (cmake's default) that needs
    its parts and the C++ library linked too. Returns the link flags and the
    folder it was found in.
    """
    for d in dirs:
        if (os.path.exists(d + '/libglslang.so')
                or os.path.exists(d + '/libglslang.dylib')):
            return ['-L' + d, '-lglslang',
                    '-lglslang-default-resource-limits'], d
        if os.path.exists(d + '/libglslang.a'):
            libs = ['-L' + d, '-lglslang', '-lglslang-default-resource-limits',
                    '-lMachineIndependent', '-lGenericCodeGen',
                    '-lOSDependent', '-lSPIRV', '-lSPIRV-Tools-opt',
                    '-lSPIRV-Tools', cxx]
            # older glslang keeps its process setup there
            if os.path.exists(d + '/libOGLCompiler.a'):
                libs.insert(libs.index('-lOSDependent'), '-lOGLCompiler')
            return libs, d
    where = ', '.join(dirs)
    raise SystemExit(f'glslang not found in {where} '
                     '(docs/renderers.md)')


def gfx_flags():
    """Returns the back end's compile flags and link flags.

    The compile flags are for the runtime's objects only, so changing back
    ends leaves the translated game's alone.

    Vulkan on the Mac is MoltenVK, as Android runs it. The loader, MoltenVK
    and glslang come from Homebrew:
      brew install molten-vk vulkan-loader vulkan-headers glslang
    Linux takes the loader and glslang from the system. OpenGL needs no
    libraries: gfx9_gl.c loads it through SDL. On the Mac it runs on
    Apple's OpenGL 4.1.
    """
    cflags = []
    libs = [] if LINUX else [
        '-framework', 'Metal', '-framework', 'QuartzCore',
        '-framework', 'Foundation', '-weak_framework', 'MetalFX']
    if GFX == 'vulkan' and LINUX:
        cflags = pkg_config('--cflags', 'vulkan')
        libs = pkg_config('--libs', 'vulkan')
        dirs = [d for d in (f'/usr/lib/{platform.machine()}-linux-gnu',
                            '/usr/lib64', '/usr/lib', '/usr/local/lib')
                if os.path.isdir(d)]
        libs += glslang_libs(dirs, '-lstdc++')[0]
    elif GFX == 'vulkan':
        brew = os.environ.get('HOMEBREW_PREFIX', '/opt/homebrew')
        cflags = ['-idirafter', brew + '/include']
        found, d = glslang_libs([brew + '/lib', '/usr/local/lib'], '-lc++')
        libs += ['-L' + brew + '/lib', '-lvulkan'] + found
        if (d != brew + '/lib'
                and not os.path.exists(brew + '/include/glslang')):
            cflags += ['-idirafter', os.path.dirname(d) + '/include']
    return cflags, libs


def sdl_flags():
    """SDL3: the vendored copy on the Mac, the system's on Linux."""
    return pkg_config('--cflags', 'sdl3') if LINUX else thirdparty.flags('sdl3')


def sdl_libs():
    return pkg_config('--libs', 'sdl3') if LINUX else thirdparty.libs('sdl3')


def sdl_build():
    if not LINUX:
        thirdparty.build('sdl3')


# The game opened from Finder: its folder and the sign-in window
# (platforms/macos/mac_signin.m), with ARC. Elsewhere the launcher or
# tools/xiv_login.py signs in and passes the session in XIV_ARGS.
SIGNIN = [] if LINUX else ['platforms/macos/mac_signin.m',
                           'host/signin/signin_core.m', 'host/xiv_args.c']
SIGNIN_LIBS = [] if LINUX else ['-framework', 'AppKit',
                                '-framework', 'Security']
SYS_LIBS = ['-lm', '-lpthread'] + (['-ldl'] if LINUX else [])


def lto_link_flags(cache):
    """The linker's ThinLTO cache and threads, and the PGO hook (d3d9.c)."""
    if LINUX:
        return ['-fuse-ld=lld', '-Wl,--thinlto-cache-dir=' + cache,
                f'-Wl,--thinlto-jobs={JOBS}']
    return ['-Wl,-U,___llvm_profile_write_file',
            '-Wl,-cache_path_lto,' + cache, f'-Wl,-mllvm,-threads={JOBS}']


def run(cmd):
    line = ' '.join(shlex.quote(c) for c in cmd)
    print('>', line if len(line) < 200 else line[:200] + ' ...', flush=True)
    subprocess.check_call(cmd, cwd=ROOT)


# XIV_PROGRESS: print "@progress <step> <done> <total>" lines for each step
# (translate, compile, link). tools/xiv_run.py shows them in its window.
PROGRESS = bool(os.environ.get('XIV_PROGRESS'))


def run_lto(cmd, cache, modules):
    """Runs the ThinLTO link with a progress bar.

    Each module the link compiles writes its cache file in `cache`, so files
    written since the link started count the modules done, out of
    `modules` (the bitcode objects). Modules reused from the cache are quick
    and not counted. A terminal gets a bar; a log gets a line per tenth.
    """
    import time
    line = ' '.join(shlex.quote(c) for c in cmd)
    print('>', line if len(line) < 200 else line[:200] + ' ...', flush=True)
    os.makedirs(os.path.join(ROOT, cache), exist_ok=True)
    start = time.time() - 1
    p = subprocess.Popen(cmd, cwd=ROOT)
    tty, shown = sys.stdout.isatty(), -1
    while p.poll() is None:
        time.sleep(0.5)
        try:
            done = sum(1 for e in os.scandir(os.path.join(ROOT, cache)) if e.stat().st_mtime >= start)
        except OSError:
            done = 0
        frac = min(done / modules, 1.0) if modules else 0
        elapsed = time.time() - start
        if PROGRESS:
            print('@progress link %d %d' % (min(done, modules), modules), flush=True)
            continue
        if tty:
            sys.stdout.write('\r  linking [%-40s] %3d%%  %d / %d modules  %ds ' % (
                '#' * int(frac * 40), 100 * frac, min(done, modules), modules, elapsed))
            sys.stdout.flush()
        elif int(frac * 10) > shown:
            shown = int(frac * 10)
            print('  linking %d%% (%d / %d modules, %ds)' % (100 * frac, min(done, modules), modules, elapsed), flush=True)
    if tty:
        print()
    if p.returncode:
        raise subprocess.CalledProcessError(p.returncode, cmd)
    print('  linked in %ds (modules not counted were reused from the cache)' % (time.time() - start), flush=True)


def newest_header():
    newest = 0
    for d in INCLUDE_DIRS:
        for f in glob.glob(os.path.join(ROOT, d, '*.h')) + glob.glob(
                os.path.join(ROOT, d, '*.def')):
            newest = max(newest, os.path.getmtime(f))
    return newest


def compile_stale(sources, objdir, extra=(), gen_flags=None):
    os.makedirs(os.path.join(ROOT, objdir), exist_ok=True)
    headers = newest_header()
    # objects built with other flags (a moved guest base, PGO) are stale whatever their age
    stamp = os.path.join(ROOT, objdir, '.flags')
    sig = repr((CFLAGS, list(extra), gen_flags or GEN_FLAGS))
    if not os.path.exists(stamp) or open(stamp).read() != sig:
        headers = float('inf')
    objs, jobs = [], []
    for s in sources:
        obj = os.path.join(objdir, os.path.splitext(os.path.basename(s))[0] + '.o')
        objs.append(obj)
        full = os.path.join(ROOT, obj)
        src_time = max(os.path.getmtime(os.path.join(ROOT, s)), headers)
        if not os.path.exists(full) or os.path.getmtime(full) < src_time:
            flags = CFLAGS + list(extra) + ((gen_flags or GEN_FLAGS) if s.startswith('generated/') else [])
            if s.endswith('.m'):  # Objective-C, references counted by hand unless the call says ARC
                flags = [f for f in flags if f != '-std=c11'] + ([] if '-fobjc-arc' in flags else ['-fno-objc-arc'])
            jobs.append(['clang', '-c'] + flags + [s, '-o', obj])
    if jobs:
        print('compiling %d of %d' % (len(jobs), len(sources)), flush=True)
        failed = []
        with concurrent.futures.ThreadPoolExecutor(max_workers=os.cpu_count() or 4) as ex:
            futures = {ex.submit(subprocess.call, c, cwd=ROOT): c for c in jobs}
            for n, f in enumerate(concurrent.futures.as_completed(futures), 1):
                if f.result():
                    failed.append(futures[f][-3])
                if PROGRESS:
                    print('@progress compile %d %d' % (n, len(jobs)), flush=True)
        if failed:
            raise SystemExit('compile failed: ' + ', '.join(failed))
    with open(stamp, 'w') as f:
        f.write(sig)
    return objs


def sha256(path):
    h = hashlib.sha256()
    with open(path, 'rb') as f:
        for chunk in iter(lambda: f.read(1 << 20), b''):
            h.update(chunk)
    return h.hexdigest()


def meta(exe, ghidra):
    head = glob.glob('/opt/homebrew/opt/ghidra/libexec/support/analyzeHeadless')
    if not head:
        raise SystemExit('Ghidra not found (brew install ghidra)')
    run([head[0], os.path.abspath(ghidra), 'ffxivgame', '-process', 'ffxivgame.exe', '-noanalysis', '-readOnly',
         '-scriptPath', 'recomp/discovery', '-postScript', 'ExportFFXIV.java', os.path.join(ROOT, META), sha256(exe), '1.23b'])


def extra_entries(exe):
    """recomp/meta/extra_entries.json's functions for this build of an exe (recomp.py --entries)"""
    with open(os.path.join(ROOT, 'recomp', 'meta', 'extra_entries.json')) as f:
        known = json.load(f).get(sha256(exe))
    return ['--entries', ','.join(known['entries'])] if known else []


def translate(exe):
    run([sys.executable, 'recomp/recomp.py', '--meta', META, '--apply', APPLY, '--image', exe, '--retail', exe, '--out',
         GEN, '--all', '--wraps', WRAPS] + extra_entries(exe))


def xivboot(exe, run_it, extra, debug=False, opt='-O1', pgo=None, hosts=()):
    if not os.path.exists(os.path.join(ROOT, GEN, 'table.c')):
        translate(exe)
    gen = sorted(os.path.relpath(p, ROOT) for p in glob.glob(os.path.join(ROOT, GEN, '*.c')))
    if debug:
        # lldb build: line tables and locals for the translation. No LTO, so
        # functions keep their own frames (b f_XXXXXXXX stops where you
        # expect). Objects stay in build/xiv-dbg and the binary's debug map
        # points at them, so no dsymutil step is needed.
        objs = compile_stale(gen, 'build/xiv-dbg/gen',
                             gen_flags=[opt, '-g', CPU, '-w'])
        sdl_build()
        gfx_cflags, gfx_libs = gfx_flags()
        objs += compile_stale(PORTABLE + HOST + ['host/xivboot.c'],
                              'build/xiv-dbg/obj', sdl_flags() + gfx_cflags)
        objs += compile_stale(SIGNIN, 'build/xiv-dbg/signin', ['-fobjc-arc'])
        run(['clang', '-o', 'build/xivboot-dbg', '-g', CPU]
            + (['-fuse-ld=lld'] if LINUX else [])
            + objs + sdl_libs() + gfx_libs + SIGNIN_LIBS + SYS_LIBS)
        if run_it:
            run(['build/xivboot-dbg', exe] + extra)
        return
    # Profile-guided optimization of the translation: --pgo gen, play, then
    # --pgo use. The code is branchy and the compiler cannot guess its hot
    # paths. gen builds into build/xiv-pgo and writes build/pgo/*.profraw
    # once XIV_PGO_FRAMES frames are drawn; use merges them.
    pgo_flags, gendir = [], 'build/xiv/gen'
    if pgo == 'gen':
        os.makedirs(os.path.join(ROOT, 'build/pgo'), exist_ok=True)
        pgo_flags, gendir = ['-fprofile-generate=' + os.path.join(ROOT, 'build/pgo')], 'build/xiv-pgo/gen'
    elif pgo == 'use':
        prof = os.path.join(ROOT, 'build/pgo/merged.profdata')
        raws = glob.glob(os.path.join(ROOT, 'build/pgo/*.profraw'))
        if raws:
            run(([] if LINUX else ['xcrun'])
                + ['llvm-profdata', 'merge', '-o', prof] + raws)
        if not os.path.exists(prof):
            raise SystemExit('--pgo use: no profile (build/pgo/merged.profdata); run a --pgo gen build first')
        pgo_flags, gendir = ['-fprofile-use=' + prof, '-Wno-profile-instr-out-of-date', '-Wno-profile-instr-unprofiled'], 'build/xiv-pgouse/gen'
    objs = compile_stale(gen, gendir, gen_flags=GEN_FLAGS + pgo_flags)
    sdl_build()
    gfx_cflags, gfx_libs = gfx_flags()
    objs += compile_stale(PORTABLE + HOST + ['host/xivboot.c'],
                          'build/xiv/obj', sdl_flags() + gfx_cflags)
    objs += compile_stale(SIGNIN, 'build/xiv/signin', ['-fobjc-arc'])
    # - ThinLTO: the translated functions call each other across 291 files,
    #   and inlining the small ones needs the whole program. The cache lets
    #   relinks reuse unchanged modules.
    # - d3d9.c's profile dump finds the profile runtime only in --pgo gen
    #   builds, so the Mac's linker is told it may be missing (-U).
    # - XIV_INLINE=<threshold>: LTO inlining experiments (import limit and
    #   inline threshold).
    inl = os.environ.get('XIV_INLINE')
    inl_flags = ['-Wl,-mllvm,-import-instr-limit=%d' % (int(inl) * 2), '-Wl,-mllvm,-inline-threshold=%s' % inl] if inl else []
    run_lto(['clang', '-o', 'build/xivboot', '-flto=thin', '-O3', CPU]
            + pgo_flags + inl_flags + lto_link_flags('build/xiv/lto-cache')
            + objs + sdl_libs() + gfx_libs + SIGNIN_LIBS + SYS_LIBS,
            'build/xiv/lto-cache', len(gen))
    if not LINUX:
        xiv_bundle(exe, hosts)
    with open(os.path.join(ROOT, 'build', 'xivboot.sha256'), 'w') as f:  # which ffxivgame.exe (xiv_run.py)
        f.write(sha256(exe) + '\n')
    if run_it:
        run(['build/xivboot', exe] + extra)


# the launcher programs: no game hooks, their own translation each (host/xivexe.c)
GAME_ONLY = (r'xiv_(ui|probe|native|direct_login|groundsnap|discord)\.c$'
             r'|^plugins/')
EXE_PORTABLE = [p for p in PORTABLE if not re.search(GAME_ONLY, p)]
EXE_HOST = [p for p in HOST if 'xaudio2' not in p] + ['runtime/portable/winapi/k32_launch.c', 'platforms/macos/ui_appkit.m', 'platforms/macos/webbrowser.m', 'runtime/portable/winapi/winhttp.c']


def program_meta(exe, name):
    """Returns the address map for this build of a launcher program.

    That is the recomp/meta/<name>.<build>.meta.json whose sha256 is the
    exe's (the disc's builds and the patched ones differ), and that sha256.
    """
    want = sha256(exe)
    for p in sorted(glob.glob(os.path.join(ROOT, 'recomp', 'meta', name + '.*.meta.json'))):
        with open(p) as f:
            m = re.search(r'"sha256":\s*"([0-9a-f]{64})"', f.read(4096))
        if m and m.group(1) == want:
            return os.path.relpath(p, ROOT), want
    raise SystemExit('%s: no address map for this build (sha256 %s) in recomp/meta/' % (exe, want))


def program_current(exe, name):
    """Whether build/bin/<name> was built from this exe (build/bin/<name>.sha256 says what from)."""
    stamp = os.path.join(ROOT, 'build', 'bin', name + '.sha256')
    return (os.path.exists(os.path.join(ROOT, 'build', 'bin', name)) and os.path.exists(stamp)
            and open(stamp).read().strip() == sha256(exe))


def program(exe, name, run_it, extra):
    """Builds build/bin/<name> (ffxivboot, ffxivlogin, ffxivupdater).

    The exe is translated with its address map into
    generated/<name>-<sha256 prefix> and linked with the shims the game
    uses. The updater replaces these programs, so build/bin/<name>.sha256
    records which build this is, for program_current.
    """
    if LINUX:
        raise SystemExit('exe: the launcher programs build on macOS only')
    meta_path, want = program_meta(exe, name)
    tag = '%s-%s' % (name, want[:12])
    gen_dir = 'generated/' + tag
    if not os.path.exists(os.path.join(ROOT, gen_dir, 'table.c')):
        run([sys.executable, 'recomp/recomp.py', '--meta', meta_path, '--image', exe,
             '--retail', exe, '--out', gen_dir, '--all'] + extra_entries(exe))
    gen = sorted(os.path.relpath(p, ROOT) for p in glob.glob(os.path.join(ROOT, gen_dir, '*.c')))
    objs = compile_stale(gen, f'build/{tag}/gen',
                         gen_flags=['-O2', CPU, '-w'])
    thirdparty.build('sdl3')
    objs += compile_stale(EXE_PORTABLE + EXE_HOST + ['host/xivexe.c'], 'build/exe/obj', thirdparty.flags('sdl3'))
    os.makedirs(os.path.join(ROOT, 'build/bin'), exist_ok=True)
    if PROGRESS:
        print('@progress link 0 1', flush=True)
    run(['clang', '-o', 'build/bin/' + name, CPU,
         '-Wl,-U,___llvm_profile_write_file'] + objs + thirdparty.libs('sdl3')
        + gfx_flags()[1] + ['-framework', 'WebKit', '-lm', '-lpthread'])
    if PROGRESS:
        print('@progress link 1 1', flush=True)
    with open(os.path.join(ROOT, 'build', 'bin', name + '.sha256'), 'w') as f:
        f.write(want + '\n')
    if run_it:
        run(['build/bin/' + name, exe] + extra)


XIV_APP = 'build/FINAL FANTASY XIV.app'
XIV_PLIST = '''<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>CFBundleExecutable</key><string>xivboot</string>
	<key>CFBundleIdentifier</key><string>local.ffxiv10.recomp</string>
	<key>CFBundleName</key><string>FINAL FANTASY XIV</string>
	<key>CFBundlePackageType</key><string>APPL</string>
	<key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
	<key>CFBundleShortVersionString</key><string>1.23b</string>
	<key>CFBundleVersion</key><string>1</string>
	<key>LSApplicationCategoryType</key><string>public.app-category.role-playing-games</string>
	<key>LSSupportsGameMode</key><true/>
	<key>NSHighResolutionCapable</key><true/>
	<key>NSAppTransportSecurity</key>@ATS@
</dict>
</plist>
'''


def exe_icns(exe, out):
    """Writes the exe's own icon as a .icns for an app bundle.

    The RT_GROUP_ICON and RT_ICON resources are put back together as a .ico
    and converted, from the player's file at build time. Returns False when
    the exe has no icon.
    """
    import struct
    import tempfile
    import pefile
    pe = pefile.PE(exe, fast_load=True)
    pe.parse_data_directories(directories=[pefile.DIRECTORY_ENTRY['IMAGE_DIRECTORY_ENTRY_RESOURCE']])
    types = {t.id: t for t in pe.DIRECTORY_ENTRY_RESOURCE.entries} if hasattr(pe, 'DIRECTORY_ENTRY_RESOURCE') else {}
    if 14 not in types or 3 not in types:
        return False

    def data(tid, name=None):
        for e in types[tid].directory.entries:
            if name is None or e.id == name:
                d = e.directory.entries[0].data.struct
                return pe.get_data(d.OffsetToData, d.Size)
        return b''
    grp = data(14)
    n = struct.unpack_from('<H', grp, 4)[0]
    images = [data(3, struct.unpack_from('<H', grp, 6 + 14 * i + 12)[0]) for i in range(n)]
    ico = bytearray(struct.pack('<HHH', 0, 1, n))
    off = 6 + 16 * n
    for i in range(n):
        ico += grp[6 + 14 * i:6 + 14 * i + 8] + struct.pack('<II', len(images[i]), off)
        off += len(images[i])
    for d in images:
        ico += d
    with tempfile.NamedTemporaryFile(suffix='.ico') as f:
        f.write(ico)
        f.flush()
        os.makedirs(os.path.dirname(out), exist_ok=True)
        return subprocess.call(['sips', '-s', 'format', 'icns', f.name, '--out', out], stdout=subprocess.DEVNULL,
                               stderr=subprocess.DEVNULL) == 0


def transport_security(hosts):
    """App Transport Security for the sign-in (host/signin/signin_core.m).

    The 1.23b login page is plain http, so plain http is allowed, but only to
    the login hosts (--login-host) and the local network.
    """
    ats = {'NSAllowsLocalNetworking': True}
    if hosts:
        ats['NSExceptionDomains'] = {h: {'NSExceptionAllowsInsecureHTTPLoads': True} for h in hosts}
    return ats


def login_hosts(values):
    """--login-host values as bare hosts: no scheme, port or path"""
    out = []
    for v in values or []:
        h = v.split('://', 1)[-1].split('/', 1)[0]
        h = h.rsplit(':', 1)[0] if h.count(':') == 1 else h
        if h and h not in out:
            out.append(h)
    return out


def plist_dict(d):
    """a dict of dicts and booleans as plist XML, on one line"""
    out = '<dict>'
    for k, v in d.items():
        out += '<key>%s</key>' % k.replace('&', '&amp;').replace('<', '&lt;')
        out += plist_dict(v) if isinstance(v, dict) else '<true/>' if v else '<false/>'
    return out + '</dict>'


def xiv_bundle(game_exe=None, hosts=()):
    """Hard-links build/xivboot into an app bundle, so macOS sees a game.

    Game Mode turns on when it runs full screen, and it shows ffxivgame.exe's
    icon. xiv_login.py starts this copy.
    """
    macos = os.path.join(ROOT, XIV_APP, 'Contents', 'MacOS')
    os.makedirs(macos, exist_ok=True)
    exe = os.path.join(macos, 'xivboot')
    if os.path.lexists(exe):
        os.remove(exe)
    os.link(os.path.join(ROOT, 'build', 'xivboot'), exe)
    plist = XIV_PLIST.replace('@ATS@', plist_dict(transport_security(hosts)))
    if game_exe and exe_icns(game_exe, os.path.join(ROOT, XIV_APP, 'Contents', 'Resources', 'AppIcon.icns')):
        plist = plist.replace('<key>CFBundleName</key>', '<key>CFBundleIconFile</key><string>AppIcon</string>\n\t<key>CFBundleName</key>')
    with open(os.path.join(ROOT, XIV_APP, 'Contents', 'Info.plist'), 'w') as f:
        f.write(plist)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('target', choices=('meta', 'translate', 'xivboot', 'exe'))
    ap.add_argument('--exe', required=True, help='ffxivgame.exe (1.23b, 2012.09.19.0001)')
    ap.add_argument('--ghidra', help='meteor-decomp/build/ghidra (meta)')
    ap.add_argument('--run', action='store_true')
    ap.add_argument('--debug', action='store_true', help='build/xivboot-dbg: -g translation, no LTO (for lldb)')
    ap.add_argument('--opt', default='-O1',
                    help='optimization for the translation in --debug builds '
                    '(-O0 shows every register local but runs slowly)')
    ap.add_argument('--pgo', choices=('gen', 'use'), help='profile-guided optimization: an instrumented build, or one using its profile')
    ap.add_argument('--name', help='exe: which launcher program (ffxivboot, ffxivlogin, ffxivupdater); default from --exe')
    ap.add_argument('--login-host', action='append',
                    help="xivboot: the login server's host (repeatable); the app allows plain http to it only")
    ap.add_argument('rest', nargs='*')
    a = ap.parse_args()
    exe = os.path.abspath(a.exe)
    if a.target == 'meta':
        meta(exe, a.ghidra or os.path.join(ROOT, '..', 'decomp', 'build', 'ghidra'))
    elif a.target == 'exe':
        program(exe, a.name or os.path.splitext(os.path.basename(exe))[0], a.run, a.rest)
    elif a.target == 'translate':
        translate(exe)
    else:
        xivboot(exe, a.run, a.rest, a.debug, a.opt, a.pgo, login_hosts(a.login_host))


if __name__ == '__main__':
    main()
