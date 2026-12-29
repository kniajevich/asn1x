#!/usr/bin/env python3
"""Probe asn1x against unmodified ETSI ITS & IEEE 1609.2 ASN.1 specifications."""

import argparse
import collections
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
LOC_RE = re.compile(r"^(?:(?:resolve|parse) error:\s*)?(.+?):\s*(\d+):(\d+):")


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


def strip_comments(txt: str) -> str:
    return re.sub(r"--[^\n]*", "", txt)


def first_module_name(path: pathlib.Path) -> str | None:
    txt = strip_comments(path.read_text(encoding="utf-8", errors="replace"))
    m = re.search(r"(?:^|\n)\s*([A-Za-z][A-Za-z0-9-]*)\s+(?:\{[^{}]*\}\s*)?DEFINITIONS\b", txt)
    return m.group(1) if m else None


def imported_modules(path: pathlib.Path) -> list[str]:
    txt = strip_comments(path.read_text(encoding="utf-8", errors="replace"))
    mods: list[str] = []
    for blk in re.finditer(r"\bIMPORTS\b(.*?);", txt, re.S):
        for m in re.finditer(r"\bFROM\s+([A-Za-z][A-Za-z0-9-]*)", blk.group(1)):
            name = m.group(1)
            if name not in mods:
                mods.append(name)
    return mods


def pick_dep_candidate(cur: pathlib.Path, cands: list[pathlib.Path]) -> pathlib.Path:
    if len(cands) == 1:
        return cands[0]
    same_dir = [c for c in cands if c.parent == cur.parent]
    if len(same_dir) == 1:
        return same_dir[0]
    pool = same_dir if same_dir else cands
    cur_low = cur.as_posix().lower()
    is_r2 = any(k in cur_low for k in ("r2", "v2", "cpm", "vam", "102941", "103300", "103324", "ts102894-2v2"))
    if is_r2:
        r2_pool = [c for c in pool if any(k in c.as_posix().lower() for k in ("r2", "v2", "ts102894-2v2"))]
        if r2_pool:
            return sorted(r2_pool)[-1]
    return sorted(pool)[-1]


def resolve_closure(root_file: pathlib.Path, mod_to_paths: dict[str, list[pathlib.Path]]) -> list[pathlib.Path]:
    seen: dict[pathlib.Path, None] = {root_file: None}
    q: collections.deque[pathlib.Path] = collections.deque([root_file])
    while q:
        cur = q.popleft()
        for mod in imported_modules(cur):
            cands = mod_to_paths.get(mod)
            if not cands:
                continue
            chosen = pick_dep_candidate(cur, cands)
            if chosen not in seen:
                seen[chosen] = None
                q.append(chosen)
    return list(seen.keys())


def index_modules(asn_files: list[pathlib.Path]) -> dict[str, list[pathlib.Path]]:
    mod_to_paths: dict[str, list[pathlib.Path]] = collections.defaultdict(list)
    for f in asn_files:
        mod = first_module_name(f)
        if mod:
            mod_to_paths[mod].append(f)
    return mod_to_paths


def show_context(err_text: str, all_files: dict[str, pathlib.Path]) -> None:
    for line in err_text.splitlines():
        print(f"    {line}", flush=True)
        m = LOC_RE.match(line.strip())
        if not m:
            continue
        raw_path, ln_s, _ = m.groups()
        p = pathlib.Path(raw_path.strip())
        if not p.exists():
            p = all_files.get(p.name, p)
        if p.exists():
            ln_no = int(ln_s)
            src_lines = p.read_text(encoding="utf-8", errors="replace").splitlines()
            lo = max(1, ln_no - 3)
            hi = min(len(src_lines), ln_no + 3)
            for k in range(lo, hi + 1):
                mark = ">" if k == ln_no else " "
                print(f"      {mark} {k:4d}: {src_lines[k - 1]}", flush=True)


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


def build_r1_targets(asn_files: list[pathlib.Path]) -> list[tuple[str, list[pathlib.Path], str | None]]:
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
        root_ieee = first_module_name(main_ieee) or "IEEE1609dot2"
        targets.append(("IEEE-1609.2", ieee_files, root_ieee))
    return targets


