#!/usr/bin/env bash
# Headless boot smoke test: expect banner + prompt on serial, then quit QEMU.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

export PATH="${HOME}/.rustup/toolchains/nightly-aarch64-apple-darwin/bin:${HOME}/.cargo/bin:${PATH}"
export CARGO_TARGET_DIR="${ROOT}/target"

KERNEL_ELF="target/x86_64-unknown-none/debug/kernel"
IMAGE="target/quan-os.img"
SERIAL_LOG="target/quan-os-serial.log"

cargo build -p kernel --target x86_64-unknown-none
cargo run -p mkimage -- "$KERNEL_ELF" "$IMAGE"

QEMU_BIN="${QEMU_BIN:-qemu-system-x86_64}"
if ! command -v "$QEMU_BIN" >/dev/null 2>&1; then
  if [[ -x /opt/homebrew/bin/qemu-system-x86_64 ]]; then
    QEMU_BIN=/opt/homebrew/bin/qemu-system-x86_64
  elif [[ -x /usr/local/bin/qemu-system-x86_64 ]]; then
    QEMU_BIN=/usr/local/bin/qemu-system-x86_64
  else
    echo "qemu-system-x86_64 not found" >&2
    exit 1
  fi
fi

rm -f "$SERIAL_LOG"

"$QEMU_BIN" \
  -drive format=raw,file="$IMAGE" \
  -m 256M \
  -display none \
  -serial file:"$SERIAL_LOG" \
  -no-reboot \
  -monitor none \
  -netdev user,id=net0 \
  -device virtio-net-pci,netdev=net0 \
  -device qemu-xhci,id=xhci \
  -device usb-mouse,bus=xhci.0 &
QEMU_PID=$!

cleanup() {
  kill "$QEMU_PID" 2>/dev/null || true
  wait "$QEMU_PID" 2>/dev/null || true
}
trap cleanup EXIT

deadline=$((SECONDS + 60))
while (( SECONDS < deadline )); do
  if [[ -f "$SERIAL_LOG" ]] && grep -q 'quan>' "$SERIAL_LOG"; then
    echo "PASS: QuanOS banner/prompt found on serial"
    grep -E 'QuanOS|quan>|heap|PIC|PCI|net |xHCI|usb' "$SERIAL_LOG" || true
    exit 0
  fi
  if ! kill -0 "$QEMU_PID" 2>/dev/null; then
    echo "FAIL: QEMU exited early" >&2
    cat "$SERIAL_LOG" >&2 || true
    exit 1
  fi
  sleep 0.5
done

echo "FAIL: timed out waiting for quan> prompt" >&2
cat "$SERIAL_LOG" >&2 || true
exit 1
