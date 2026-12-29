#!/usr/bin/env python3
# watch-tower
# Copyright (C) 2026 Chris Tisdale
#
# This program is free software: you can redistribute it and/or modify
# it under the terms of the GNU General Public License as published by
# the Free Software Foundation, either version 3 of the License, or
# (at your option) any later version.
#
# This program is distributed in the hope that it will be useful,
# but WITHOUT ANY WARRANTY; without even the implied warranty of
# MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
# GNU General Public License for more details.
#
# You should have received a copy of the GNU General Public License
# along with this program.  If not, see <http://www.gnu.org/licenses/>.

"""Append random log lines to a file, to exercise Watch Tower's follow-tail logic.

The default highlight rules (crates/watch-tower-config/src/highlight_rule_config.rs):
  Errors    \\b(ERROR|FATAL|PANIC)\\b   regex, case-insensitive, whole row
  Warnings  \\b(WARN|WARNING)\\b        regex, case-insensitive, whole row
The first matching rule wins, so a line with both is styled as an error.
Rules match the text as shown, after ANSI escapes are removed.

Usage:
  log-writer.py FILE                      random writes until Ctrl+C
  log-writer.py FILE --all-cases          write every highlight case once, then exit
  log-writer.py FILE --all-cases --then-random
  log-writer.py FILE --rate 20 --count 500 --seed 1
  log-writer.py FILE --truncate-every 300 --rotate-every 0

Options:
  --rate N            average writes per second (default 5)
  --count N           stop after N writes (default: run forever)
  --seed N            make the run repeatable
  --fresh             empty FILE before starting
  --truncate-every N  truncate FILE in place every N writes (0 = never)
  --rotate-every N    rename FILE to FILE.1 and start a new FILE every N writes (0 = never)
"""

from __future__ import annotations

import argparse
import datetime as dt
import os
import random
import sys
import time

SERVICES = ["api", "auth", "billing", "gateway", "indexer", "scheduler", "worker"]
USERS = ["alice", "bob", "carol", "dave", "erin", "frank"]
PATHS = ["/v1/orders", "/v1/users/42", "/health", "/v2/search?q=tail", "/login", "/metrics"]

# Lines that must NOT match either default rule (word-boundary near misses and
# plain levels). \b treats "_" and digits as word characters.
NON_MATCHING = [
    "INFO  {svc} request {method} {path} status=200 took={ms}ms",
    "DEBUG {svc} cache hit key=user:{n} ttl=300s",
    "TRACE {svc} entering handler id={n}",
    "INFO  {svc} user={user} logged in from 10.0.{a}.{b}",
    "INFO  {svc} error_count=0 warn_count=0 (underscores keep these from matching)",
    "INFO  {svc} ERRORS=0 WARNINGS=0 (plural forms don't match)",
    "INFO  {svc} the terrorist movie review was posted (word contains the letters of a level)",
    "INFO  {svc} job finished, no warnings were emitted, panicked=false",
    "INFO  {svc} fatalistic outlook from user={user} (word starts with a level name)",
    "INFO  {svc} ERROR2 and WARN3 are codes, not levels (digits are word characters)",
]

ERROR_LINES = [
    "ERROR {svc} failed to connect to db host=db-{n}.internal: connection refused",
    "FATAL {svc} out of memory, shutting down",
    "PANIC {svc} thread 'main' panicked at src/lib.rs:{n}:5",
    "error {svc} lower-case level still matches (rule is case-insensitive)",
    "Error {svc} Title-case level still matches",
    "INFO  {svc} retrying after ERROR from upstream (match in the middle of the row)",
    "[{svc}] request id={n} -> ERROR: timeout after {ms}ms (punctuation is a word boundary)",
]

WARNING_LINES = [
    "WARN  {svc} slow query took={ms}ms threshold=500ms",
    "WARNING {svc} disk usage at {pct}% on /var",
    "warn  {svc} lower-case warn still matches",
    "Warning {svc} Title-case warning still matches",
    "INFO  {svc} config reload produced a WARN for key=timeout (match mid-row)",
]

BOTH_LINES = [
    "WARN  {svc} retry 3/3 failed, escalating to ERROR (both rules match; Errors wins)",
    "ERROR {svc} previous WARNING ignored, now failing (both rules match; Errors wins)",
]

ANSI_LINES = [
    "\x1b[32mINFO \x1b[0m {svc} green ANSI level, no rule match",
    "\x1b[31mERROR\x1b[0m {svc} red ANSI level, matches Errors",
    "\x1b[33mWARN \x1b[0m {svc} yellow ANSI level, matches Warnings",
    "\x1b[1;35mDEBUG\x1b[0m {svc} \x1b[4munderlined\x1b[0m bold magenta, no match",
]

ODD_LINES = [
    "INFO  {svc}\ttab\tseparated\tfields\tid={n}",
    "INFO  {svc} unicode: café naïve 日本語 emoji 🚀 id={n}",
    "INFO  {svc} trailing spaces   ",
    "",
]


def fill(template: str, rng: random.Random) -> str:
    return template.format(
        svc=rng.choice(SERVICES),
        user=rng.choice(USERS),
        path=rng.choice(PATHS),
        method=rng.choice(["GET", "POST", "PUT", "DELETE"]),
        ms=rng.randint(1, 5000),
        n=rng.randint(1, 99999),
        a=rng.randint(0, 255),
        b=rng.randint(0, 255),
        pct=rng.randint(80, 99),
    )


def stamp() -> str:
    return dt.datetime.now().isoformat(timespec="milliseconds")


def line(template: str, rng: random.Random) -> str:
    text = fill(template, rng)
    return f"{stamp()} {text}" if text else text


