"""Check the actual class-derived name used by the frozen typed receiver."""

import hashlib
import json
import subprocess
from pathlib import Path
from tempfile import TemporaryDirectory


SOURCE = "test/test_dead_code_dynamic_dispatch.py"
CASE = f"{SOURCE}::test_getattr_on_typed_receiver_reaches_subclass_attributes"
FROZEN = [f"{SOURCE}:{line}" for line in (343, 344, 345, 346)]
PREREQUISITES = ["installed-sdk", "grep-verification-disabled"]
ASSERTIONS = [
    "typed-receiver-keeps-the-call-and-excludes-the-differently-named-field",
    "correct-class-derived-name-selects-only-its-declaration",
    "typed-receiver-lookup-agrees-with-runtime-and-worker-cache-controls",
]
SOURCES = {
    "pkg/__init__.py": "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
    "pkg/plugins.py": "34b1a32ccdba8fc43bb58e8e8d6fdb99d60a56ec00177af0622837e7c60dfee9",
    "pkg/playlist.py": "6a8f01713732f584ce9c6eb183420d9ef60d05ce4019d59a0dd7a4a31e4ddec9",
}
PREFIX = "pkg.playlist.PlaylistPlugin."


def summarize(report):
    evidence = {row["qualified_name"]: {edge["kind"] for edge in row["evidence"] if edge["certainty"] == "certain"}
                for row in report["dead_code_evidence"]["symbols"]}
    return {
        "coverage": report["coverage"],
        "paths": report["selected_paths"],
        "unused": sorted(row["full_name"] for bucket in ("unused_functions", "unused_variables")
                         for row in report[bucket]),
        "members": sorted(name for name, edges in evidence.items() if "finite_reflective_member" in edges),
        "calls": sorted([row["name"], caller["name"]] for row in report["definitions"].values()
                        for caller in row.get("dispatch_callers", ())
                        if caller["kind"] == "finite_dispatch_call" and "finite_dispatch_call" in evidence.get(row["name"], ())),
    }


def assertions(observed):
    if observed["fixture_sha256"] != SOURCES:
        return []
    original, corrected = observed["original"], observed["corrected"]
    coverage = {"status": "complete", "selected_files": 3, "extracted_files": 3, "issues": []}
    dead = {PREFIX + "unused_setting", PREFIX + "stale_method"}
    called = PREFIX + "on_import"
    exact = [called, "pkg.plugins.notify"]
    checks = (
        original["coverage"] == coverage and original["paths"] == sorted(SOURCES)
        and original["calls"] == [exact] and original["members"] == [called]
        and dead | {PREFIX + "item_queries"} <= set(original["unused"]) and called not in original["unused"],
        corrected["coverage"] == coverage and corrected["paths"] == sorted(SOURCES)
        and corrected["calls"] == [exact] and corrected["members"] == [called, PREFIX + "playlistplugin_queries"]
        and dead <= set(corrected["unused"]) and not {called, PREFIX + "playlistplugin_queries"} & set(corrected["unused"]),
        observed["runtime"] == [[[], 1], [["playlist"], 1]]
        and observed["cache_equivalence"] == [[True, True], [True, True]],
    )
    return [name for name, passed in zip(ASSERTIONS, checks, strict=True) if passed]


def observe(path, options, original, scan, python):
    sources = {file.relative_to(path).as_posix(): file.read_bytes() for file in path.rglob("*.py")}
    hashes = {name: hashlib.sha256(data).hexdigest() for name, data in sources.items()}
    if hashes != SOURCES or options.get("conf") != 0 or options.get("grep_verify") is not False:
        raise ValueError("Typed receiver review requires the exact frozen sources and scan settings")
    result = {"fixture_sha256": hashes, "runtime": [], "cache_equivalence": []}
    runtime = """
import json
import sys
sys.path.insert(0, sys.argv[1])
from pkg import playlist
print(json.dumps([sorted(playlist.named_queries(playlist.PlaylistPlugin)), playlist.notify(playlist.plugin, "import")]))
"""
    with TemporaryDirectory(prefix="skarmory-typed-receiver-") as directory:
        root = Path(directory)
        project = root / "project"
        for name, data in sources.items():
            file = project / name
            file.parent.mkdir(parents=True, exist_ok=True)
            file.write_bytes(data)
        for label in ("original", "corrected"):
            if label == "corrected":
                (project / "pkg/playlist.py").write_bytes(
                    sources["pkg/playlist.py"].replace(b"item_queries =", b"playlistplugin_queries =")
                )
            execution = subprocess.run([str(python), "-I", "-B", "-c", runtime, str(project)],
                                       cwd=project, capture_output=True, text=True, check=True, timeout=20)
            result["runtime"].append(json.loads(execution.stdout))
            expected = original if label == "original" else scan(project, options)
            result[label] = summarize(expected)
            equivalent = []
            for workers, hits in ((1, 0), (4, 3)):
                report = scan(project, {**options, "cache_dir": root / label, "workers": workers})
                cache = report.pop("cache")
                equivalent.append(report == expected and (cache["hits"], cache["misses"]) == (hits, 3 - hits))
            result["cache_equivalence"].append(equivalent)
    return result
