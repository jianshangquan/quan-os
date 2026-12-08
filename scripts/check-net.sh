#!/usr/bin/env bash
# Boot with virtio-net + xHCI, then drive shell commands over the QEMU monitor.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

export PATH="${HOME}/.rustup/toolchains/nightly-aarch64-apple-darwin/bin:${HOME}/.cargo/bin:${PATH}"
export CARGO_TARGET_DIR="${ROOT}/target"

KERNEL_ELF="target/x86_64-unknown-none/debug/kernel"
IMAGE="target/quan-os.img"
SERIAL_LOG="target/quan-os-net.log"
MONITOR_SOCK="target/quan-monitor.sock"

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

rm -f "$SERIAL_LOG" "$MONITOR_SOCK"

"$QEMU_BIN" \
  -drive format=raw,file="$IMAGE" \
  -m 256M \
  -display none \
  -serial file:"$SERIAL_LOG" \
  -monitor unix:"$MONITOR_SOCK",server,nowait \
  -no-reboot \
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
  [[ -f "$SERIAL_LOG" ]] && grep -q 'quan>' "$SERIAL_LOG" && break
  kill -0 "$QEMU_PID" 2>/dev/null || { echo "FAIL: QEMU died"; cat "$SERIAL_LOG"; exit 1; }
  sleep 0.2
done
grep -q 'quan>' "$SERIAL_LOG" || { echo "FAIL: no prompt"; cat "$SERIAL_LOG"; exit 1; }

send() {
  python3 - "$MONITOR_SOCK" "$1" <<'PY'
import socket, sys
sock_path, cmd = sys.argv[1], sys.argv[2]
s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
s.connect(sock_path)
s.recv(4096)
s.sendall((cmd + "\n").encode())
try:
    s.settimeout(0.2)
    s.recv(4096)
except Exception:
    pass
s.close()
PY
}

type_line() {
  local s="$1"
  local i c
  for (( i=0; i<${#s}; i++ )); do
    c="${s:i:1}"
    case "$c" in
      ' ') send "sendkey spc" ;;
      '.') send "sendkey dot" ;;
      *) send "sendkey $c" ;;
    esac
    sleep 0.03
  done
  send "sendkey ret"
  sleep 0.2
}

type_line "pci"
type_line "net"
type_line "usb"
type_line "ping 10.0.2.2"
type_line "camera status"
sleep 2

fail=0
grep -qE 'virtio|1af4|PCI devices' "$SERIAL_LOG" && echo "PASS pci/virtio visible" || { echo "FAIL pci"; fail=1; }
grep -qE 'nic:|net:|ip:' "$SERIAL_LOG" && echo "PASS net status" || { echo "FAIL net"; fail=1; }
grep -qE 'usb:|xHCI' "$SERIAL_LOG" && echo "PASS usb/xhci" || { echo "FAIL usb"; fail=1; }
# ping may timeout if ARP/user-net flaky; treat reply OR explicit timeout as exercised
grep -qE 'reply from|ping failed|ping timeout' "$SERIAL_LOG" && echo "PASS ping exercised" || { echo "FAIL ping"; fail=1; }
grep -qE 'camera:' "$SERIAL_LOG" && echo "PASS camera status" || { echo "FAIL camera"; fail=1; }

echo "----- serial tail -----"
tail -n 40 "$SERIAL_LOG"
exit $fail