class Writer:
    def __init__(self, path: str, rng: random.Random) -> None:
        self.path = path
        self.rng = rng

    def append(self, data: str) -> None:
        # Open per write, like many loggers, so truncation/rotation are visible.
        with open(self.path, "a", encoding="utf-8", newline="") as f:
            f.write(data)
            f.flush()

    # --- write kinds -------------------------------------------------------

    def single(self, pool: list[str]) -> str:
        self.append(line(self.rng.choice(pool), self.rng) + "\n")
        return "single"

    def burst(self) -> str:
        n = self.rng.randint(10, 200)
        pools = [NON_MATCHING] * 6 + [ERROR_LINES, WARNING_LINES, BOTH_LINES, ANSI_LINES]
        chunk = "".join(line(self.rng.choice(self.rng.choice(pools)), self.rng) + "\n" for _ in range(n))
        self.append(chunk)
        return f"burst({n})"

    def partial(self) -> str:
        # A line written in pieces: the view must not show a half line as final.
        text = line(self.rng.choice(NON_MATCHING + ERROR_LINES), self.rng)
        cut = self.rng.randint(1, max(1, len(text) - 1))
        self.append(text[:cut])
        time.sleep(self.rng.uniform(0.2, 1.5))
        self.append(text[cut:] + "\n")
        return "partial"

    def long_line(self) -> str:
        filler = " ".join(f"k{i}=v{self.rng.randint(0, 999)}" for i in range(self.rng.randint(300, 3000)))
        lead = self.rng.choice(["INFO ", "WARN ", "ERROR"])
        self.append(f"{stamp()} {lead} {self.rng.choice(SERVICES)} {filler}\n")
        return f"long({lead.strip()})"

    def crlf(self) -> str:
        self.append(line(self.rng.choice(NON_MATCHING + WARNING_LINES), self.rng) + "\r\n")
        return "crlf"

    def multiline(self) -> str:
        # Stack trace: first row matches Errors, continuation rows don't.
        svc = self.rng.choice(SERVICES)
        rows = [f"{stamp()} ERROR {svc} unhandled exception"]
        rows += [f"    at {svc}.module{i}.fn{self.rng.randint(1, 50)} (file{i}.rs:{self.rng.randint(1, 400)})"
                 for i in range(self.rng.randint(3, 12))]
        self.append("\n".join(rows) + "\n")
        return "stacktrace"

    def blank_run(self) -> str:
        self.append("\n" * self.rng.randint(1, 5))
        return "blank"

    def truncate(self) -> str:
        with open(self.path, "w", encoding="utf-8"):
            pass
        return "TRUNCATE"

    def rotate(self) -> str:
        if os.path.exists(self.path):
            os.replace(self.path, self.path + ".1")
        self.append("")
        return "ROTATE"

    def random_write(self) -> str:
        kinds = [
            (lambda: self.single(NON_MATCHING), 40),
            (lambda: self.single(ERROR_LINES), 8),
            (lambda: self.single(WARNING_LINES), 10),
            (lambda: self.single(BOTH_LINES), 3),
            (lambda: self.single(ANSI_LINES), 5),
            (lambda: self.single(ODD_LINES), 4),
            (self.burst, 8),
            (self.partial, 5),
            (self.long_line, 3),
            (self.crlf, 3),
            (self.multiline, 4),
            (self.blank_run, 2),
        ]
        fns, weights = zip(*kinds)
        return self.rng.choices(fns, weights=weights)[0]()

    def all_cases(self) -> None:
        sections = [
            ("no rule matches", NON_MATCHING),
            ("Errors rule", ERROR_LINES),
            ("Warnings rule", WARNING_LINES),
            ("both rules (Errors wins)", BOTH_LINES),
            ("ANSI colors", ANSI_LINES),
            ("tabs, unicode, whitespace", ODD_LINES),
        ]
        out = []
        for title, pool in sections:
            out.append(f"{stamp()} INFO  ---- case: {title} ----")
            out.extend(line(t, self.rng) for t in pool)
        self.append("\n".join(out) + "\n")
        self.multiline()
        self.long_line()
        self.crlf()


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("file")
    ap.add_argument("--rate", type=float, default=5.0)
    ap.add_argument("--count", type=int, default=0)
    ap.add_argument("--seed", type=int)
    ap.add_argument("--fresh", action="store_true")
    ap.add_argument("--all-cases", action="store_true")
    ap.add_argument("--then-random", action="store_true")
    ap.add_argument("--truncate-every", type=int, default=0)
    ap.add_argument("--rotate-every", type=int, default=0)
    args = ap.parse_args()

    rng = random.Random(args.seed)
    w = Writer(args.file, rng)
    os.makedirs(os.path.dirname(os.path.abspath(args.file)), exist_ok=True)
    if args.fresh:
        w.truncate()

    if args.all_cases:
        w.all_cases()
        print(f"wrote all highlight cases to {args.file}")
        if not args.then_random:
            return 0

    written = 0
    try:
        while args.count == 0 or written < args.count:
            written += 1
            if args.truncate_every and written % args.truncate_every == 0:
                kind = w.truncate()
            elif args.rotate_every and written % args.rotate_every == 0:
                kind = w.rotate()
            else:
                kind = w.random_write()
            print(f"{written:6d} {kind}", file=sys.stderr)
            # Jittered pauses, with an occasional long quiet gap.
            delay = rng.expovariate(args.rate) if args.rate > 0 else 0
            if rng.random() < 0.02:
                delay += rng.uniform(2, 6)
            time.sleep(delay)
    except KeyboardInterrupt:
        pass
    print(f"stopped after {written} writes", file=sys.stderr)
    return 0


if __name__ == "__main__":
    sys.exit(main())
