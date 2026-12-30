#!/usr/bin/env python3
"""Self-test for alt_tui.py (stdlib only): drives the fixture through a pty with
synthetic input bytes and asserts what it paints and what it emits.

Run through `python3 -I -m unittest discover` like the other fixture tests.
"""
import fcntl
import os
import pty
import select
import signal
import struct
import subprocess
import sys
import termios
import time
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
TUI = os.path.join(HERE, "alt_tui.py")
COPY = os.path.join(HERE, "..", "..", "..", "tests", "e2e", "terminal-stack", "fixtures", "alt_tui.py")
ESC = b"\x1b"


def set_size(fd: int, rows: int, cols: int) -> None:
    fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", rows, cols, 0, 0))


class Session:
    """The fixture on a pty: `out` accumulates everything it wrote."""

    def __init__(self, *flags: str, rows: int = 24, cols: int = 80) -> None:
        self.master, slave = pty.openpty()
        set_size(slave, rows, cols)
        self.proc = subprocess.Popen(
            [sys.executable, "-I", TUI, *flags],
            stdin=slave, stdout=slave, stderr=slave, start_new_session=True,
            close_fds=True,
        )
        os.close(slave)
        self.out = b""

    def pump(self, until=None, timeout: float = 10.0) -> bytes:
        end = time.time() + timeout
        while time.time() < end:
            if until is not None and until in self.out:
                return self.out
            r, _, _ = select.select([self.master], [], [], 0.1)
            if r:
                try:
                    chunk = os.read(self.master, 65536)
                except OSError:
                    break
                if not chunk:
                    break
                self.out += chunk
            elif until is None and self.proc.poll() is not None:
                break
        return self.out

    def send(self, data: bytes) -> None:
        os.write(self.master, data)

    def close(self) -> None:
        try:
            self.proc.kill()
        except OSError:
            pass
        self.proc.wait(timeout=10)
        os.close(self.master)


