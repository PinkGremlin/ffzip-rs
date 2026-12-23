#!/usr/bin/env python3
import sys
import zipfile


def main():
    if len(sys.argv) < 3:
        print("usage: interop.py archive.zip arcname=file ...", file=sys.stderr)
        return 2
    archive = sys.argv[1]
    pairs = []
    for arg in sys.argv[2:]:
        if "=" not in arg:
            print("bad pair: " + arg, file=sys.stderr)
            return 2
        name, path = arg.split("=", 1)
        pairs.append((name, path))
    with zipfile.ZipFile(archive) as z:
        bad = z.testzip()
        if bad is not None:
            raise SystemExit("bad crc: " + bad)
        names = set(z.namelist())
        for name, path in pairs:
            if name not in names:
                raise SystemExit("missing entry: " + name)
            data = z.read(name)
            expect = open(path, "rb").read()
            if data != expect:
                raise SystemExit("mismatch: " + name)
    print("interop ok: %d entries" % len(pairs))
    return 0


if __name__ == "__main__":
    sys.exit(main())
