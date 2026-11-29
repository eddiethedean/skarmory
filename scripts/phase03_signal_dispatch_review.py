"""Review the original signal fixture and finite signal-name controls."""

import hashlib
import json
import subprocess
from pathlib import Path
from tempfile import TemporaryDirectory


SOURCE = "test/test_dead_code_dynamic_dispatch.py"
CASE = f"{SOURCE}::test_printf_formatted_getattr_name_reaches_prefixed_methods"
FROZEN = [f"{SOURCE}:{line}" for line in (73, 74, 75, 76)]
PREREQUISITES = ["installed-sdk", "grep-verification-disabled"]
ASSERTIONS = [
    "original-signal-comprehension-raises-before-dispatch",
    "finite-signal-controls-preserve-the-exact-handler-and-alias",
    "signal-dispatch-reports-agree-across-workers-and-cache-states",
]
SOURCES = {
    "pkg/__init__.py": "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
    "pkg/arbiter.py": "20ff5e6cec47282550fb887eccb923ffa664770851c26036f211a4d23df405f2",
}
PREFIX = "pkg.arbiter.Arbiter."
METHODS = {"term": PREFIX + "handle_term", "ttin": PREFIX + "handle_ttin", "cld": PREFIX + "handle_ttin"}


def summarize(report):
    return {
        "coverage": report["coverage"],
        "paths": report["selected_paths"],
        "unused": sorted(row["full_name"] for row in report["unused_functions"]),
        "calls": sorted([row["name"], caller["name"]] for row in report["definitions"].values()
                        for caller in row.get("dispatch_callers", ()) if caller["kind"] == "finite_dispatch_call"),
        "certain": sorted(row["qualified_name"] for row in report["dead_code_evidence"]["symbols"]
                          if {"kind": "finite_dispatch_call", "certainty": "certain"} in row["evidence"]),
    }


def assertions(observed):
    if observed["fixture_sha256"] != SOURCES:
        return []
    original = observed["original"]
    exact = {"status": "complete", "selected_files": 2, "extracted_files": 2, "issues": []}
    checks = (
        original["paths"] == sorted(SOURCES) and original["coverage"]["status"] == "incomplete"
        and original["coverage"]["issues"] and not original["calls"] and not original["unused"]
        and observed["runtime_original"] == ["TypeError", "unhashable type: 'dict'"],
        all(
            observed["known"][name]["paths"] == sorted(SOURCES)
            and observed["known"][name]["coverage"] == exact
            and observed["known"][name]["calls"] == [[method, PREFIX + "run"]]
            and observed["known"][name]["certain"] == [method]
            and ({PREFIX + "stale_helper"} | (set(METHODS.values()) - {method})) <= set(observed["known"][name]["unused"])
            for name, method in METHODS.items()
        ) and observed["runtime_called"] == {"term": ["StopIteration", ""], "ttin": [1], "cld": [1]},
        observed["cache_equivalence"] == [[True, True]] * 4,
    )
    return [name for name, passed in zip(ASSERTIONS, checks, strict=True) if passed]


def observe(path, options, original, scan, python):
    sources = {file.relative_to(path).as_posix(): file.read_bytes() for file in path.rglob("*.py")}
    hashes = {name: hashlib.sha256(data).hexdigest() for name, data in sources.items()}
    if hashes != SOURCES or options.get("conf") != 0 or options.get("grep_verify") is not False:
        raise ValueError("Signal dispatch review requires the exact frozen sources and scan settings")
    result = {"fixture_sha256": hashes, "original": summarize(original), "known": {},
              "runtime_called": {}, "cache_equivalence": []}
    known_control = b"SIG_NAMES = {getattr(signal, n): n[3:].lower() for n in dir(signal)}"
    launch = """
import json
import runpy
import signal
import sys
try:
    scope = runpy.run_path(sys.argv[1])
except (TypeError, StopIteration) as error:
    print(json.dumps([type(error).__name__, str(error)]))
else:
    arbiter = scope["Arbiter"]
    print(json.dumps([getattr(arbiter(), "handle_" + sys.argv[2])()]))
"""
    with TemporaryDirectory(prefix="skarmory-signal-dispatch-") as directory:
        root = Path(directory)
        project = root / "project"
        for name, data in sources.items():
            file = project / name
            file.parent.mkdir(parents=True, exist_ok=True)
            file.write_bytes(data)
        file = project / "pkg" / "arbiter.py"
        numbers = subprocess.run([str(python), "-I", "-B", "-c", (
            "import json, signal; print(json.dumps([int(signal.SIGTERM), int(signal.SIGTTIN), "
            "int(getattr(signal, 'SIGCLD', signal.SIGCHLD))]))"
        )], capture_output=True, text=True, check=True, timeout=20)
        names = dict(zip(json.loads(numbers.stdout), METHODS, strict=True))
        literal = f"SIG_NAMES = {names!r}".encode()
        fixed_source = sources["pkg/arbiter.py"].replace(b"import signal\n", b"").replace(known_control, literal)
        for label, number in (("original", None), *((name, value) for value, name in names.items())):
            if number is not None:
                file.write_bytes(fixed_source.replace(b"Arbiter().run(15)", f"Arbiter().run({number})".encode()))
            runtime = subprocess.run([str(python), "-I", "-B", "-c", launch, str(file), label],
                                     cwd=project, capture_output=True, text=True, check=True, timeout=20)
            expected = original if label == "original" else scan(project, options)
            if label == "original":
                result["runtime_original"] = json.loads(runtime.stdout)
            else:
                result["known"][label] = summarize(expected)
                result["runtime_called"][label] = json.loads(runtime.stdout)
            equivalent = []
            for workers, hits in ((1, 0), (4, 2)):
                report = scan(project, {**options, "cache_dir": root / label, "workers": workers})
                cache = report.pop("cache")
                equivalent.append(report == expected and (cache["hits"], cache["misses"]) == (hits, 2 - hits))
            result["cache_equivalence"].append(equivalent)
    return result
