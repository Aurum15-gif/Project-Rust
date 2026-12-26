# Starting the computer

## The loader

`boot/uefi/loader.rs` runs as a UEFI program. It

1. finds a 32-bit RGB or BGR screen (GOP) and the ACPI tables,
2. reads `EFI/PROJECT/KERNEL.BIN` into an 8 MiB region. The file starts with a 32-byte
   header; magic, version, entry point and memory size are checked,
3. reads `EFI/PROJECT/APTRAMP.BIN`, the 4 KiB page on which the other processors start,
   to an address below 1 MiB,
4. reads `EFI/PROJECT/DISK.IMG` into memory, if there is such a file,
5. fills in the boot information block,
6. ends the firmware's services, disables interrupts and jumps to the kernel with the
   address of the block in `RDI`.

`GetMemoryMap` and `ExitBootServices` belong together: any firmware call between them
can change the memory map and make the second one fail. So nothing is called between
them, and a failure repeats both, three times at most. After that, and after success, no
firmware service may be used any more.

`kernel/rust/src/boot_info.rs` defines the header and the block. Both programs compile
this file. A change of the layout needs a new version number, because the kernel refuses
a block with another version or size. The block, the kernel image, the memory map and
the low page stay reserved.

## A disk in memory

With `EFI/PROJECT/DISK.IMG`, Project Rust starts from a USB stick and leaves the computer's own disk
alone. The file is an ext4 file system like that of the disk, in whole pages. The loader
reads all of it, so programs use it as fast as other memory, but a large one makes the start longer, and it
takes its size from the memory of programs. Changes are lost when the computer is turned off.
If the file is there but cannot be read, the start ends with a message.

`free_disk` (`firmware/inventory.rs`) counts this memory as free, so that the kernel maps it like all
other, and the page allocator gives it to the disk before anything else. The
driver of the disk then works as always, but `bus/nvme/memory.rs` carries out its commands, and the
controller is not started for it.

Only in such a start do programs find the computer's own disk, as `/dev/nvme0n1` (`syscall/disk_device.rs`), which
only root can use. The controller stays as it is until a program opens this file. It then gets queues
of its own (`bus/nvme/kernel/other_disk.rs`), and up to eight pages are on their way to the disk at once. `fsync`
waits until the disk has stored them. Every page takes two changes of the page tables, and other calls into the
kernel wait until the last page of a `read` or `write` has begun. This happens only while a program uses the disk in this way. An installed system
does not have the file; each of its reads and writes only checks that the open file is not this disk, in a few nanoseconds.

The PC has no serial port, so such a start also shows the kernel's messages, and the output of programs that
have no other, on the screen (`boot_screen/log.rs`) instead of the boot screen. At the end of the
screen the text goes on at the top. Drawing waits for the screen's memory with each message, which an
installed system does not do. It ends when a program shows a picture.

`make usb-stick` makes `build/usb-stick.zip`: the kernel with a disk that loads the driver of the
graphics card and asks the card for its state with NVIDIA's `nvidia-smi`. It also fetches a page from the network, and lets the
card draw a picture with NVIDIA's Vulkan library (`tools/fixtures/vulkan_probe.rs`). Its contents go on an empty
FAT32 stick. Secure Boot has to be off, because the loader is not signed.

Without the file the kernel uses the computer's disk. It writes to it only after it has found an ext4 file
system that is its own, so a disk of another system stays as it is. `tools/qemu_ext4_test.py` compares such a
disk after both kinds of start.

## An installed disk

`tools/make_install_stick.sh SYSTEM STICK [DESKTOP]` makes the files for a USB stick that installs an ext4 file system
with a system. The stick starts from a disk in memory, and its `/init` runs `installer DISK EFI SYSTEM`
(`installer/main.rs`). That asks first, and only the typed word `ERASE` lets it go on. It reads the
keyboard from `/dev/input`, because no terminal takes its keys. Then it replaces everything on a disk with a table of partitions (GPT) and two
partitions:

