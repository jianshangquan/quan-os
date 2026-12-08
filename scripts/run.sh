#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

# Prefer rustup toolchain over a broken Homebrew rustc.
export PATH="${HOME}/.rustup/toolchains/nightly-aarch64-apple-darwin/bin:${HOME}/.cargo/bin:${PATH}"
export CARGO_TARGET_DIR="${ROOT}/target"

KERNEL_ELF="target/x86_64-unknown-none/debug/kernel"
IMAGE="target/quan-os.img"

echo "==> building kernel"
cargo build -p kernel --target x86_64-unknown-none

echo "==> creating disk image"
cargo run -p mkimage -- "$KERNEL_ELF" "$IMAGE"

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

# NIC: virtio-net (primary). Alternate: -device e1000,netdev=net0
# USB: qemu-xhci + a simple device for enumeration smoke tests.
# Camera: attach a host webcam via UTM USB sharing or QEMU usb-host (platform-specific).
echo "==> launching QEMU ($QEMU_BIN)"
exec "$QEMU_BIN" \
  -drive format=raw,file="$IMAGE" \
  -m 256M \
  -serial stdio \
  -no-reboot \
  -netdev user,id=net0 \
  -device virtio-net-pci,netdev=net0 \
  -device qemu-xhci,id=xhci \
  -device usb-mouse,bus=xhci.0
