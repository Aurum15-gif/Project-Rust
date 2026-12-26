#!/usr/bin/env python3
"""Exercise the serial protocol without claiming a Debian boot passed."""
import unittest

from qemu_debian_test import (
    Profile,
    COMMAND, INIT_FAILED_MARKER,
    LoginSession, MARKER, classify_debian_output, cube_fault, launcher_fault, login_fault, mines_fault, page_fault, page_sound_fault,
    sign_in_fault, window_fault,
)


class DebianInitTests(unittest.TestCase):
    def test_an_init_that_ends_is_reported_once_its_status_is_complete(self):
        from qemu_boot_test import INIT_EXITED_MARKER
        line = f"{INIT_EXITED_MARKER} {127:016X}"
        self.assertEqual(classify_debian_output(line), "INCOMPLETE")
        self.assertEqual(classify_debian_output(line + "\r\n"), "INIT_EXITED")


class DebianDiagnosticClassificationTest(unittest.TestCase):
    def test_a_failure_is_reported_once_its_status_is_complete(self):
        self.assertEqual(classify_debian_output("Project Rust: kernel READY\n" + INIT_FAILED_MARKER), "INCOMPLETE")

    def test_other_init_failure_remains_a_kernel_fatal_diagnostic(self):
        output = (
            "Project Rust: kernel READY\n"
            + INIT_FAILED_MARKER
            + " 000000000000020D\n"
        )
        self.assertEqual(classify_debian_output(output), "KERNEL_FATAL")


class LoginSessionTest(unittest.TestCase):
    def test_fragmented_login_and_command(self):
        session = LoginSession()
        self.assertIsNone(session.feed(b"kernel READY\r\nrust log"))
        self.assertEqual(session.feed(b"in: "), b"me\n")
        self.assertIsNone(session.feed(b"me\r\nPass"))
        self.assertEqual(session.feed(b"word: "), b"rust-test\n")
        self.assertEqual(session.feed(b"\r\nWelcome\r\n$ "), COMMAND)
        self.assertNotIn(MARKER, COMMAND)
        self.assertIsNone(session.feed(COMMAND))
        self.assertEqual(session.state, "COMMAND_NOT_CONFIRMED")
        self.assertIsNone(session.feed(MARKER[:9]))
        self.assertIsNone(session.feed(MARKER[9:] + b"\r\n"))
        self.assertEqual(session.state, "READY")

    def test_no_false_success(self):
        session = LoginSession()
        for data in (MARKER + b"\n", b"Password: ", b"\n$ "):
            self.assertIsNone(session.feed(data))
        self.assertEqual(session.state, "LOGIN_NOT_REACHED")

    def test_login_failure_does_not_pass(self):
        session = LoginSession()
        session.feed(b"rust login: ")
        session.feed(b"\nPassword: ")
        session.feed(b"\nLogin incorrect\nrust login: ")
        self.assertEqual(session.state, "SHELL_NOT_REACHED")

    def test_marker_must_be_complete_output_line(self):
        session = LoginSession()
        session.feed(b"login: ")
        session.feed(b"\nPassword: ")
        session.feed(b"\n$ ")
        session.feed(b"prefix " + MARKER + b"\n" + MARKER)
        self.assertEqual(session.state, "COMMAND_NOT_CONFIRMED")
        session.feed(b"\n")
        self.assertEqual(session.state, "READY")


class ProfileTest(unittest.TestCase):
    def test_places_are_named_and_counted(self):
        symbols = """
            1000             1000       31     1                 kernel_entry
            1034             1034        0     1                 a_label
            2000             2000       40     1                 <a::Queue>::poll
"""
        profile = Profile()
        profile.seen = [0x7D002010, 0x7D002000, 0x7D001035, None]
        self.assertEqual(profile.report(symbols, "kernel load base (hex): 000000007D000000\r\n").splitlines(),
                         [" 50.0 % <a::Queue>::poll", " 25.0 % kernel_entry", " 25.0 % programs"])
        self.assertEqual(Profile().report(symbols, ""), "")
        profile = Profile()
        profile.note("CPU#0\nRIP=0000000000001010 RFL=00000002 [-------] CPL=0 II=0 A20=1 SMM=0 HLT=0\n"
                     "CPU#1\nRIP=0000000000001010 RFL=00000002 [-------] CPL=0 II=0 A20=1 SMM=0 HLT=1\n"
                     "CPU#2\nRIP=0000000000401000 RFL=00000202 [-------] CPL=3 II=0 A20=1 SMM=0 HLT=0\n")
        self.assertEqual(profile.seen, [0x1010, "asleep", None])


