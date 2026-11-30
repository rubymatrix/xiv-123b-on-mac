"""Report an XIV_SAMPLE profile: where the samples fell, overall and per thread.

  python3 tools/debug/xiv_sample.py <samples.bin> --slide 0x... \\
      [--binary build/xivboot] [--top 40] [--tid N] [--after SECONDS]

Samples are the 72-byte records runtime/portable/sampler_posix.c writes
(pc, lr, tid, ms, six return addresses). PCs are mapped to symbols with
`nm -n`. --slide is the load slide: xivboot logs sampler_start's runtime
address as "[sample] ... sampler_start at 0x...".
"""
import argparse
import bisect
import collections
import re
import struct
import subprocess
import sys


def symbols(binary):
    out = subprocess.run(['nm', '-n', '--defined-only', binary], capture_output=True, text=True).stdout
    addrs, names = [], []
    for line in out.splitlines():
        parts = line.split()
        if len(parts) == 3 and parts[1].lower() == 't':
            addrs.append(int(parts[0], 16))
            names.append(parts[2].lstrip('_'))
    return addrs, names


def text_end(binary):
    """Returns the end of the code section.

    That is Mach-O's __text (from otool), or an ELF's .text (Android's
    libmain.so).
    """
    with open(binary, 'rb') as f:
        head = f.read(64)
        if head[:4] == b'\x7fELF':
            shoff, = struct.unpack_from('<Q', head, 0x28)
            shentsize, shnum, shstrndx = struct.unpack_from('<HHH', head, 0x3A)
            f.seek(shoff)
            secs = [struct.unpack_from('<IIQQQQ', f.read(shentsize)) for _ in range(shnum)]
            f.seek(secs[shstrndx][4])
            strtab = f.read(secs[shstrndx][5])
            for name, _type, _flags, addr, _off, size in secs:
                if strtab[name:strtab.index(b'\0', name)] == b'.text':
                    return addr + size
            raise SystemExit('no .text in ' + binary)
    out = subprocess.run(['sh', '-c', "otool -l %s | awk '/sectname __text/{f=1} f&&/addr/{a=$2} f&&/size/{print a\" \"$2; exit}'" % binary],
                         capture_output=True, text=True).stdout.split()
    return int(out[0], 16) + int(out[1], 16)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('samples')
    ap.add_argument('--binary', default='build/xivboot')
    ap.add_argument('--slide', type=lambda s: int(s, 0), required=True, help='runtime address of main minus its nm address')
    ap.add_argument('--top', type=int, default=40)
    ap.add_argument('--tid', type=int, help='only this thread')
    ap.add_argument('--after', type=float, default=0, help='only samples this many seconds after launch')
    a = ap.parse_args()
    addrs, names = symbols(a.binary)
    end = text_end(a.binary)
    data = open(a.samples, 'rb').read()
    n = len(data) // 72
    by_fn = collections.Counter()
    by_tid = collections.Counter()
    by_tid_fn = collections.defaultdict(collections.Counter)
    for i in range(n):
        pc, lr, tid, ms, *fr = struct.unpack_from('<QQII6Q', data, 72 * i)
        if ms < a.after * 1000:
            continue
        if a.tid and tid != a.tid:
            continue
        k = bisect.bisect_right(addrs, pc - a.slide) - 1
        # In a system library: name it [sys] plus the nearest caller in ours.
        if pc - a.slide >= end:
            fn = '[sys] ?'
            for r in [lr] + fr:
                if r and 0 < r - a.slide < end:
                    k = bisect.bisect_right(addrs, r - a.slide) - 1
                    fn = '[sys] ' + names[k]
                    break
        else:
            fn = names[k] if k >= 0 else '?'
        by_fn[fn] += 1
        by_tid[tid] += 1
        by_tid_fn[tid][fn] += 1
    total = sum(by_fn.values())
    print('%d samples' % total)
    print('\nthreads:')
    for tid, c in by_tid.most_common(10):
        top = ', '.join('%s %d%%' % (f, 100 * k // c) for f, k in by_tid_fn[tid].most_common(4))
        print('  %8d %5.1f%%  %s' % (tid, 100.0 * c / total, top))
    print('\nfunctions:')
    for fn, c in by_fn.most_common(a.top):
        print('  %5.1f%%  %s' % (100.0 * c / total, fn))


if __name__ == '__main__':
    main()
