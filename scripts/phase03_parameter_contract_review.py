"""Validate the unused parameter on a directly called, non-overriding method."""

import hashlib
import json
import subprocess
from pathlib import Path
from tempfile import TemporaryDirectory


SOURCE = "test/test_dead_code_unnamed_members.py"
CASE = f"{SOURCE}::test_parameters_a_caller_or_contract_can_require_stay_unreported"
FROZEN = [f"{SOURCE}:268"]
PREREQUISITES = ["installed-sdk", "installed-sdk-qualification-source-admission", "grep-verification"]
ASSERTIONS = [
    "direct-helper-parameter-is-unused-and-contract-parameters-are-preserved",
    "removing-only-the-unused-direct-parameter-preserves-runtime-behavior",
    "parameter-contract-reports-agree-across-workers-and-cache-states",
]
DIGEST = "1b8648beaf2bcdcbb1f927fad440ba98b5ee37257a39b5ed4f90e51a0ba1369e"
CONTRACTS = [
    "app.Base._step", "app.Impl._step", "app.Plain._hook", "app.Special._hook",
    "app._alternative", "app._by_name", "app._default_hook", "app._on_event",
    "app._variadic", "app._wrapped",
]


def summarize(report):
    symbols = report["dead_code_evidence"]["symbols"]
    return {
        "coverage": report["coverage"],
        "paths": report["selected_paths"],
        "parameters": sorted([row["full_name"], row["confidence"]] for row in report["unused_parameters"]),
        "contracts": sorted(row["qualified_name"] for row in symbols
                            if {"kind": "callable_parameter_contract", "certainty": "certain"} in row["evidence"]),
        "direct_helper_call": any(row["qualified_name"] == "app.Impl._helper"
                                  and {"kind": "closed_registry_call", "certainty": "certain"} in row["evidence"]
                                  for row in symbols),
    }


def assertions(observed):
    if observed["fixture_sha256"] != {"app.py": DIGEST}:
        return []
    complete = {"status": "complete", "selected_files": 1, "extracted_files": 1, "issues": []}
    expected = {"coverage": complete, "paths": ["app.py"], "contracts": CONTRACTS, "direct_helper_call": True}
    output = ["event 1 1 1 1 None 1 1 1 1 3 None"]
    checks = (
        observed["original"] == {**expected, "parameters": [["app.Impl._helper.spare", 100]]},
        observed["without_spare"] == {**expected, "parameters": []}
        and observed["runtime"] == [output, output, ["TypeError", "_on_event"]],
        observed["cache_equivalence"] == [[True, True], [True, True]],
    )
    return [name for name, passed in zip(ASSERTIONS, checks, strict=True) if passed]


def observe(path, options, original, scan, python):
    sources = {file.relative_to(path).as_posix(): file.read_bytes() for file in path.rglob("*.py")}
    hashes = {name: hashlib.sha256(data).hexdigest() for name, data in sources.items()}
    if hashes != {"app.py": DIGEST} or options.get("conf") != 60 or options.get("grep_verify") is not True:
        raise ValueError("Parameter review requires the exact frozen source and scan settings")
    source = sources["app.py"]
    without_spare = source.replace(b"def _helper(self, item, spare):", b"def _helper(self, item):").replace(
        b"Impl()._helper(1, 2)", b"Impl()._helper(1)")
    without_context = source.replace(b"def _on_event(event, context):", b"def _on_event(event):")
    result = {"fixture_sha256": hashes, "runtime": [], "cache_equivalence": []}
    launch = """
import contextlib
import io
import json
import runpy
import sys

with contextlib.redirect_stdout(io.StringIO()) as output:
    try:
        runpy.run_path(sys.argv[1])
    except TypeError as error:
        result = [type(error).__name__, str(error).split('(', 1)[0]]
    else:
        lines = output.getvalue().splitlines()
        assert len(lines) == 2 and lines[0].startswith('<function serve.<locals>.<lambda> at ')
        result = lines[1:]
print(json.dumps(result))
"""
    with TemporaryDirectory(prefix="skarmory-parameter-contract-") as directory:
        root = Path(directory)
        project = root / "project"
        project.mkdir()
        file = project / "app.py"
        for label, data in (("original", source), ("without_spare", without_spare), ("without_context", without_context)):
            file.write_bytes(data)
            runtime = subprocess.run([str(python), "-I", "-B", "-c", launch, str(file)],
                                     cwd=project, capture_output=True, text=True, check=True, timeout=20)
            result["runtime"].append(json.loads(runtime.stdout))
            if label == "without_context":
                continue
            expected = original if label == "original" else scan(project, options)
            result[label] = summarize(expected)
            equivalent = []
            for workers, hits in ((1, 0), (4, 1)):
                report = scan(project, {**options, "cache_dir": root / label, "workers": workers})
                cache = report.pop("cache")
                equivalent.append(report == expected and (cache["hits"], cache["misses"]) == (hits, 1 - hits))
            result["cache_equivalence"].append(equivalent)
    return result
