#!/usr/bin/env python3
"""Synthetic alternate-screen, mouse-tracking TUI (stdlib only, content-free).

A stand-in for any full-screen program (editor, pager, agent UI) so the web
terminal can be proven correct for alt-screen input without a real harness.

It enters the alternate screen (?1049h), enables mouse tracking (?1000h ?1002h
?1006h) and bracketed paste (?2004h), puts its tty in raw mode and DECODES what
it receives. Every decoded input event is painted as a text line on the alt
screen, so a test asserts on what the PROGRAM received:

    ALT rows=24 cols=80 evts=3     status row (row 1), repainted on SIGWINCH
    ALT-READY                      row 2, printed once the first paint is done
    EVT wheel-up 12,5              SGR wheel report (button 64), 1-based col,row
    EVT wheel-down 12,5            SGR wheel report (button 65)
    EVT click 3,4                  left press;  EVT release 3,4 on the release
    EVT drag 3,4                   motion with a button held
    EVT move 3,4                   motion without one (--any-motion)
    EVT mouse <b> c,r <M|m>        any other button / modifier combination
    EVT paste 5b hello             bracketed paste: byte count and the text
    EVT key pgup|pgdn|up|down|left|right|home|end|enter|esc|tab|x   keys

Keys: `q` quits (restoring the modes unless --no-reset), `c` emits OSC 52 when
--osc52 was given. Prints `ALT-EXIT` on the main screen after leaving.

Flags
  --frames2026      wrap every repaint in ?2026h ... ?2026l
  --osc52 TEXT      on key `c` emit OSC 52 (clipboard "c") carrying TEXT
  --reassert-mouse  re-emit the mouse/paste enables on every SIGWINCH repaint
  --any-motion      also ask for motion without a button (?1003h), as the
                    full-screen agents do
  --no-reset        on exit leave the mouse modes SET (still leaves ?1049): the
                    behaviour of a program that died without cleaning up
  --gate FILE       wait (main screen, prints ALT-WAIT) until FILE exists before
                    entering the alt screen, so a viewer can join first
  --history N       print N numbered main-screen lines before anything else (a
                    scroll-back to prove wheel behaviour on the main screen)
Run with `python3 -I`.
"""
import argparse
import base64
import os
import select
import signal
import sys
import termios
import time
import tty

ESC = "\x1b"
ENABLE = f"{ESC}[?1000h{ESC}[?1002h{ESC}[?1006h{ESC}[?2004h"
RESET_MOUSE = f"{ESC}[?1000l{ESC}[?1002l{ESC}[?1006l"
ANY_MOTION = f"{ESC}[?1003h"
RESET_ANY_MOTION = f"{ESC}[?1003l"
RESET_PASTE = f"{ESC}[?2004l"

KEYS = {
    "[5~": "pgup", "[6~": "pgdn", "[A": "up", "[B": "down", "[C": "right",
    "[D": "left", "[H": "home", "[F": "end", "[1~": "home", "[4~": "end",
    "OA": "up", "OB": "down", "OC": "right", "OD": "left", "OH": "home", "OF": "end",
}


def out(s: str) -> None:
    os.write(1, s.encode("utf-8", "replace"))


def size() -> tuple:
    try:
        sz = os.get_terminal_size(1)
        return sz.lines, sz.columns
    except OSError:
        return 24, 80


def printable(b: bytes) -> str:
    return "".join(chr(c) if 32 <= c < 127 else "." for c in b)


class Decoder:
    """Incremental input decoder: feed bytes, collect event strings."""

    def __init__(self) -> None:
        self.buf = b""
        self.paste = None  # bytes collected inside a bracketed paste, else None

    def feed(self, data: bytes, final: bool = False) -> list:
        self.buf += data
        events = []
        while self.buf:
            if self.paste is not None:
                end = self.buf.find(b"\x1b[201~")
                if end < 0:
                    self.paste += self.buf
                    self.buf = b""
                    break
                self.paste += self.buf[:end]
                self.buf = self.buf[end + 6:]
                events.append(f"paste {len(self.paste)}b {printable(self.paste)}")
                self.paste = None
                continue
            if self.buf[0] != 0x1B:
                c = self.buf[0]
                self.buf = self.buf[1:]
                events.append(self._plain(c))
                continue
            rest = self.buf[1:]
            if rest.startswith(b"[200~"):
                self.buf = rest[5:]
                self.paste = b""
                continue
            if rest.startswith(b"[<"):
                i = 2
                while i < len(rest) and rest[i] not in b"Mm":
                    i += 1
                if i >= len(rest):
                    if final:
                        self.buf = b""
                        events.append("key esc")
                    break
                body = rest[2:i].decode("ascii", "replace")
                final_ch = chr(rest[i])
                self.buf = rest[i + 1:]
                events.append(self._mouse(body, final_ch))
                continue
            if rest[:1] in (b"[", b"O"):
                i = 1
                while i < len(rest) and not (0x40 <= rest[i] <= 0x7E):
                    i += 1
                if i >= len(rest):
                    if final:
                        self.buf = b""
                        events.append("key esc")
                    break
                seq = rest[: i + 1].decode("ascii", "replace")
                self.buf = rest[i + 1:]
                events.append(f"key {KEYS.get(seq, 'csi ' + seq)}")
                continue
            if not rest:
                if final:
                    self.buf = b""
                    events.append("key esc")
                break
            # ESC + one char (alt-modified key)
            self.buf = rest[1:]
            events.append(f"key alt-{printable(rest[:1])}")
        return events

    @staticmethod
    def _plain(c: int) -> str:
        if c in (13, 10):
            return "key enter"
        if c == 9:
            return "key tab"
        if c == 127 or c == 8:
            return "key backspace"
        if c < 32:
            return f"key ctrl-{chr(c + 64)}"
        if c < 127:
            return f"key {chr(c)}"
        return f"key 0x{c:02x}"

    @staticmethod
    def _mouse(body: str, final: str) -> str:
        try:
            b, col, row = (int(x) for x in body.split(";"))
        except ValueError:
            return f"mouse-bad {body}"
        base = b & ~(4 | 8 | 16)  # drop shift/meta/ctrl
        pos = f"{col},{row}"
        if base == 64 and final == "M":
            return f"wheel-up {pos}"
        if base == 65 and final == "M":
            return f"wheel-down {pos}"
        if base == 35 and final == "M":
            return f"move {pos}"
        if base & 32 and final == "M":
            return f"drag {pos}"
        if base == 0 and final == "M":
            return f"click {pos}"
        if base == 0 and final == "m":
            return f"release {pos}"
        return f"mouse {b} {pos} {final}"


