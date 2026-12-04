#!/usr/bin/env python3
"""Monkey test of the sections of the trays, in the running app (test hook GRAINEO_SECTION_FUZZ, crates/app/src/section_fuzz.rs).

Starts graineo with a test folder of its own (never the real library) on copies of the given photos and lets the app
drive itself with real input events: random, reproducible step sequences (one per seed) and the fixed plan (every
section of every tray opened once, per photo kind, colour and black & white, plus the user flow of 1.8.0-test.6/7).
After every step the app checks the invariants itself and reports findings; this script watches from outside:

- a sign of life at least every 3 s (else a `sample` of the process is taken; no sign within 8 s more = hang, the
  process is ended); the app's frame-gap check reports stalls over 2 s itself;
- the app quitting without "done": a crash (exit code, end of stderr, crash.log);
- the step "restart": the app quits after writing what it shows, the script starts it again on the same test folder,
  the app compares;
- with --overlap: GRAINEO_UI_OVERLAP=tight, new overlap reports after the start are listed.

Usage:
  scripts/section-fuzz.py --photos A.X3F B.RAF [C.X3F …]            # standard, before a test build: 3 seeds × 100 steps + plan (~8 min)
  scripts/section-fuzz.py --long --photos …                           # long run: 20 seeds × 300 steps + plan (~70 min)
  scripts/section-fuzz.py --seeds 1 --first-seed 7 --steps 300 --photos …   # one seed
  scripts/section-fuzz.py --replay 7 --upto 123 --photos …            # replay seed 7 up to step 123, window stays open,
                                                                      # screenshots of the last 5 steps
Photos also from GRAINEO_SECTION_FUZZ_PHOTOS (separated by ':'). A synthetic PNG is always added. Only copies are used.
BIN=<path> or --bin: the graineo binary (default: $CARGO_TARGET_DIR/release/graineo, else target/release/graineo).
Results in --out (default /tmp/graineo-section-fuzz): findings.txt, steps-<seed>.log, screenshots, hang samples,
summary.txt. Exit code 1 when there are findings.
"""

import argparse
import os
import shutil
import signal
import struct
import subprocess
import sys
import threading
import time
import zlib
from pathlib import Path

BEAT_S = 3.0
HANG_S = 8.0


def synthetic_png(path: Path, w: int = 900, h: int = 600) -> None:
    """A smooth colour gradient (no external libraries)."""
    rows = bytearray()
    for y in range(h):
        rows.append(0)
        for x in range(w):
            rows += bytes(((x * 255) // w, (y * 255) // h, 128))
    def chunk(t: bytes, d: bytes) -> bytes:
        return struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d) & 0xFFFFFFFF)
    data = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(bytes(rows), 6)) + chunk(b"IEND", b"")
    path.write_bytes(data)


def default_bin() -> str:
    if os.environ.get("BIN"):
        return os.environ["BIN"]
    t = os.environ.get("CARGO_TARGET_DIR")
    if t:
        return str(Path(t) / "release" / "graineo")
    return str(Path(__file__).resolve().parent.parent / "target" / "release" / "graineo")


class Run:
    """One app process with its stderr read on a thread."""

    def __init__(self, cmd, env, log_path: Path):
        self.log = open(log_path, "a", encoding="utf-8", errors="replace")
        self.p = subprocess.Popen(cmd, env=env, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, text=True, errors="replace")
        self.last_beat = time.time()
        self.beats = 0
        self.lines = []
        self.done = False
        self.restart = False
        self.overlap = []
        self.t = threading.Thread(target=self.read, daemon=True)
        self.t.start()

    def read(self):
        for line in self.p.stderr:
            line = line.rstrip("\n")
            self.log.write(line + "\n")
            if line.startswith("section-fuzz "):
                self.last_beat = time.time()
                self.beats += 1
                if line.startswith("section-fuzz done"):
                    self.done = True
                elif line == "section-fuzz restart":
                    self.restart = True
            elif line.startswith("ui-tight:") or line.startswith("ui-overlap:"):
                self.overlap.append((self.beats, line))
            self.lines.append(line)
            if len(self.lines) > 400:
                del self.lines[:200]
        self.log.flush()


