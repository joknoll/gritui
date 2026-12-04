"""Check that GritUI highlights a diff: compare a source file with plain text.

usage: highlight-colors.py GRITUI REPO PLAIN_REPO MARKER

Runs GritUI in a PTY on REPO and on PLAIN_REPO. The first unstaged file in each
must contain the same change with MARKER; in PLAIN_REPO it has no known language.
Syntax highlighting must add foreground colors that the plain run lacks.
"""

import fcntl
import os
import pty
import re
import select
import struct
import sys
import termios
import time

COLOR = re.compile(rb"\x1b\[[0-9;]*?38;(?:2;\d+;\d+;\d+|5;\d+)")
MIN_SYNTAX_COLORS = 3


def foreground_colors(binary, repo, marker, env):
    pid, fd = pty.fork()
    if pid == 0:
        os.chdir(repo)
        os.execve(binary, [binary, repo], env)
    fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", 40, 160, 0, 0))
    output = b""
    seen = None
    deadline = time.monotonic() + 10
    while time.monotonic() < deadline:
        # Keep reading briefly after the marker appears so highlighting can arrive.
        if seen is not None and time.monotonic() - seen > 1.5:
            break
        ready, _, _ = select.select([fd], [], [], 0.1)
        if not ready:
            continue
        try:
            chunk = os.read(fd, 65536)
        except OSError:
            break
        output += chunk
        if seen is None and marker in output:
            seen = time.monotonic()
    os.write(fd, b"q")
    os.waitpid(pid, 0)
    os.close(fd)
    if seen is None:
        sys.exit(f"diff with {marker.decode()!r} never appeared")
    return set(COLOR.findall(output))


def main():
    binary, repo, plain_repo, marker = sys.argv[1:4] + [sys.argv[4].encode()]
    env = dict(os.environ, TERM="xterm-256color")
    highlighted = foreground_colors(binary, repo, marker, env)
    plain = foreground_colors(binary, plain_repo, marker, env)
    syntax = highlighted - plain
    if len(syntax) < MIN_SYNTAX_COLORS:
        sys.exit(
            f"syntax highlighting missing: {len(syntax)} extra colors "
            f"({len(highlighted)} for source, {len(plain)} for plain text)"
        )
    print(f"highlighting: {len(syntax)} syntax colors")


main()
