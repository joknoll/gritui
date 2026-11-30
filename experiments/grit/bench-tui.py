"""Measure external write to a correct status pane on a Linux PTY (requires pyte)."""

import argparse
import fcntl
import math
import os
import pty
import re
import select
import statistics
import struct
import subprocess
import tempfile
import termios
import time
from pathlib import Path

import pyte


class Terminal:
    def __init__(self, binary, repo, env):
        self.screen = pyte.Screen(120, 34)
        self.stream = pyte.ByteStream(self.screen)
        self.master, slave = pty.openpty()
        try:
            size = struct.pack("HHHH", self.screen.lines, self.screen.columns, 0, 0)
            fcntl.ioctl(slave, termios.TIOCSWINSZ, size)
            self.process = subprocess.Popen(
                [binary, repo],
                cwd=repo,
                env=env,
                stdin=slave,
                stdout=slave,
                stderr=slave,
                start_new_session=True,
            )
        except BaseException:
            os.close(self.master)
            raise
        finally:
            os.close(slave)

    def until(self, expected):
        deadline = time.monotonic() + 15
        while time.monotonic() < deadline:
            if not select.select(
                [self.master], [], [], max(0, deadline - time.monotonic())
            )[0]:
                break
            self.stream.feed(os.read(self.master, 65536))
            rows = self.screen.display
            staged = next(
                (i for i, row in enumerate(rows) if "Staged ·" in row[:40]), len(rows)
            )
            pane = "\n".join(row[:40] for row in rows[:staged])
            if all(re.search(pattern, pane) for pattern in expected):
                return time.monotonic_ns()
        raise RuntimeError(f"missing {expected!r}:\n" + "\n".join(self.screen.display))

    def close(self, check_exit):
        try:
            if self.process.poll() is None:
                os.write(self.master, b"q")
                self.process.wait(timeout=5)
            if check_exit and self.process.returncode != 0:
                raise RuntimeError(f"TUI exit: {self.process.returncode}")
        finally:
            if self.process.poll() is None:
                self.process.kill()
                self.process.wait()
            os.close(self.master)


def measure(args, name, binary, env):
    tracked = args.repo / args.tracked
    created = tracked.with_name("zz-bench-created.txt")
    original = tracked.read_bytes()
    if created.exists() or created.is_symlink():
        raise ValueError(f"benchmark path already exists: {created}")
    terminal = Terminal(binary, args.repo, env)
    results = {"tracked-edit": [], "file-create": []}
    clean = [r"Unstaged · 0(?: |─)", "Working tree clean"]
    change = r"Unstaged · 1(?: |─)"
    owns_created = False
    try:
        terminal.until(clean)
        time.sleep(1)  # let the startup watcher install before the first external write
        for i in range(args.warmup + args.samples):
            start = time.monotonic_ns()
            with tracked.open("ab") as file:
                file.write(b"\nlatency fixture edit\n")
            elapsed = (
                terminal.until([change, r"M\s+" + re.escape(tracked.name)]) - start
            )
            if i >= args.warmup:
                results["tracked-edit"].append(elapsed / 1e6)
            tracked.write_bytes(original)
            terminal.until(clean)
            time.sleep(0.25)

            start = time.monotonic_ns()
            with created.open("xb") as file:
                owns_created = True
                file.write(b"latency fixture creation\n")
            elapsed = (
                terminal.until([change, r"A\s+" + re.escape(created.name)]) - start
            )
            if i >= args.warmup:
                results["file-create"].append(elapsed / 1e6)
            created.unlink()
            owns_created = False
            terminal.until(clean)
            time.sleep(0.25)
    except BaseException:
        terminal.close(check_exit=False)
        raise
    else:
        terminal.close(check_exit=True)
    finally:
        if tracked.read_bytes() != original:
            tracked.write_bytes(original)
        if owns_created:
            created.unlink(missing_ok=True)
    return results


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "repo", type=lambda path: Path(path).resolve(), help="disposable clean checkout"
    )
    parser.add_argument(
        "tracked", type=Path, help="short, tracked text path relative to repo"
    )
    parser.add_argument(
        "binaries",
        type=lambda path: Path(path).resolve(),
        nargs=3,
        metavar="BINARY",
        help="legacy, Grit status-only, then Grit status+watcher",
    )
    parser.add_argument("--warmup", type=int, default=3)
    parser.add_argument(
        "--samples", type=int, default=20, help="samples per operation per round"
    )
    parser.add_argument(
        "--rounds", type=int, default=2, help="rotate variant order each round"
    )
    args = parser.parse_args()
    if args.warmup < 0 or args.samples < 1 or args.rounds < 1:
        parser.error("need nonnegative warmups and positive samples and rounds")
    tracked = args.repo / args.tracked
    if (
        args.tracked.is_absolute()
        or not tracked.is_file()
        or tracked.resolve() != tracked
    ):
        parser.error("tracked path must be a plain file inside the disposable checkout")

    variants = list(zip(("legacy", "status", "watcher"), args.binaries, strict=True))
    results = {}
    with tempfile.TemporaryDirectory(prefix="tuigit-pty-") as isolated:
        env = dict(
            os.environ,
            TERM="xterm-256color",
            TZ="UTC",
            LC_ALL="C.UTF-8",
            XDG_CONFIG_HOME=isolated,
            XDG_STATE_HOME=isolated,
            GIT_CONFIG_GLOBAL="/dev/null",
            GIT_CONFIG_NOSYSTEM="1",
        )
        for round_no in range(args.rounds):
            shift = round_no % len(variants)
            for name, binary in variants[shift:] + variants[:shift]:
                for operation, durations in measure(args, name, binary, env).items():
                    results.setdefault((name, operation), []).extend(durations)
                    for ms in durations:
                        print(f"sample,{name},{operation},{ms:.2f}", flush=True)
    print("variant,operation,n,p50_ms,p95_ms")
    for (name, operation), durations in results.items():
        ordered = sorted(durations)
        p95 = ordered[math.ceil(0.95 * len(ordered)) - 1]
        print(
            f"{name},{operation},{len(ordered)},{statistics.median(ordered):.2f},{p95:.2f}"
        )


if __name__ == "__main__":
    main()
