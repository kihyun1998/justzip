#!/usr/bin/env bash
# Makes the sample archives beside this script, with tools other than justzip:
# GNU tar, gzip, Info-ZIP and Python on Linux, and through WSL the bsdtar that
# Windows ships, 7-Zip, Windows Explorer and Windows PowerShell 5.1. Explorer
# names files in the code page of the system, which has to be CP949, and the
# times of Explorer and PowerShell are those of Korea.
# Usage: make.sh <work folder on a Linux disk> <bsdtar.exe> <7z.exe> <powershell.exe>
set -euo pipefail

out=$(cd "$(dirname "$0")" && pwd)
work=$1
bsdtar=$2
sevenzip=$3
powershell=$4
export TZ=UTC LC_ALL=C.UTF-8

mkdir "$work"
cd "$work"

long_dir=tree/$(printf 'd%.0s' {1..60})/$(printf 'e%.0s' {1..60})
long_file=$long_dir/$(printf 'f%.0s' {1..70})
mkdir -p "$long_dir"
printf 'hello\n' >tree/hello.txt
printf '#!/bin/sh\necho run\n' >tree/run.sh
: >tree/empty
python3 -I - <<'EOF'
with open("tree/big.bin", "wb") as f:
    f.write(bytes(i * i // 7 % 251 for i in range(100_000)))
with open("sparse.bin", "wb") as f:
    for k in range(30):
        f.seek(k * 16384)
        f.write(bytes([ord("a") + k % 26]) * 4096)
    f.truncate(600_000)
with open("hole.bin", "wb") as f:
    f.truncate(100_000)
EOF
printf 'long\n' >"$long_file"
printf 'korean\n' >tree/한글.txt
ln -s hello.txt tree/link
ln tree/hello.txt tree/hard
chmod 755 tree tree/run.sh "$long_dir" "$(dirname "$long_dir")"
chmod 644 tree/hello.txt tree/empty tree/big.bin "$long_file" tree/한글.txt
find tree sparse.bin hole.bin -exec touch -h -d '2001-02-03T04:05:06Z' {} +
touch -d '2001-02-03T04:05:06.123456700Z' tree/run.sh
touch -d '2002-03-04T05:06:07Z' tree

pack() {
    local name=$1
    shift
    tar --sort=name --owner=0 --group=0 --numeric-owner -cf "$name" "$@"
}
pack gnutar-ustar.tar --format=ustar tree
pack gnutar-gnu.tar --format=gnu tree
pack gnutar-pax.tar --format=posix tree
pack sparse-oldgnu.tar --format=gnu -S sparse.bin hole.bin
pack sparse-pax-0.0.tar --format=posix -S --sparse-version=0.0 sparse.bin hole.bin
pack sparse-pax-0.1.tar --format=posix -S --sparse-version=0.1 sparse.bin hole.bin
pack sparse-pax-1.0.tar --format=posix -S --sparse-version=1.0 sparse.bin hole.bin

shared=$(mktemp -d -p "$out" work.XXXXXX)
trap 'rm -r "$shared"' EXIT
cp gnutar-pax.tar "$shared/in.tar"
(
    cd "$shared"
    "$bsdtar" -cf bsdtar-pax.tar --format pax @in.tar
    "$bsdtar" -cf bsdtar-ustar.tar --format ustar @in.tar
    mkdir files
    cp "$work/tree/hello.txt" "$work/tree/big.bin" files/
    "$sevenzip" a -ttar 7zip.tar ./files >/dev/null
)
mv "$shared"/bsdtar-pax.tar "$shared"/bsdtar-ustar.tar "$shared"/7zip.tar .

python3 -I - <<'EOF'
import tarfile

with tarfile.open("gnutar-pax.tar") as source, tarfile.open(
    "python-pax.tar", "w", format=tarfile.PAX_FORMAT
) as target:
    for member in source:
        target.addfile(member, source.extractfile(member) if member.isreg() else None)
EOF

for name in *.tar; do
    gzip -9n <"$name" >"$out/$name.gz"
done
cp gnutar-ustar.tar "$out/gnutar-ustar.tar"

printf 'some notes\n' >notes.txt
touch -d '2003-04-05T06:07:08Z' notes.txt
gzip -kN notes.txt
cp notes.txt.gz "$out/notes.gz"
gzip -n <notes.txt >"$out/no-name.gz"
cat notes.txt.gz <(printf 'and more\n' | gzip -1n) <(gzip -n </dev/null) >"$out/members.gz"
head -c 8000000 /dev/zero | gzip -9n >"$out/zeros.gz"
cp "$out/gnutar-ustar.tar.gz" "$out/holds-a-tar.gz"
cp "$out/notes.gz" "$out/holds-text.tar.gz"
python3 -I - "$out/all-header-fields.gz" <<'EOF'
import struct
import sys
import zlib

data = b"every optional field\n"
extra = b"Ap\x04\x00abcd"
header = b"\x1f\x8b\x08\x1f" + struct.pack("<IBB", 981173106, 2, 3)
header += struct.pack("<H", len(extra)) + extra + b"fields.txt\0" + b"a comment\0"
header += struct.pack("<H", zlib.crc32(header) & 0xFFFF)
packer = zlib.compressobj(9, zlib.DEFLATED, -15)
body = packer.compress(data) + packer.flush()
with open(sys.argv[1], "wb") as f:
    f.write(header + body + struct.pack("<II", zlib.crc32(data), len(data)))
EOF

mkdir zip
cp -a tree zip/tree
(cd zip && zip -qry "$out/infozip.zip" tree)
python3 -I - "$out/python.zip" <<'EOF'
import os
import sys
import zipfile

with zipfile.ZipFile(sys.argv[1], "w", zipfile.ZIP_DEFLATED) as z:
    for folder, folders, files in os.walk("tree"):
        folders.sort()
        z.write(folder)
        for name in sorted(files):
            path = os.path.join(folder, name)
            if not os.path.islink(path):
                z.write(path)
EOF
python3 -I - far.bin <<'EOF'
import random
import sys

random.seed(1)
start = bytes(random.randrange(256) for _ in range(3000))
with open(sys.argv[1], "wb") as f:
    f.write(start + bytes(60_000) + start + b"x" * 100_000 + start)
EOF

mkdir "$shared/zip"
cp gnutar-pax.tar "$shared/zip/in.tar"
mkdir "$shared/zip/files"
cp tree/hello.txt tree/big.bin far.bin "$shared/zip/files/"
cp tree/한글.txt "$shared/zip/files/"
touch -d '2001-02-03T04:05:06.123456700Z' "$shared"/zip/files/* "$shared/zip/files"
mkdir -p "$shared/zip/top/folder" "$shared/zip/top/empty"
printf 'hello\n' >"$shared/zip/top/hello.txt"
printf 'korean\n' >"$shared/zip/top/folder/한글.txt"
find "$shared/zip/top" -exec touch -d '2001-02-03T04:05:06Z' {} +
for name in plain zipcrypto aes; do
    printf '%s\n' "$name" >"$shared/zip/$name.txt"
done
cat >"$shared/zip/explorer.ps1" <<'EOF'
param([string]$Source, [string]$Zip)
$ErrorActionPreference = 'Stop'
[IO.File]::WriteAllBytes($Zip, [byte[]](0x50, 0x4B, 5, 6) + (New-Object byte[] 18))
(New-Object -ComObject Shell.Application).NameSpace($Zip).CopyHere($Source, 0x614)
$last = -1
while ($true) {
    Start-Sleep -Milliseconds 700
    $size = (Get-Item $Zip).Length
    if ($size -gt 22 -and $size -eq $last) {
        try { [IO.File]::Open($Zip, 'Open', 'Read', 'None').Close(); break } catch {}
    }
    $last = $size
}
EOF
(
    cd "$shared/zip"
    "$bsdtar" -cf bsdtar.zip --format zip @in.tar
    "$sevenzip" a -tzip -mm=Deflate64 -mx=9 7zip-deflate64.zip ./files >/dev/null
    "$sevenzip" a -tzip encrypted.zip plain.txt >/dev/null
    "$sevenzip" a -tzip -psecret encrypted.zip zipcrypto.txt >/dev/null
    "$sevenzip" a -tzip -psecret -mem=AES256 encrypted.zip aes.txt >/dev/null
    "$sevenzip" a -tzip lzma.zip plain.txt >/dev/null
    "$sevenzip" a -tzip -mm=LZMA lzma.zip files/hello.txt files/big.bin >/dev/null
    "$powershell" -NoProfile -ExecutionPolicy Bypass -File explorer.ps1 \
        -Source "$(wslpath -w files)" -Zip "$(wslpath -w .)\\explorer-cp949.zip"
    "$powershell" -NoProfile -Command \
        "\$ProgressPreference = 'SilentlyContinue'; Compress-Archive top powershell-5.1.zip"
)
mv "$shared"/zip/{bsdtar,7zip-deflate64,explorer-cp949,powershell-5.1}.zip "$out/"
mv "$shared/zip/encrypted.zip" "$out/7zip-encrypted.zip"
mv "$shared/zip/lzma.zip" "$out/7zip-lzma.zip"

mkdir "$shared/encrypted"
cd "$shared/encrypted"
mkdir secret
printf 'hello\n' >secret/small.txt
seq 400 >secret/text.txt
: >secret/empty.txt
touch -d '2001-02-03T04:05:06Z' secret/*.txt secret
for method in aes128 aes256 zipcrypt; do
    "$bsdtar" --format zip --options "zip:encryption=$method" --passphrase secret \
        -cf "bsdtar-$method.zip" secret
done
"$sevenzip" a -tzip -psecret 7zip-zipcrypto.zip ./secret >/dev/null
for bits in 128 192 256; do
    cp -r --preserve=timestamps secret "aes$bits"
    "$sevenzip" a -tzip -psecret "-mem=AES$bits" 7zip-aes.zip "./aes$bits" >/dev/null
done
"$sevenzip" a -tzip -pfirst -mem=AES256 7zip-two-passwords.zip ./secret/small.txt >/dev/null
"$sevenzip" a -tzip -psecond 7zip-two-passwords.zip ./secret/text.txt >/dev/null
printf '\003\000rest' >data-behind-deflate.bin
"$sevenzip" a -tzip -psecret -mem=AES128 7zip-data-behind-deflate.zip data-behind-deflate.bin >/dev/null
mv ./*.zip "$out/"

cp -r --preserve=timestamps secret "$work/secret"
cd "$work"
chmod 755 secret
chmod 644 secret/*.txt
ln -s text.txt secret/link
rm -f "$out/infozip-zipcrypto.zip"
zip -qry -P secret "$out/infozip-zipcrypto.zip" secret
zip -q - secret/small.txt secret/text.txt | cat >infozip-zipcloak.zip
python3 -I - infozip-zipcloak.zip <<'EOF'
import os
import pty
import sys

child, terminal = pty.fork()
if child == 0:
    os.execvp("zipcloak", ["zipcloak", sys.argv[1]])
for _ in range(2):
    asked = b""
    while b"password: " not in asked:
        asked += os.read(terminal, 100)
    os.write(terminal, b"secret\n")
try:
    while os.read(terminal, 1000):
        pass
except OSError:
    pass
sys.exit(os.waitstatus_to_exitcode(os.waitpid(child, 0)[1]))
EOF
mv infozip-zipcloak.zip "$out/"
