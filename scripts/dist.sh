#!/usr/bin/env bash
# Build Limine BIOS HDD image + bootable ISO into dist/ for UTM/QEMU.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

export PATH="${HOME}/.rustup/toolchains/nightly-aarch64-apple-darwin/bin:${HOME}/.cargo/bin:/opt/homebrew/bin:/usr/local/bin:${PATH}"
export CARGO_TARGET_DIR="${ROOT}/target"
export RUSTFLAGS="${RUSTFLAGS:--C relocation-model=static}"

KERNEL_ELF="target/x86_64-unknown-none/debug/kernel"
HELLO_ELF="target/x86_64-unknown-none/debug/hello"
NANO_ELF="target/x86_64-unknown-none/debug/nano"
DIST_DIR="${ROOT}/dist"
IMAGE="${DIST_DIR}/quan-os.img"
ISO="${DIST_DIR}/quan-os.iso"
PAD_MIB="${UTM_DISK_MIB:-64}"
FS_LBA_START="${FS_LBA_START:-16384}"
BOOT_LBA_START=2048
BOOT_SECTORS=$((FS_LBA_START - BOOT_LBA_START))

LIMINE_DIR="${ROOT}/third_party/limine/limine-binary"
LIMINE_TOOL="${LIMINE_DIR}/limine"

mkdir -p "$DIST_DIR"

if [[ ! -x "$LIMINE_TOOL" ]]; then
  echo "==> building limine host tool"
  make -C "$LIMINE_DIR"
fi

echo "==> building kernel"
cargo build -p kernel --target x86_64-unknown-none

echo "==> building userspace hello + nano"
cargo build -p hello -p nano --target x86_64-unknown-none

BYTES=$((PAD_MIB * 1024 * 1024))
SECTORS=$((BYTES / 512))
PART_SECTORS=$((SECTORS - FS_LBA_START))
if (( BOOT_SECTORS < 2048 || PART_SECTORS < 2048 )); then
  echo "disk too small for boot + FAT data partitions" >&2
  exit 1
fi

echo "==> creating empty disk ${IMAGE} (${PAD_MIB} MiB)"
rm -f "$IMAGE"
dd if=/dev/zero of="$IMAGE" bs=1m count="$PAD_MIB" status=none 2>/dev/null \
  || dd if=/dev/zero of="$IMAGE" bs=1M count="$PAD_MIB" status=none

echo "==> writing MBR partition table (boot FAT @${BOOT_LBA_START}, data FAT16 @${FS_LBA_START})"
python3 - "$IMAGE" "$BOOT_LBA_START" "$BOOT_SECTORS" "$FS_LBA_START" "$PART_SECTORS" <<'PY'
import struct, sys
path, boot_start, boot_count, data_start, data_count = sys.argv[1], *[int(x) for x in sys.argv[2:]]
with open(path, "r+b") as f:
    mbr = bytearray(512)
    # Protective/legacy BIOS: two partitions
    def put(slot, bootable, ptype, start, count):
        off = 446 + slot * 16
        mbr[off] = 0x80 if bootable else 0x00
        mbr[off + 4] = ptype
        struct.pack_into("<I", mbr, off + 8, start)
        struct.pack_into("<I", mbr, off + 12, count)
    put(0, True, 0x0E, boot_start, boot_count)   # FAT16 LBA (boot / Limine)
    put(1, False, 0x06, data_start, data_count)  # FAT16 (data)
    mbr[510:512] = b"\x55\xAA"
    f.seek(0)
    f.write(mbr)
print(f"part0 boot start={boot_start} count={boot_count}")
print(f"part1 data start={data_start} count={data_count}")
PY

BOOT_IMG="${DIST_DIR}/boot.fat"
DATA_IMG="${DIST_DIR}/data.fat"
dd if="$IMAGE" of="$BOOT_IMG" bs=512 skip="$BOOT_LBA_START" count="$BOOT_SECTORS" status=none
dd if="$IMAGE" of="$DATA_IMG" bs=512 skip="$FS_LBA_START" count="$PART_SECTORS" status=none

