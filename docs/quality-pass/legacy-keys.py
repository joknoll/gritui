"""Replay legacy shifted character bytes through hc's enhanced keyboard mode."""

import fcntl
import os
import pty
import re
import struct
import sys
import termios

size = os.get_terminal_size()
first_read = True


def read_output(fd):
    global first_read
    if first_read:
        first_read = False
        fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", size.lines, size.columns, 0, 0))
    return os.read(fd, 4096)


def read_input(fd):
    # hc sends an unshifted key code with a modifier, not the alternate character.
    data = os.read(fd, 4096)
    data = re.sub(rb"\x1b\[([0-9]+);2u", shifted_character, data)
    return data


def shifted_character(match):
    code = int(match[1])
    if 97 <= code <= 122:
        return bytes((code - 32,))
    if code == ord("/"):
        return b"?"
    return match[0]


raise SystemExit(os.waitstatus_to_exitcode(pty.spawn(sys.argv[1:], read_output, read_input)))
