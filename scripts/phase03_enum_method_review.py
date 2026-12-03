"""Review an enum method the frozen scan treats as used without a call."""

import hashlib
import subprocess
from pathlib import Path
from tempfile import TemporaryDirectory


SOURCE = "test/test_dynamic_patterns.py"
CASE = f"{SOURCE}::TestEnumMemberDetection::test_enum_methods_not_flagged"
FROZEN = [f"{SOURCE}:285"]
PREREQUISITES = ["installed-sdk", "installed-sdk-qualification-source-admission",
                 "grep-verification-disabled"]
ASSERTIONS = [
    "enum-member-declarations-remain-distinct-from-method-calls",
    "calling-the-enum-method-selects-its-own-declaration",
    "enum-method-control-agrees-with-runtime-and-cache-results",
]
DIGEST = "8041fdce31deb8485897930c6b778a4eae8fffae8d0edd929c0dafa04155fadc"
METHOD = "mod.Color.hex_code"


def summarize(report):
    return {
        "coverage": report["coverage"],
        "paths": report["selected_paths"],
        "errors": report["analysis_errors"],
        "members": sorted(row["qualified_name"] for row in report["dead_code_evidence"]["symbols"]
                          if {"kind": "enum_member_declaration", "certainty": "certain"} in row["evidence"]),
        "method_called": any(row["qualified_name"] == METHOD
                             and {"kind": "closed_registry_call", "certainty": "certain"} in row["evidence"]
                             for row in report["dead_code_evidence"]["symbols"]),
        "unused": sorted(row["full_name"] for row in report["unused_functions"]),
    }


def assertions(observed):
    if observed["fixture_sha256"] != {"mod.py": DIGEST}:
        return []
    foundation = {
        "coverage": {"status": "complete", "selected_files": 1, "extracted_files": 1, "issues": []},
        "paths": ["mod.py"], "errors": [], "members": ["mod.Color.GREEN", "mod.Color.RED"],
    }
    checks = (
        observed["original"] == {**foundation, "method_called": False, "unused": [METHOD]},
        observed["called"] == {**foundation, "method_called": True, "unused": []},
        observed["runtime"] == ["", "#000001\n"] and observed["cache_equivalence"] == [[True, True], [True, True]],
    )
    return [name for name, passed in zip(ASSERTIONS, checks, strict=True) if passed]


def observe(path, options, original, scan, python):
    sources = {file.relative_to(path).as_posix(): file.read_bytes() for file in path.rglob("*.py")}
    hashes = {name: hashlib.sha256(data).hexdigest() for name, data in sources.items()}
    if hashes != {"mod.py": DIGEST} or any(options.get(key) != value for key, value in {
        "conf": 0, "grep_verify": False,
    }.items()):
        raise ValueError("Enum method review requires the exact frozen source and scan settings")
    result = {"fixture_sha256": hashes, "runtime": [], "cache_equivalence": []}
    with TemporaryDirectory(prefix="skarmory-enum-method-") as directory:
        root = Path(directory)
        project = root / "project"
        project.mkdir()
        file = project / "mod.py"
        data = sources["mod.py"]
        for label, source in (("original", data), ("called", data + b"\nprint(c.hex_code())\n")):
            file.write_bytes(source)
            runtime = subprocess.run([str(python), "-I", "-B", str(file)],
                                     cwd=project, capture_output=True, text=True, check=True, timeout=20)
            result["runtime"].append(runtime.stdout)
            expected = original if label == "original" else scan(project, options)
            result[label] = summarize(expected)
            equivalent = []
            for workers, hits in ((1, 0), (4, 1)):
                report = scan(project, {**options, "cache_dir": root / label, "workers": workers})
                cache = report.pop("cache")
                equivalent.append(report == expected and (cache["hits"], cache["misses"]) == (hits, 1 - hits))
            result["cache_equivalence"].append(equivalent)
    return result
