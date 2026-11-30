"""Replay pinned public-API assertions against the native analysis engine."""

import ast
import hashlib
import itertools
import json
from pathlib import Path
import stat
import subprocess
import sys
from unittest.mock import patch

ENGINE_TEST = "phase02::analysis::public_api::tests::pinned_public_api_engine_port"
ENGINE_PROOF = "native-public-api-targets-and-findings"
SOURCES = {
    "test/test_public_api_binding_precision.py",
    "test/test_public_api_lazy_precision.py",
    "test/test_public_api_policy_precision.py",
}
_COVERAGE_EXPECTATIONS = json.loads(
    (Path(__file__).with_name("phase03-public-api-coverage.json")).read_text(
        encoding="utf-8"
    )
)["expected_incomplete_cases"]


def public_api_engine_case(key, case):
    return (
        case.get("source") in SOURCES
        and case.get("variants") == ["linux-x86_64-cp311-python-engine"]
        and key.startswith(f"{case['source']}::")
    )


def _parameters(test, function_id, key):
    marks = [mark for mark in getattr(test, "pytestmark", ()) if mark.name == "parametrize"]
    if not marks:
        if "[" in function_id:
            raise ValueError(f"Unrecognized public-API case parameters for {key}")
        return ()

    from _pytest.mark.structures import ParameterSet
    from _pytest.python import IdMaker

    # IdMaker can resolve the pinned parameter IDs without constructing a
    # pytest Config (which would load host-installed entry-point plugins).
    config = None
    dimensions = []
    for mark in marks:
        argnames, parameter_sets = ParameterSet._for_parametrize(
            mark.args[0], mark.args[1], test, config, key,
        )
        ids = IdMaker(
            func_name=test.__name__,
            argnames=argnames,
            parametersets=parameter_sets,
            idfn=mark.kwargs.get("ids") if callable(mark.kwargs.get("ids")) else None,
            ids=mark.kwargs.get("ids") if not callable(mark.kwargs.get("ids")) else None,
            config=config,
            nodeid=key,
        ).make_unique_parameterset_ids()
        dimensions.append([
            (identifier, dict(zip(argnames, parameter_set.values, strict=True)))
            for identifier, parameter_set in zip(ids, parameter_sets, strict=True)
        ])

    expected = function_id
    for ordered in (dimensions, list(reversed(dimensions))):
        for combination in itertools.product(*ordered):
            identifier = "-".join(item[0] for item in combination)
            candidate = f"{test.__name__}[{identifier}]"
            if candidate == expected:
                values = {}
                for _, mapping in combination:
                    values.update(mapping)
                return tuple(values[name] for name in inspect_parameters(test) if name in values)
    raise ValueError(f"Could not resolve pinned pytest parameters for {key}")


def inspect_parameters(test):
    import inspect

    return tuple(inspect.signature(test).parameters)


def _fixture_hashes(root):
    hashes = {}
    for path in sorted(root.rglob("*")):
        try:
            mode = path.lstat().st_mode
        except OSError:
            continue
        if not stat.S_ISREG(mode):
            continue
        relative = path.relative_to(root).as_posix()
        hashes[relative] = hashlib.sha256(path.read_bytes()).hexdigest()
    return hashes


def _native_scan(project, fixture, argv, env, observations, outcomes):
    report_path = fixture / f"native-public-api-{len(observations)}.json"
    outcome = subprocess.run(
        argv,
        env={
            **env,
            "SKARMORY_PHASE03_PUBLIC_API_FIXTURE": str(project),
            "SKARMORY_PHASE03_PUBLIC_API_REPORT": str(report_path),
        },
        capture_output=True,
        text=True,
        timeout=60,
        check=False,
    )
    outcomes.append(outcome)
    expected_paths = sorted(
        path.relative_to(project).as_posix()
        for path in project.rglob("*.py")
        if stat.S_ISREG(path.lstat().st_mode)
    )
    report = json.loads(report_path.read_text(encoding="utf-8")) if report_path.is_file() else None
    if outcome.returncode or report is None:
        raise ValueError(f"The pinned native public-API test failed: {outcome.stdout} {outcome.stderr}")
    extracted_paths = set(report["extracted_paths"])
    extraction_issue_paths = {issue["path"] for issue in report["extraction_issues"]}
    if (
        report["selected_paths"] != expected_paths
        or report["extracted_files"] != len(extracted_paths)
        or extracted_paths & extraction_issue_paths
        or extracted_paths | extraction_issue_paths != set(expected_paths)
        or report["complete"]
        != (
            not report["discovery_issues"]
            and not report["extraction_issues"]
            and not report["analysis_issues"]
        )
    ):
        raise ValueError("Native public-API replay changed the selected Python sources")
    targets = set(report["api_targets"])
    unused = set(report["unused"])
    confidence = report["confidence"]
    if targets & unused:
        raise ValueError("Native public-API evidence left an exported target unused")
    if set(confidence) != unused or any(
        type(value) is not int or not 0 <= value <= 100
        for value in confidence.values()
    ):
        raise ValueError("Native public-API findings are missing bounded confidence evidence")
    observations.append({
        "api_targets": report["api_targets"],
        "unused": report["unused"],
        "confidence": report["confidence"],
        "issues": report["issues"],
        "analysis_issues": report["analysis_issues"],
        "uncertainties": report["uncertainties"],
        "api_export_names": report["api_export_names"],
        "discovery_issues": report["discovery_issues"],
        "extraction_issues": report["extraction_issues"],
        "complete": report["complete"],
    })
    return report


