"""Check source receiver calls independently of callback and service publication."""

import hashlib
import json
import subprocess
from pathlib import Path
from tempfile import TemporaryDirectory


TEST_SOURCE = "test/test_dead_code_unnamed_members.py"
TEST = f"{TEST_SOURCE}::test_methods_an_unresolved_receiver_can_name_stay_unreported"
MANIFEST = "benchmarks/dead_code/manifest.json"
BENCHMARK_NAME = "python-unnamed-receiver-methods"
BENCHMARK = f"{MANIFEST}::{BENCHMARK_NAME}"
CASES = {TEST, BENCHMARK}
TEST_PREREQUISITES = ["installed-sdk", "grep-verification"]
BENCHMARK_PREREQUISITES = [
    "installed-sdk", "tracked fixture tree available", "confidence=60", "grep-verification",
    "simple kind/file/symbol match, strict_labels=false, original max_seconds when specified",
]
SCORER = BENCHMARK_PREREQUISITES[-1]
FROZEN_TEST = [f"{TEST_SOURCE}:143"]
FROZEN_BENCHMARK = [
    "complete analysis before grading", "unused:function:app.py:is_cached", "unused:function:app.py:_evict",
    *(f"used:function:app.py:{name}" for name in ("get", "by_literal", "handle_open", "_named_in_table", "_through_proxy",
                                                 "_as_callback", "_flush", "write", "launch", "describe")),
    "max_seconds: 5.0",
]
ASSERTIONS = [
    "original-receiver-scan-preserves-coverage-and-runtime-call-boundaries",
    "published-receivers-and-callbacks-do-not-activate-dormant-method-bodies",
    "exact-callback-and-dispatcher-controls-select-only-their-own-methods",
    "receiver-control-results-agree-across-runtime-workers-and-cache-states",
]
DIGESTS = {TEST: "fafc9587097ead00d86f5433266528fc0a287206beba6eeb0c32e5446d90d280",
           BENCHMARK: "aebdfaa7707101af09f5bb919ec27f473915868a33cde5a248ebcc1308cbf78c"}
PROXY_TARGETS = {"Cache.by_literal", "Cache.handle_open", "Cache._named_in_table", "Cache._through_proxy"}
BASE_CALLS = PROXY_TARGETS | {"Cache.register", "Proxy.__getattr__", "FileSink.write"}
PROXY = "Cache._through_proxy"
CALLBACK = "Cache._as_callback"
LAUNCH = "First.launch"
DESCRIBE = "Shipped.describe"
XMLRPC = "SimpleXMLRPCDispatcher.register_instance"
UNUSED = {"FileSink._flush", "First.launch", "Second.launch"}


def contract(case):
    if case == BENCHMARK:
        return "sdk", MANIFEST, FROZEN_BENCHMARK, ASSERTIONS
    return "sdk", TEST_SOURCE, FROZEN_TEST, ASSERTIONS


def unscored_original(outcome):
    return (outcome.get("id") == BENCHMARK_NAME and outcome.get("analysis_status") == "incomplete"
            and outcome.get("scored") is False and outcome.get("analysis_issues")
            and outcome["elapsed_seconds"] <= 5.0)


def summarize(report):
    tracked = {"closed_registry_call", "finite_dispatch_call", "callback_registry_declaration"}
    return {
        "coverage": report["coverage"], "paths": report["selected_paths"],
        "unused": sorted(row["full_name"].removeprefix("app.") for row in report["unused_functions"]),
        "evidence": sorted([row["qualified_name"].removeprefix("app."), event["kind"], event["certainty"]]
                           for row in report["dead_code_evidence"]["symbols"]
                           for event in row["evidence"] if event["kind"] in tracked),
        "callers": sorted([row["name"], caller["file"], caller["name"] or "", caller["kind"]]
                          for row in report["definitions"].values() for caller in row.get("dispatch_callers", ())),
    }


def controls(case, source):
    dormant = (source.replace(b"import sys\n", b"").replace(b"from typing import Protocol\n", b"")
               .replace(b"class Sink(Protocol):", b"class Sink:")
               .replace(b"    sys.stdout = FileSink()", b'    FileSink().write("probe")')
               .replace(b"print(run([]))", b"registry = []\nrun(registry)"))
    if case == BENCHMARK:
        dormant = dormant.replace(b"SimpleXMLRPCServer", b"SimpleXMLRPCDispatcher")
        dormant = dormant.replace(
            b'    SimpleXMLRPCDispatcher(("localhost", 0)).register_instance(Shipped())',
            b"    rpc = SimpleXMLRPCDispatcher()\n    rpc.register_instance(Shipped())")
    active = dormant + b"registry[0]()\nregistry[1].launch()\n"
    if case == BENCHMARK:
        active = active.replace(b"    rpc.register_instance(Shipped())", b'    rpc.register_instance(Shipped())\n    rpc._dispatch("describe", ())')
    return dormant, active


