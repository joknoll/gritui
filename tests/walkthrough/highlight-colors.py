"""Check that GritUI highlights a diff: compare colors with and without a runtime.

usage: highlight-colors.py GRITUI REPO MARKER

Runs GritUI twice in a PTY on REPO, whose first unstaged file must be a changed
source file containing MARKER. The second run hides every highlighting runtime.
Syntax highlighting must add foreground colors that the plain run lacks.
"""

import fcntl
import os
import pty
import re
import select
import struct
import sys
import tempfile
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
    binary, repo, marker = sys.argv[1], sys.argv[2], sys.argv[3].encode()
    env = dict(os.environ, TERM="xterm-256color")
    highlighted = foreground_colors(binary, repo, marker, env)
    with tempfile.TemporaryDirectory() as empty:
        plain_env = dict(env, XDG_DATA_HOME=empty, HOME=empty)
        plain_env.pop("HELIX_RUNTIME", None)
        plain = foreground_colors(binary, repo, marker, plain_env)
    syntax = highlighted - plain
    if len(syntax) < MIN_SYNTAX_COLORS:
        sys.exit(
            f"syntax highlighting missing: {len(syntax)} extra colors "
            f"({len(highlighted)} with runtime, {len(plain)} without); run `just runtime`"
        )
    print(f"highlighting: {len(syntax)} syntax colors")


main()
