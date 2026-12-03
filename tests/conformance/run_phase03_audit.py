"""Replay the reviewed CPython 3.11 inventory against the original Skylos checkout."""

import argparse
import importlib.util
import json
import os
import platform
import subprocess
import sys
import tomllib
from collections import Counter
from pathlib import Path

from run_phase03_seed import ROOT, AssertionTrace, environment

INVENTORY = ROOT / "tests/conformance/phase03-inventory.toml"
OBSERVATION = "darwin-arm64-cp311:"


def reviewed_cases(inventory):
    cases = {}
    for case in inventory["cases"]:
        key, source = case["id"], case["source"]
        if (
            case["milestone"] != "0.3"
            or not source.startswith("test/")
            or not key.startswith(f"{source}::")
        ):
            continue
        observations = [
            item.removeprefix(OBSERVATION)
            for item in case.get("audit_reference", ())
            if item.startswith(OBSERVATION)
        ]
        if not observations:
            continue
        if len(observations) != 1:
            raise ValueError(f"{key}: expected one frozen CPython 3.11 observation")
        [outcome] = observations
        if outcome in {"original-mixed-passed", "passed"}:
            cases[key] = case, "passed", None
        elif outcome.startswith("xfailed (") and outcome.endswith(")"):
            cases[key] = case, "xfailed", outcome.removeprefix("xfailed (")[:-1]
        elif not outcome.startswith(("original-mixed-failed (", "skipped (")):
            raise ValueError(f"{key}: unrecognized audit observation {outcome!r}")
    if not cases:
        raise ValueError("no required frozen CPython 3.11 cases were selected")
    return cases


def evidence_errors(key, case, expected_status, expected_reason, result):
    errors = []
    failure = case.get("reference_xfail")
    if result["status"] != expected_status:
        errors.append(f"{key}: expected {expected_status}, observed {result['status']}")
    if result["xfail_reason"] != expected_reason:
        errors.append(f"{key}: frozen xfail reason differs from the recorded observation")
    if result["failed_assertion"] != failure:
        errors.append(f"{key}: expected failing assertion {failure}, observed {result['failed_assertion']}")
    assertions = case["assertions"]
    if failure:
        assertions = assertions[:assertions.index(failure)]
    if result["completed_assertions"] != assertions:
        errors.append(
            f"{key}: completed {result['completed_assertions']}, expected {assertions}"
        )
    return errors


def replay(upstream, output_dir, cases):
    import pytest

    class Capture:
        def __init__(self):
            self.results = {}
            self.errors = []

        def pytest_collection_finish(self, session):
            collected = Counter(item.nodeid for item in session.items)
            if collected != Counter(cases.keys()):
                self.errors.append("pytest did not collect exactly one item per selected case")

        def result(self, key):
            return self.results.setdefault(key, {
                "status": "missing-call",
                "xfail_reason": None,
                "failed_assertion": None,
                "completed_assertions": [],
            })

        @pytest.hookimpl(wrapper=True)
        def pytest_runtest_call(self, item):
            if item.nodeid not in cases:
                yield
                return
            case, _, _ = cases[item.nodeid]
            sources = {label.rpartition(":")[0] for label in case["assertions"]}
            trace = AssertionTrace(upstream, sources)
            old_trace = sys.gettrace()
            sys.settrace(trace)
            try:
                yield
            finally:
                sys.settrace(old_trace)
                self.result(item.nodeid)["completed_assertions"] = [
                    label for label in case["assertions"] if label in trace.completed
                ]

        def pytest_runtest_makereport(self, item, call):
            if call.when == "call" and call.excinfo and call.excinfo.errisinstance(AssertionError):
                failure = call.excinfo.traceback[-1]
                path = failure.path.resolve()
                if path.is_relative_to(upstream):
                    source = path.relative_to(upstream).as_posix()
                    self.result(item.nodeid)["failed_assertion"] = f"{source}:{failure.lineno + 1}"

        def pytest_runtest_logreport(self, report):
            result = self.result(report.nodeid)
            reason = getattr(report, "wasxfail", None)
            if report.skipped:
                result["status"] = "xfailed" if reason is not None else "skipped"
                result["xfail_reason"] = reason
            elif report.failed:
                if report.longreprtext.startswith("[XPASS(strict)]"):
                    result["status"] = "xpassed"
                else:
                    result["status"] = "failed" if report.when == "call" else "error"
            elif report.when == "call":
                result["status"] = "xpassed" if reason is not None else "passed"

    output_dir.mkdir(parents=True, exist_ok=True)
    node_list = output_dir / "reviewed-node-ids.txt"
    node_list.write_text("".join(f"{node_id}\n" for node_id in cases), encoding="utf-8")
    junit = output_dir / "reviewed-reference.xml"
    args = ["-q", "-p", "no:cacheprovider", f"@{node_list}", f"--junitxml={junit}"]
    capture = Capture()
    exit_code = int(pytest.main(args, plugins=[capture]))
    errors = capture.errors.copy()
    if exit_code:
        errors.append(f"pytest exited with status {exit_code}")
    if not junit.is_file():
        errors.append("pytest did not write the frozen JUnit report")
    errors.extend(f"{key}: unexpected frozen result" for key in capture.results.keys() - cases.keys())
    for key, (case, status, reason) in cases.items():
        errors.extend(evidence_errors(key, case, status, reason, capture.result(key)))
    return args, pytest.__version__, capture.results, errors


