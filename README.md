# QuanOS

A freestanding x86_64 kernel written in Rust. Boots under BIOS via **[Limine](https://github.com/limine-bootloader/limine)** (bootable **ISO** + HDD), draws a framebuffer console, handles interrupts (PIC + PIT + PS/2 keyboard), mounts a **FAT16** volume, can **`exec`** ring-3 ELF programs, and includes a live-ISO **`install`** path. Shell also covers **PCI**, **networking** (virtio-net / e1000), **USB (xHCI)**, and **camera** bring-up.

## Memory / segmentation (`.env`)

Edit the workspace [`.env`](.env) (see [`.env.example`](.env.example)), then rebuild the kernel. Values are baked in at compile time by [`kernel/build.rs`](kernel/build.rs):

| Key | Meaning |
|-----|---------|
| `PAGE_SIZE` | Frame size in bytes (must be `4096` today) |
| `HEAP_START` | Kernel heap virtual address |
| `HEAP_SIZE_MIB` | Heap size in MiB |
| `DF_STACK_PAGES` | Double-fault IST stack pages |
| `KERNEL_STACK_SIZE_KIB` | Limine stack size request (KiB) |
| `SEGMENTATION_USER` | `1` installs ring-3 user code/data GDT segments (required for `exec`) |
| `FS_LBA_START` | Absolute LBA of the FAT16 data partition (default `16384`) |

## Prerequisites

- Rust nightly (pinned by `rust-toolchain.toml`) with target `x86_64-unknown-none`
- QEMU (`brew install qemu`)
- `xorriso` (`brew install xorriso`) for the bootable ISO
- `mtools` (`brew install mtools`) for FAT seeding
- On Apple Silicon, QEMU/UTM emulates x86_64

```sh
rustup target add x86_64-unknown-none
rustup component add rust-src llvm-tools-preview
```

Vendored Limine binaries live in [`third_party/limine/limine-binary`](third_party/limine/limine-binary); `make dist` builds the host `limine` tool there.

## Disk / ISO (`dist/`)

```sh
make dist    # or: ./scripts/dist.sh
```

| Artifact | Role |
|----------|------|
| **`dist/quan-os.iso`** | Bootable CD (Limine El Torito) — **preferred for UTM** |
| **`dist/quan-os.img`** | Bootable IDE disk (Limine + FAT16 data @ `FS_LBA_START`) |
| **`dist/quan-os.qcow2`** | qcow2 of the disk (if `qemu-img` present) |

The ISO embeds `boot/install.img` (a copy of the HDD image) as a Limine module for the shell `install` command.

## Run (QEMU)

```sh
make run                 # ISO + blank install-target.img (default)
QUANOS_BOOT=disk make run   # boot the IDE .img instead
```

Focus the QEMU window to type (PS/2). Serial is also on stdio.

## UTM

1. **Emulate** → **Other** → **x86_64** → machine **i440FX**, **UEFI off**
2. Memory ≥ **256 MiB**
3. **Preferred:** CD/DVD → `dist/quan-os.iso`, boot from CD (Legacy BIOS)
4. Optional second IDE disk for `install`
5. Or IDE disk → `dist/quan-os.img` (映像类型 **磁盘映像**, 接口 **IDE**)
6. **Force PS/2 controller** for keyboard

Re-browse the ISO/disk after every `make dist` (UTM copies files).

## Shell commands

| Command | Action |
|---------|--------|
| `help` | List commands |
| `pwd` / `cd` / `ls` / `cat` / `write` / `touch` / `mkdir` / `rm` | FAT16 on the IDE data partition |
| `exec <file>` | Load a userspace ELF from FAT and run it in ring 3 (`HELLO` / `NANO` seeded by `make dist`) |
| `nano [file]` | Userspace nano-style editor (`^O` save, `^X` exit) |
| `install [drive]` | Text setup wizard: confirm disk → progress bar → reboot hint |
| `pci` / `net` / `ping` / `udp` / `usb` / `camera …` | Device bring-up |
| `mem` / `uptime` / `about` | System info |
| `reboot` / `halt` | Power control |

Limine cmdline (optional): `cmdline: exec=HELLO` in [`limine-hdd.conf`](limine-hdd.conf) / ISO [`limine.conf`](limine.conf) auto-runs a program before the prompt.

### Installer flow

1. Attach a **blank IDE disk** (UTM: 磁盘映像, 接口 IDE) **and** the ISO as CD
2. Boot from the CD — QuanOS offers **QuanOS Setup** (press `Y`)
3. Confirm erase (`Y`), wait for the progress bar, then reboot / remove CD
4. Or skip setup and run `install` later at `quan>`

## Tests

```sh
make check-boot   # ISO serial smoke → quan>
make check-net    # pci/net/usb/ping/camera via monitor keys
make check        # both
```

## Layout

- `kernel/src/` — `boot` (Limine), `arch`, `mem`, `bus`, `block`, `console`, `input`, `shell`, `fs`, `proc`, `net`, `usb`, `camera`
- `userspace/hello` — sample ring-3 ELF (`HELLO` on the data volume)
- `userspace/nano` — nano-style text editor (`NANO` on the data volume)
- `third_party/limine/` — Limine BIOS binaries + install tool source
- `scripts/` — `dist.sh`, `run.sh`, checks
- `design/` — boot/about ASCII banner

## Non-goals (current)

TCP/sockets/DHCP, MSI/IOAPIC, full USB hub/HID replacement, UEFI-first boot, Linux ABI / package manager.