def finding(out: Path, tag: str, kind: str, text: str) -> None:
    line = f"FINDING {tag} {kind}: {text}"
    print(line, flush=True)
    with open(out / "findings.txt", "a", encoding="utf-8") as f:
        f.write(line + "\n")


def run_one(args, tag: str, spec: str, photos_dir: Path, out: Path) -> dict:
    data = out / f"data-{tag}"
    if data.exists():
        shutil.rmtree(data)
    data.mkdir(parents=True)
    # German user interface: the section titles are the keys the checks use
    (data / "settings.json").write_text('{"language": "de"}\n')
    env = dict(os.environ)
    env.update({
        "GRAINEO_DATA_DIR": str(data),
        "GRAINEO_NO_XMP": "1",
        "GRAINEO_NO_PHOTOKIT": "1",
        "GRAINEO_LIBRARY_NO_SYNC": "1",
        "GRAINEO_LIBRARY_SIDECARS": "0",
        "GRAINEO_NO_SPLASH": "1",
        "GRAINEO_WINDOW": args.window,
        "GRAINEO_TAB": "develop",
        "GRAINEO_SECTION_FUZZ": spec,
        "GRAINEO_SECTION_FUZZ_OUT": str(out),
        "GRAINEO_SECTION_FUZZ_RESTART": "1",
    })
    for k in ("GRAINEO_QUIT", "GRAINEO_SCREENSHOT", "GRAINEO_INPUT"):
        env.pop(k, None)
    if args.overlap:
        env["GRAINEO_UI_OVERLAP"] = "tight"
    cmd = [args.bin, str(photos_dir)]
    result = {"tag": tag, "restarts": 0, "hang": False, "crash": False, "done": False, "overlap": set()}
    started = time.time()
    limit = args.run_timeout
    while True:
        r = Run(cmd, env, out / f"stderr-{tag}.log")
        hang_reported = False
        while r.p.poll() is None:
            time.sleep(0.25)
            if r.done and args.replay is not None:
                # replay: the window stays open at the last step for a look (quit it yourself)
                print(f"{tag}: replay reached step {args.upto}; the window stays open (pid {r.p.pid}), screenshots in {out}", flush=True)
                result["done"] = True
                return result
            quiet = time.time() - r.last_beat
            if quiet > BEAT_S and not hang_reported:
                hang_reported = True
                sample = out / f"hang-{tag}-{int(time.time())}.txt"
                subprocess.run(["sample", str(r.p.pid), "2", "-file", str(sample)], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
                print(f"{tag}: no sign of life for {quiet:.1f} s, sample in {sample}", flush=True)
            if hang_reported and quiet <= BEAT_S:
                finding(out, tag, "stall", f"no sign of life for more than {BEAT_S:.0f} s, then it went on (sample in hang-{tag}-*.txt); last lines: {' | '.join(l for l in r.lines[-3:])}")
                hang_reported = False
            if quiet > BEAT_S + HANG_S:
                finding(out, tag, "hang", f"no sign of life for {quiet:.0f} s – process ended (stack: hang-{tag}-*.txt); last lines: {' | '.join(r.lines[-4:])}")
                r.p.kill()
                result["hang"] = True
                break
            if time.time() - started > limit:
                finding(out, tag, "timeout", f"run took longer than {limit} s – ended")
                r.p.kill()
                break
        r.t.join(timeout=5)
        r.log.close()
        for beats, line in r.overlap:
            # reports of the first seconds (start, before step 1) are the baseline of the start screen
            result["overlap"].add(line.split(" at ")[0] if beats > 4 else "start: " + line.split(" at ")[0])
        if result["hang"]:
            break
        if r.restart and not r.done:
            result["restarts"] += 1
            continue
        if r.done:
            result["done"] = True
        elif r.p.returncode not in (0, None) or not r.done:
            crash = data / "logs" / "crash.log"
            tail = crash.read_text(errors="replace")[-1500:] if crash.exists() else " | ".join(r.lines[-6:])
            if not (time.time() - started > limit):
                finding(out, tag, "crash", f"app ended without 'done' (exit {r.p.returncode}): {tail}")
                result["crash"] = True
        break
    return result


def tidy(out: Path, tag: str) -> None:
    """The test folder of a run without findings is not needed any more (previews take room)."""
    f = out / "findings.txt"
    if not (f.exists() and f" {tag} " in f.read_text()):
        shutil.rmtree(out / f"data-{tag}", ignore_errors=True)


def main() -> int:
    ap = argparse.ArgumentParser(description="monkey test of the sections (GRAINEO_SECTION_FUZZ)")
    ap.add_argument("--photos", nargs="*", default=[p for p in os.environ.get("GRAINEO_SECTION_FUZZ_PHOTOS", "").split(":") if p])
    ap.add_argument("--seeds", type=int, default=3)
    ap.add_argument("--first-seed", type=int, default=1)
    ap.add_argument("--steps", type=int, default=100)
    ap.add_argument("--long", action="store_true", help="20 seeds × 300 steps + the plan (about 70 min)")
    ap.add_argument("--no-plan", action="store_true")
    ap.add_argument("--only-plan", action="store_true")
    ap.add_argument("--replay", type=int, help="replay this seed (with --upto)")
    ap.add_argument("--upto", type=int)
    ap.add_argument("--overlap", action="store_true", help="also GRAINEO_UI_OVERLAP=tight")
    ap.add_argument("--bin", default=default_bin())
    ap.add_argument("--out", default="/tmp/graineo-section-fuzz")
    ap.add_argument("--window", default="1512x900")
    ap.add_argument("--run-timeout", type=int, default=0, help="seconds per run (default: 6 s per step + 120)")
    args = ap.parse_args()
    if args.long:
        args.seeds, args.steps = 20, 300
    if not Path(args.bin).exists():
        print(f"no graineo binary at {args.bin} (BIN=… or --bin)", file=sys.stderr)
        return 2
    if not args.photos:
        print("no photos: --photos <files> or GRAINEO_SECTION_FUZZ_PHOTOS (copies are used)", file=sys.stderr)
        return 2
    out = Path(args.out)
    out.mkdir(parents=True, exist_ok=True)
    for f in out.glob("findings.txt"):
        f.unlink()
    photos_dir = out / "photos"
    if photos_dir.exists():
        shutil.rmtree(photos_dir)
    photos_dir.mkdir()
    for p in args.photos:
        shutil.copy2(p, photos_dir / Path(p).name)
    synthetic_png(photos_dir / "synthetic.png")
    runs = []
    if args.replay is not None:
        n = args.upto or args.steps
        args.run_timeout = args.run_timeout or 6 * n + 120
        spec = f"seed={args.replay};steps={n};upto={n};hold=1;shots=5"
        runs.append(run_one(args, f"seed{args.replay}", spec, photos_dir, out))
    else:
        if not args.only_plan:
            for seed in range(args.first_seed, args.first_seed + args.seeds):
                args.run_timeout_eff = args.run_timeout or 6 * args.steps + 120
                a = argparse.Namespace(**vars(args))
                a.run_timeout = args.run_timeout_eff
                print(f"seed {seed}: {args.steps} steps", flush=True)
                t0 = time.time()
                runs.append(run_one(a, f"seed{seed}", f"seed={seed};steps={args.steps}", photos_dir, out))
                tidy(out, f"seed{seed}")
                print(f"seed {seed}: {time.time() - t0:.0f} s, restarts {runs[-1]['restarts']}", flush=True)
        if not args.no_plan:
            a = argparse.Namespace(**vars(args))
            a.run_timeout = args.run_timeout or 3600
            print("fixed plan", flush=True)
            t0 = time.time()
            runs.append(run_one(a, "plan", "plan", photos_dir, out))
            print(f"plan: {time.time() - t0:.0f} s", flush=True)
    findings = (out / "findings.txt").read_text().splitlines() if (out / "findings.txt").exists() else []
    lines = [f"runs: {len(runs)}, findings: {len(findings)}"]
    for r in runs:
        lines.append(f"  {r['tag']}: {'done' if r['done'] else 'NOT done'}, restarts {r['restarts']}{', HANG' if r['hang'] else ''}{', CRASH' if r['crash'] else ''}")
    overlap = sorted(set().union(*[r["overlap"] for r in runs])) if runs else []
    if overlap:
        lines.append("overlap reports (GRAINEO_UI_OVERLAP=tight):")
        lines += [f"  {o}" for o in overlap]
    lines += findings
    (out / "summary.txt").write_text("\n".join(lines) + "\n")
    print("\n".join(lines))
    return 1 if findings else 0


if __name__ == "__main__":
    sys.exit(main())