def assertions(case, observed):
    if observed["fixture_sha256"] != {"app.py": DIGESTS[case]}:
        return []
    original, dormant, active = (observed[label] for label in ("original", "dormant", "active"))
    complete = {"status": "complete", "selected_files": 1, "extracted_files": 1, "issues": []}
    expected_unused = UNUSED.copy()
    expected_base = BASE_CALLS.copy()
    activated = {CALLBACK, LAUNCH}
    if case == BENCHMARK:
        expected_base.update({"Cache.get", XMLRPC})
        expected_unused.update({"Cache.is_cached", "Cache._evict", DESCRIBE})
        activated.add(DESCRIBE)

    def called(report):
        return {name for name, kind, certainty in report["evidence"]
                if kind in {"closed_registry_call", "finite_dispatch_call"} and certainty == "certain"}

    def dispatch(report):
        return {tuple(edge) for edge in report["callers"] if edge[3] == "finite_dispatch_call"}

    expected_calls = {("app." + name, "app.py", caller, "finite_dispatch_call") for name, caller in (
        ("Cache.by_literal", "app.run"), ("Cache.handle_open", "app.dispatch"),
        ("Cache._named_in_table", "app.dispatch"), (PROXY, "app.run"),
    )}
    if case == BENCHMARK:
        framework_call = {("app." + DESCRIBE, "app.py", "app.run", "finite_dispatch_call")}
    else:
        framework_call = set()
    checks = (
        original["paths"] == ["app.py"] and not original["unused"]
        and original["coverage"]["status"] == "incomplete"
        and original["coverage"]["selected_files"] == original["coverage"]["extracted_files"] == 1
        and any(issue["kind"] == "unresolved_attribute_write" and issue["path"] == "app.py"
                for issue in original["coverage"]["issues"])
        and observed["shutdown"] == [120, "AttributeError: 'FileSink' object has no attribute 'flush'"]
        and set(observed["runtime"]["original"]) == expected_base,
        dormant["paths"] == ["app.py"] and dormant["coverage"] == complete
        and set(dormant["unused"]) == expected_unused and dispatch(dormant) == expected_calls
        and [CALLBACK, "callback_registry_declaration", "certain"] in dormant["evidence"]
        and not called(dormant) & activated,
        active["paths"] == ["app.py"] and active["coverage"] == complete
        and set(active["unused"]) == expected_unused - activated and activated <= called(active)
        and dispatch(active) == expected_calls | framework_call | {("app." + CALLBACK, "app.py", "", "finite_dispatch_call")},
        observed["cache_equivalence"] == [[True, True]] * 3
        and set(observed["runtime"]["dormant"]) == expected_base
        and set(observed["runtime"]["active"]) == expected_base | activated,
    )
    return [name for name, passed in zip(ASSERTIONS, checks, strict=True) if passed]


def observe(case, sources, options, original, scan, python):
    hashes = {name: hashlib.sha256(data).hexdigest() for name, data in sources.items()}
    if hashes != {"app.py": DIGESTS[case]} or options.get("conf") != 60 or options.get("grep_verify") is not True:
        raise ValueError("Unnamed receiver review requires the exact frozen sources and scan settings")
    launch = """
import json
import pathlib
import runpy
import sys
names = set(json.loads(sys.argv[1]))
calls = set()
def record(frame, event, _arg):
    if event == 'call':
        code = frame.f_code
        filename = pathlib.Path(code.co_filename)
        if code.co_qualname in names and (filename.name == 'app.py'
                or filename.parent.name == 'xmlrpc' and filename.name == 'server.py'):
            calls.add(code.co_qualname)
stdout = sys.stdout
sys.setprofile(record)
try:
    runpy.run_path('app.py')
finally:
    sys.setprofile(None)
    sys.stdout = stdout
print(json.dumps(sorted(calls)))
"""
    tracked = BASE_CALLS | UNUSED | {CALLBACK, DESCRIBE, XMLRPC, "Sink._flush", "Cache.get", "Cache.is_cached", "Cache._evict"}
    source = sources["app.py"]
    dormant, active = controls(case, source)
    result = {"fixture_sha256": hashes, "runtime": {}, "cache_equivalence": []}
    with TemporaryDirectory(prefix="skarmory-unnamed-receivers-") as directory:
        root = Path(directory)
        project = root / "project"
        project.mkdir()
        file = project / "app.py"
        for label, data in (("original", source), ("dormant", dormant), ("active", active)):
            file.write_bytes(data)
            args = [str(python), "-I", "-B"]
            if label == "original":
                standalone = subprocess.run(args + ["app.py"], cwd=project, capture_output=True, text=True, timeout=20)
                result["shutdown"] = [standalone.returncode, standalone.stderr.splitlines()[-1] if standalone.stderr else ""]
            runtime = subprocess.run(args + ["-c", launch, json.dumps(sorted(tracked))], cwd=project,
                                     capture_output=True, text=True, check=True, timeout=20)
            result["runtime"][label] = json.loads(runtime.stdout)
            report = original if label == "original" else scan(project, options)
            result[label] = summarize(report)
            equivalent = []
            for workers, hits in ((1, 0), (4, 1)):
                cached = scan(project, {**options, "cache_dir": root / label, "workers": workers})
                cache = cached.pop("cache")
                equivalent.append(cached == report and (cache["hits"], cache["misses"]) == (hits, 1 - hits))
            result["cache_equivalence"].append(equivalent)
    return result