def worker(upstream, inventory_path, output_dir):
    from check_dead_code_gate import read_inventory, sha256
    from phase03_reference import BASELINE, git, phase03_revisions

    original, _ = phase03_revisions(tomllib.loads(BASELINE.read_text(encoding="utf-8")))
    head = git(upstream, "rev-parse", "HEAD").decode().strip()
    if head != original or git(upstream, "status", "--porcelain", "--untracked-files=no"):
        raise ValueError("audit requires the unmodified original Skylos revision")
    if platform.python_implementation() != "CPython" or sys.version_info[:2] != (3, 11):
        raise ValueError("audit requires a CPython 3.11 reference environment")
    inventory, digest, _, _ = read_inventory(inventory_path)
    cases = reviewed_cases(inventory)
    os.chdir(upstream)
    sys.path.insert(0, str(upstream))
    if importlib.util.find_spec("skylos_fast") is not None:
        raise ValueError("the frozen fallback replay requires an environment without skylos_fast")

    args, pytest_version, results, errors = replay(upstream, output_dir, cases)
    counts = Counter(result["status"] for result in results.values())
    junit = output_dir / "reviewed-reference.xml"
    receipt = {
        "reference_revision": head,
        "reference_lock_sha256": sha256(upstream / "uv.lock"),
        "inventory_sha256": digest,
        "node_ids_sha256": sha256(output_dir / "reviewed-node-ids.txt"),
        "junit_sha256": sha256(junit) if junit.is_file() else None,
        "python": platform.python_version(),
        "platform": platform.platform(),
        "pytest": pytest_version,
        "pytest_args": args,
        "counts": counts,
        "results": results,
        "errors": errors,
    }
    (output_dir / "reviewed-reference.json").write_text(
        json.dumps(receipt, indent=2) + "\n", encoding="utf-8",
    )
    for error in errors:
        print(error, file=sys.stderr)
    return int(bool(errors))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--upstream", type=Path, required=True)
    parser.add_argument("--inventory", type=Path, default=INVENTORY)
    parser.add_argument("--output-dir", type=Path, required=True)
    parser.add_argument("--worker", action="store_true", help=argparse.SUPPRESS)
    args = parser.parse_args()
    upstream = args.upstream.resolve()
    inventory = args.inventory.resolve()
    output_dir = args.output_dir.resolve()
    if not args.worker:
        env = environment()
        env.update(PYTHONDONTWRITEBYTECODE="1", PYTHONPATH=str(upstream))
        return subprocess.run(
            [sys.executable, __file__, "--worker", "--upstream", str(upstream),
             "--inventory", str(inventory), "--output-dir", str(output_dir)],
            env=env, check=False,
        ).returncode
    sys.path.insert(0, str(ROOT / "scripts"))
    try:
        return worker(upstream, inventory, output_dir)
    except (OSError, ValueError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    raise SystemExit(main())
