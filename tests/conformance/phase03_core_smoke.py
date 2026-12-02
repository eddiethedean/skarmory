"""Replay the original standalone Python smoke script and retain scan coverage."""

import hashlib
import json
from pathlib import Path
import runpy
import sys
from tempfile import TemporaryDirectory
from unittest.mock import patch

from phase03_registry import verify_cache_and_workers

SOURCE = "test/test_skylos.py"
PREFIX = f"script:{SOURCE}::SkylosTest."
FIXTURES = {
    "test1.py", "test2.py", "test3.py", "testpkg/__init__.py",
    "testpkg/module1.py", "testpkg/module2.py",
}
CHECKS = {
    "test_basic_unused_detection": (60, (297, 300, 301, 302, 306, 309, 314, 317, 320)),
    "test_magic_and_test_methods": (60, (329, 332, 335, 339, 342, 346)),
    "test_package_exports": (60, (358, 361, 364, 368, 371)),
    "test_confidence_threshold": (None, (394,)),
}


def replay_core_smoke(args, cases, scan_candidate):
    previous_path = sys.path.copy()
    try:
        namespace = runpy.run_path(str(args.upstream / SOURCE))
    finally:
        sys.path[:] = previous_path
    cls = namespace["SkylosTest"]
    originals = cls.run_analyzer.__globals__
    reference = originals["analyze"]
    results = {}
    for key, case in cases.items():
        name = key.removeprefix(PREFIX)
        initial, lines = CHECKS[name]
        expected_thresholds = [initial] if initial is not None else [90, 30]
        assertions = [f"{SOURCE}:{line}" for line in lines]
        if case["source"] != SOURCE or case["assertions"] != assertions:
            raise ValueError(f"{key}: standalone assertion mapping differs from the original test")
        with TemporaryDirectory(prefix="skarmory-pinned-python-smoke-") as workspace:
            project = Path(workspace).resolve()
            runner = cls()
            runner.test_dir = str(project)
            runner.create_test_files()
            hashes = {
                path.relative_to(project).as_posix(): hashlib.sha256(path.read_bytes()).hexdigest()
                for path in project.rglob("*") if path.is_file()
            }
            if set(hashes) != FIXTURES:
                raise ValueError("The original standalone script did not create all six files")
            observed = []

            def analyze(path, confidence):
                if Path(path) != project:
                    raise ValueError("The standalone test changed its source root")
                if args.mode == "candidate":
                    options = {"conf": confidence, "grep_verify": True}
                    raw = scan_candidate(args.sdk_python, path, options)
                    report = json.loads(raw)
                    coverage = report["coverage"]
                    if set(report["selected_paths"]) != FIXTURES or coverage["selected_files"] != len(FIXTURES):
                        raise ValueError("The native scan changed the standalone file selection")
                    if report["analysis_summary"]["grep_verify"]["enabled"] is not True:
                        raise ValueError("The standalone scan did not use the pinned grep option")
                    verify_cache_and_workers(
                        project, options, report,
                        lambda path, settings: json.loads(scan_candidate(args.sdk_python, path, settings)),
                    )
                else:
                    raw = reference(path, confidence)
                    summary = json.loads(raw)["analysis_summary"]
                    if summary["total_files"] != len(FIXTURES):
                        raise ValueError("The reference scan did not admit all standalone files")
                    coverage = {"status": "incomplete" if summary["analysis_error_count"] else "complete"}
                observed.append({"confidence": confidence, "coverage": coverage})
                return raw

            with patch.dict(originals, {"analyze": analyze}):
                test = getattr(runner, name)
                if initial is None:
                    test()
                else:
                    test(runner.run_analyzer(initial))

        if [scan["confidence"] for scan in observed] != expected_thresholds:
            raise ValueError("The standalone script did not run its pinned confidence thresholds")
        complete = all(
            scan["coverage"]["status"] == "complete"
            and (args.mode != "candidate" or (
                scan["coverage"]["extracted_files"] == len(FIXTURES)
                and not scan["coverage"]["issues"]
            ))
            for scan in observed
        )
        passed = complete and runner.tests_failed == 0 and runner.tests_passed == len(assertions)
        prerequisites = dict.fromkeys(case["prerequisites"], "blocked")
        if passed:
            prerequisites = dict.fromkeys(prerequisites, "passed")
        results[key] = {
            "status": "passed" if passed else "failed" if complete else "blocked",
            "assertions": assertions if passed else [],
            "prerequisites": prerequisites,
            "smoke": {
                "fixture_sha256": hashes,
                "scans": observed,
                "checks_passed": runner.tests_passed,
                "checks_failed": runner.tests_failed,
            },
        }
    return results
