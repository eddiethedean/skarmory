"""Qualify an unresolved registration and a source-owned callback control."""

import hashlib
import json
import subprocess
from pathlib import Path
from tempfile import TemporaryDirectory


SOURCE = "test/test_duck_typed_callback_liveness.py"
FROZEN = [f"{SOURCE}:{line}" for line in (266, 267, 268)]
ARGUMENT = r"from eventlib import register\nregister(Boto3Client.download)"
CASES = {
    f"{SOURCE}::test_unused_external_wrapper_preserves_ordinary_method_use[{ARGUMENT}-{grep}]": grep
    for grep in (False, True)
}
ASSERTIONS = [
    "missing-provider-retains-only-the-possible-callback-argument",
    "source-provider-executes-the-exact-callback-and-its-dependency",
    "unresolved-and-resolved-callback-reports-agree-across-cache-states",
]
DIGEST = "7588007f204f46fe50e4ac5c70ac03e0c414e6a19bbc1b5ba9535e290114cca1"
CALLBACK = "playlist.Boto3Client.download"
DEPENDENCY = "playlist.decode_playlist"
REGISTRAR = "eventlib.register"
WRAPPER = "playlist.unused_wrapper"


def prerequisites(case):
    return ["installed-sdk", "runtime-trace-disabled",
            "grep-verification" if CASES[case] else "grep-verification-disabled"]


def summarize(report):
    return {
        "coverage": report["coverage"],
        "paths": report["selected_paths"],
        "unused": sorted(row["full_name"] for row in report["unused_functions"]),
        "evidence": {
            row["qualified_name"]: [[edge["kind"], edge["certainty"]] for edge in row["evidence"]]
            for row in report["dead_code_evidence"]["symbols"] if row["qualified_name"] in {CALLBACK, DEPENDENCY, REGISTRAR}
        },
        "callback_arguments": sorted(row["qualified_name"] for row in report["dead_code_evidence"]["symbols"]
                                     if {"kind": "opaque_callback_argument", "certainty": "possible"} in row["evidence"]),
    }


def assertions(observed):
    if observed["fixture_sha256"] != {"playlist.py": DIGEST}:
        return []
    original, known = observed["original"], observed["known"]
    issues = original["coverage"]["issues"]
    checks = (
        original["paths"] == ["playlist.py"] and original["coverage"]["status"] == "incomplete"
        and original["coverage"]["extracted_files"] == 1 and original["unused"] == []
        and [(issue["kind"], issue["path"], issue["line"]) for issue in issues] == [("unresolved_call", "playlist.py", 12)]
        and original["callback_arguments"] == [CALLBACK]
        and original["evidence"] == {CALLBACK: [["opaque_callback_argument", "possible"]]}
        and observed["runtime_original"] == "ModuleNotFoundError",
        known["paths"] == ["eventlib.py", "playlist.py"] and known["coverage"] == {
            "status": "complete", "selected_files": 2, "extracted_files": 2, "issues": [],
        } and WRAPPER in known["unused"] and CALLBACK not in known["unused"]
        and known["callback_arguments"] == []
        and ["closed_registry_call", "certain"] in known["evidence"].get(CALLBACK, ())
        and ["closed_registry_target", "certain"] in known["evidence"].get(CALLBACK, ())
        and ["closed_registry_owner", "certain"] in known["evidence"].get(REGISTRAR, ())
        and ["closed_registry_call", "certain"] in known["evidence"].get(DEPENDENCY, ())
        and observed["runtime_known"] == ["uri", ""],
        observed["cache_equivalence"] == [[True, True], [True, True]],
    )
    return [name for name, passed in zip(ASSERTIONS, checks, strict=True) if passed]


def observe(case, path, options, original, scan, python):
    sources = {file.relative_to(path).as_posix(): file.read_bytes() for file in path.rglob("*.py")}
    hashes = {name: hashlib.sha256(data).hexdigest() for name, data in sources.items()}
    if hashes != {"playlist.py": DIGEST} or any(options.get(key) != value for key, value in {
        "conf": 0, "grep_verify": CASES[case], "grep_cache": False, "trace_file": False,
    }.items()):
        raise ValueError("Opaque callback review requires the exact frozen source and scan settings")
    result = {"fixture_sha256": hashes, "cache_equivalence": []}
    runtime = """
import json
import runpy
import sys
sys.path.insert(0, sys.argv[1])
try:
    scope = runpy.run_path(sys.argv[1] + "/playlist.py")
except ModuleNotFoundError as error:
    if error.name != "eventlib":
        raise
    print(json.dumps(type(error).__name__))
else:
    print(json.dumps(sys.modules["eventlib"].register(scope["Boto3Client"].download)))
"""
    with TemporaryDirectory(prefix="skarmory-opaque-callback-") as directory:
        root = Path(directory)
        project = root / "project"
        project.mkdir()
        (project / "playlist.py").write_bytes(sources["playlist.py"])
        for label, count in (("original", 1), ("known", 2)):
            if label == "known":
                (project / "eventlib.py").write_text(
                    "def register(callback):\n"
                    "    callbacks = {}\n"
                    "    callbacks[str] = callback\n"
                    "    return callbacks[type('uri')]('uri')\n",
                    encoding="utf-8",
                )
            execution = subprocess.run([str(python), "-I", "-B", "-c", runtime, str(project)],
                                       cwd=project, capture_output=True, text=True, check=True, timeout=20)
            result["runtime_" + label] = json.loads(execution.stdout)
            expected = original if label == "original" else scan(project, options)
            result[label] = summarize(expected)
            equivalent = []
            for workers, hits in ((1, 0), (4, count)):
                report = scan(project, {**options, "cache_dir": root / label, "workers": workers})
                cache = report.pop("cache")
                equivalent.append(report == expected and (cache["hits"], cache["misses"]) == (hits, count - hits))
            result["cache_equivalence"].append(equivalent)
    return result
