#!/usr/bin/env python3
"""Start the system of the PC, and use it only as its owner can: with mouse, keyboard and screen.

Each time the desktop has to come up by itself. A click on Firefox in the taskbar starts it, and a typed
address has to show a page of this test. On the installed system, clicks on Discord and Steam have to fetch them from
their makers, and show where someone signs in. "Turn off" in the launcher then has to end QEMU, and the disk
has to be free of errors. A USB stick installs the system first, on a disk like that of the PC. Then it starts
twice from only this disk, and the second start finds what the first one has left behind. With `--stick` it starts
once from a USB stick, which may not change the computer's disk.
"""
from __future__ import annotations

import argparse
import contextlib
import http.server
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import threading
import time

from ovmf_firmware import resolve_ovmf_pair
from qemu_boot_test import _read_log, _stop_process, build_qemu_command, fastest_accelerator, nvme_image_path
from qemu_debian_test import (
    PageServer, discord_answers, last_lines, login_fault, middle_of, page_fault, sign_in_fault, take_picture, tell_qemu,
)
from qemu_power_test import DISK_SIZE, INSTALLED, QUESTION, SYSTEM_PLACE

ROOT = Path(__file__).resolve().parents[1]
TURNED_OFF = "Project Rust: turning the computer off"
# The colors of the taskbar and of the empty desktop above it.
BAR = b"\x1b\x1f\x25"
BACKGROUND = b"\x10\x13\x17"
# The begin of a disk that belongs to another system.
FOREIGN = b"\xff" * (4 << 20)
# The installation may take so many times as long as another step, and so may the first start of Discord and Steam.
INSTALLATION = 5


def desktop_fault(picture: bytes) -> str | None:
    """Why a picture of the screen does not show the empty desktop."""
    middle = middle_of(picture)
    if isinstance(middle, str):
        return middle
    # At the start the mouse pointer is there.
    if middle.count(BACKGROUND) * 10 < 9 * len(middle):
        return "the middle of the screen is not empty"
    width = int(picture.split(maxsplit=2)[1])
    bar = picture[-8 * width * 3:]
    count = sum(bar[place:place + 3] == BAR for place in range(0, len(bar), 3))
    return None if count * 2 > 8 * width else f"only {count} of the {8 * width} lowest pixels have the color of the taskbar"


def keys(text: str) -> list[str]:
    """The names of the keys that write this address."""
    names = {".": "dot", "/": "slash", ":": "shift-semicolon"}
    return [names.get(letter, letter) for letter in text]


class Computer:
    """The running computer, with its mouse and keyboard."""

    def __init__(self, monitor: Path, picture: Path) -> None:
        self.monitor, self.picture = monitor, picture

    def look(self) -> bytes:
        return take_picture(self.monitor, self.picture)

    def click(self, right: int, up: int) -> None:
        """Click on a place, counted from the lower left corner."""
        tell_qemu(self.monitor, "mouse_move -5000 5000")
        # The mouse reports a long way in many parts.
        time.sleep(1)
        for order in (f"mouse_move {right} {-up}", "mouse_button 1", "mouse_button 0"):
            tell_qemu(self.monitor, order)
            time.sleep(0.3)

    def type(self, names: list[str]) -> None:
        for name in names:
            tell_qemu(self.monitor, f"sendkey {name} 30")
            time.sleep(0.1)

    def wait(self, fault_of, end: float) -> str | None:
        """Look until there is no fault any more. Returns the last one."""
        fault = "there was no time to look"
        while fault is not None and time.monotonic() < end:
            time.sleep(0.5)
            fault = fault_of(self.look())
        return fault


def close(computer: Computer, patience: float) -> str | None:
    """End the program in front with its own keys. Returns what went wrong."""
    computer.type(["ctrl-q"])
    fault = computer.wait(desktop_fault, time.monotonic() + patience)
    return None if fault is None else f"its window does not close: {fault}"


