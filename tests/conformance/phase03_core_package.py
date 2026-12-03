"""Collect independent coverage and finding receipts for the frozen package."""

import hashlib
import json
import os
from pathlib import Path
import runpy
import subprocess
import sys
from tempfile import TemporaryDirectory
from unittest.mock import patch

SOURCE = "test/test_fast_parity.py"
CASE = f"{SOURCE}::TestEndToEndParity::test_dead_code_findings_match"
ASSERTIONS = [f"{SOURCE}:{line}" for line in (615, 623, 631)]
GROUPS = ("unused_functions", "unused_classes", "unused_imports")
SOURCE_COUNTS = {".py": 1065, ".go": 45, ".js": 1}
EXCLUDES = ["venv", "__pycache__", ".git", "node_modules"]


def tracked_package_files(upstream):
    root = upstream / "skylos"
    listing = subprocess.check_output(
        ["git", "ls-files", "-z", "--", "skylos/"], cwd=upstream,
    ).decode("utf-8")
    paths = [Path(name).relative_to("skylos") for name in listing.split("\0") if name]
    if {ext: sum(path.suffix == ext for path in paths) for ext in SOURCE_COUNTS} != SOURCE_COUNTS:
        raise ValueError("Frozen package source inventory differs from the pinned comparison")
    return {path: (root / path).read_bytes() for path in paths}


def finding_digests(report, package, *, python_only):
    digests = {}
    for group in GROUPS:
        findings = set()
        for row in report[group]:
            path = Path(row["file"])
            if python_only and path.suffix != ".py":
                continue
            if path.is_absolute():
                path = path.relative_to(package)
            elif path.parts[0] == package.name:
                path = path.relative_to(package.name)
            findings.add((path.as_posix(), row["name"], row["line"]))
        data = json.dumps(sorted(findings), separators=(",", ":")).encode()
        digests[group] = {"count": len(findings), "sha256": hashlib.sha256(data).hexdigest()}
    return digests


def replay_frozen_package(args, case, scan_candidate, trace):
    if case["source"] != SOURCE or case["assertions"] != ASSERTIONS:
        raise ValueError("Frozen package assertion mapping differs from the original test")
    package = args.upstream / "skylos"
    inputs = tracked_package_files(args.upstream)
    python_paths = {path.as_posix() for path in inputs if path.suffix == ".py"}
    receipt = {
        "package_file_sha256": {
            path.as_posix(): hashlib.sha256(data).hexdigest() for path, data in inputs.items()
        },
    }

    if args.mode == "reference":
        source_count = sum(SOURCE_COUNTS.values())
        namespace = runpy.run_path(str(args.upstream / SOURCE))
        test = namespace["TestEndToEndParity"]().test_dead_code_findings_match
        helper_name = "_run_dead_code_parity_scans_in_subprocess"
        helper = test.__globals__[helper_name]

        def scan(path):
            if path != package or "fallback" in receipt:
                raise ValueError("Frozen test changed its package or scan count")
            go_engine = getattr(args, "reference_go_engine", None)
            engine_env = {}
            if go_engine is not None:
                if not go_engine.is_file() or not os.access(go_engine, os.X_OK):
                    raise ValueError("Frozen reference Go engine is not executable")
                engine_env["SKYLOS_GO_BIN"] = str(go_engine)
            with patch.dict(os.environ, engine_env):
                accelerated, fallback = helper(path)
            for backend, report in (("accelerated", accelerated), ("fallback", fallback)):
                summary = report["analysis_summary"]
                count = summary["total_files"]
                errors = summary["analysis_error_count"]
                receipt[backend] = {
                    "coverage": {
                        "status": "complete" if count == source_count and errors == 0 else "incomplete",
                        "selected_files": count,
                        "analysis_error_count": errors,
                        "issues": report.get("analysis_errors", []),
                    },
                    "python_findings": finding_digests(report, package, python_only=True),
                    "mixed_findings": finding_digests(report, package, python_only=False),
                }
            return accelerated, fallback

        previous = sys.gettrace()
        failure = None
        with patch.dict(test.__globals__, {helper_name: scan}):
            try:
                sys.settrace(trace)
                test()
            except AssertionError as error:
                failure = str(error)
            finally:
                sys.settrace(previous)
        accelerated, fallback = receipt["accelerated"], receipt["fallback"]
        receipt["mixed_findings_match"] = accelerated["mixed_findings"] == fallback["mixed_findings"]
        receipt["python_findings_match"] = accelerated["python_findings"] == fallback["python_findings"]
        assertions_passed = (
            failure is None and set(ASSERTIONS) <= trace.completed
            and receipt["mixed_findings_match"] and receipt["python_findings_match"]
        )
        complete = all(row["coverage"]["status"] == "complete" for row in (accelerated, fallback))
        return {
            "status": ("passed" if complete else "blocked") if assertions_passed else "failed",
            "assertions": ASSERTIONS if assertions_passed else [],
            "reference_failure": failure,
            "frozen_package": receipt,
        }

    # The upstream workspace config contains unrelated policy keys. Isolate the
    # exact tracked package tree while keeping its name and relative paths.
    with TemporaryDirectory(prefix="skarmory-frozen-python-package-") as workspace:
        package = Path(workspace).resolve() / package.name
        for name, data in inputs.items():
            path = package / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(data)
        raw = scan_candidate(args.sdk_python, package, {"exclude_folders": EXCLUDES, "grep_verify": False})
        report = json.loads(raw)
    coverage = report["coverage"]
    receipt["coverage"] = coverage
    if sorted(report["selected_paths"]) != sorted(python_paths) or coverage["selected_files"] != len(python_paths):
        raise ValueError("Native scan did not select the exact frozen Python inventory")
    if report["analysis_summary"]["grep_verify"]["enabled"] is not False:
        raise ValueError("Native frozen package scan changed the pinned grep option")
    if coverage["status"] == "complete":
        if coverage["issues"] or coverage["extracted_files"] != len(python_paths):
            raise ValueError("Native frozen package coverage is inconsistent")
        receipt["python_findings"] = finding_digests(report, package, python_only=True)
    return {
        "status": "blocked",
        "assertions": [],
        "prerequisites": dict.fromkeys(case["prerequisites"], "blocked"),
        "frozen_package": receipt,
    }


def compare_frozen_package(reference, candidate):
    if not reference or not candidate or reference["package_file_sha256"] != candidate["package_file_sha256"]:
        raise ValueError("Frozen package bytes differ between replays")
    findings = candidate.get("python_findings")
    if candidate["coverage"]["status"] != "complete" or findings is None:
        return None
    if any(reference[backend]["coverage"]["status"] != "complete" for backend in ("accelerated", "fallback")):
        return None
    return all(findings == reference[backend]["python_findings"] for backend in ("accelerated", "fallback"))
