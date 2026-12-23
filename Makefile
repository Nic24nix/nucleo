TARGET       := x86_64-unknown-none
PROFILE      ?= release
KERNEL_BIN   := target/$(TARGET)/$(PROFILE)/nucleo-kernel
BUILD_DIR    := build
ISO_ROOT     := $(BUILD_DIR)/iso_root
ISO_PATH     := $(BUILD_DIR)/nucleo.iso
LIMINE_DIR   := $(BUILD_DIR)/limine
LIMINE_BRANCH := v9.x-binary

CARGO_FLAGS  := --target $(TARGET)
ifeq ($(PROFILE),release)
CARGO_FLAGS  += --release
endif

QEMU         := qemu-system-x86_64
QEMU_FLAGS   := -machine q35 -cpu qemu64,+smep,+smap -m 256M -no-reboot -no-shutdown -display none -serial stdio

.PHONY: all build iso run run-gui run-headless test clippy fmt clean limine

all: build

build:
	cargo build -p nucleo-kernel $(CARGO_FLAGS)

limine:
	@if [ ! -d "$(LIMINE_DIR)" ]; then \
		mkdir -p $(BUILD_DIR); \
		git clone --depth=1 --branch=$(LIMINE_BRANCH) https://github.com/limine-bootloader/limine.git $(LIMINE_DIR); \
		$(MAKE) -C $(LIMINE_DIR); \
	fi

iso: build limine
	rm -rf $(ISO_ROOT)
	mkdir -p $(ISO_ROOT)/boot/limine $(ISO_ROOT)/EFI/BOOT
	cp $(KERNEL_BIN) $(ISO_ROOT)/boot/nucleo.elf
	cp limine.conf $(ISO_ROOT)/boot/limine/limine.conf
	cp $(LIMINE_DIR)/limine-bios.sys $(ISO_ROOT)/boot/limine/
	cp $(LIMINE_DIR)/limine-bios-cd.bin $(ISO_ROOT)/boot/limine/
	cp $(LIMINE_DIR)/limine-uefi-cd.bin $(ISO_ROOT)/boot/limine/
	cp $(LIMINE_DIR)/BOOTX64.EFI $(ISO_ROOT)/EFI/BOOT/
	xorriso -as mkisofs -R -r -J \
		-b boot/limine/limine-bios-cd.bin \
		-no-emul-boot -boot-load-size 4 -boot-info-table -hfsplus \
		-apm-block-size 2048 --efi-boot boot/limine/limine-uefi-cd.bin \
		-efi-boot-part --efi-boot-image --protective-msdos-label \
		$(ISO_ROOT) -o $(ISO_PATH)
	$(LIMINE_DIR)/limine bios-install $(ISO_PATH)

run: iso
	$(QEMU) $(QEMU_FLAGS) -cdrom $(ISO_PATH)

run-headless: iso
	bash ./tests/qemu/check_m1.sh $(ISO_PATH)
	bash ./tests/qemu/check_m2.sh $(ISO_PATH)
	bash ./tests/qemu/check_m3.sh $(ISO_PATH)

run-gui: iso
	$(QEMU) -machine q35 -cpu qemu64,+smep,+smap -m 256M -no-reboot -no-shutdown -serial stdio -cdrom $(ISO_PATH)

test: run-headless

clippy:
	cargo clippy -p nucleo-kernel $(CARGO_FLAGS) -- -D warnings
	cargo clippy -p nucleo-mm -p nucleo-host-tests -- -D warnings

fmt:
	cargo fmt --all -- --check

clean:
	cargo clean
	rm -rf $(BUILD_DIR)
