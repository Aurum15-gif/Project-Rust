#!/usr/bin/env python3
"""Stage 7 gate: boot stock Debian, authenticate over COM1, run a shell command and look at a window."""
from __future__ import annotations

import argparse
import bisect
import calendar
import collections
import contextlib
import hashlib
import http.server
import json
import math
import os
from pathlib import Path
import re
import selectors
import shutil
import socket
import ssl
import subprocess
import tempfile
import threading
import time
import urllib.request

from ovmf_firmware import resolve_ovmf_pair
from qemu_boot_test import (
    INIT_EXITED_MARKER, INIT_FAILED_MARKER, NVME_IMAGE_SIGNATURE, build_qemu_command,
    fastest_accelerator, nvme_image_path, _stop_process, classify_serial_output, QEMU_VCPU_COUNT,
)
from qemu_busybox_test import heard_frames, is_frame, sound_fault
from usb_microphone import Microphone
from virtual_screen import VirtualScreen

ROOT = Path(__file__).resolve().parents[1]
IMAGE_SIZE = 8 * 1024 * 1024 * 1024
WINDOWS_PROGRAM = ROOT / "build/triangle.exe"
LOGIN = re.compile(rb"(?:^|\n)(?:[^\r\n]* )?login: *$", re.M)
PASSWORD = re.compile(rb"(?:^|\n)Password: *$", re.M)
SHELL = re.compile(rb"(?:^|\n)[^\r\n]*\$ *$", re.M)
MARKER = b"PA_DEBIAN_LOGIN_OK"


# Firefox hides the computer from the programs that show pages.
RESTRICTED = b"sh /etc/sandbox-check && printf 'PA_DEBIAN_%s\\n' RESTRICTED\n"

# PipeWire's thread for sound goes before all ordinary ones.
PRIORITY = b"sh /etc/priority-check && printf 'PA_DEBIAN_%s\\n' PRIORITY\n"


def reported_init_failure(output: str) -> int | None:
    match = re.search(
        re.escape(INIT_FAILED_MARKER) + r" ([0-9A-F]{16})\r?\n", output
    )
    return int(match.group(1), 16) if match else None


def classify_debian_output(output: str) -> str:
    """Tell why /init could not be started, and tell that from a kernel fatal."""
    if INIT_FAILED_MARKER in output:
        failure_status = reported_init_failure(output)
        if failure_status is None:
            return "INCOMPLETE"
        return "KERNEL_FATAL"
    if classify_serial_output(output) == "FATAL":
        return "KERNEL_FATAL"
    if re.search(re.escape(INIT_EXITED_MARKER) + r" [0-9A-F]{16}\r?\n", output):
        return "INIT_EXITED"  # Debian's init never returns once it works.
    return "INCOMPLETE"


def last_lines(log: Path, count: int = 80) -> str:
    """The end of the serial log, readable in a CI step's own output."""
    try:
        text = log.read_bytes().decode("utf-8", "replace")
    except OSError:
        return "(no serial log)"
    return "\n".join(text.replace("\r", "").split("\n")[-count:])


# Deliberately split the expected marker so echoing the command is not proof.
# The first program finds the screen in /sys with the library of window programs.
# The news about devices were collected at the start; if they are wrong, show them.
# The last program asks what Debian's service for devices found out.
COMMAND = (
    b"udevadm info -q property -n /dev/dri/card0 | grep -x SUBSYSTEM=drm"
    b" && { grep -qx DEVNAME=/dev/dri/card0 /run/device-news"
    b" && ! grep -qx SUBSYSTEM=input /run/device-news || { cat /run/device-news; false; }; }"
    b" && sh /etc/device-check && sh /etc/process-check && sh /etc/copy-check && sh /etc/narrow-check"
    b" && printf 'PA_DEBIAN_%s\\n' 'LOGIN_OK'\n"
)

# A mouse that is plugged in later is known to Debian's service and to the
# compositor, and both forget it when it is pulled out.
PLUGGED_IN = (
    b"for second in $(seq 20); do udevadm info -q property -n /dev/input/event2 2>&1 | grep -qx ID_INPUT_MOUSE=1"
    b" && grep -q 'event2 .*is a pointer' /run/window-log && printf 'PA_DEBIAN_%s\\n' PLUGGED_IN && break; sleep 1; done\n"
)
PULLED_OUT = (
    b"for second in $(seq 20); do test ! -e /dev/input/event2 && test ! -e /run/udev/data/c13:66"
    b" && grep -q 'event2 .*device removed' /run/window-log && printf 'PA_DEBIAN_%s\\n' PULLED_OUT && break; sleep 1; done\n"
)

# Debian's programs play a file on the sound card and record another one.
SOUND = b"sh /etc/sound-check && printf 'PA_DEBIAN_%s\\n' SOUND\n"

# QEMU gives the address and names itself as the name server. The file is a link
# from the disk to the kernel's /proc/net/pnp. The datagram goes
# to a port of this computer, which answers with the text turned around.
NETWORK = (
    "for second in $(seq 20); do grep -qx 'nameserver 10.0.2.3' /etc/resolv.conf && break; sleep 1; done;"
    " perl -e 'socket(my $s, 2, 2, 0) or die $!; connect($s, pack(\"SnNx8\", 2, {port}, 0x0A000202)) or die $!;"
    " alarm 20; syswrite($s, \"KROWTEN_\") or die $!; sysread($s, my $answer, 99) or die $!;"
    " print \"PA_DEBIAN$answer\\n\"'\n"
)