def replay_public_api_engine(key, source, fixture, argv, env, trace):
    _, function_id = key.split("::", 1)
    function_name = function_id.split("[", 1)[0]
    test = source[function_name]
    test_globals = test.__globals__
    parameters = _parameters(test, function_id, key)
    observations = []
    outcomes = []
    failure = None
    previous_trace = sys.gettrace()

    def declared(_definitions, _parsed, root, _module_names=None):
        report = _native_scan(Path(root), fixture, argv, env, observations, outcomes)
        definitions = _definitions
        return [
            (definitions[name], "native public-API export evidence")
            for name in report["api_targets"]
            if name in definitions
        ]

    def all_info(tree):
        project = fixture / "literal-all"
        project.mkdir(exist_ok=True)
        (project / "app.py").write_text(
            ast.unparse(tree)
            + "\ndef first(): return 1\ndef second(): return 2\n",
            encoding="utf-8",
        )
        report = _native_scan(project, fixture, argv, env, observations, outcomes)
        names = set(report["api_export_names"].get("app", ()))
        targets = set(report["api_targets"])
        resolved = {f"app.{name}" for name in names}
        return report["complete"] and resolved <= targets, names

    try:
        module = source.get("public_api")
        patches = []
        monkeypatches = []
        if module is not None and hasattr(module, "find_declared_public_api_targets"):
            patches.append(patch.object(module, "find_declared_public_api_targets", declared))
        if "find_declared_public_api_targets" in test_globals:
            patches.append(patch.dict(test_globals, {"find_declared_public_api_targets": declared}))
        if function_name == "test_literal_export_updates_preserve_both_declared_names":
            patches.append(patch.object(module, "_all_info", all_info))
        for item in patches:
            item.start()
        try:
            import pytest

            args = []
            parameter_iter = iter(parameters)
            for name in inspect_parameters(test):
                if name == "tmp_path":
                    path = fixture / "project"
                    path.mkdir(exist_ok=True)
                    args.append(path)
                elif name == "monkeypatch":
                    monkeypatch = pytest.MonkeyPatch()
                    monkeypatches.append(monkeypatch)
                    args.append(monkeypatch)
                else:
                    args.append(next(parameter_iter))
            sys.settrace(trace)
            test(*args)
        finally:
            sys.settrace(previous_trace)
            for monkeypatch in reversed(monkeypatches):
                monkeypatch.undo()
            for item in reversed(patches):
                item.stop()
    except (AssertionError, OSError, ValueError, StopIteration) as error:
        failure = str(error) or "Native public-API evidence differed from the pinned assertion"
    finally:
        sys.settrace(previous_trace)

    if not observations:
        raise ValueError(f"The pinned public-API assertion did not invoke the native probe: {failure}")
    expected_coverage = _COVERAGE_EXPECTATIONS.get(key)
    if expected_coverage is None:
        if any(not observation["complete"] for observation in observations):
            failure = failure or "Native public-API replay reported unreviewed incomplete analysis coverage"
    else:
        expected_observations = expected_coverage["observations"]
        if len(observations) != len(expected_observations) or any(
            observation["complete"]
            or observation["analysis_issues"] != expected["analysis_issues"]
            for observation, expected in zip(observations, expected_observations)
        ):
            failure = failure or (
                "Native public-API replay coverage differs from the reviewed incomplete "
                "coverage for this pinned negative control"
            )
    return outcomes[-1], _fixture_hashes(fixture), {
        "assertion_error": failure,
        "proof": ENGINE_PROOF,
        "public_api_observations": observations,
    }
