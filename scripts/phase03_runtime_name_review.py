"""Check finite source candidates without claiming arbitrary-name coverage."""

import hashlib
import json
import subprocess
from pathlib import Path
from tempfile import TemporaryDirectory


SOURCE = "test/test_getattr_reachability.py"
CONDITIONAL = f"{SOURCE}::test_unknown_receiver_expressions_keep_possible_targets_uncertain[Remote() if input() else object()]"
CASES = {
    f"{SOURCE}::test_known_module_lookup_does_not_mask_other_modules": {
        "frozen": [18, 122, 123],
        "sources": {
            "dispatch.py": "e1f184a005b15101b376a5e2b969c7193dcee7eb08fe15ce195a5a850d147523",
            "handlers.py": "82517071d3e703eb579b439c6a18d0a956049be30595a83655c25fa0cafb35b6",
            "billing.py": "c07679d9a832dd9c5f5a94a94d140afb809a65bc266bba37e37914c4bce4e3c6",
        },
        "location": [2, 1],
        "caller": None,
        "targets": {"handle_request": "handlers.handle_request"},
        "unrelated": ["billing.obsolete"],
    },
    f"{SOURCE}::test_reassigned_attribute_name_is_conservative": {
        "frozen": [18, 350, 351],
        "sources": {"dispatch.py": "cce773da6864424431887db9af8acbfa6a7d779810a1a2af2e209d214fa715ea"},
        "location": [5, 16],
        "caller": "dispatch.Dispatcher.dispatch",
        "targets": {"do_refund": "dispatch.Dispatcher.do_refund", "other_method": "dispatch.Dispatcher.other_method"},
        "unrelated": [],
    },
    CONDITIONAL: {
        "frozen": [18, 272, 274, 275],
        "sources": {"dispatch.py": "39f0124a505a9ecc337be7825cd62d950381a04c11190624054f0eec9c719a58"},
        "location": [5, 1],
        "caller": None,
        "targets": {"perform": "dispatch.Remote.perform"},
        "unrelated": [],
    },
}
PREREQUISITES = ["installed-sdk", "runtime-trace-disabled", "grep-verification-disabled"]
ASSERTIONS = [
    "runtime-name-retains-scoped-possible-calls-and-incomplete-coverage",
    "literal-name-controls-select-only-their-concrete-callbacks",
    "runtime-name-results-agree-with-python-and-worker-cache-controls",
]


def contract(case):
    frozen = [f"{SOURCE}:{line}" for line in CASES[case]["frozen"]]
    return "sdk", SOURCE, frozen, ASSERTIONS


def summarize(report):
    evidence = {row["qualified_name"]: {item["certainty"] for item in row["evidence"]
                                        if item["kind"] == "finite_dispatch_call"}
                for row in report["dead_code_evidence"]["symbols"]}
    return {
        "coverage": report["coverage"],
        "paths": report["selected_paths"],
        "unused": sorted(row["full_name"] for row in report["unused_functions"]),
        "calls": sorted([
            [row["name"], caller["name"], sorted(evidence[row["name"]])]
            for row in report["definitions"].values() for caller in row.get("dispatch_callers", ())
            if caller["kind"] == "finite_dispatch_call"
        ]),
    }


def assertions(case, observed):
    expected = CASES[case]
    if observed["fixture_sha256"] != expected["sources"]:
        return []
    targets = expected["targets"]
    paths = sorted(expected["sources"])
    base = {"selected_files": len(paths), "extracted_files": len(paths)}
    original = observed["original"]
    line, column = expected["location"]
    expected_calls = sorted([target, expected["caller"], ["possible"]] for target in targets.values())
    runtime = {**dict.fromkeys(targets, ""), "unmatched": "AttributeError", "eof": "EOFError"}
    complete = {**base, "status": "complete", "issues": []}
    other_branch = True
    if case == CONDITIONAL:
        runtime.update(no_receiver="AttributeError", no_name="EOFError")
        other_branch = observed["other_branch"] == {
            "paths": paths, "coverage": complete, "calls": [], "unused": ["dispatch.Remote.perform"],
        }
    checks = (
        original["paths"] == paths and original["unused"] == [] and original["calls"] == expected_calls
        and original["coverage"] == {**base, "status": "incomplete", "issues": [{
            "kind": "unresolved_call", "path": "dispatch.py", "line": line, "column": column,
            "message": "runtime attribute names outside the known source receiver remain outside the bounded model",
        }]},
        other_branch and all(observed["literals"][name]["paths"] == paths
            and observed["literals"][name]["coverage"] == complete
            and observed["literals"][name]["calls"] == [[target, expected["caller"], ["certain"]]]
            and (set(targets.values()) - {target} | set(expected["unrelated"])) <= set(observed["literals"][name]["unused"])
            for name, target in targets.items()),
        observed["runtime"] == runtime
        and observed["cache_equivalence"] == [True, True],
    )
    return [name for name, passed in zip(ASSERTIONS, checks, strict=True) if passed]


def observe(case, path, options, original, scan, python):
    expected = CASES[case]
    sources = {file.relative_to(path).as_posix(): file.read_bytes() for file in path.rglob("*.py")}
    hashes = {name: hashlib.sha256(data).hexdigest() for name, data in sources.items()}
    if hashes != expected["sources"] or any(options.get(key) != value for key, value in {
        "conf": 60, "grep_verify": False, "trace_file": False,
    }.items()):
        raise ValueError("Runtime name review requires the exact frozen sources and scan settings")
    result = {"fixture_sha256": hashes, "original": summarize(original), "literals": {},
              "runtime": {}, "cache_equivalence": []}
    with TemporaryDirectory(prefix="skarmory-runtime-name-") as directory:
        root = Path(directory)
        project = root / "project"
        project.mkdir()
        for name, data in sources.items():
            (project / name).write_bytes(data)
        launch = """
import json
import runpy
import sys
sys.path.insert(0, sys.argv[1])
try:
    runpy.run_path(sys.argv[1] + "/dispatch.py")
except (AttributeError, EOFError) as error:
    print(json.dumps(type(error).__name__))
else:
    print(json.dumps(""))
"""
        inputs = {name: name + "\n" for name in (*expected["targets"], "unmatched")}
        if case == CONDITIONAL:
            inputs = {name: "yes\n" + data for name, data in inputs.items()}
            inputs.update(no_receiver="\nperform\n", no_name="yes\n")
        for name, data in {**inputs, "eof": ""}.items():
            runtime = subprocess.run([str(python), "-I", "-B", "-c", launch, str(project)],
                                     cwd=project, input=data,
                                     capture_output=True, text=True, check=True, timeout=20)
            result["runtime"][name] = json.loads(runtime.stdout)
        count = len(sources)
        for workers, hits in ((1, 0), (4, count)):
            report = scan(project, {**options, "cache_dir": root / "cache", "workers": workers})
            cache = report.pop("cache")
            result["cache_equivalence"].append(report == original and (cache["hits"], cache["misses"]) == (hits, count - hits))
        file = project / "dispatch.py"
        source = sources["dispatch.py"]
        if case == CONDITIONAL:
            alternative = b"Remote() if input() else object()"
            file.write_bytes(source.replace(alternative, b"object()").replace(b"input()", b'"perform"'))
            result["other_branch"] = summarize(scan(project, options))
            source = source.replace(alternative, b"Remote()")
        for name in expected["targets"]:
            file.write_bytes(source.replace(b"input()", json.dumps(name).encode()))
            result["literals"][name] = summarize(scan(project, options))
    return result