class WindowPictureTest(unittest.TestCase):
    @staticmethod
    def picture(color) -> bytes:
        pixels = b"".join(bytes(color(x, y)) for y in range(120) for x in range(160))
        return b"P6\n160 120\n255\n" + pixels

    def test_a_window_has_many_colors_and_changes(self):
        first = self.picture(lambda x, y: (x, y, 0))
        second = self.picture(lambda x, y: (x, y, 9))
        self.assertIsNone(window_fault(first, second))
        self.assertIn("change", window_fault(first, first))

    def test_the_launcher_covers_the_place_above_its_button(self):
        header, line = b"P6\n400 300\n255\n", bytes(3 * 400)
        closed = header + line * 300
        for lines, opened in ((40, True), (39, False)):
            panel = line * 200 + (b"\x01" * 900 + bytes(300)) * lines + line * (100 - lines)
            fault = launcher_fault(closed, header + panel)
            self.assertEqual(fault is None, opened, fault)
        # The mouse alone is not enough.
        self.assertIsNotNone(launcher_fault(closed, closed))

    def test_a_cube_turns_in_front_of_gray(self):
        def paint(blue):
            return self.picture(lambda x, y: (x, y, blue) if 20 < x < 140 else (51, 51, 51))

        self.assertIsNone(cube_fault(paint(0), paint(9)))
        self.assertIn("change", cube_fault(paint(0), paint(0)))
        others = [self.picture(lambda x, y: (x, y, blue)) for blue in (0, 9)]
        self.assertIn("gray", cube_fault(*others))

    def test_a_page_has_the_color_that_its_script_got(self):
        picture = b"P6\n120 100\n255\n" + bytes((1, 2, 255)) * 12_000
        self.assertIsNone(page_fault(picture, b"#0102ff"))
        self.assertIn("#0102ff", page_fault(picture, b"#0102fe"))
        self.assertIn("2 colors", page_fault(picture[:-3 * 60] + bytes(3 * 60), b"#0102ff"))
        self.assertIn("no picture", page_fault(b"", b"#0102ff"))

    def test_the_login_screen_has_many_colors(self):
        def paint(colors):
            return b"P6\n120 100\n255\n" + b"".join((number % colors).to_bytes(3, "big") for number in range(12_000))

        self.assertIsNone(login_fault(paint(2500)))
        self.assertIn("300 colors", login_fault(paint(300)))
        self.assertIn("no picture", login_fault(b""))

    def test_the_sign_in_window_of_steam_has_a_large_blue_button(self):
        def window(width):
            return self.picture(lambda x, y: (40, 150, 255) if x < width else (24, 26, 33))

        self.assertIsNone(sign_in_fault(window(100)))
        self.assertIn("as blue as the button", sign_in_fault(window(5)))
        self.assertIn("no picture", sign_in_fault(b""))

    def test_the_minesweeper_of_wine_has_green_fields(self):
        self.assertIsNone(mines_fault(self.picture(lambda x, y: (0, 128, 0) if x < 100 else (0, 0, 0))))
        self.assertIn("as green as the fields", mines_fault(self.picture(lambda x, y: (0, 129, 0))))
        self.assertIn("no picture", mines_fault(b""))

    def test_other_pictures_do_not_pass(self):
        plain = self.picture(lambda x, y: (1, 2, 3))
        moving = self.picture(lambda x, y: (x, y, 0))
        self.assertIn("colors", window_fault(plain, moving))
        self.assertIn("no picture", window_fault(b"", moving))
        self.assertIn("complete", window_fault(moving[:200], moving))

    def test_the_sound_of_a_page_is_in_order_and_little_is_lost(self):
        def play(numbers):
            samples = ((number * 25717 + 0x8000) % 0x10000 - 0x8000 for number in numbers)
            return [(round(sample * 240 / 255), round((-1 - sample) * 240 / 255)) for sample in samples]

        self.assertEqual(page_sound_fault(play(range(9000)), 9000), (None, 0))
        gap = [*range(2000), *range(2512, 8900)]
        self.assertEqual(page_sound_fault(play(gap), 9000), (None, 612))
        for wrong in ([*range(100), *range(50, 9000)], [*range(100), 7, *range(101, 9000)], range(9001),
                      range(4000), [*range(10), *range(6000, 9000)], []):
            self.assertIsNotNone(page_sound_fault(play(wrong), 9000)[0])


if __name__ == "__main__":
    unittest.main()
