# QuanOS

A freestanding x86_64 kernel written in Rust. Boots under BIOS via [`bootloader`](https://github.com/rust-osdev/bootloader) 0.11, draws a framebuffer console, handles interrupts (PIC + PIT + PS/2 keyboard), and runs an interactive shell.

## Prerequisites

- Rust nightly (pinned by `rust-toolchain.toml`) with target `x86_64-unknown-none`
- QEMU (`brew install qemu`)
- On Apple Silicon, QEMU emulates x86_64

```sh
rustup target add x86_64-unknown-none
rustup component add rust-src llvm-tools-preview
```

## Run

```sh
chmod +x scripts/run.sh scripts/check-boot.sh
./scripts/run.sh
```

Focus the QEMU window to type. Serial output is mirrored in your terminal.

### Shell commands

| Command   | Action                          |
|-----------|---------------------------------|
| `help`    | List commands                   |
| `echo`    | Print text                      |
| `clear`   | Clear the framebuffer           |
| `mem`     | Usable RAM and heap info        |
| `uptime`  | Seconds since boot (100 Hz PIT) |
| `about`   | Version banner                  |
| `reboot`  | Triple-fault-style reboot via KBC |
| `halt`    | Disable interrupts and halt     |

### Headless smoke test

```sh
./scripts/check-boot.sh
```

## Layout

- `kernel/` — `no_std` kernel (`x86_64-unknown-none`)
- `mkimage/` — host tool that wraps the kernel ELF into a BIOS disk image
- `scripts/` — build, run, and boot-check helpers
