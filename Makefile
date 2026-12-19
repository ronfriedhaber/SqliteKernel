NVME_IMAGE ?= build/sqlite-nvme.img
MACHINE ?= q35
SQL_PORT ?= 15432

.PHONY: run image release
run: image $(NVME_IMAGE)
	@MACHINE="$(MACHINE)" SQL_PORT="$(SQL_PORT)" sh tools/run-qemu.sh build/boot.img "$(NVME_IMAGE)"

release: image
	@python3 tools/release.py

build/sqlite-nvme.img: | tools/demo-disk.py
	@python3 tools/demo-disk.py $@

image:
	@cargo build -q --release -p kernel --target-dir build \
		--config "target.x86_64-unknown-none.rustflags=['--remap-path-prefix=$${CARGO_HOME:-$$HOME/.cargo}=/cargo', '--remap-path-prefix=$(CURDIR)=/workspace']"
	@nasm -f bin boot.asm -o build/boot.img