def use_fetched(computer: Computer, patience: float, steam: bool) -> str | None:
    """Start Discord and Steam, which are fetched if they are not there. Returns what went wrong."""
    programs = [("Discord", 120, login_fault)] if discord_answers() else []
    if steam:
        programs.append(("Steam", 168, sign_in_fault))
    for name, place, fault_of in programs:
        start = time.monotonic()
        computer.click(place, 24)
        fault = computer.wait(fault_of, start + INSTALLATION * patience)
        if fault is not None:
            return f"{name} does not show where someone signs in: {fault}"
        print(f"{name} showed where someone signs in after {time.monotonic() - start:.1f} s", flush=True)
        # Steam comes last, and is still there when the computer turns off.
        if name != "Steam" and (fault := close(computer, patience)) is not None:
            return f"{name}: {fault}"
    return None


def use(computer: Computer, process: subprocess.Popen, patience: float, fetched: bool, steam: bool) -> str | None:
    """One start of the computer, until it is off. Returns what went wrong."""
    start = time.monotonic()
    fault = computer.wait(desktop_fault, start + patience)
    if fault is not None:
        return f"there is no desktop: {fault}"
    print(f"The desktop was there after {time.monotonic() - start:.1f} s", flush=True)
    PageServer.color = b"#" + os.urandom(3).hex().encode()
    with http.server.ThreadingHTTPServer(("127.0.0.1", 0), PageServer) as server:
        threading.Thread(target=server.serve_forever, daemon=True).start()
        start = time.monotonic()
        # Firefox is the first app after the launcher's button.
        computer.click(72, 24)
        fault = computer.wait(lambda picture: None if desktop_fault(picture) is not None else "no window has opened",
                              start + patience)
        # Until its window is complete, Firefox does not take keys.
        while fault is None and time.monotonic() < start + patience:
            computer.type(["ctrl-l", *keys(f"10.0.2.2:{server.server_address[1]}/"), "ret"])
            if (page := computer.wait(lambda picture: page_fault(picture, PageServer.color), time.monotonic() + 10)) is None:
                break
        else:
            fault = fault or f"Firefox does not show the page: {page}"
        server.shutdown()
    if fault is not None:
        return fault
    print(f"Firefox showed the page after {time.monotonic() - start:.1f} s", flush=True)
    if fetched:
        fault = close(computer, patience)
        fault = f"Firefox: {fault}" if fault is not None else use_fetched(computer, patience, steam)
        if fault is not None:
            return fault
    start = time.monotonic()
    # The launcher, and in its last row "Turn off".
    computer.click(24, 24)
    with contextlib.suppress(OSError):
        # QEMU can end before it has answered.
        computer.click(40, 84)
    try:
        process.wait(patience)
    except subprocess.TimeoutExpired:
        return "the computer does not turn off"
    print(f"The computer turned off after {time.monotonic() - start:.1f} s", flush=True)
    return None


def install(computer: Computer, process: subprocess.Popen, serial_log: Path, patience: float) -> str | None:
    """Answer the installer's question, and wait until the computer is off. Returns what went wrong."""
    start = time.monotonic()
    while QUESTION not in _read_log(serial_log):
        if process.poll() is not None or time.monotonic() > start + patience:
            return "the installer does not ask"
        time.sleep(0.2)
    print(f"The installer asked after {time.monotonic() - start:.1f} s", flush=True)
    start = time.monotonic()
    computer.type([*"erase", "ret"])
    try:
        process.wait(INSTALLATION * patience)
    except subprocess.TimeoutExpired:
        return "the installation does not end"
    print(f"The computer turned off after {time.monotonic() - start:.1f} s", flush=True)
    return None if INSTALLED in _read_log(serial_log) else "nothing was installed"


