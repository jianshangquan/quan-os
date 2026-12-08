# QuanOS — thin wrappers around scripts/
.PHONY: help dist run check check-boot check-net clean kernel

ROOT := $(abspath $(dir $(lastword $(MAKEFILE_LIST))))
SCRIPTS := $(ROOT)/scripts

help:
	@echo "QuanOS targets:"
	@echo "  make dist        build Limine ISO + HDD img (+ .qcow2) for UTM"
	@echo "  make run         dist + boot ISO in QEMU (QUANOS_BOOT=disk for .img)"
	@echo "  make kernel      cargo build kernel only"
	@echo "  make check       check-boot + check-net"
	@echo "  make check-boot  serial boot smoke test"
	@echo "  make check-net   pci/net/usb/ping smoke test"
	@echo "  make clean       remove dist/ and cargo target/"

dist:
	@$(SCRIPTS)/dist.sh

run:
	@$(SCRIPTS)/run.sh

kernel:
	@export PATH="$(HOME)/.rustup/toolchains/nightly-aarch64-apple-darwin/bin:$(HOME)/.cargo/bin:$$PATH"; \
	 export CARGO_TARGET_DIR="$(ROOT)/target"; \
	 cargo build -p kernel --target x86_64-unknown-none

check-boot:
	@$(SCRIPTS)/check-boot.sh

check-net:
	@$(SCRIPTS)/check-net.sh

check: check-boot check-net

clean:
	rm -rf "$(ROOT)/dist"
	rm -rf "$(ROOT)/target"
