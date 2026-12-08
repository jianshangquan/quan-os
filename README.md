# QuanOS

A freestanding x86_64 kernel written in Rust. Boots under BIOS via [`bootloader`](https://github.com/rust-osdev/bootloader) 0.11, draws a framebuffer console, handles interrupts (PIC + PIT + PS/2 keyboard), and runs an interactive shell with **PCI**, **networking** (virtio-net / e1000), **USB (xHCI)**, and **camera** bring-up commands.

## Memory / segmentation (`.env`)

Edit the workspace [`.env`](.env) (see [`.env.example`](.env.example)), then rebuild the kernel. Values are baked in at compile time by [`kernel/build.rs`](kernel/build.rs):

| Key | Meaning |
|-----|---------|
| `PAGE_SIZE` | Frame size in bytes (must be `4096` today) |
| `HEAP_START` | Kernel heap virtual address |
| `HEAP_SIZE_MIB` | Heap size in MiB |
| `DF_STACK_PAGES` | Double-fault IST stack pages |
| `KERNEL_STACK_SIZE_KIB` | Bootloader kernel stack (KiB) |
| `SEGMENTATION_USER` | `1` installs ring-3 user code/data GDT segments |

```sh
# example
HEAP_SIZE_MIB=32 SEGMENTATION_USER=1  # or edit .env
cargo build -p kernel --target x86_64-unknown-none
```

## Prerequisites

- Rust nightly (pinned by `rust-toolchain.toml`) with target `x86_64-unknown-none`
- QEMU (`brew install qemu`)
- On Apple Silicon, QEMU/UTM emulates x86_64

```sh
rustup target add x86_64-unknown-none
rustup component add rust-src llvm-tools-preview
```

## Run (QEMU)

```sh
chmod +x scripts/*.sh
./scripts/run.sh
```

Default QEMU flags include:

- `-netdev user,id=net0 -device virtio-net-pci,netdev=net0`
- `-device qemu-xhci -device usb-mouse`

Focus the QEMU window to type. Serial output is mirrored in your terminal.

### Alternate NIC (e1000)

```sh
qemu-system-x86_64 -drive format=raw,file=target/quan-os.img -m 256M -serial stdio \
  -netdev user,id=net0 -device e1000,netdev=net0 \
  -device qemu-xhci,id=xhci -device usb-mouse,bus=xhci.0
```

## UTM

1. Build `target/quan-os.img` with `./scripts/run.sh` (quit QEMU after build) or `mkimage`.
2. Create an **Emulated** x86_64 VM, **Legacy BIOS** (not UEFI).
3. Import `quan-os.img` as a raw disk.
4. Add a virtio-net or e1000 NIC if UTM exposes device options; otherwise use the image with QEMU flags above.
5. For a real webcam: use **USB sharing** / passthrough so the guest xHCI sees a UVC device. Then `camera status` / `camera start`.

## Shell commands

| Command | Action |
|---------|--------|
| `help` | List commands |
| `pci` | List PCI devices |
| `net` | NIC / IP / stats |
| `ping <ip>` | ICMP echo (default guest IP `10.0.2.15`, gateway `10.0.2.2`) |
| `udp <ip> <port> <msg>` | Send a UDP datagram |
| `usb` | List USB devices on xHCI |
| `camera status\|start\|stop\|snap` | UVC / preview (test pattern until isochronous UVC is fully wired) |
| `mem` / `uptime` / `about` | System info |
| `reboot` / `halt` | Power control |

## Tests

```sh
./scripts/check-boot.sh   # banner + prompt
./scripts/check-net.sh    # pci/net/usb/ping/camera via monitor keys
```

## Layout

- `kernel/` — `no_std` kernel (`x86_64-unknown-none`)
- `mkimage/` — host tool → BIOS disk image
- `scripts/` — build, run, and check helpers

## Real hardware notes

- Boot requires **BIOS** (or CSM); UEFI needs an APIC path not in this tree yet.
- Networking: virtio-net (VMs) or Intel e1000-compatible NICs.
- USB: PCI xHCI controllers (`class 0C:03:30`).
- Camera: USB Video Class devices; full isochronous streaming is progressive — bring-up uses enumeration + framebuffer preview helpers.

## Non-goals (current)

TCP/sockets/DHCP, MSI/IOAPIC, full USB hub/HID replacement, Wi-Fi/Bluetooth/audio.
