#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

export PATH="${HOME}/.rustup/toolchains/nightly-aarch64-apple-darwin/bin:${HOME}/.cargo/bin:${PATH}"
export CARGO_TARGET_DIR="${ROOT}/target"

"${ROOT}/scripts/dist.sh"

ISO="${ROOT}/dist/quan-os.iso"
IMAGE="${ROOT}/dist/quan-os.img"
INSTALL_TARGET="${ROOT}/dist/install-target.img"

QEMU_BIN="${QEMU_BIN:-qemu-system-x86_64}"
if ! command -v "$QEMU_BIN" >/dev/null 2>&1; then
  if [[ -x /opt/homebrew/bin/qemu-system-x86_64 ]]; then
    QEMU_BIN=/opt/homebrew/bin/qemu-system-x86_64
  elif [[ -x /usr/local/bin/qemu-system-x86_64 ]]; then
    QEMU_BIN=/usr/local/bin/qemu-system-x86_64
  else
    echo "qemu-system-x86_64 not found; install with: brew install qemu" >&2
    exit 1
  fi
fi

# Blank second IDE disk for `install` testing (primary slave).
if [[ ! -f "$INSTALL_TARGET" ]]; then
  dd if=/dev/zero of="$INSTALL_TARGET" bs=1m count=64 status=none 2>/dev/null \
    || dd if=/dev/zero of="$INSTALL_TARGET" bs=1M count=64 status=none
fi

BOOT_MODE="${QUANOS_BOOT:-iso}" # iso | disk

echo "==> launching QEMU ($QEMU_BIN) boot=${BOOT_MODE}"
if [[ "$BOOT_MODE" == "disk" ]]; then
  exec "$QEMU_BIN" \
    -machine pc \
    -drive format=raw,file="$IMAGE",if=ide,index=0 \
    -drive format=raw,file="$INSTALL_TARGET",if=ide,index=1 \
    -m 256M \
    -serial stdio \
    -no-reboot \
    -netdev user,id=net0 \
    -device virtio-net-pci,netdev=net0 \
    -device qemu-xhci,id=xhci \
    -device usb-mouse,bus=xhci.0
else
  # CD live + blank IDE disk for `install` (drive 0).
  exec "$QEMU_BIN" \
    -machine pc \
    -cdrom "$ISO" \
    -boot d \
    -drive format=raw,file="$INSTALL_TARGET",if=ide,index=0 \
    -m 256M \
    -serial stdio \
    -no-reboot \
    -netdev user,id=net0 \
    -device virtio-net-pci,netdev=net0 \
    -device qemu-xhci,id=xhci \
    -device usb-mouse,bus=xhci.0
fi
