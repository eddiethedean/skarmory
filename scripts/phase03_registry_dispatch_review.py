"""Runtime and native evidence for the two non-mutating registry controls."""

import hashlib
import json
import subprocess
from pathlib import Path
from tempfile import TemporaryDirectory


SOURCE = "test/test_finite_dispatch.py"
FROZEN = [f"{SOURCE}:{line}" for line in (35, 36, 121)]
PREREQUISITES = ["installed-sdk", "grep-verification-disabled"]
ASSERTIONS = [
    "original-registry-retains-exact-dispatch-edges",
    "literal-registry-key-leaves-the-other-handler-unused",
    "original-fixture-invokes-both-handlers-with-matching-inputs",
    "dispatch-reports-agree-across-workers-and-cache-states",
]
CASES = {
    f"{SOURCE}::test_registry_rebinding_wrong_receiver_and_escaping_table_do_not_rescue[<lambda>{index}]": digest
    for index, digest in (
        (4, "79fee3462c7f0e744938bfa14f7ce5d4f547d1ec9f45ab3a4bb177218528385b"),
        (5, "1512e6ed2a45345630d98003d020a37dc42a59fe465057be9b1dfd99fda9c7a4"),
    )
}
PEERS_DIGEST = "15cf04f4f471b0af1414dae9c26ecf41fa6583305c32dfeaad61e4fd082c4aa1"
TARGETS = {"a": "app.Formatter.render_a", "b": "app.Formatter.render_b"}
PEER = "peers.Peer.render_a"
OBSOLETE = "app.Formatter.obsolete"


def fixture_hashes(case_id):
    return {"app.py": CASES[case_id], "peers.py": PEERS_DIGEST}


def summarize(report):
    return {
        "coverage": report["coverage"],
        "paths": report["selected_paths"],
        "errors": report["analysis_errors"],
        "grep": report["analysis_summary"]["grep_verify"]["enabled"],
        "unused": sorted(row["full_name"] for row in report["unused_functions"]),
        "callers": {row["name"]: row["dispatch_callers"] for row in report["definitions"].values()
                    if "dispatch_callers" in row},
        "evidence": {row["qualified_name"]: [item["certainty"] for item in row["evidence"]
                                              if item["kind"] == "finite_dispatch_call"]
                     for row in report["dead_code_evidence"]["symbols"]
                     if any(item["kind"] == "finite_dispatch_call" for item in row["evidence"])},
    }


def verify(report, keys, certainty):
    called = {TARGETS[key] for key in keys}
    unused = set(report["unused"])
    caller = {"file": "app.py", "line": 24, "name": "app.Formatter.render", "kind": "finite_dispatch_call"}
    return (
        report["paths"] == ["app.py", "peers.py"]
        and report["coverage"] == {"status": "complete", "selected_files": 2, "extracted_files": 2, "issues": []}
        and report["errors"] == [] and report["grep"] is False
        and report["callers"] == {name: [caller] for name in called}
        and report["evidence"] == {name: [certainty] for name in called}
        and not (called & unused)
        and ({PEER, OBSOLETE} | (set(TARGETS.values()) - called)) <= unused
    )


def assertions(case_id, observed):
    if observed["fixture_sha256"] != fixture_hashes(case_id):
        return []
    checks = (
        verify(observed["original"], TARGETS, "possible"),
        all(verify(observed["literal"][key], [key], "certain") for key in TARGETS),
        observed["runtime"] == {"a": "4\n", "b": "6\n", "unmatched": "2\n"},
        observed["cache"] == [{"workers": 1, "hits": 0, "misses": 2, "equivalent": True},
                              {"workers": 4, "hits": 2, "misses": 0, "equivalent": True}],
    )
    return [name for name, passed in zip(ASSERTIONS, checks, strict=True) if passed]


def observe(case_id, path, options, original, scan, python):
    sources = {p.relative_to(path).as_posix(): p.read_bytes() for p in path.rglob("*.py")}
    hashes = {name: hashlib.sha256(value).hexdigest() for name, value in sources.items()}
    if hashes != fixture_hashes(case_id) or any(options.get(key) != value for key, value in {
        "conf": 60, "grep_verify": False, "grep_cache": False,
    }.items()):
        raise ValueError("Registry runtime review requires the exact frozen sources and scan settings")
    result = {"fixture_sha256": hashes, "original": summarize(original), "literal": {}, "runtime": {}, "cache": []}
    with TemporaryDirectory(prefix="skarmory-registry-review-") as directory:
        root = Path(directory)
        project, cache = root / "project", root / "cache"
        project.mkdir()
        for name, source in sources.items():
            (project / name).write_bytes(source)
        # Execute only the two reviewed source files, in an isolated interpreter.
        code = "import runpy, sys; sys.path.insert(0, sys.argv[1]); runpy.run_path(sys.argv[1] + '/app.py')"
        for key in (*TARGETS, "unmatched"):
            control = subprocess.run([str(python), "-I", "-B", "-c", code, str(project)],
                                     cwd=project, input=f"{key}\n", capture_output=True,
                                     text=True, check=False, timeout=20)
            result["runtime"][key] = control.stdout if control.returncode == 0 and not control.stderr else None
        for workers in (1, 4):
            report = scan(project, {**options, "cache_dir": cache, "workers": workers})
            stats = report.pop("cache")
            result["cache"].append({"workers": workers, "hits": stats["hits"], "misses": stats["misses"],
                                    "equivalent": report == original})
        for key in TARGETS:
            (project / "app.py").write_bytes(sources["app.py"].replace(b"input()", json.dumps(key).encode()))
            result["literal"][key] = summarize(scan(project, options))
    return result