| Partition | Contents |
|---|---|
| Start, 512 MiB from 1 MiB on | FAT32 with the directory `EFI`, from which the firmware starts the loader |
| Project Rust, the rest | the ext4 file system with the system's files |

The second has a type that only Project Rust uses. The kernel looks for this type in the first page of the disk
(`bus/partitions.rs`), so it never takes the partition of another system. All its transfers then begin at
the partition, which costs one addition for each. Without such a partition the file system has to begin
with the disk, as in most tests.

The old table is erased first and the new one written last. A disk on which this was interrupted has none.
In between, `zcat` unpacks the file system to its partition, and `resize2fs` lets it grow to the end. It leaves the new
tables of inodes as they are, with what the disk held before: the kernel clears each place when a file first needs it.
After each 256 MB the installer waits until the disk has stored them. The kernel gives this disk about two minutes for
an answer.
The stick keeps the system compressed, because the loader reads all of `DISK.IMG` into memory and FAT32 has
no files of 4 GiB or more. The firmware's list of systems is not changed. It finds the loader at the place where it looks
for one on any disk.

`make qemu-power-test` first tries the disk alone (`tools/fixtures/disk_probe.rs`). Then it types another answer, after
which the disk has to be the same as before, and then the right one. It starts the
computer from only that disk, which is as large as that of the target PC, and starts it again.

## The kernel image

The loader asks the firmware for memory as high as possible below `0x7E000000`, where the kernel is
not in the way of Windows programs ([PROGRAMS.md](PROGRAMS.md#where-things-are)). If there is none,
the firmware chooses the place, so the image works at any address. It is
linked at zero and nothing is relocated when it is loaded. Therefore:

- Code and data are only reached relative to the instruction pointer. In `asm!` use
  `lea reg, [rip + symbol]` and relative calls.
- No table may hold an address: no `static` with pointers, function pointers or `dyn`.

`tools/check_relocations.py` refuses a kernel that breaks this. The image with all its
cleared memory must fit in 8 MiB.

## The order

`kernel/rust/src/startup/kernel.rs` calls the steps one after another:

1. `kernel_entry` turns interrupts off, takes its own stack and clears the kernel's
   memory. Nothing may be called before that.
2. Descriptor tables, serial port, `SYSCALL`, clocks and processor features. Only then
   is the boot information checked and used.
3. The memory is listed, the page allocator starts, and the kernel's own page tables are
   built ([MEMORY.md](MEMORY.md)). The firmware's page tables are still in use.
4. The firmware's ACPI tables are read. This has to happen here, because the kernel's
   page tables do not map them.
5. The boot screen is drawn, after its address, size and format were checked.
6. The kernel switches to its own page tables.
7. The disk, USB and the network start.
8. The other processors start and wait. A small built-in program checks the way into user mode
   and back. Then `/init` runs ([PROGRAMS.md](PROGRAMS.md)), and all processors run programs.
9. After `/init` has ended, the timer is checked, the other processors report themselves online and the
   kernel threads run ([PROCESSORS.md](PROCESSORS.md)). An installed system never gets
   this far, because its `/init` does not end.

A step that fails says why on the serial port. If nothing can work without it, the
kernel halts.

## Firmware tables and devices

- **ACPI.** Lengths and checksums are checked before a table is used. MADT gives the
  processors and interrupt controllers, FADT the ports for turning off
  ([POWER.md](POWER.md)), and MCFG the memory for PCIe settings. The kernel only makes
  an inventory of the AML code in DSDT and SSDT and never runs it.
- **PCI.** Devices are listed through the ports `0xCF8` and `0xCFC`. Listing changes
  nothing. The drivers turn on what they need themselves.
- **Disk.** The first processor drives the NVMe disk without interrupts: queue 1 has
  room for reads and writes that run while programs go on.

## Tests

`cargo test` in `make check-boot` runs the loader against a pretend firmware and the
parsers against broken tables. `make boot-test` starts everything in QEMU with OVMF.
`tools/qemu_fault_delivery_test.py` and the two `qemu-user-*` tests check that errors
stop the kernel with the right message.
