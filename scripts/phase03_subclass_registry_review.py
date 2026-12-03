"""Qualify the transitive subclass registry whose frozen initializer raises."""

import hashlib
import json
import subprocess
from pathlib import Path
from tempfile import TemporaryDirectory


SOURCE = "test/test_dynamic_patterns.py"
CASE = f"{SOURCE}::TestInitSubclassRegistry::test_transitive_subclass_not_flagged_unused"
FROZEN = [f"{SOURCE}:{line}" for line in (224, 225, 226)]
PREREQUISITES = ["installed-sdk", "grep-verification", "installed-sdk-qualification-source-admission"]
ASSERTIONS = [
    "original-subclass-hook-stops-initialization-at-missing-name",
    "corrected-hierarchy-registers-only-the-actual-subclasses",
    "subclass-registry-reports-agree-across-workers-and-cache-states",
]
DIGEST = "3175da6e1cd10b78d594d36c66ce6ead2be98fb141f32c0ce90c1fbfac4f39b5"
CLASSES = ["registry.Intermediate", "registry.LeafA", "registry.LeafB"]


def summarize(report):
    return {
        "coverage": report["coverage"],
        "paths": report["selected_paths"],
        "errors": report["analysis_errors"],
        "declared": sorted(row["qualified_name"] for row in report["dead_code_evidence"]["symbols"]
                           if {"kind": "subclass_registry_declaration", "certainty": "certain"} in row["evidence"]),
        "hooks": sorted(row["qualified_name"] for row in report["dead_code_evidence"]["symbols"]
                        if {"kind": "subclass_hook", "certainty": "certain"} in row["evidence"]),
        "unused": sorted(row["full_name"] for row in report["unused_classes"]),
    }


def assertions(observed):
    if observed["fixture_sha256"] != {"registry.py": DIGEST}:
        return []
    original, corrected = observed["original"], observed["corrected"]
    complete = {"status": "complete", "selected_files": 1, "extracted_files": 1, "issues": []}
    exact_hook = ["registry.Base.__init_subclass__"]
    checks = (
        original == {
            "coverage": complete, "paths": ["registry.py"], "errors": [],
            "declared": [], "hooks": exact_hook, "unused": CLASSES[1:],
        } and observed["runtime_original"] == ["AttributeError", "type object 'Intermediate' has no attribute 'name'"],
        corrected == {
            "coverage": complete, "paths": ["registry.py"], "errors": [],
            "declared": CLASSES, "hooks": exact_hook, "unused": [],
        } and observed["runtime_corrected"] == {"a": "LeafA", "b": "LeafB", "intermediate": "Intermediate"},
        observed["cache_equivalence"] == [[True, True], [True, True]],
    )
    return [name for name, passed in zip(ASSERTIONS, checks, strict=True) if passed]


def observe(path, options, original, scan, python):
    sources = {file.relative_to(path).as_posix(): file.read_bytes() for file in path.rglob("*.py")}
    hashes = {name: hashlib.sha256(data).hexdigest() for name, data in sources.items()}
    if hashes != {"registry.py": DIGEST} or any(options.get(key) != value for key, value in {
        "conf": 0, "grep_verify": True, "grep_cache": True,
    }.items()):
        raise ValueError("Subclass registry review requires the exact frozen source and scan settings")
    result = {"fixture_sha256": hashes, "original": summarize(original), "cache_equivalence": []}
    runtime = """
import json
import runpy
import sys
try:
    scope = runpy.run_path(sys.argv[1])
except AttributeError as error:
    print(json.dumps([type(error).__name__, str(error)]))
else:
    print(json.dumps({key: cls.__name__ for key, cls in scope["_REGISTRY"].items()}))
"""
    with TemporaryDirectory(prefix="skarmory-subclass-registry-") as directory:
        root = Path(directory)
        project = root / "project"
        project.mkdir()
        file = project / "registry.py"
        data = sources["registry.py"]
        control = data.replace(b"class Intermediate(Base):\n    pass", b'class Intermediate(Base):\n    name = "intermediate"')
        for label, source in (("original", data), ("corrected", control)):
            file.write_bytes(source)
            observation = subprocess.run([str(python), "-I", "-B", "-c", runtime, str(file)],
                                         cwd=project, capture_output=True, text=True, check=True, timeout=20)
            result["runtime_" + label] = json.loads(observation.stdout)
            expected = original if label == "original" else scan(project, options)
            result[label] = summarize(expected)
            equivalent = []
            for workers, hits in ((1, 0), (4, 1)):
                report = scan(project, {**options, "cache_dir": root / label, "workers": workers})
                cache = report.pop("cache")
                equivalent.append(report == expected and (cache["hits"], cache["misses"]) == (hits, 1 - hits))
            result["cache_equivalence"].append(equivalent)
    return result
