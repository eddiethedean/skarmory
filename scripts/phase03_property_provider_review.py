"""Observe the missing property provider and its source-backed control."""

import hashlib
import json
import subprocess
from pathlib import Path
from tempfile import TemporaryDirectory


SOURCE = "test/test_python_property_factory_kinds.py"
CASE = (
    f"{SOURCE}::test_unproven_or_replaced_property_keeps_the_plain_variable_candidate"
    r"[from foreign import property\n-property(None)--extra1]"
)
FROZEN = [f"{SOURCE}:{line}" for line in (27, 37, 221, 222)]
PREREQUISITES = ["installed-sdk", "installed-sdk-qualification-source-admission", "grep-verification-disabled"]
ASSERTIONS = [
    "missing-provider-preserves-incomplete-coverage-without-descriptor-evidence",
    "source-provider-leaves-the-ordinary-field-reportable",
    "candidate-reports-agree-across-cache-and-worker-settings",
]
FIXTURE = "bc03d6c634691b7e43dd7b764e42220b11fa374603d53ebca77a8d9e61ab28cf"
FIELD = "app.Model.setting"
RUNTIME = """
import contextlib
import io
import json
import runpy
import sys

sys.path.insert(0, sys.argv[1])
try:
    with contextlib.redirect_stdout(io.StringIO()):
        scope = runpy.run_path(sys.argv[1] + "/app.py")
except ModuleNotFoundError as error:
    print(json.dumps([type(error).__name__, error.name]))
else:
    setting = vars(scope["Model"])["setting"]
    print(json.dumps([type(setting).__name__, setting]))
"""


def summarize(report):
    return {
        "coverage": report["coverage"],
        "paths": report["selected_paths"],
        "unused": [row["full_name"] for row in report["unused_variables"]],
        "definitions": [
            [row["file"], row["line"], row["column"], row.get("declaration")]
            for row in report["definitions"].values()
            if row["name"] == FIELD and row["type"] == "variable"
        ],
    }


def assertions(observed):
    if observed["fixture_sha256"] != FIXTURE:
        return []
    original = observed["original"]
    control = observed["control"]
    definition = [["app.py", 3, 5, None]]
    checks = (
        original["paths"] == ["app.py"] and original["coverage"]["status"] == "incomplete"
        and original["coverage"]["selected_files"] == original["coverage"]["extracted_files"] == 1
        and [(issue["kind"], issue["path"], issue["line"]) for issue in original["coverage"]["issues"]]
        == [("unresolved_call", "app.py", 3)]
        and original["definitions"] == definition
        and observed["runtime_original"] == ["ModuleNotFoundError", "foreign"],
        control["paths"] == ["app.py", "foreign.py"] and control["coverage"] == {
            "status": "complete", "selected_files": 2, "extracted_files": 2, "issues": [],
        }
        and control["definitions"] == definition and FIELD in control["unused"]
        and observed["runtime_control"] == ["int", 7],
        observed["cache_equivalence"] == [[True, True], [True, True]],
    )
    return [name for name, passed in zip(ASSERTIONS, checks, strict=True) if passed]


def observe(path, options, original, scan, python):
    files = sorted(item.relative_to(path).as_posix() for item in path.rglob("*.py"))
    if files != ["app.py"] or any(options.get(key) is not False for key in ("grep_verify", "grep_cache")):
        raise ValueError("The property provider diagnostic requires the frozen source scope and scan settings")
    source = (path / "app.py").read_bytes()
    observed = {"fixture_sha256": hashlib.sha256(source).hexdigest(), "cache_equivalence": []}
    if observed["fixture_sha256"] != FIXTURE:
        raise ValueError("The frozen missing-property-provider source changed")
    with TemporaryDirectory(prefix="skarmory-property-provider-") as directory:
        root = Path(directory)
        project = root / "project"
        project.mkdir()
        (project / "app.py").write_bytes(source)
        for label, count in (("original", 1), ("control", 2)):
            if label == "control":
                (project / "foreign.py").write_text("def property(value):\n    return 7\n", encoding="utf-8")
            run = subprocess.run([str(python), "-I", "-S", "-B", "-c", RUNTIME, str(project)],
                                 cwd=project, capture_output=True, text=True, check=True, timeout=20)
            observed[f"runtime_{label}"] = json.loads(run.stdout)
            expected = original if label == "original" else scan(project, options)
            observed[label] = summarize(expected)
            equal = []
            for workers, hits in ((1, 0), (4, count)):
                report = scan(project, {**options, "cache_dir": root / label, "workers": workers})
                cache = report.pop("cache")
                equal.append(report == expected and (cache["hits"], cache["misses"]) == (hits, count - hits))
            observed["cache_equivalence"].append(equal)
    return observed
