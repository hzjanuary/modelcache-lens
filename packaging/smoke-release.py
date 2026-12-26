"""Exercise the installed CLI with isolated synthetic files; never touch caches."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

exe = sys.argv[1]
version = sys.argv[2]


def run(*args):
    return subprocess.check_output([exe, *args], text=True, encoding="utf-8")


assert run("--version").strip() == f"modelcache-lens {version}"
assert "compare" in run("compare", "--help").lower()
with tempfile.TemporaryDirectory(prefix="mcl-release-smoke-") as temp:
    base = Path(temp)
    root = base / "cache"
    root.mkdir()
    data = bytes(range(256)) * 32
    original = root / "original.bin"
    alias = root / "hardlink.bin"
    copy = root / "copy.bin"
    original.write_bytes(data)
    os.link(original, alias)

    def scan(name):
        output = run("scan", "--strict", "--json", "--root", f"lmstudio={root}")
        report = json.loads(output)
        assert report["summary"]["error_count"] == 0
        path = base / name
        path.write_text(output, encoding="utf-8")
        return path, report

    before_path, before = scan("before.json")
    copy.write_bytes(data)
    after_path, after = scan("after.json")
    assert before["summary"]["regular_file_count"] == 2
    assert after["summary"]["regular_file_count"] == 3

    comparison = json.loads(run("compare", str(before_path), str(after_path), "--json"))
    assert comparison["roots_comparable"] is True
    assert comparison["regular_file_count"]["delta"] == 1
    assert comparison["total_entry_logical_bytes"]["delta"] == len(data)
    assert comparison["duplicate_status"] == "comparable"
    assert comparison["duplicate_group_count"] is not None
    if os.name == "nt":
        files = {f["rel_path"]: f for f in after["files"]}
        a, b, c = (files[n] for n in ("original.bin", "hardlink.bin", "copy.bin"))
        assert a["identity"]["status"] == "known"
        assert a["identity"] == b["identity"]
        assert c["identity"]["status"] == "known"
        assert a["identity"] != c["identity"]
        assert all(f["allocated_bytes"] is not None for f in (a, b, c))
        assert before["summary"]["distinct_known_object_count"] == 1
        assert after["summary"]["distinct_known_object_count"] == 2
        allocated = comparison["measured_allocated_bytes"]
        assert allocated is not None
        assert allocated["delta"] == c["allocated_bytes"]
    assert original.read_bytes() == alias.read_bytes() == copy.read_bytes() == data

print("Installed CLI version, offline comparison and synthetic cache integrity verified.")
