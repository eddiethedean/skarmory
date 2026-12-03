"""Check the certain call hidden by the frozen assigned-name heuristic."""

import hashlib
import json
import subprocess
from pathlib import Path
from tempfile import TemporaryDirectory


SOURCE = "test/test_getattr_reachability.py"
CASE = f"{SOURCE}::test_assigned_attribute_hints_preserve_actual_calls"
FROZEN = [f"{SOURCE}:{line}" for line in (18, 318, 319, 320, 324)]
PREREQUISITES = ["installed-sdk", "installed-sdk-qualification-source-admission",
                 "runtime-trace-disabled", "grep-verification-disabled"]
ASSERTIONS = [
    "assigned-name-resolves-the-certain-source-caller-and-target",
    "dormant-assigned-name-leaves-the-method-unused",
    "assigned-dispatch-agrees-with-runtime-and-cache-controls",
]
DIGEST = "49ca1ee459810a7f83df646e191c41bc8496c00a592c2909a51f0ef8f658f48d"
METHOD = "dispatch.Dispatcher.do_refund"
LIVE = "dispatch.do_live_work"
STALE = "dispatch.do_obsolete_work"


def indexed_definitions(report):
    """Adapt qualified names and certain calls to the frozen lookup shape."""
    certain_calls = {
        (row["file"], row["line"], row["qualified_name"]) for row in report["dead_code_evidence"]["symbols"]
        if any(evidence["certainty"] == "certain" and evidence["kind"] in {
            "closed_registry_call", "direct_call", "finite_dispatch_call",
        } for evidence in row["evidence"])
    }
    definitions = {}
    for definition in report["definitions"].values():
        name = definition["name"]
        if name in definitions:
            raise ValueError("The assigned receiver fixture changed its qualified declarations")
        key = definition["file"], definition["line"], name
        definitions[name] = dict(definition)
        if key in certain_calls:
            definitions[name]["dead_code_classification"] = "alive"
    return definitions


def summarize(report):
    definitions = indexed_definitions(report)
    method = definitions[METHOD]
    return {
        "coverage": report["coverage"],
        "paths": report["selected_paths"],
        "errors": report["analysis_errors"],
        "unused": sorted(row["full_name"] for row in report["unused_functions"]),
        "method_callers": method.get("dispatch_callers", []),
        "live": definitions[LIVE].get("dead_code_classification"),
        "method": method.get("dead_code_classification"),
    }


def assertions(observed):
    if observed["fixture_sha256"] != {"dispatch.py": DIGEST}:
        return []
    complete = {"status": "complete", "selected_files": 1, "extracted_files": 1, "issues": []}
    base = {"coverage": complete, "paths": ["dispatch.py"], "errors": [], "live": "alive"}
    caller = {"name": "dispatch.Dispatcher.dispatch", "file": "dispatch.py", "line": 2, "kind": "finite_dispatch_call"}
    checks = (
        observed["original"] == {**base, "unused": [STALE], "method_callers": [caller], "method": "alive"},
        observed["dormant"] == {
            **base, "unused": ["dispatch.Dispatcher.dispatch", METHOD, STALE], "method_callers": [], "method": None,
        },
        observed["runtime"] == [1, 2] and observed["cache_equivalence"] == [True, True],
    )
    return [name for name, passed in zip(ASSERTIONS, checks, strict=True) if passed]


def observe(path, options, original, scan, python):
    sources = {file.relative_to(path).as_posix(): file.read_bytes() for file in path.rglob("*.py")}
    hashes = {name: hashlib.sha256(data).hexdigest() for name, data in sources.items()}
    if hashes != {"dispatch.py": DIGEST} or any(options.get(key) != value for key, value in {
        "conf": 60, "grep_verify": False, "trace_file": False,
    }.items()):
        raise ValueError("Assigned receiver review requires the exact frozen source and scan settings")
    with TemporaryDirectory(prefix="skarmory-assigned-receiver-") as directory:
        root = Path(directory)
        project = root / "project"
        project.mkdir()
        file = project / "dispatch.py"
        data = sources["dispatch.py"]
        file.write_bytes(data)
        runtime = ("import json, runpy, sys; scope = runpy.run_path(sys.argv[1]); "
                   "print(json.dumps([scope['Dispatcher']().dispatch('refund'), scope['do_live_work']()]))")
        result = subprocess.run([str(python), "-I", "-B", "-c", runtime, str(file)],
                                cwd=project, capture_output=True, text=True, check=True, timeout=20)
        cache_equivalence = []
        for workers, hits in ((1, 0), (4, 1)):
            report = scan(project, {**options, "cache_dir": root / "cache", "workers": workers})
            cache = report.pop("cache")
            cache_equivalence.append(report == original and (cache["hits"], cache["misses"]) == (hits, 1 - hits))
        file.write_bytes(data.replace(b'Dispatcher().dispatch("refund")\n', b"Dispatcher()\n"))
        dormant = scan(project, options)
    return {"fixture_sha256": hashes, "original": summarize(original), "dormant": summarize(dormant),
            "runtime": json.loads(result.stdout), "cache_equivalence": cache_equivalence}