# curl gets the certificate of the harness's server, and then a large file through
# TLS. It sends that file back too, and the server tells what it has got.
DOWNLOAD = (
    "cd /tmp && curl -sS -m 60 http://10.0.2.2:{plain}/certificate -o certificate"
    " && curl -sS -m 100 --cacert certificate https://10.0.2.2:{secret}/file -o file"
    " && sha256sum < file"
    " && curl -sS -m 100 --cacert certificate --data-binary @file https://10.0.2.2:{secret}/file"
    " && printf 'PA_DEBIAN_%s\\n' DOWNLOAD\n"
)

# A desktop draws with the graphics card, and not with the processor.
GRAPHICS = b"sh /etc/graphics-check && printf 'PA_DEBIAN_%s\\n' GRAPHICS\n"

# A program draws with Vulkan.
VULKAN = b"sh /etc/vulkan-check && printf 'PA_DEBIAN_%s\\n' VULKAN\n"

CHROMIUM = b"sh /etc/chromium-check && printf 'PA_DEBIAN_%s\\n' CHROMIUM\n"

# The real internet is not under the control of this test, so this only reports.
INTERNET = (
    b"curl -sS -m 30 -w '\\n%{http_code} from %{remote_ip} after %{time_total} s\\n' https://example.com > page 2>&1;"
    b" grep -o '<title>.*</title>' page || { cat /etc/resolv.conf; tail -c 1000 page; };"
    b" printf 'PA_DEBIAN_%s\\n' INTERNET\n"
)

# Discord needs its servers, so this counts only if they answer this computer.
DISCORD = "sh /etc/discord-check {seconds} && printf 'PA_DEBIAN_%s\\n' DISCORD\n"

STEAM = "sh /etc/steam-check {seconds} && printf 'PA_DEBIAN_%s\\n' STEAM\n"

WINE = b"sh /etc/wine-check && printf 'PA_DEBIAN_%s\\n' WINE\n"

# The program draws with Direct3D, which Wine passes on to OpenGL or Vulkan. The first
# message in the log names Vulkan if Wine really uses it.
DIRECT3D = (
    "export XDG_RUNTIME_DIR=/run/window DISPLAY=:0 WINEDEBUG=err+all,fixme-all WINEDLLOVERRIDES=mscoree,mshtml=;"
    " curl --no-progress-meter -m 30 http://10.0.2.2:{plain}/triangle.exe -o /tmp/triangle.exe"
    " || { df /tmp; ls -l /tmp/triangle.exe; : > /tmp/triangle.exe; false; }"
    " && wine reg add 'HKCU\\Software\\Wine\\Direct3D' /v renderer /d {renderer} /f > /tmp/triangle-log 2>&1 && { wineserver -k;"
    " (wine /tmp/triangle.exe; echo \"the program ended with $?\") > /tmp/triangle-log 2>&1 & printf 'PA_DEBIAN_%s\\n' DIRECT3D; }\n"
)
VULKAN_USED = (
    "test {renderer} = gl || grep 'Using the Vulkan renderer' /tmp/triangle-log && printf 'PA_DEBIAN_%s\\n' RENDERER\n"
)

# {now} is the time of the clock chip in milliseconds, shortly before the program looks.
CLOCK = (
    "ahead=$(($(date +%s%N) / 1000000 - {now})); echo \"the clock is $ahead ms ahead\";"
    " test $ahead -gt -300 && test $ahead -lt 10000 && printf 'PA_DEBIAN_%s\\n' CLOCK\n"
)

BROWSE = (
    "echo http://10.0.2.2:{port}/ > /tmp/address && mv /tmp/address /tmp/page && printf 'PA_DEBIAN_%s\\n' BROWSE\n"
)
# A key makes the page play the same second of sound as the other programs. A browser
# allows sound only after the user did something.
PAGE = b"""<!DOCTYPE html><title>Test page</title><body style="background: red">
<h1>This page takes its color from the server</h1>
<script>
fetch("/color").then(answer => answer.text()).then(color => document.body.style.background = color);
async function play() {
    const context = new AudioContext({sampleRate: 48000});
    const sound = context.createBuffer(2, 48000, 48000);
    const [left, right] = [sound.getChannelData(0), sound.getChannelData(1)];
    for (let number = 0; number < 48000; number++) {
        const sample = (number * 25717 + 0x8000) % 0x10000 - 0x8000;
        left[number] = sample / 0x8000;
        right[number] = (-1 - sample) / 0x8000;
    }
    const source = context.createBufferSource();
    source.buffer = sound;
    source.connect(context.destination);
    source.onended = () => fetch("/played");
    await context.resume();
    source.start();
}
addEventListener("keydown", play, {once: true});
</script>
"""
# So many of its frames may be lost if the test's computer is busy.
LOST_FRAMES = 4800

FILE = b"".join(hashlib.sha256(str(number).encode()).digest() for number in range(250_000))


class FileServer(http.server.BaseHTTPRequestHandler):
    """Gives out the file and the certificate, and looks at what is sent."""

    certificate = b""
    program = b""

    def answer(self, body: bytes, code: int = 200) -> None:
        self.send_response(code)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self) -> None:
        self.answer({"/file": FILE, "/triangle.exe": self.program}.get(self.path, self.certificate))

    def do_POST(self) -> None:
        data = self.rfile.read(int(self.headers["Content-Length"]))
        right = data == FILE
        self.answer(b"the same file came back\n" if right else b"another file came back\n")

    def log_message(self, *_: object) -> None:
        pass


class PageServer(FileServer):
    """Gives out a page, whose script asks for its color."""

    color = b"#000000"
    played = threading.Event()

    def do_GET(self) -> None:
        if self.path == "/played":
            self.played.set()
        self.send_response(200)
        body, kind = (PAGE, "text/html") if self.path == "/" else (self.color, "text/plain")
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