def make_stick(files: Path, stick: Path) -> None:
    """A stick with FAT32 that holds these files. QEMU's own directories are too small for them."""
    with stick.open("wb") as stream:
        stream.truncate(8_000_000_000 // 512 * 512)
    subprocess.run(["mformat", "-F", "-i", stick, "::"], check=True)
    subprocess.run(["mcopy", "-s", "-i", stick, files / "EFI", "::"], check=True)


def foreign(disk: Path) -> tuple[bytes, int]:
    """What another system's disk holds, to see whether anything has changed it."""
    with disk.open("rb") as stream:
        return stream.read(len(FOREIGN)), os.stat(disk).st_blocks


def run(args: argparse.Namespace, directory: Path) -> str | None:
    """What went wrong, or None."""
    code, variables, detail = resolve_ovmf_pair()
    if code is None or variables is None:
        return detail
    disk, stick = nvme_image_path(directory), directory / "stick"
    with disk.open("wb") as stream:
        stream.write(FOREIGN)
        stream.truncate(DISK_SIZE)
    before = foreign(disk)
    make_stick(args.stick or args.installer, stick)
    vars_copy, monitor, serial_log = directory / "OVMF_VARS.fd", directory / "monitor", directory / "serial.log"
    shutil.copyfile(variables, vars_copy)
    accelerator = fastest_accelerator()
    print(f"The computer runs with {accelerator}", flush=True)
    # The PC has 16 GiB. The stick's disk is in the memory too, in the same range as that of programs.
    megabytes = 6144 if args.stick is None else 10240
    command = build_qemu_command("qemu-system-x86_64", stick, code, vars_copy, serial_log,
                                 network_card="rtl8139", accelerator=accelerator, megabytes=megabytes)
    # QEMU ends when the computer turns off.
    command.remove("-no-shutdown")
    command[command.index("-monitor") + 1] = f"unix:{monitor},server=on,wait=off"
    loader = next(at for at, word in enumerate(command) if "file=fat:" in word)
    command[loader] = f"format=raw,file={stick}"

    def start(work) -> str | None:
        """Start the computer and do this work with it, which ends when it is off."""
        serial_log.unlink(missing_ok=True)
        monitor.unlink(missing_ok=True)
        with args.serial_log.with_suffix(".stderr").open("wb") as stderr:
            process = subprocess.Popen(command, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=stderr,
                                       start_new_session=True)
            computer = Computer(monitor, directory / "screen.ppm")
            try:
                while not monitor.exists() and process.poll() is None:
                    time.sleep(0.1)
                fault = work(computer, process)
                if fault is not None and process.poll() is None:
                    args.serial_log.with_suffix(".screen.ppm").write_bytes(computer.look())
            except OSError as error:
                fault = f"QEMU ended: {error}"
            finally:
                _stop_process(process)
        shutil.copyfile(serial_log, args.serial_log)
        if fault is None and TURNED_OFF not in _read_log(args.serial_log):
            fault = "QEMU ended, but the computer did not turn off"
        return fault

    def use_desktop(computer: Computer, process: subprocess.Popen) -> str | None:
        # Steam does not fit into the stick's disk, and gives up on its browser if the computer is too slow.
        return use(computer, process, args.timeout, args.stick is None, accelerator == "kvm")

    if args.stick is not None:
        return start(use_desktop) or (None if foreign(disk) == before else "the computer's own disk has changed")
    fault = start(lambda computer, process: install(computer, process, serial_log, args.timeout))
    if fault is not None:
        return f"installation: {fault}"
    # From now on there is only the disk.
    del command[loader - 1:loader + 1]
    stick.unlink()
    system = f"{disk}?offset={SYSTEM_PLACE}"
    for number in ("first", "second"):
        fault = start(use_desktop)
        if fault is None:
            check = subprocess.run(["e2fsck", "-fn", system], capture_output=True, text=True)
            fault = None if check.returncode == 0 else f"the disk has errors: {check.stdout}"
        if fault is not None:
            for log in ("window-log", "window/sound-log", "device-news"):
                said = subprocess.run(["debugfs", "-R", f"cat /run/{log}", system], capture_output=True).stdout
                print(f"--- /run/{log}", said.decode("utf-8", "replace")[-4000:], sep="\n")
            return f"{number} start: {fault}"
    return None


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--installer", type=Path, default=ROOT / "build/install-stick",
                        help="install from a stick with these files (make_install_stick.sh)")
    parser.add_argument("--stick", type=Path, help="start from a stick with these files (make_desktop_stick.sh)")
    parser.add_argument("--timeout", type=float, default=120, help="how long each step may take")
    parser.add_argument("--serial-log", type=Path, default=ROOT / "build/system-test.serial.log")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="project-rust-system-") as work:
        fault = run(args, Path(work))
    if fault is not None:
        print(f"--- end of serial log\n{last_lines(args.serial_log)}\n---")
    print(f"System test: {'PASS' if fault is None else 'FAIL — ' + fault}")
    return 0 if fault is None else 1


if __name__ == "__main__":
    raise SystemExit(main())
