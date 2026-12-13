#!/usr/bin/env python3
"""Rewrites direct uses of std::fs, std::time::Instant / SystemTime::now and std::thread in Rust files to the platform
facades sysdirs::{vfs, clock, thread} (web version, phase 1). Rule based; what it cannot rewrite (nested `use std::{…}`
lists, `std::fs::File` inside other paths) the facade lint reports afterwards (scripts/check-web.sh facades).

usage: scripts/facade-rewrite.py <file.rs>...     (rewrites in place, prints the changed files)
The crate needs `sysdirs` as a dependency."""
import pathlib
import re
import sys

CLOCK = {"Instant", "UNIX_EPOCH", "SystemTime", "SystemTimeError"}


def split_time_use(m):
    items = [i.strip() for i in m.group(1).split(",") if i.strip()]
    clock = [i for i in items if i.split(" as ")[0] in CLOCK]
    rest = [i for i in items if i not in clock]
    out = []
    if rest:
        out.append("use std::time::{%s};" % ", ".join(rest) if len(rest) > 1 else "use std::time::%s;" % rest[0])
    if clock:
        out.append("use sysdirs::clock::{%s};" % ", ".join(clock) if len(clock) > 1 else "use sysdirs::clock::%s;" % clock[0])
    return "\n".join(out)


def rewrite(s):
    s = re.sub(r"use std::time::\{([^}]*)\};", split_time_use, s)
    s = re.sub(r"use std::time::(Instant|SystemTime|UNIX_EPOCH)\b", r"use sysdirs::clock::\1", s)
    s = re.sub(r"\b(?:sysdirs::clock::|std::time::)?SystemTime::now\(\)", "sysdirs::clock::now()", s)
    s = re.sub(r"\bstd::time::(Instant|SystemTime|UNIX_EPOCH|SystemTimeError)\b", r"sysdirs::clock::\1", s)
    s = s.replace("use std::fs;", "use sysdirs::vfs as fs;")
    s = re.sub(r"use std::fs::\{self(,|\})", r"use sysdirs::vfs::{self as fs\1", s)
    s = re.sub(r"\bstd::fs::", "sysdirs::vfs::", s)
    s = s.replace("use std::thread;", "use sysdirs::thread;")
    s = re.sub(r"\bstd::thread::(spawn|sleep|scope|Builder|JoinHandle|available_parallelism|current|yield_now|park)\b", r"sysdirs::thread::\1", s)
    return s


for f in sys.argv[1:]:
    p = pathlib.Path(f)
    s = p.read_text()
    t = rewrite(s)
    if t != s:
        p.write_text(t)
        print("rewrote", f)