format_fat16() {
  local img="$1" label="$2"
  local part_sectors=$(($(wc -c <"$img") / 512))
  if command -v newfs_msdos >/dev/null 2>&1; then
    newfs_msdos -F 16 -v "$label" -S 512 -s "$part_sectors" -h 16 -u 63 "$img"
    return
  fi
  if command -v mkfs.fat >/dev/null 2>&1; then
    mkfs.fat -F 16 -n "$label" "$img"
    return
  fi
  echo "need newfs_msdos or mkfs.fat" >&2
  exit 1
}

echo "==> formatting boot + data FAT16"
format_fat16 "$BOOT_IMG" QUANBOOT
format_fat16 "$DATA_IMG" QUANOS

put_file() {
  local img="$1" host="$2" dest="$3"
  if command -v mcopy >/dev/null 2>&1; then
    export MTOOLS_SKIP_CHECK=1
    mcopy -i "$img" "$host" "::$dest"
  else
    python3 "${ROOT}/scripts/fat16_add.py" "$img" "$host" "$dest"
  fi
}

echo "==> populating boot partition (Limine + kernel)"
# Create directories with mmd when available
if command -v mmd >/dev/null 2>&1; then
  export MTOOLS_SKIP_CHECK=1
  mmd -i "$BOOT_IMG" ::/boot || true
  mmd -i "$BOOT_IMG" ::/boot/limine || true
  mcopy -i "$BOOT_IMG" "$KERNEL_ELF" ::/boot/kernel.elf
  mcopy -i "$BOOT_IMG" "${ROOT}/limine-hdd.conf" ::/boot/limine/limine.conf
  mcopy -i "$BOOT_IMG" "${LIMINE_DIR}/limine-bios.sys" ::/boot/limine/limine-bios.sys
else
  # Flat root fallback (Limine also scans /limine.conf)
  put_file "$BOOT_IMG" "$KERNEL_ELF" KERNEL.ELF
  put_file "$BOOT_IMG" "${ROOT}/limine.conf" LIMINE.CON
  put_file "$BOOT_IMG" "${LIMINE_DIR}/limine-bios.sys" LIMINE.SYS
  # Adjust conf for flat layout when using 8.3 names — rewrite a flat limine.conf
  printf '%s\n' 'timeout: 0' '/QuanOS' '    protocol: limine' '    path: boot():/KERNEL.ELF' >"${DIST_DIR}/limine-flat.conf"
  put_file "$BOOT_IMG" "${DIST_DIR}/limine-flat.conf" LIMINE.CON
fi

echo "==> seeding data partition"
SEED_DIR="${DIST_DIR}/seed"
mkdir -p "$SEED_DIR"
printf 'QuanOS data volume\n' >"$SEED_DIR/README.TXT"
cp "$ROOT/design/quan-os.txt" "$SEED_DIR/BANNER.TXT" 2>/dev/null || true
if command -v mcopy >/dev/null 2>&1; then
  export MTOOLS_SKIP_CHECK=1
  mcopy -i "$DATA_IMG" "$SEED_DIR/README.TXT" ::README.TXT || true
  [[ -f "$SEED_DIR/BANNER.TXT" ]] && mcopy -i "$DATA_IMG" "$SEED_DIR/BANNER.TXT" ::BANNER.TXT || true
  mcopy -i "$DATA_IMG" "$HELLO_ELF" ::HELLO || true
  mcopy -i "$DATA_IMG" "$NANO_ELF" ::NANO || true
else
  put_file "$DATA_IMG" "$SEED_DIR/README.TXT" README.TXT
  [[ -f "$SEED_DIR/BANNER.TXT" ]] && put_file "$DATA_IMG" "$SEED_DIR/BANNER.TXT" BANNER.TXT
  put_file "$DATA_IMG" "$HELLO_ELF" HELLO
  put_file "$DATA_IMG" "$NANO_ELF" NANO
