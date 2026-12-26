# Turning the computer off and restarting it

`reboot(2)` with `CAP_SYS_BOOT` and Linux's two numbers takes these commands:

| Command | What happens |
| --- | --- |
| `RESTART`, `RESTART2` | The computer starts again. The text of `RESTART2` is not used. |
| `POWER_OFF` | The computer turns off. If that is not possible, it stops. |
| `HALT` | The processor stops, and the serial port says so. |
| `CAD_ON`, `CAD_OFF` | Only the setting changes. Ctrl-Alt-Del does nothing. |

Sleeping on the disk and starting a second kernel give `EINVAL`.

## Before the end

The kernel (`kernel/rust/src/syscall/reboot.rs`) saves all files, also those in
shared mappings. Linux leaves this to the program. If something cannot be saved, the
serial port says so and the computer still turns off. Then the NVMe controller gets
the shutdown order and up to 5 seconds to put its own memory in a safe place. Other
programs get no signal: that is the work of `/sbin/init`.

## The ports

`kernel/rust/src/firmware/power.rs` reads the firmware's tables once, at start-up:

- The FADT names the reset register, the two PM1 control and status registers, and
  the port that makes the firmware give up these registers. Only I/O ports are used.
- The object `_S5_` in the DSDT or an SSDT holds the numbers that mean "off". The
  kernel looks for this one definition and does not run the firmware's bytecode.

To turn off, the kernel takes the registers over if the firmware still has them,
clears the signs of the power button and of waking up, writes the numbers and then
the bit that starts it.

To restart, it tries these in order, with half a second for each: the FADT's reset
register, the chipset's port `0xCF9`, the keyboard controller, and an exception
without a handler.

## Limits

- The firmware's methods `_PTS` and `_SST` are not run before turning off. Some
  computers need `_PTS`.
- Computers without PM1 registers ("reduced hardware") can restart but not turn off.
- The power button, sleep states and `/sys/power` are missing.

## Test

`tools/qemu_power_test.py` (`make qemu-power-test`) starts a program as `/init`. It
creates a file and restarts at once. After the second start it finds the file and
turns the computer off. QEMU must end by itself, and `e2fsck` must find no errors on
the disk. `make debian-test` turns Debian off from the desktop, with Debian's `poweroff`. The target PC has not been tried.
