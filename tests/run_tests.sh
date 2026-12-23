#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"
cargo build --release --locked
cargo test --release --locked --quiet
FZIP="$ROOT/target/release/ffzip"
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT

fail() {
	echo "FAIL: $*" >&2
	exit 1
}

mkdir -p "$TMP/in/sub"
python3 - "$TMP/in" <<'PY'
import os
import random
import sys

root = sys.argv[1]
lines = [f"row {i},some repeated text,{i * 7 % 1000},abcdefghij\n" for i in range(4000)]
open(os.path.join(root, "text.csv"), "w").write("".join(lines))
rng = random.Random(1234)
open(os.path.join(root, "random.bin"), "wb").write(rng.randbytes(200000))
open(os.path.join(root, "empty.bin"), "wb").write(b"")
open(os.path.join(root, "sub", "nested.txt"), "w").write("nested\n" * 100)
PY

cd "$TMP"
"$FZIP" c archive.zip in/text.csv in/random.bin in/empty.bin in/sub/nested.txt
unzip -tq archive.zip >/dev/null
if command -v 7z >/dev/null; then
	7z t -bd -bso0 -bsp0 archive.zip >/dev/null
fi
python3 "$ROOT/tests/interop.py" archive.zip \
	in/text.csv=in/text.csv in/random.bin=in/random.bin \
	in/empty.bin=in/empty.bin in/sub/nested.txt=in/sub/nested.txt

mkdir own unz sev
"$FZIP" x archive.zip own
unzip -q archive.zip -d unz
if command -v 7z >/dev/null; then
	7z x -y -bd -bso0 -bsp0 -osev archive.zip >/dev/null
fi
for f in in/text.csv in/random.bin in/empty.bin in/sub/nested.txt; do
	cmp "$f" "own/$f"
	cmp "$f" "unz/$f"
	if [ -d sev ]; then cmp "$f" "sev/$f"; fi
done

unzip -lv archive.zip | grep -E 'Stored.*in/random.bin' >/dev/null || fail "random data not stored"

python3 - "$TMP/foreign.zip" <<'PY'
import sys
import zipfile

with zipfile.ZipFile(sys.argv[1], "w") as z:
	z.writestr("a.txt", "hello world\n" * 100, compress_type=zipfile.ZIP_DEFLATED)
	z.writestr("b.bin", bytes(range(256)) * 10, compress_type=zipfile.ZIP_STORED)
PY
mkdir foreign
"$FZIP" x foreign.zip foreign
[ "$(head -1 foreign/a.txt)" = "hello world" ]
python3 -c 'import sys; sys.stdout.buffer.write(bytes(range(256)) * 10)' > expect.bin
cmp expect.bin foreign/b.bin

cp archive.zip bad.zip
python3 - "$TMP/bad.zip" <<'PY'
import sys

p = sys.argv[1]
b = bytearray(open(p, "rb").read())
b[len(b) // 2] ^= 0xff
open(p, "wb").write(b)
PY
if "$FZIP" x bad.zip badout >/dev/null 2>&1; then
	fail "corrupt archive accepted"
fi

if [ -x /usr/bin/time ]; then
	head -c 50000000 /dev/urandom > big.bin
	rss=$(/usr/bin/time -v "$FZIP" c big.zip big.bin 2>&1 | awk '/Maximum resident/ {print $6}')
	[ "$rss" -lt 200000 ] || fail "rss too high: $rss"
fi

echo "all tests passed"