def start_file_servers(directory: Path) -> list[http.server.ThreadingHTTPServer]:
    """One server without and one with TLS, and a certificate only for this test."""
    key, certificate = directory / "key.pem", directory / "certificate.pem"
    subprocess.run(
        ["openssl", "req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1",
         "-nodes", "-days", "2", "-subj", "/CN=harness", "-addext", "subjectAltName=IP:10.0.2.2",
         "-keyout", str(key), "-out", str(certificate)],
        check=True, capture_output=True,
    )
    FileServer.certificate = certificate.read_bytes()
    FileServer.program = WINDOWS_PROGRAM.read_bytes()
    servers = [http.server.ThreadingHTTPServer(("127.0.0.1", 0), FileServer) for _ in range(2)]
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.load_cert_chain(certificate, key)
    servers[1].socket = context.wrap_socket(servers[1].socket, server_side=True)
    for server in servers:
        threading.Thread(target=server.serve_forever, daemon=True).start()
    return servers


def answer_datagrams(server: socket.socket) -> None:
    """Send every datagram back, turned around, until the socket is closed."""
    while True:
        try:
            data, sender = server.recvfrom(2048)
        except OSError:
            return
        server.sendto(data[::-1], sender)


def middle_of(picture: bytes) -> list[bytes] | str:
    """The 100 by 100 pixels in the middle of a picture (PPM), or what is wrong with it."""
    fields = picture.split(maxsplit=4)[:4]
    if len(fields) < 4 or fields[0] != b"P6" or fields[3] != b"255":
        return "there is no picture"
    width, height = int(fields[1]), int(fields[2])
    pixels = picture[-width * height * 3:]
    if width < 100 or height < 100 or len(pixels) != width * height * 3:
        return "the picture is not complete"
    return [
        pixels[(line * width + column) * 3:(line * width + column + 1) * 3]
        for line in range(height // 2 - 50, height // 2 + 50)
        for column in range(width // 2 - 50, width // 2 + 50)
    ]


def launcher_fault(before: bytes, after: bytes) -> str | None:
    """Why two pictures of the screen do not show that the launcher has opened, which has its
    place above the first button of the taskbar."""
    for picture in (before, after):
        middle = middle_of(picture)
        if isinstance(middle, str):
            return middle
    width, height = map(int, before.split(maxsplit=4)[1:3])
    lines = range(height - 100, height - 60)
    parts = [[picture[(line - height) * width * 3 + 60:][:600] for line in lines] for picture in (before, after)]
    changed = sum(first != second for first, second in zip(*parts))
    return None if changed == len(lines) else f"only {changed} of {len(lines)} lines above the first button have changed"


def window_fault(first: bytes, second: bytes) -> str | None:
    """Why two pictures of the screen do not show the window, which changes all the time."""
    middles = [middle_of(first), middle_of(second)]
    for middle in middles:
        if isinstance(middle, str):
            return middle
    colors = len(set(middles[0]))
    if colors < 50:
        return f"the middle of the screen has only {colors} colors"
    return "the window does not change" if middles[0] == middles[1] else None


def cube_fault(first: bytes, second: bytes) -> str | None:
    """Why two pictures of the screen do not show the turning cube in front of dark gray."""
    fault = window_fault(first, second)
    if fault is not None:
        return fault
    width, height = map(int, first.split(maxsplit=4)[1:3])
    pixels = first[-width * height * 3:]
    gray = sum(pixels[place:place + 3] == b"\x33\x33\x33" for place in range(0, len(pixels), 3))
    return None if gray * 10 > width * height else f"only {gray} of {width * height} pixels are gray"


def page_fault(picture: bytes, color: bytes) -> str | None:
    """Why a picture of the screen does not show the page, whose script took this color."""
    middle = middle_of(picture)
    if isinstance(middle, str):
        return middle
    colors = {b"#" + pixel.hex().encode() for pixel in middle}
    return None if colors == {color} else f"the middle has {len(colors)} colors, such as {min(colors).decode()}"


def login_fault(picture: bytes) -> str | None:
    """Why a picture of the screen does not show Discord's login screen. Its painted
    background has thousands of colors, but the window before it only some hundreds."""
    middle = middle_of(picture)
    if isinstance(middle, str):
        return middle
    width, height = map(int, picture.split(maxsplit=4)[1:3])
    pixels = picture[-width * height * 3:]
    colors = len({pixels[place:place + 3] for place in range(0, len(pixels), 3)})
    return None if colors >= 2000 else f"the screen has only {colors} colors"


def sign_in_fault(picture: bytes) -> str | None:
    """Why a picture of the screen does not show Steam's sign-in window. Its button is a
    large area of bright blue, which goes from light to dark."""
    middle = middle_of(picture)
    if isinstance(middle, str):
        return middle
    width, height = map(int, picture.split(maxsplit=4)[1:3])
    pixels = picture[-width * height * 3:]
    blue = sum(red <= 60 and 100 <= green <= 200 and blue >= 250
               for red, green, blue in zip(pixels[::3], pixels[1::3], pixels[2::3]))
    return None if blue >= 5000 else f"only {blue} pixels are as blue as the button"


def mines_fault(picture: bytes) -> str | None:
    """Why a picture of the screen does not show Wine's Minesweeper, whose 81 fields are
    dark green."""
    middle = middle_of(picture)
    if isinstance(middle, str):
        return middle
    width, height = map(int, picture.split(maxsplit=4)[1:3])
    pixels = picture[-width * height * 3:]
    green = sum(pixels[place:place + 3] == b"\x00\x80\x00" for place in range(0, len(pixels), 3))
    return None if green >= 10_000 else f"only {green} pixels are as green as the fields"


def discord_answers() -> bool:
    """Whether this computer reaches Discord."""
    request = urllib.request.Request("https://discord.com/login", headers={"User-Agent": "Mozilla/5.0"})
    try:
        with urllib.request.urlopen(request, timeout=20) as answer:
            return answer.status == 200
    except OSError as error:
        print(f"discord.com does not answer this computer: {error}")
        return False


def page_sound_fault(heard: list[tuple[int, int]], frames: int = 48000) -> tuple[str | None, int]:
    """What is wrong with the sound of the page, and how many frames were lost. The others
    have to be right and in order."""
    number = lost = 0
    for index, frame in enumerate(heard):
        if not is_frame(frame, number):
            # The frames that follow tell where the sound goes on.
            following = heard[index:index + 8]
            skipped = next((skipped for skipped in range(1, LOST_FRAMES + 1) if all(
                is_frame(later, number + skipped + step) for step, later in enumerate(following)
            )), None)
            if skipped is None:
                return f"frame {number} is {frame[0]}, {frame[1]}", lost
            number += skipped
            lost += skipped
        number += 1
    lost += frames - number
    if number > frames or lost > LOST_FRAMES:
        return f"heard {len(heard)} frames instead of {frames}", lost
    return None, lost


def tell_qemu(monitor: Path, order: str) -> str:
    """Give an order to QEMU's monitor, wait until it is done and return what it says."""
    with socket.socket(socket.AF_UNIX) as connection:
        connection.settimeout(10)
        connection.connect(str(monitor))
        connection.sendall(f"{order}\n".encode())
        # The prompt comes back at the end.
        answer = b""
        while answer.count(b"(qemu)") < 2:
            data = connection.recv(4096)
            if not data:
                break
            answer += data
    # The first line is the order itself.
    return "\n".join(answer.decode("utf-8", "replace").replace("(qemu)", "").splitlines()[2:])


def chip_lead(monitor: Path) -> float:
    """How many seconds QEMU's clock chip is ahead of this computer. The kernel reads
    it once at the start, and can only be as right as the chip."""
    def look() -> int:
        now = json.loads(tell_qemu(monitor, "qom-get /machine rtc-time"))
        parts = (now[f"tm_{name}"] for name in ("year", "mon", "mday", "hour", "min", "sec"))
        year, month, *rest = parts
        return calendar.timegm((year + 1900, month + 1, *rest))

    # The chip tells only whole seconds, so wait for the next one to begin.
    first = look()
    for _ in range(1000):
        before = time.time()
        if (second := look()) != first:
            return second - before
        time.sleep(0.002)
    raise RuntimeError("QEMU's clock chip stands still")


def standstill(monitor: Path) -> str:
    """Where the processors are and what the disk does, a few times in a row."""
    facts = []
    for _ in range(4):
        facts.append(time.strftime("%H:%M:%S"))
        registers = tell_qemu(monitor, "info registers -a")
        facts += re.findall(r"RIP=[0-9a-f]+.*|CR3=\w+", registers)
        facts.append(tell_qemu(monitor, "info blockstats").strip())
        time.sleep(1)
    return "\n".join(facts)


class Profile:
    """Where the processors are, seen many times."""

    def __init__(self) -> None:
        self.seen: list[int | None | str] = []

    def look(self, monitor: Path) -> None:
        self.note(tell_qemu(monitor, "info registers -a"))

    def note(self, registers: str) -> None:
        for at, level, sleeps in re.findall(r"RIP=([0-9a-f]+).*?CPL=(\d).*?HLT=(\d)", registers):
            self.seen.append("asleep" if sleeps == "1" else int(at, 16) if level == "0" else None)

    def report(self, symbols: str, serial: str) -> str:
        """How often each function of the kernel was seen."""
        table = sorted((int(found[1], 16), found[2]) for found in re.finditer(
            r"^ *([0-9a-f]+) +[0-9a-f]+ +[1-9a-f][0-9a-f]* +\d+ {17}(\S.*)$", symbols, re.MULTILINE))
        base = re.search(r"kernel load base \(hex\): ([0-9A-F]+)", serial)
        start = int(base[1], 16) if base else 0
        places: collections.Counter[str] = collections.Counter()
        for address in self.seen:
            if isinstance(address, str):
                places[address] += 1
                continue
            index = bisect.bisect_right(table, (0 if address is None else address - start, "~")) - 1
            if address is None:
                places["programs"] += 1
            elif index >= 0 and address - start < 1 << 23:
                places[table[index][1]] += 1
            else:
                places[f"{address:#x}"] += 1
        return "\n".join(f"{100 * count / len(self.seen):5.1f} % {place}" for place, count in places.most_common(40))


def exits(monitor: Path) -> collections.Counter[str]:
    """How often the processors have left the virtual machine so far, and why. Empty without KVM."""
    names = "exits,mmio_exits,io_exits,halt_exits,irq_exits,irq_injections,halt_wakeup"
    counts: collections.Counter[str] = collections.Counter()
    for processor in range(QEMU_VCPU_COUNT):
        tell_qemu(monitor, f"cpu {processor}")
        answer = tell_qemu(monitor, f"info stats vcpu {names}")
        for name, count in re.findall(r"^\s+(\w+)[^:\n]*: (\d+)", answer, re.MULTILINE):
            counts[name] += int(count)
    tell_qemu(monitor, "cpu 0")
    return counts


def take_picture(monitor: Path, picture: Path) -> bytes:
    """What QEMU's screen shows, or nothing if it does not answer."""
    picture.unlink(missing_ok=True)
    tell_qemu(monitor, f"screendump {picture}")
    return picture.read_bytes() if picture.exists() else b""


class LoginSession:
    """Incremental serial conversation; each transition consumes its prompt."""

    def __init__(self) -> None:
        self.state = "LOGIN_NOT_REACHED"
        self.pending = b""

    def feed(self, data: bytes) -> bytes | None:
        self.pending += data.replace(b"\r", b"")
        if self.state == "LOGIN_NOT_REACHED":
            pattern, next_state, reply = LOGIN, "PASSWORD_NOT_REACHED", b"stage7\n"
        elif self.state == "PASSWORD_NOT_REACHED":
            pattern, next_state, reply = PASSWORD, "SHELL_NOT_REACHED", b"rust-test\n"
        elif self.state == "SHELL_NOT_REACHED":
            pattern, next_state, reply = SHELL, "COMMAND_NOT_CONFIRMED", COMMAND
        elif self.state == "COMMAND_NOT_CONFIRMED":
            if any(line == MARKER for line in self.pending.split(b"\n")[:-1]):
                self.state = "READY"
            self.pending = self.pending[-4096:]
            return None
        else:
            return None
        match = pattern.search(self.pending)
        if match:
            self.state = next_state
            self.pending = self.pending[match.end():]
            return reply
        self.pending = self.pending[-4096:]
        return None


# Vulkan's buffers are in memory that the card shares with programs.
VULKAN_CARD = ",blob=on,hostmem=256M,venus=on"


def put_program(image: Path, program: Path) -> None:
    """Install a program in the file system of a disk."""
    place = f"/usr/bin/{program.name}"
    orders = "".join(f"{order}\n" for order in (
        f"write {program} {place}", f"set_inode_field {place} mode 0100755",
        f"set_inode_field {place} uid 0", f"set_inode_field {place} gid 0",
    ))
    subprocess.run(["debugfs", "-w", "-f", "-", image], input=orders.encode(), check=True, capture_output=True)
    # Its result does not tell whether everything worked.
    copy = image.with_name("program")
    subprocess.run(["debugfs", "-R", f"dump {place} {copy}", image], check=True, capture_output=True)
    if copy.read_bytes() != program.read_bytes():
        raise OSError(f"{program} was not installed")


def run(args: argparse.Namespace) -> str:
    if not math.isfinite(args.timeout) or args.timeout <= 0:
        return "INVALID_TIMEOUT"
    qemu = shutil.which(args.qemu)
    if not qemu:
        return "MISSING_QEMU"
    if (args.image.is_symlink() or not args.image.is_file()
            or args.image.stat().st_size != IMAGE_SIZE):
        return "MISSING_OR_INVALID_FIXTURE"
    esp = args.esp.resolve()
    if not args.desktop.is_file():
        return "MISSING_DESKTOP"
    if not all((esp / p).is_file() for p in (
        "EFI/BOOT/BOOTX64.EFI", "EFI/PROJECT/KERNEL.BIN"
    )):
        return "MISSING_BUILD"
    code, variables, detail = resolve_ovmf_pair(
        code_override=args.ovmf_code, vars_override=args.ovmf_vars
    )
    if code is None or variables is None:
        print(detail)
        return "MISSING_FIRMWARE"

    args.serial_log.parent.mkdir(parents=True, exist_ok=True)
    args.stderr_log.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="pa-debian-") as temp:
        directory = Path(temp)
        image = nvme_image_path(directory)
        # Most of the disk is empty, and stays so in the copy.
        subprocess.run(["cp", "--sparse=always", args.image, image], check=True)
        put_program(image, args.desktop.resolve())
        with image.open("r+b") as stream:
            stream.write(NVME_IMAGE_SIGNATURE)
        vars_copy = directory / "OVMF_VARS.fd"
        shutil.copyfile(variables, vars_copy)
        accelerator = fastest_accelerator()
        print(f"The guest runs with {accelerator}", flush=True)
        command = build_qemu_command(
            # The predecessor of the target PC's card, which has the same rings.
            qemu, esp, code, vars_copy, directory / "serial.log", network_card="rtl8139",
            accelerator=accelerator,
            # Firefox and its helpers need more than the other tests have.
            megabytes=6144,
        )
        # QEMU ends when the computer turns off.
        command.remove("-no-shutdown")
        command[command.index("-serial") + 1] = "stdio"
        recording = directory / "sound.wav"
        place = command.index("-audiodev") + 1
        command[place] = command[place].replace("none", f"wav,path={recording}", 1)
        command += Microphone.arguments(directory / "microphone")
        monitor = directory / "monitor"
        command[command.index("-monitor") + 1] = f"unix:{monitor},server=on,wait=off"
        screen = contextlib.nullcontext()
        if args.graphics:
            command[command.index("-display") + 1] = "sdl,gl=on"
            command += ["-vga", "none", "-device", "virtio-vga-gl" + (VULKAN_CARD if args.vulkan else "")]
            screen = VirtualScreen(args.stderr_log.with_suffix(".screen.log"))
        session = LoginSession()
        # A certificate made later would not be valid yet if the guest's clock is a little behind.
        servers = start_file_servers(directory)
        with (args.serial_log.open("wb") as serial, args.stderr_log.open("wb") as stderr,
              Microphone(directory / "microphone"), screen):
            process = subprocess.Popen(
                command, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=stderr,
                start_new_session=True, env={**os.environ, **screen.environment} if args.graphics else None,
            )
            try:
                assert process.stdin is not None and process.stdout is not None
                deadline = time.monotonic() + args.timeout
                transcript = bytearray()
                with selectors.DefaultSelector() as selector:
                    selector.register(process.stdout, selectors.EVENT_READ)
                    while time.monotonic() < deadline:
                        events = selector.select(min(0.2, max(0, deadline - time.monotonic())))
                        if not events:
                            if process.poll() is not None:
                                return "EARLY_EXIT_" + session.state
                            continue
                        data = os.read(process.stdout.fileno(), 65536)
                        if not data:
                            return "EARLY_EXIT_" + session.state
                        serial.write(data)
                        serial.flush()
                        transcript.extend(data)
                        status = classify_debian_output(transcript.decode("utf-8", "replace"))
                        if status in ("KERNEL_FATAL", "INIT_EXITED"):
                            return status
                        reply = session.feed(data)
                        if reply is not None:
                            process.stdin.write(reply)
                            process.stdin.flush()
                        if session.state == "READY":
                            break
                    if session.state != "READY":
                        return session.state

                    def answers(request: bytes, wanted: list[bytes], seconds: float) -> bool:
                        """Whether the shell prints these lines, the last one last, in time."""
                        process.stdin.write(request)
                        process.stdin.flush()
                        end = time.monotonic() + seconds
                        output = b""
                        while time.monotonic() < end:
                            if selector.select(1):
                                data = os.read(process.stdout.fileno(), 65536)
                                serial.write(data)
                                serial.flush()
                                output += data.replace(b"\r", b"")
                                # The prompt may come only after the request was sent.
                                lines = [line.removeprefix(b"$ ") for line in output.split(b"\n")[:-1]]
                                if wanted[-1] in lines:
                                    return all(line in lines for line in wanted)
                        return False

                    def show_window_log() -> None:
                        """Let the shell show what the compositor and the program said."""
                        answers(b"tail -n 60 /run/window-log\n", [b"-"], 10)

                    fault = "there was no time to look"
                    while time.monotonic() < deadline:
                        pictures = []
                        for _ in range(2):
                            time.sleep(1)
                            pictures.append(take_picture(monitor, directory / "screen.ppm"))
                        fault = window_fault(*pictures)
                        if fault is None:
                            break
                    if fault is not None:
                        print(f"No window: {fault}")
                        show_window_log()
                        return "NO_WINDOW"
                    # The mouse goes to the first button and opens the launcher, and a key closes
                    # it. The mouse stays there, where it does not cover any window.
                    tell_qemu(monitor, "mouse_move -5000 5000")
                    time.sleep(1)
                    closed = take_picture(monitor, directory / "screen.ppm")
                    for orders, look in (
                        (("mouse_button 1", "mouse_button 0"), lambda now: launcher_fault(closed, now)),
                        (("sendkey esc",), lambda now: "it is still open" if launcher_fault(closed, now) is None else None),
                    ):
                        for order in orders:
                            tell_qemu(monitor, order)
                            time.sleep(0.2)
                        for _ in range(20):
                            time.sleep(0.5)
                            fault = look(take_picture(monitor, directory / "screen.ppm"))
                            if fault is None:
                                break
                        if fault is not None:
                            print(f"The launcher does not obey {orders[0]}: {fault}")
                            show_window_log()
                            return "NO_LAUNCHER"
                    if args.graphics:
                        drew = answers(GRAPHICS, [b"PA_DEBIAN_GRAPHICS"], 60)
                        print(last_lines(args.serial_log, 6))
                        if not drew:
                            return "NO_GRAPHICS"
                        if args.vulkan:
                            drew = answers(VULKAN, [b"PA_DEBIAN_VULKAN"], 90)
                            print(last_lines(args.serial_log, 6))
                            if not drew:
                                return "NO_VULKAN"
                            fault = "there was no time to look"
                            end = time.monotonic() + 30
                            while fault is not None and time.monotonic() < end:
                                pictures = []
                                for _ in range(2):
                                    time.sleep(1)
                                    pictures.append(take_picture(monitor, directory / "screen.ppm"))
                                fault = cube_fault(*pictures)
                            if fault is not None:
                                print(f"No cube on the screen: {fault}")
                                show_window_log()
                                answers(b"cat /tmp/vulkan/screen-log\n", [b"-"], 10)
                                return "NO_CUBE"
                        return "READY"
                    for order, request, answer in (
                        ("device_add usb-mouse,bus=usb.0,id=later", PLUGGED_IN, b"PA_DEBIAN_PLUGGED_IN"),
                        ("device_del later", PULLED_OUT, b"PA_DEBIAN_PULLED_OUT"),
                    ):
                        tell_qemu(monitor, order)
                        if not answers(request, [answer], 60):
                            show_window_log()
                            return "NOT_" + answer.decode().removeprefix("PA_DEBIAN_")
                    if not answers(SOUND, [b"PA_DEBIAN_SOUND"], 60):
                        return "NO_SOUND"
                    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as server:
                        server.bind(("127.0.0.1", 0))
                        threading.Thread(target=answer_datagrams, args=(server,), daemon=True).start()
                        request = NETWORK.replace("{port}", str(server.getsockname()[1])).encode()
                        if not answers(request, [b"PA_DEBIAN_NETWORK"], 60):
                            return "NO_NETWORK"
                    plain, secret = (str(server.server_address[1]) for server in servers)
                    request = DOWNLOAD.replace("{plain}", plain).replace("{secret}", secret).encode()
                    digest = hashlib.sha256(FILE).hexdigest().encode() + b"  -"
                    wanted = [digest, b"the same file came back", b"PA_DEBIAN_DOWNLOAD"]
                    start = time.monotonic()
                    if not answers(request, wanted, 240):
                        return "NO_DOWNLOAD"
                    print(f"8 MB there and back through TLS: {time.monotonic() - start:.1f} s")
                    start = time.monotonic()
                    if not answers(CHROMIUM, [b"PA_DEBIAN_CHROMIUM"], 90):
                        return "NO_CHROMIUM"
                    print(f"Chromium started and read a page: {time.monotonic() - start:.1f} s")
                    PageServer.color = b"#" + os.urandom(3).hex().encode()
                    with http.server.ThreadingHTTPServer(("127.0.0.1", 0), PageServer) as server:
                        threading.Thread(target=server.serve_forever, daemon=True).start()
                        request = BROWSE.replace("{port}", str(server.server_address[1])).encode()
                        start = time.monotonic()
                        fault = "the shell did not answer"
                        profile, before = Profile(), exits(monitor)
                        # A real processor needs about 15 seconds.
                        patience = min(args.page_timeout, 90) if accelerator == "kvm" else args.page_timeout
                        if answers(request, [b"PA_DEBIAN_BROWSE"], 20):
                            while fault is not None and time.monotonic() < start + patience:
                                for _ in range(40):
                                    time.sleep(0.05)
                                    profile.look(monitor)
                                fault = page_fault(take_picture(monitor, directory / "screen.ppm"), PageServer.color)
                        shown = time.monotonic() - start
                        # The first key may come before the page listens.
                        for _ in range(10):
                            if fault is not None or PageServer.played.is_set():
                                break
                            tell_qemu(monitor, "sendkey a")
                            PageServer.played.wait(3)
                        server.shutdown()
                    left = exits(monitor)
                    left.subtract(before)
                    print(f"Firefox started in {shown:.1f} s: {dict(left)}. The processors were here:")
                    print(profile.report((ROOT / "build/kernel.map").read_text(), args.serial_log.read_text("utf-8", "replace")))
                    if fault is not None:
                        print(f"Firefox does not show the page: {fault}")
                        show_window_log()
                        return "NO_PAGE"
                    print(f"Firefox started and showed the page after {shown:.1f} s")
                    if not PageServer.played.is_set():
                        print("The page did not play its sound")
                        answers(b"tail -n 60 /run/window/sound-log\n", [b"-"], 10)
                        show_window_log()
                        return "NO_PAGE_SOUND"
                    if not answers(PRIORITY, [b"PA_DEBIAN_PRIORITY"], 20):
                        print("PipeWire has no real-time priority")
                        answers(b"tail -n 60 /run/window/sound-log\n", [b"-"], 10)
                        return "NO_PRIORITY"
                    # By now a clock with a wrong speed is wrong, too.
                    lead = chip_lead(monitor)
                    print(f"QEMU's clock chip is {lead * 1000:.0f} ms ahead of this computer")
                    asked = time.monotonic()
                    if not answers(CLOCK.replace("{now}", str(int((time.time() + lead) * 1000))).encode(), [b"PA_DEBIAN_CLOCK"], 20):
                        print(f"The shell is silent, or its clock is wrong:\n{standstill(monitor)}")
                        late = answers(b"", [b"PA_DEBIAN_CLOCK"], 100)
                        print(f"{'An' if late else 'No'} answer after {time.monotonic() - asked:.0f} s")
                        return "WRONG_CLOCK"
                    restricted = answers(RESTRICTED, [b"PA_DEBIAN_RESTRICTED"], 20)
                    print(last_lines(args.serial_log, 12))
                    if not restricted:
                        print("The sandbox of Firefox is not complete")
                        show_window_log()
                        return "NOT_RESTRICTED"
                    title = b"<title>Example Domain</title>"
                    reached = answers(INTERNET, [title, b"PA_DEBIAN_INTERNET"], 40)
                    print(f"https://example.com: {'reached' if reached else 'not reached'}")
                    if not reached:
                        print(last_lines(args.serial_log, 20))
                    if discord_answers():
                        start = time.monotonic()
                        patience = min(args.page_timeout, 180) if accelerator == "kvm" else args.page_timeout
                        request = DISCORD.replace("{seconds}", str(int(patience))).encode()
                        if not answers(request, [b"PA_DEBIAN_DISCORD"], patience + 20):
                            return "NO_DISCORD"
                        fault = "there was no time to look"
                        while fault is not None and time.monotonic() < start + patience + 30:
                            time.sleep(1)
                            fault = login_fault(take_picture(monitor, directory / "screen.ppm"))
                        if fault is not None:
                            print(f"Discord does not show its login screen: {fault}")
                            answers(b"tail -n 60 /tmp/discord-log\n", [b"-"], 10)
                            return "NO_LOGIN_SCREEN"
                        print(f"Discord started and showed its login screen after {time.monotonic() - start:.1f} s")
                    if accelerator == "kvm":
                        start = time.monotonic()
                        request = STEAM.replace("{seconds}", "300").encode()
                        asks = answers(request, [b"PA_DEBIAN_STEAM"], 320)
                        # Its page is there a moment before it can be seen.
                        for _ in range(30 if asks else 1):
                            time.sleep(1)
                            picture = take_picture(monitor, directory / "screen.ppm")
                            fault = sign_in_fault(picture)
                            if fault is None:
                                break
                        if not asks or fault is not None:
                            print(f"Steam does not show its sign-in window: its page was {'' if asks else 'not '}there, {fault}")
                            args.serial_log.with_suffix(".screen.ppm").write_bytes(picture)
                            answers(b"grep title /tmp/steam-pages; grep -v crash.key /tmp/steam-log | tail -n 40; tail -n 30 /run/window-log\n", [b"-"], 10)
                            return "NO_SIGN_IN"
                        print(f"Steam started and showed its sign-in window after {time.monotonic() - start:.1f} s")
                        start = time.monotonic()
                        runs = answers(WINE, [b"PA_DEBIAN_WINE"], 240)
                        for _ in range(60 if runs else 1):
                            time.sleep(1)
                            picture = take_picture(monitor, directory / "screen.ppm")
                            fault = mines_fault(picture)
                            if fault is None:
                                break
                        if not runs or fault is not None:
                            print(f"Wine does not show its game: Windows programs {'' if runs else 'do not '}run, {fault}")
                            args.serial_log.with_suffix(".screen.ppm").write_bytes(picture)
                            answers(b"tail -n 40 /tmp/wine-log; tail -n 20 /run/window-log\n", [b"-"], 10)
                            return "NO_WINE"
                        print(f"Wine started and showed its game after {time.monotonic() - start:.1f} s")
                        for renderer in ("gl", "vulkan"):
                            start = time.monotonic()
                            fault = "the program is not there"
                            request = DIRECT3D.replace("{plain}", plain).replace("{renderer}", renderer).encode()
                            if answers(request, [b"PA_DEBIAN_DIRECT3D"], 60):
                                while fault is not None and time.monotonic() < start + 120:
                                    pictures = []
                                    for _ in range(2):
                                        time.sleep(1)
                                        pictures.append(take_picture(monitor, directory / "screen.ppm"))
                                    fault = window_fault(*pictures)
                            request = VULKAN_USED.replace("{renderer}", renderer).encode()
                            if fault is None and not answers(request, [b"PA_DEBIAN_RENDERER"], 20):
                                fault = "Wine uses another renderer"
                            if fault is not None:
                                print(f"Windows programs do not draw with Direct3D through {renderer}: {fault}")
                                answers(b"tail -n 60 /tmp/triangle-log\n", [b"-"], 10)
                                return "NO_DIRECT3D"
                            print(f"A Windows program drew with Direct3D through {renderer} after {time.monotonic() - start:.1f} s")
                    else:
                        print("Steam gives up on such a slow computer, so it is left out, and Wine too")
                    # The mouse is still at the first button. "Turn off" is in the last row of the
                    # launcher, which closes the open windows. Debian's own programs do the rest.
                    start = time.monotonic()
                    for order in ("mouse_button 1", "mouse_button 0", "mouse_move 40 -84", "mouse_button 1"):
                        tell_qemu(monitor, order)
                        time.sleep(0.5)
                    # QEMU ends with the computer, which can take less than a second. What the
                    # computer said last is still there then.
                    ending, open_still = bytearray(), True
                    while open_still and time.monotonic() < start + 120:
                        if selector.select(1):
                            data = os.read(process.stdout.fileno(), 65536)
                            serial.write(data)
                            serial.flush()
                            ending += data
                            open_still = bool(data)
                    if open_still or b"Project Rust: turning the computer off" not in ending:
                        print("The computer does not turn off")
                        if open_still:
                            args.serial_log.with_suffix(".screen.ppm").write_bytes(take_picture(monitor, directory / "screen.ppm"))
                            show_window_log()
                        return "NOT_TURNED_OFF"
                    print(f"The computer turned off after {time.monotonic() - start:.1f} s")
                    # It writes the end of the recording.
                    process.wait(10)
                # QEMU finishes the recording when it ends.
                _stop_process(process)
                heard = heard_frames(recording.read_bytes())
                fault = sound_fault(heard[:48000])
                if fault is not None:
                    print(f"The sound of aplay is wrong: {fault}")
                    return "WRONG_SOUND"
                fault, lost = page_sound_fault(heard[48000:])
                print(f"{lost} of 48000 frames of the page's sound were lost")
                if fault is not None:
                    print(f"The sound of the page is wrong: {fault}")
                    return "WRONG_PAGE_SOUND"
                return "READY"
            finally:
                _stop_process(process)
                for server in servers:
                    server.shutdown()
                    server.server_close()


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--qemu", default="qemu-system-x86_64")
    parser.add_argument("--esp", type=Path, default=ROOT / "build/esp")
    parser.add_argument("--image", type=Path, default=ROOT / ".debian-fixture/nvme-ext4-debian.img")
    parser.add_argument("--desktop", type=Path, default=ROOT / "desktop/target/release/project-rust-desktop",
                        help="the desktop, which is installed in a copy of the image")
    parser.add_argument("--ovmf-code", type=Path)
    parser.add_argument("--ovmf-vars", type=Path)
    parser.add_argument("--serial-log", type=Path, default=ROOT / "build/debian-test.serial.log")
    parser.add_argument("--stderr-log", type=Path, default=ROOT / "build/debian-test.qemu.stderr.log")
    parser.add_argument("--timeout", type=float, default=180)
    parser.add_argument("--graphics", action="store_true",
                        help="only look whether programs draw with a graphics card")
    parser.add_argument("--vulkan", action="store_true",
                        help="like --graphics, and draw with Vulkan, too (needs QEMU 9.2)")
    parser.add_argument("--page-timeout", type=float, default=300, help="how long Firefox may take")
    args = parser.parse_args()
    args.graphics |= args.vulkan
    try:
        status = run(args)
    except (OSError, ValueError) as exc:
        print(f"Debian QEMU test: LAUNCH_ERROR: {exc}")
        status = "LAUNCH_ERROR"
    if status != "READY":
        print(f"--- end of serial log\n{last_lines(args.serial_log)}\n---")
    print(f"Debian QEMU test: {status}")
    print(f"Serial log: {args.serial_log}")
    print(f"QEMU stderr: {args.stderr_log}")
    return 0 if status == "READY" else 1


if __name__ == "__main__":
    raise SystemExit(main())