def build_r2_its_targets(asn_files: list[pathlib.Path], mod_to_paths: dict[str, list[pathlib.Path]]) -> list[tuple[str, list[pathlib.Path], str | None]]:
    r1_skip = ("en302637-2v141", "en302637-3v131", "ts102894-2v131", "tr103562v211")
    specs = [
        ("ETSI-R2-CDD", ("102894", "v2")),
        ("ETSI-R2-CAM", ("-cam",)),
        ("ETSI-R2-DENM", ("-denm",)),
        ("ETSI-R2-CPM", ("cpm-",)),
        ("ETSI-R2-VAM", ("vam-",)),
    ]
    targets: list[tuple[str, list[pathlib.Path], str | None]] = []
    seen_roots: set[pathlib.Path] = set()
    for label, needles in specs:
        matches = [
            f for f in asn_files
            if all(n in f.name.lower() for n in needles)
            and not any(s in f.name.lower() for s in r1_skip)
        ]
        for m in matches:
            if m in seen_roots:
                continue
            seen_roots.add(m)
            tag = label if len(matches) == 1 else f"{label}-{m.stem}"
            targets.append((tag, resolve_closure(m, mod_to_paths), first_module_name(m)))
    return targets


def build_r2_sec_targets(asn_files: list[pathlib.Path], mod_to_paths: dict[str, list[pathlib.Path]]) -> list[tuple[str, list[pathlib.Path], str | None]]:
    ts102941_files = [f for f in asn_files if "102941" in f.as_posix().lower() and "v221" in f.as_posix().lower()]
    if not ts102941_files:
        ts102941_files = [f for f in asn_files if "102941" in f.as_posix().lower()]
    return [(f"TS102941-{m.stem}", resolve_closure(m, mod_to_paths), first_module_name(m)) for m in ts102941_files]


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--suite", choices=("gate", "r1", "r2", "r2-sec"), default="gate")
    args_ns = parser.parse_args()

    subprocess.check_call(["cargo", "build", "--quiet", "-p", "asn1-cli"], cwd=ROOT)
    failed = 0
    passed = 0
    with tempfile.TemporaryDirectory() as tmp:
        tmp_path = pathlib.Path(tmp)
        repo_dir = tmp_path / "vanetza"
        asn_files = fetch_asn_files(repo_dir)
        print(f"Found {len(asn_files)} .asn files in vanetza", flush=True)
        by_name = {f.name: f for f in asn_files}
        mod_to_paths = index_modules(asn_files)

        if args_ns.suite == "r1":
            targets = build_r1_targets(asn_files)
        elif args_ns.suite == "gate":
            targets = build_r1_targets(asn_files) + build_r2_its_targets(asn_files, mod_to_paths)
        elif args_ns.suite == "r2-sec":
            targets = build_r2_sec_targets(asn_files, mod_to_paths)
        else:
            targets = build_r2_its_targets(asn_files, mod_to_paths) + build_r2_sec_targets(asn_files, mod_to_paths)

        if not targets:
            print(f"No matching targets found for suite={args_ns.suite}!", flush=True)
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
            passed += 1
            first_line = res.stdout.splitlines()[0] if res.stdout else "ok"
            print(f"  parse: PASS ({first_line})", flush=True)

            slug = re.sub(r"[^a-z0-9_]", "_", label.lower())
            for cmd, kind in [("gen", "rs_per"), ("gen-c", "c_per"), ("gen-oer", "rs_oer"), ("gen-c-oer", "c_oer")]:
                g = subprocess.run([str(CLI), cmd] + args, text=True, capture_output=True)
                if g.returncode != 0:
                    failed += 1
                    print(f"  {cmd}: FAIL", flush=True)
                    show_context(g.stderr or g.stdout, by_name)
                    continue
                if kind == "c_per":
                    ok, msg = probe_c_compile(tmp_path, f"{slug}_per.h", g.stdout, C_PER_RT)
                elif kind == "c_oer":
                    ok, msg = probe_c_compile(tmp_path, f"{slug}_oer.h", g.stdout, C_OER_RT)
                elif kind == "rs_per":
                    ok, msg = probe_rust_check(tmp_path, f"{slug}_per", g.stdout, "asn1-codec-core", ROOT / "crates" / "asn1-codec-core")
                else:
                    ok, msg = probe_rust_check(tmp_path, f"{slug}_oer", g.stdout, "asn1-oer", ROOT / "crates" / "asn1-oer")
                if ok:
                    passed += 1
                    print(f"  {cmd}: PASS ({len(g.stdout.encode('utf-8')):,} B)", flush=True)
                else:
                    failed += 1
                    print(f"  {cmd}: COMPILE FAIL ({len(g.stdout.encode('utf-8')):,} B)", flush=True)
                    for ln in msg.splitlines():
                        print(f"    {ln}", flush=True)
            print(flush=True)

    print(f"probe summary ({args_ns.suite}): {passed} passed, {failed} failed", flush=True)
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
