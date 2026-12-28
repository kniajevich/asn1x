#!/usr/bin/env python3
"""Probe asn1x against unmodified ETSI ITS & IEEE 1609.2 ASN.1 specifications."""

import pathlib
import re
import shutil
import subprocess
import sys
import tempfile

ROOT = pathlib.Path(__file__).resolve().parent.parent
CLI = ROOT / "target" / "debug" / "asn1-cli"
C_PER_RT = ROOT / "runtime" / "c" / "asn1x_per.h"
C_OER_RT = ROOT / "runtime" / "c" / "asn1x_oer.h"
VANETZA_REPO = "https://github.com/riebl/vanetza.git"


def fetch_asn_files(dst_repo: pathlib.Path) -> list[pathlib.Path]:
    subprocess.check_call(
        ["git", "clone", "--quiet", "--depth", "1", "--filter=blob:none", "--no-checkout", VANETZA_REPO, str(dst_repo)]
    )
    tree = subprocess.check_output(["git", "ls-tree", "-r", "--name-only", "HEAD"], cwd=dst_repo, text=True)
    asn_rels = sorted(ln.strip() for ln in tree.splitlines() if ln.strip().endswith(".asn"))
    if not asn_rels:
        raise RuntimeError("no .asn files found in vanetza")
    subprocess.check_call(["git", "checkout", "--quiet", "HEAD", "--"] + asn_rels, cwd=dst_repo)
    return [dst_repo / rel for rel in asn_rels]


def first_module_name(path: pathlib.Path) -> str | None:
    txt = path.read_text(encoding="utf-8", errors="replace")
    m = re.search(r"^\s*([A-Za-z][A-Za-z0-9-]*)\s+(?:\{[^}]*\}\s*)?DEFINITIONS", txt, re.M)
    return m.group(1) if m else None


def show_context(err_text: str, all_files: dict[str, pathlib.Path]) -> None:
    for line in err_text.splitlines():
        print(f"    {line}", flush=True)
        parts = line.split(":")
        for idx in range(len(parts) - 2):
            if parts[idx + 1].isdigit() and parts[idx + 2].isdigit():
                candidate = parts[idx].strip()
                if candidate.startswith("parse error"):
                    continue
                p = pathlib.Path(candidate)
                if not p.exists():
                    p = all_files.get(p.name, p)
                if p.exists():
                    ln_no = int(parts[idx + 1])
                    src_lines = p.read_text(encoding="utf-8", errors="replace").splitlines()
                    lo = max(1, ln_no - 2)
                    hi = min(len(src_lines), ln_no + 2)
                    for k in range(lo, hi + 1):
                        mark = ">" if k == ln_no else " "
                        print(f"      {mark} {k:4d}: {src_lines[k - 1]}", flush=True)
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
        return False, "\n".join((res.stderr or res.stdout).splitlines()[:25])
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
    res = subprocess.run(["cargo", "check", "--quiet"], cwd=rdir, text=True, capture_output=True)
    if res.returncode != 0:
        return False, "\n".join((res.stderr or res.stdout).splitlines()[:25])
    return True, "OK"


def pick_first(files: list[pathlib.Path], *needles: str) -> pathlib.Path | None:
    for f in files:
        low = f.as_posix().lower()
        if all(n.lower() in low for n in needles):
            return f
    return None


def main() -> int:
    subprocess.check_call(["cargo", "build", "--quiet", "-p", "asn1-cli"], cwd=ROOT)
    failed = 0
    with tempfile.TemporaryDirectory() as tmp:
        tmp_path = pathlib.Path(tmp)
        repo_dir = tmp_path / "vanetza"
        asn_files = fetch_asn_files(repo_dir)
        print(f"Found {len(asn_files)} .asn files in vanetza:", flush=True)
        for f in asn_files:
            print(f"  - {f.relative_to(repo_dir)} ({f.stat().st_size:,} B)", flush=True)
        print(flush=True)
        by_name = {f.name: f for f in asn_files}

        cdd = pick_first(asn_files, "102894", "cdd") or pick_first(asn_files, "its-container")
        denm = pick_first(asn_files, "denm")
        cam = pick_first(asn_files, "cam")
        ieee_files = [f for f in asn_files if "1609dot2" in f.name.lower() and "dot1" not in f.name.lower()]

        targets: list[tuple[str, list[pathlib.Path], str | None]] = []
        if cdd:
            targets.append(("ETSI-CDD", [cdd], first_module_name(cdd)))
        if denm and cdd:
            targets.append(("ETSI-DENM", [denm, cdd], first_module_name(denm)))
        if cam and cdd:
            targets.append(("ETSI-CAM", [cam, cdd], first_module_name(cam)))
        if ieee_files:
            main_ieee = pick_first(ieee_files, "ieee1609dot2.asn") or ieee_files[0]
            targets.append(("IEEE-1609.2", ieee_files, first_module_name(main_ieee)))

        if not targets:
            print("No matching ETSI/IEEE targets found!", flush=True)
            return 1

        for label, files, root_mod in targets:
            rel_names = [f.name for f in files]
            print(f"=== {label} (files={rel_names}, root={root_mod}) ===", flush=True)
            args = [str(f) for f in files]
            if root_mod:
                args += ["--root", root_mod]
            res = subprocess.run([str(CLI), "parse"] + args, text=True, capture_output=True)
            if res.returncode != 0:
                failed += 1
                print("  parse: FAIL", flush=True)
                show_context(res.stderr or res.stdout, by_name)
                print(flush=True)
                continue
            first_line = res.stdout.splitlines()[0] if res.stdout else "ok"
            print(f"  parse: PASS ({first_line})", flush=True)

            for cmd, kind in [("gen", "rs_per"), ("gen-c", "c_per"), ("gen-oer", "rs_oer"), ("gen-c-oer", "c_oer")]:
                g = subprocess.run([str(CLI), cmd] + args, text=True, capture_output=True)
                if g.returncode != 0:
                    failed += 1
                    print(f"  {cmd}: FAIL", flush=True)
                    show_context(g.stderr or g.stdout, by_name)
                    continue
                if kind == "c_per":
                    ok, msg = probe_c_compile(tmp_path, f"{label.lower().replace('-', '_').replace('.', '_')}_per.h", g.stdout, C_PER_RT)
                elif kind == "c_oer":
                    ok, msg = probe_c_compile(tmp_path, f"{label.lower().replace('-', '_').replace('.', '_')}_oer.h", g.stdout, C_OER_RT)
                elif kind == "rs_per":
                    ok, msg = probe_rust_check(tmp_path, f"{label.lower().replace('-', '_').replace('.', '_')}_per", g.stdout, "asn1-codec-core", ROOT / "crates" / "asn1-codec-core")
                else:
                    ok, msg = probe_rust_check(tmp_path, f"{label.lower().replace('-', '_').replace('.', '_')}_oer", g.stdout, "asn1-oer", ROOT / "crates" / "asn1-oer")
                if ok:
                    print(f"  {cmd}: PASS ({len(g.stdout.encode('utf-8')):,} B)", flush=True)
                else:
                    failed += 1
                    print(f"  {cmd}: COMPILE FAIL ({len(g.stdout.encode('utf-8')):,} B)", flush=True)
                    for ln in msg.splitlines():
                        print(f"    {ln}", flush=True)
            print(flush=True)

    print(f"probe summary: {failed} issue(s) found", flush=True)
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