fi

echo "==> merging partitions into disk image"
dd if="$BOOT_IMG" of="$IMAGE" bs=512 seek="$BOOT_LBA_START" conv=notrunc status=none
dd if="$DATA_IMG" of="$IMAGE" bs=512 seek="$FS_LBA_START" conv=notrunc status=none

echo "==> limine bios-install → ${IMAGE}"
"$LIMINE_TOOL" bios-install "$IMAGE"

if command -v qemu-img >/dev/null 2>&1; then
  echo "==> writing ${DIST_DIR}/quan-os.qcow2"
  qemu-img convert -f raw -O qcow2 "$IMAGE" "${DIST_DIR}/quan-os.qcow2"
fi

# --- Bootable ISO (El Torito no-emul + Limine) ---
ISO_ROOT="${DIST_DIR}/iso-root"
rm -rf "$ISO_ROOT" "$ISO"
mkdir -p "$ISO_ROOT/boot/limine" "$ISO_ROOT/EFI/BOOT"
cp "$KERNEL_ELF" "$ISO_ROOT/boot/kernel.elf"
cp "${ROOT}/limine.conf" "$ISO_ROOT/boot/limine/limine.conf"
cp "${LIMINE_DIR}/limine-bios.sys" "$ISO_ROOT/boot/limine/"
cp "${LIMINE_DIR}/limine-bios-cd.bin" "$ISO_ROOT/boot/limine/"
cp "${LIMINE_DIR}/limine-uefi-cd.bin" "$ISO_ROOT/boot/limine/" 2>/dev/null || true
cp "${LIMINE_DIR}/BOOTX64.EFI" "$ISO_ROOT/EFI/BOOT/" 2>/dev/null || true
# Install payload module (full HDD image) + userspace ELFs for live `exec`/`nano`
cp "$IMAGE" "$ISO_ROOT/boot/install.img"
cp "$HELLO_ELF" "$ISO_ROOT/boot/hello.elf"
cp "$NANO_ELF" "$ISO_ROOT/boot/nano.elf"

if ! command -v xorriso >/dev/null 2>&1; then
  echo "xorriso required for bootable ISO (brew install xorriso)" >&2
  exit 1
fi

echo "==> writing bootable ISO → ${ISO}"
xorriso -as mkisofs \
  -R -J -V "QUANOS" \
  -b boot/limine/limine-bios-cd.bin \
  -no-emul-boot -boot-load-size 4 -boot-info-table \
  --efi-boot boot/limine/limine-uefi-cd.bin \
  -efi-boot-part --efi-boot-image --protective-msdos-label \
  "$ISO_ROOT" -o "$ISO"
"$LIMINE_TOOL" bios-install "$ISO"
rm -rf "$ISO_ROOT" "$BOOT_IMG" "$DATA_IMG"

echo "==> ready for UTM/QEMU:"
ls -lh "$IMAGE" "${DIST_DIR}/quan-os.qcow2" "$ISO" 2>/dev/null || true
cat <<'EOF'

Artifacts:
  dist/quan-os.iso   — bootable CD (Limine El Torito) — preferred for UTM
  dist/quan-os.img   — bootable IDE disk (Limine + FAT16 data)
  dist/quan-os.qcow2 — qcow2 of the disk image (if qemu-img present)

UTM (ISO — preferred):
  CD/DVD → dist/quan-os.iso, Legacy BIOS, boot from CD
  Optional 2nd IDE disk for `install`

UTM (disk):
  IDE → 磁盘映像 → dist/quan-os.img → 接口 IDE

Checklist:
  1. Emulate → Other → x86_64 → i440FX, UEFI off
  2. Force PS/2 controller for keyboard
  3. Memory ≥ 256 MiB
EOF
