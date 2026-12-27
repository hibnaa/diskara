#!/bin/sh
# Build the NTFS image used by crates/platform/tests/mft.rs. Needs root,
# mkntfs, ntfs-3g and FUSE. Usage: make_ntfs_fixture.sh OUTPUT
set -eu
out=$(readlink -f "$1")
work=$(mktemp -d)
trap 'umount "$work/m" 2>/dev/null || true; rm -rf "$work"' EXIT
mkdir "$work/m"
truncate -s 24M "$work/i"
mkntfs -F -q -Q -c 4096 -L FIXTURE "$work/i"
ntfs-3g -o streams_interface=windows "$work/i" "$work/m"
cd "$work/m"
mkdir -p deep/a/b/c "Türkçe klasör"
printf 'small' > deep/a/b/c/resident.txt
head -c 100000 /dev/zero | tr '\0' x > "Türkçe klasör/Işıklı İÇERİK.bin"
printf 'stream' > 'deep/plain.txt'
printf 'hidden data in a named stream' > 'deep/plain.txt:extra'
truncate -s 5M sparse.img
printf 'end' >> sparse.img
printf 'x' > links.txt
i=0
while [ $i -lt 40 ]; do
  ln links.txt "deep/hard link with a long name number $i.txt"
  i=$((i + 1))
done
ln -s deep/a symlink
printf 'gone' > removed.txt
rm removed.txt
mv deep/a/b "Türkçe klasör/moved"
cd /
umount "$work/m"
python3 - "$work/i" "$out" <<'P'
# Keep only the boot sector and file records. Format: u32 block index, 4 KiB.
import struct, sys
image = open(sys.argv[1], "rb").read()
with open(sys.argv[2], "wb") as out:
    for i in range(0, len(image), 4096):
        block = image[i:i + 4096]
        if i == 0 or any(block[r:r + 4] == b"FILE" for r in range(0, 4096, 1024)):
            out.write(struct.pack("<I", i // 4096) + block)
P
