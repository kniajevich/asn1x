#!/usr/bin/env python3
"""Probe asn1x against unmodified ETSI ITS & IEEE 1609.2 ASN.1 specifications."""

import pathlib
import shutil
import subprocess
import sys
import tempfile
import urllib.request

ROOT = pathlib.Path(__file__).resolve().parent.parent
CLI = ROOT / "target" / "debug" / "asn1-cli"
C_PER_RT = ROOT / "runtime" / "c" / "asn1x_per.h"
C_OER_RT = ROOT / "runtime" / "c" / "asn1x_oer.h"

BASE_URL = "https://raw.githubusercontent.com/riebl/vanetza/master/vanetza/asn1"
SPEC_FILES = [
    "TS102894-2v131-CDD.asn",
    "EN302637-3v131-DENM.asn",
    "IEEE1609dot2.asn",
]

TARGETS = [
    ("ETSI-ITS-Container", ["TS102894-2v131-CDD.asn"], "ITS-Container"),
    ("ETSI-DENM", ["EN302637-3v131-DENM.asn", "TS102894-2v131-CDD.asn"], "DENM-PDU-Descriptions"),
    ("IEEE-1609.2", ["IEEE1609dot2.asn"], "IEEE1609dot2"),
]


def download_file(name: str, dst: pathlib.Path) -> None:
    req = urllib.request.Request(
        f"{BASE_URL}/{name}",
        headers={"User-Agent": "asn1x-probe/0.1"},
    )
    with urllib.request.urlopen(req, timeout=30) as resp:
        dst.write_bytes(resp.read())


def show_context(err_text: str, spec_dir: pathlib.Path) -> None:
    for line in err_text.splitlines():
        print(f"    {line}")
        parts = line.split(":")
        # Match formats: <path>:<line>:<col>: msg  OR  parse error: <line>:<col>: msg
        for idx in range(len(parts) - 2):
            if parts[idx + 1].isdigit() and parts[idx + 2].isdigit():
                candidate = parts[idx].strip()
                if candidate.startswith("parse error"):
                    continue
                p = pathlib.Path(candidate)
                if not p.exists():
                    p = spec_dir / p.name
                if p.exists():
                    ln_no = int(parts[idx + 1])
                    src_lines = p.read_text(encoding="utf-8", errors="replace").splitlines()
                    lo = max(1, ln_no - 2)
                    hi = min(len(src_lines), ln_no + 2)
                    for k in range(lo, hi + 1):
                        mark = ">" if k == ln_no else " "
                        print(f"      {mark} {k:4d}: {src_lines[k - 1]}")
                break


def probe_c_compile(tmp: pathlib.Path, header_name: str, header_text: str, rt_src: pathlib.Path) -> tuple[bool, str]:
    cdir = tmp / f"c_{header_name}"
    cdir.mkdir(exist_ok=True)
    shutil.copy2(rt_src, cdir / rt_src.name)
    (cdir / header_name).write_text(header_text, encoding="utf-8")
    (cdir / "probe.c").write_text(
        f'#include "{header_name}"\nint asn1x_probe_stub(void) {{ return 0; }}\n',
        encoding="utf-8",
    )
    res = subprocess.run(
        ["gcc", "-std=c99", "-Wall", "-Wextra", "-Werror", "-pedantic", "-c", "probe.c", "-o", "probe.o"],
        cwd=cdir,
        text=True,
        capture_output=True,
    )
    if res.returncode != 0:
        return False, "\n".join((res.stderr or res.stdout).splitlines()[:20])
    return True, "OK"


def probe_rust_check(tmp: pathlib.Path, label: str, code: str, dep_name: str, dep_path: pathlib.Path) -> tuple[bool, str]:
    rdir = tmp / f"rs_{label}"
    (rdir / "src").mkdir(parents=True, exist_ok=True)
    (rdir / "Cargo.toml").write_text(
        f'[package]\nname = "probe-{label}"\nversion = "0.1.0"\nedition = "2021"\n'
        f'[dependencies]\n{dep_name} = {{ path = "{dep_path}" }}\n',
        encoding="utf-8",
    )
    (rdir / "src" / "lib.rs").write_text(code, encoding="utf-8")
    res = subprocess.run(
        ["cargo", "check", "--quiet"],
        cwd=rdir,
        text=True,
        capture_output=True,
    )
    if res.returncode != 0:
        return False, "\n".join((res.stderr or res.stdout).splitlines()[:20])
    return True, "OK"


def main() -> int:
    subprocess.check_call(["cargo", "build", "--quiet", "-p", "asn1-cli"], cwd=ROOT)
    failed = 0
    with tempfile.TemporaryDirectory() as tmp:
        tmp_path = pathlib.Path(tmp)
        spec_dir = tmp_path / "specs"
        spec_dir.mkdir()
        for fname in SPEC_FILES:
            dst = spec_dir / fname
            download_file(fname, dst)
            print(f"downloaded {fname} ({dst.stat().st_size:,} B)")
        print()

        for label, files, root_mod in TARGETS:
            print(f"=== {label} (root={root_mod}) ===")
            args = [str(spec_dir / f) for f in files] + ["--root", root_mod]
            res = subprocess.run([str(CLI), "parse"] + args, text=True, capture_output=True)
            if res.returncode != 0:
                failed += 1
                print("  parse: FAIL")
                show_context(res.stderr or res.stdout, spec_dir)
                print()
                continue
            first_line = res.stdout.splitlines()[0] if res.stdout else "ok"
            print(f"  parse: PASS ({first_line})")

            for cmd, kind in [("gen", "rs_per"), ("gen-c", "c_per"), ("gen-oer", "rs_oer"), ("gen-c-oer", "c_oer")]:
                g = subprocess.run([str(CLI), cmd] + args, text=True, capture_output=True)
                if g.returncode != 0:
                    failed += 1
                    print(f"  {cmd}: FAIL")
                    show_context(g.stderr or g.stdout, spec_dir)
                    continue
                if kind == "c_per":
                    ok, msg = probe_c_compile(tmp_path, f"{label.lower().replace('-', '_')}_per.h", g.stdout, C_PER_RT)
                elif kind == "c_oer":
                    ok, msg = probe_c_compile(tmp_path, f"{label.lower().replace('-', '_')}_oer.h", g.stdout, C_OER_RT)
                elif kind == "rs_per":
                    ok, msg = probe_rust_check(tmp_path, f"{label.lower().replace('-', '_')}_per", g.stdout, "asn1-codec-core", ROOT / "crates" / "asn1-codec-core")
                else:
                    ok, msg = probe_rust_check(tmp_path, f"{label.lower().replace('-', '_')}_oer", g.stdout, "asn1-oer", ROOT / "crates" / "asn1-oer")
                if ok:
                    print(f"  {cmd}: PASS ({len(g.stdout.encode('utf-8')):,} B)")
                else:
                    failed += 1
                    print(f"  {cmd}: COMPILE FAIL ({len(g.stdout.encode('utf-8')):,} B)")
                    for ln in msg.splitlines():
                        print(f"    {ln}")
            print()

    print(f"probe summary: {failed} issue(s) found")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