class Tui:
    def __init__(self, a: argparse.Namespace) -> None:
        self.a = a
        self.enable = ENABLE + (ANY_MOTION if a.any_motion else "")
        self.events: list = []
        self.count = 0
        self.ready = False
        self.winch_r, self.winch_w = os.pipe()
        os.set_blocking(self.winch_w, False)

    def _on_winch(self, *_args) -> None:
        try:
            os.write(self.winch_w, b"x")
        except OSError:
            pass

    def paint(self, reassert: bool = False) -> None:
        rows, cols = size()
        parts = []
        if self.a.frames2026:
            parts.append(f"{ESC}[?2026h")
        if reassert:
            parts.append(self.enable)
        parts.append(f"{ESC}[2J{ESC}[H")
        parts.append(f"ALT rows={rows} cols={cols} evts={self.count}")
        if self.ready:
            parts.append(f"{ESC}[2;1HALT-READY")
        room = max(0, rows - 3)
        for i, ev in enumerate(self.events[-room:] if room else []):
            parts.append(f"{ESC}[{3 + i};1HEVT {ev}")
        if self.a.frames2026:
            parts.append(f"{ESC}[?2026l")
        out("".join(parts))

    def run(self) -> int:
        a = self.a
        for n in range(a.history):
            out(f"MAIN-LINE-{n + 1:04d}\r\n")
        if a.gate:
            out("ALT-WAIT\r\n")
            while not os.path.exists(a.gate):
                time.sleep(0.05)
        fd = 0
        old = None
        if os.isatty(fd):
            old = termios.tcgetattr(fd)
            tty.setraw(fd)
        signal.signal(signal.SIGWINCH, self._on_winch)
        out(f"{ESC}[?1049h{self.enable}")
        self.paint()
        self.ready = True
        self.paint()
        dec = Decoder()
        quit_ = False
        idle = 0  # select timeouts since the last byte; a half sequence is a bare ESC after 1 s
        try:
            while not quit_:
                try:
                    r, _, _ = select.select([fd, self.winch_r], [], [], 0.25)
                except InterruptedError:
                    continue
                if self.winch_r in r:
                    os.read(self.winch_r, 64)
                    self.paint(reassert=a.reassert_mouse)
                if fd in r:
                    data = os.read(fd, 4096)
                    if not data:
                        break
                    idle = 0
                    evs = dec.feed(data)
                else:
                    idle += 1
                    evs = dec.feed(b"", final=True) if idle >= 4 and dec.buf and dec.paste is None else []
                for ev in evs:
                    self.events.append(ev)
                    self.count += 1
                    if ev == "key q":
                        quit_ = True
                    if ev == "key c" and a.osc52 is not None:
                        enc = base64.b64encode(a.osc52.encode()).decode()
                        out(f"{ESC}]52;c;{enc}\x07")
                if evs:
                    self.paint()
        finally:
            tail = ""
            if not a.no_reset:
                tail += (RESET_ANY_MOTION if a.any_motion else "") + RESET_MOUSE
            tail += RESET_PASTE + f"{ESC}[?1049l"
            out(tail)
            if old is not None:
                termios.tcsetattr(fd, termios.TCSADRAIN, old)
            out("ALT-EXIT\r\n")
        return 0


def main() -> int:
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--frames2026", action="store_true")
    p.add_argument("--osc52", default=None, metavar="TEXT")
    p.add_argument("--reassert-mouse", action="store_true")
    p.add_argument("--any-motion", action="store_true")
    p.add_argument("--no-reset", action="store_true")
    p.add_argument("--gate", default=None, metavar="FILE")
    p.add_argument("--history", type=int, default=0, metavar="N")
    return Tui(p.parse_args()).run()


if __name__ == "__main__":
    sys.exit(main())
