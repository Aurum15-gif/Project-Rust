.PHONY: check check-audit check-boot check-desktop check-build-transaction doctor preflight bootstrap-toolchain build native-build test boot-test qemu-user-write-return-test qemu-user-exit-status-test qemu-init-test qemu-power-test qemu-save-test qemu-ext4-test busybox-fixture busybox-test usb-stick desktop debian-fixture system system-test desktop-stick install-stick windows-probe debian-test debian-vulkan-test clean

# Keep the complete host-side gate, but expose bounded groups so failures can
# be reproduced without rerunning every source/reference suite.
check: check-audit check-boot check-desktop check-build-transaction

check-audit:
	python3 tools/check_abi.py
	python3 -m py_compile tools/*.py
	python3 tools/test_check_groups.py
	bash -n tools/build_desktop.sh build.sh tools/run_qemu.sh tools/bootstrap_toolchain.sh tools/install_rust_toolchain.sh tools/build_busybox_fixture.sh tools/make_busybox_ext4_fixture.sh tools/build_nvidia_driver.sh tools/make_usb_stick.sh tools/make_desktop_stick.sh tools/make_install_stick.sh tools/put_desktop.sh

check-boot:
	tools/test_nvidia_layer.sh
	cd kernel/rust && cargo test --locked --quiet
	python3 tools/test_abi.py
	python3 tools/test_relocations.py
	python3 tools/test_artifact_verifier.py
	python3 tools/test_environment.py
	python3 tools/test_bootstrap_toolchain.py
	python3 tools/test_native_preflight.py
	python3 tools/test_ci_workflow.py
	python3 tools/test_ci_scope.py
	python3 tools/test_qemu_boot.py
	python3 tools/test_qemu_busybox.py
	python3 tools/test_qemu_debian.py
	bash -n tools/make_debian_ext4_fixture.sh
	bash -n tools/make_system.sh
	bash -n tools/debian_system.sh
	for file in devices desktop session program; do sh -n system/$$file || exit 1; done
	bash -n tools/make_windows_probe.sh
	python3 tools/test_qemu_fault_delivery.py
	python3 tools/test_qemu_double_fault_delivery.py
	python3 tools/test_qemu_user_write_return.py
	python3 tools/test_qemu_user_exit_status.py
	python3 tools/test_qemu_init.py
	python3 tools/test_qemu_power.py
	python3 tools/test_qemu_save.py
	python3 tools/test_run_qemu.py
	python3 tools/test_ext4_writeback.py
	python3 tools/test_ext4_boot.py

# Needs libxkbcommon-dev, libpixman-1-dev, fonts-inter and xwayland.
check-desktop:
	cd desktop && cargo test --locked --quiet

check-build-transaction:
	python3 tools/test_build_transaction.py

doctor:
	python3 tools/check_environment.py

bootstrap-toolchain:
	tools/bootstrap_toolchain.sh

build: check
	$(MAKE) native-build

# Use after the bounded host checks have already passed (for example, in CI).
native-build:
	./build.sh

qemu-user-write-return-test: native-build
	python3 tools/qemu_user_write_return_test.py --timeout 90

qemu-user-exit-status-test: native-build
	python3 tools/qemu_user_exit_status_test.py --timeout 90

# Boot with a probe executable stored as /init in the ext4 image, then with a
# non-executable /init. Requires rustc and e2fsprogs.
qemu-init-test: native-build
	python3 tools/qemu_init_test.py --timeout 90

# Restart and turn off the computer from a program, and install a system. Requires rustc and e2fsprogs.
qemu-power-test: native-build
	$(MAKE) busybox-fixture
	python3 tools/qemu_power_test.py

# Read and save files on a slow disk while another program runs. Requires rustc and e2fsprogs.
qemu-save-test: native-build
	python3 tools/qemu_save_test.py

# Exercise on-disk extent trees in temporary images. Requires e2fsprogs.
qemu-ext4-test: native-build
	python3 tools/qemu_ext4_test.py

# Build the pinned BusyBox binary and a separate ext4 image for Stage 6.
busybox-fixture:
	tools/build_nvidia_driver.sh
	tools/build_busybox_fixture.sh

# Stage 6 done-when test: the image's /init (#!/bin/sh) runs the script under
# BusyBox sh, which must print its ordered markers.
busybox-test: native-build
	$(MAKE) busybox-fixture
	python3 tools/qemu_busybox_test.py --timeout 120

test: build
	./tools/run_qemu.sh

boot-test: build
	python3 tools/qemu_boot_test.py

preflight:
	python3 tools/check_environment.py --require-build

# The files for a USB stick that tries the target PC's graphics card.
usb-stick: native-build
	$(MAKE) busybox-fixture
	tools/make_usb_stick.sh

# The desktop for Debian. Needs Docker.
desktop:
	tools/build_desktop.sh

# Stage 7 acceptance gate; the fixture is built separately with root privileges.
debian-fixture:
	bash tools/make_debian_ext4_fixture.sh

# The system of the PC, without the desktop. Needs root, like the fixture.
system:
	bash tools/make_system.sh

# Install that system from a stick, start it from the disk and from another stick, and use it with mouse and
# keyboard. Needs e2fsprogs and mtools.
system-test: native-build desktop
	$(MAKE) install-stick desktop-stick
	python3 tools/qemu_system_test.py
	python3 tools/qemu_system_test.py --stick build/desktop-stick

# The files for a USB stick that starts the system without touching the computer's disk.
desktop-stick:
	tools/make_desktop_stick.sh .debian-fixture/system.img desktop/target/release/project-rust-desktop build/desktop-stick

# The files for a USB stick that installs the system, after a question. Everything on the disk is lost.
install-stick:
	tools/build_busybox_fixture.sh --program
	tools/make_install_stick.sh .debian-fixture/system.img build/install-stick desktop/target/release/project-rust-desktop

# The program for Windows that the Debian test runs.
windows-probe:
	tools/make_windows_probe.sh

debian-test: native-build desktop
	$(MAKE) windows-probe
	python3 tools/qemu_debian_test.py --timeout 180
	python3 tools/qemu_debian_test.py --timeout 180 --graphics

debian-vulkan-test: native-build desktop
	python3 tools/qemu_debian_test.py --timeout 180 --vulkan

clean:
	@if ! mkdir .build.lock 2>/dev/null; then printf 'Cannot clean while a native build or another cleanup is active.\n' >&2; exit 1; fi; \
	trap 'rmdir .build.lock' EXIT; \
	rm -rf build