class AltTui(unittest.TestCase):
    def start(self, *flags: str, **kw) -> Session:
        s = Session(*flags, **kw)
        self.addCleanup(s.close)
        s.pump(b"ALT-READY")
        self.assertIn(b"ALT-READY", s.out)
        return s

    def test_enters_alt_and_enables_modes_before_ready(self) -> None:
        s = self.start()
        head = s.out[: s.out.index(b"ALT-READY")]
        for seq in (b"?1049h", b"?1000h", b"?1002h", b"?1006h", b"?2004h"):
            self.assertIn(seq, head)
        self.assertIn(b"ALT rows=24 cols=80", s.out)

    def test_sgr_wheel_click_and_release_are_painted(self) -> None:
        s = self.start()
        s.send(ESC + b"[<64;12;5M" + ESC + b"[<65;7;9M")
        s.send(ESC + b"[<0;3;4M" + ESC + b"[<0;3;4m")
        s.pump(b"EVT release 3,4")
        for line in (b"EVT wheel-up 12,5", b"EVT wheel-down 7,9", b"EVT click 3,4", b"EVT release 3,4"):
            self.assertIn(line, s.out)
        self.assertIn(b"evts=4", s.out)

    def test_wheel_with_modifier_bits_is_still_a_wheel(self) -> None:
        s = self.start()
        s.send(ESC + b"[<68;1;1M")  # 64 + shift
        s.pump(b"EVT wheel-up 1,1")
        self.assertIn(b"EVT wheel-up 1,1", s.out)

    def test_bracketed_paste_and_keys(self) -> None:
        s = self.start()
        s.send(ESC + b"[200~hello" + ESC + b"[201~")
        s.send(ESC + b"[5~" + ESC + b"[6~" + ESC + b"[A" + b"x")
        s.pump(b"EVT key x")
        self.assertIn(b"EVT paste 5b hello", s.out)
        for k in (b"EVT key pgup", b"EVT key pgdn", b"EVT key up", b"EVT key x"):
            self.assertIn(k, s.out)

    def test_split_sequence_across_reads_is_one_event(self) -> None:
        s = self.start()
        s.send(ESC + b"[<64;2")
        time.sleep(0.5)
        s.send(b"0;30M")
        s.pump(b"EVT wheel-up 20,30")
        self.assertIn(b"EVT wheel-up 20,30", s.out)

    def test_sigwinch_repaints_with_the_new_size(self) -> None:
        s = self.start()
        set_size(s.master, 30, 100)
        os.killpg(s.proc.pid, signal.SIGWINCH)
        s.pump(b"ALT rows=30 cols=100")
        self.assertIn(b"ALT rows=30 cols=100", s.out)

    def test_reassert_mouse_reemits_the_enables_on_resize(self) -> None:
        for flags, expect in (((), False), (("--reassert-mouse",), True)):
            s = self.start(*flags)
            before = s.out.count(b"?1000h")
            set_size(s.master, 30, 100)
            os.killpg(s.proc.pid, signal.SIGWINCH)
            s.pump(b"ALT rows=30 cols=100")
            self.assertEqual(s.out.count(b"?1000h") > before, expect, flags)

    def test_any_motion_asks_for_moves_and_resets_that_on_exit(self) -> None:
        s = self.start("--any-motion")
        self.assertIn(b"?1003h", s.out)
        s.send(ESC + b"[<35;12;5M" + b"q")
        s.pump(b"ALT-EXIT")
        self.assertIn(b"EVT move 12,5", s.out)
        self.assertIn(b"?1003l", s.out)
        self.assertNotIn(b"?1003", self.start().out)

    def test_frames2026_wraps_every_repaint(self) -> None:
        s = self.start("--frames2026")
        self.assertIn(ESC + b"[?2026h", s.out)
        self.assertEqual(s.out.count(ESC + b"[?2026h"), s.out.count(ESC + b"[?2026l"))

    def test_osc52_only_on_key_c_and_only_with_the_flag(self) -> None:
        s = self.start("--osc52", "synthetic-copy")
        self.assertNotIn(ESC + b"]52;", s.out)
        s.send(b"c")
        s.pump(b"\x07")
        # base64("synthetic-copy")
        self.assertIn(ESC + b"]52;c;c3ludGhldGljLWNvcHk=\x07", s.out)
        plain = self.start()
        plain.send(b"c")
        plain.pump(b"EVT key c")
        self.assertNotIn(ESC + b"]52;", plain.out)

    def test_default_exit_resets_every_mode_and_leaves_alt(self) -> None:
        s = self.start()
        s.send(b"q")
        s.pump(b"ALT-EXIT")
        tail = s.out[s.out.rindex(b"EVT key q"):]
        for seq in (b"?1000l", b"?1002l", b"?1006l", b"?2004l", b"?1049l"):
            self.assertIn(seq, tail)
        self.assertEqual(s.proc.wait(timeout=10), 0)

    def test_no_reset_leaves_the_mouse_modes_set_but_still_leaves_alt(self) -> None:
        s = self.start("--no-reset")
        s.send(b"q")
        s.pump(b"ALT-EXIT")
        tail = s.out[s.out.rindex(b"EVT key q"):]
        self.assertIn(b"?1049l", tail)
        for seq in (b"?1000l", b"?1002l", b"?1006l"):
            self.assertNotIn(seq, tail)
        self.assertIn(b"?1000h", s.out)

    def test_history_and_gate_hold_the_alt_screen_back(self) -> None:
        import tempfile
        with tempfile.TemporaryDirectory() as d:
            gate = os.path.join(d, "go")
            s = Session("--history", "5", "--gate", gate)
            self.addCleanup(s.close)
            s.pump(b"ALT-WAIT")
            self.assertIn(b"MAIN-LINE-0005", s.out)
            self.assertNotIn(b"?1049h", s.out)
            open(gate, "w").close()
            s.pump(b"ALT-READY")
            self.assertIn(b"?1049h", s.out)

    def test_the_e2e_copy_is_byte_identical(self) -> None:
        with open(TUI, "rb") as a, open(COPY, "rb") as b:
            self.assertEqual(a.read(), b.read())


if __name__ == "__main__":
    unittest.main()
