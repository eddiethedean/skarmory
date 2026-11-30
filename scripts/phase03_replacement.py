"""Verify approved substitutes for incompatible frozen assertions."""

import hashlib
import json
import subprocess
from pathlib import Path
from tempfile import TemporaryDirectory

import phase03_mixed_registry as mixed_registry
import phase03_open_receiver_review as open_receiver
import phase03_assigned_receiver_review as assigned_receiver
import phase03_enum_method_review as enum_method
import phase03_opaque_callback_review as opaque_callback
import phase03_property_provider_review as property_provider
import phase03_parallel_dispatch_review as parallel_dispatch
import phase03_parameter_contract_review as parameter_contract
import phase03_runtime_name_review as runtime_name
import phase03_signal_dispatch_review as signal_dispatch
import phase03_typed_receiver_review as typed_receiver
import phase03_unnamed_receiver_review as unnamed_receiver
import phase03_registry_dispatch_review as registry_dispatch
import phase03_subclass_registry_review as subclass_registry

APPROVAL = "approved for Phase 0.3 issue #41"
TRACKING_ISSUE = "https://github.com/eddiethedean/skarmory/issues/41"
IMPORT_SOURCE = "test/test_dead_code_proof_regressions.py"
IMPORT_CASE = f"{IMPORT_SOURCE}::test_unknown_import_does_not_load_every_subclass"
RECEIVER_SOURCE = "test/test_reachability_integration_qa.py"
RECEIVER_CASES = {
    f"{RECEIVER_SOURCE}::test_unresolved_receiver_preserves_same_named_function_candidates[{grep}]": grep
    for grep in (False, True)
}
FASTAPI_SOURCE = "test/test_fastapi_route_precision.py"
FASTAPI_CASE = f"{FASTAPI_SOURCE}::test_incomplete_fastapi_proofs_preserve_all_legacy_hints"
FASTAPI_TEST = "phase02::analysis::tests::pinned_fastapi_initializer_call_budget"
FASTAPI_FIXTURE = "2f3d499042471d2b6e69235c68d3cbd6d70832c1d64dd088f6122e58df122e21"

IMPORT_ASSERTIONS = [
    "incomplete-dynamic-import",
    "subclass-abstention",
    "known-loaded-subclass",
    "known-unloaded-subclass",
    "unrestricted-input-runtime",
]
RECEIVER_ASSERTIONS = [
    "incomplete-receiver-dispatch",
    "same-named-candidate-abstentions",
    "qualified-north-control",
    "qualified-south-control",
    "unrestricted-receiver-runtime",
]
FASTAPI_ASSERTIONS = [
    "bounded-initializer-exhaustion",
    "no-unproved-activation-or-parameters",
    "sufficient-budget-activation",
]
IMPORT_FIXTURE = {
    "app.py": "44e28e561ce2a78907327a9df67f6505c45a9e648e7f27dd5506bbd9edd0cc19",
    "base.py": "ec9ff29112fdd3ef8d0747648c220c242742e74ca9995d33868c59b8da0631ae",
    "extensions.py": "5cf827d29331c056f23ae8acaf2b0482ae887b52475e3a1bfe8f4fc25ef7d638",
}
EMPTY_FILE = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
RECEIVER_FIXTURE = {
    "gateway.py": "c1ec40d841efb9dc4dc12defb86224b70eaf43ad0b771ee68b01447e0819debc",
    "north/__init__.py": EMPTY_FILE,
    "north/tasks.py": "dcba36c76223ffceaa97ae9bb874c0c552af72960b920d8e4ef65c8fb796eddf",
    "south/__init__.py": EMPTY_FILE,
    "south/tasks.py": "a6a7d86f9fbdb984c46842540f306efae3c0f2df24cf6a1b0258bfce53564dcf",
}


def contract(case_id):
    """Return the exact layer, source, frozen assertions, and replacement assertions."""
    if case_id in mixed_registry.CASES:
        return mixed_registry.contract(case_id)
    if case_id in unnamed_receiver.CASES:
        return unnamed_receiver.contract(case_id)
    if case_id == assigned_receiver.CASE:
        return "sdk", assigned_receiver.SOURCE, assigned_receiver.FROZEN, assigned_receiver.ASSERTIONS
    if case_id == enum_method.CASE:
        return "sdk", enum_method.SOURCE, enum_method.FROZEN, enum_method.ASSERTIONS
    if case_id in opaque_callback.CASES:
        return "sdk", opaque_callback.SOURCE, opaque_callback.FROZEN, opaque_callback.ASSERTIONS
    if case_id == property_provider.CASE:
        return "sdk", property_provider.SOURCE, property_provider.FROZEN, property_provider.ASSERTIONS
    if case_id in runtime_name.CASES:
        return runtime_name.contract(case_id)
    if case_id in open_receiver.CASES:
        return open_receiver.contract(case_id)
    if case_id == signal_dispatch.CASE:
        return "sdk", signal_dispatch.SOURCE, signal_dispatch.FROZEN, signal_dispatch.ASSERTIONS
    if case_id == typed_receiver.CASE:
        return "sdk", typed_receiver.SOURCE, typed_receiver.FROZEN, typed_receiver.ASSERTIONS
    if case_id == parallel_dispatch.CASE:
        return "sdk", parallel_dispatch.SOURCE, parallel_dispatch.FROZEN, parallel_dispatch.ASSERTIONS
    if case_id == parameter_contract.CASE:
        return "sdk", parameter_contract.SOURCE, parameter_contract.FROZEN, parameter_contract.ASSERTIONS
    if case_id in registry_dispatch.CASES:
        return "sdk", registry_dispatch.SOURCE, registry_dispatch.FROZEN, registry_dispatch.ASSERTIONS
    if case_id == subclass_registry.CASE:
        return "sdk", subclass_registry.SOURCE, subclass_registry.FROZEN, subclass_registry.ASSERTIONS
    if case_id == FASTAPI_CASE:
        return (
            "engine", FASTAPI_SOURCE,
            [f"{FASTAPI_SOURCE}:{line}" for line in (349, 351, 352, 353, 357, 358, 359)],
            FASTAPI_ASSERTIONS,
        )
    if case_id == IMPORT_CASE:
        return "sdk", IMPORT_SOURCE, [f"{IMPORT_SOURCE}:282"], IMPORT_ASSERTIONS
    if case_id in RECEIVER_CASES:
        return "sdk", RECEIVER_SOURCE, [f"{RECEIVER_SOURCE}:366"], RECEIVER_ASSERTIONS
    return None


def original_prerequisites(case_id):
    if case_id in mixed_registry.CASES:
        return mixed_registry.PREREQUISITES
    if case_id == unnamed_receiver.TEST:
        return unnamed_receiver.TEST_PREREQUISITES
    if case_id == unnamed_receiver.BENCHMARK:
        return unnamed_receiver.BENCHMARK_PREREQUISITES
    if case_id == assigned_receiver.CASE:
        return assigned_receiver.PREREQUISITES
    if case_id == enum_method.CASE:
        return enum_method.PREREQUISITES
    if case_id in opaque_callback.CASES:
        return opaque_callback.prerequisites(case_id)
    if case_id == property_provider.CASE:
        return property_provider.PREREQUISITES
    if case_id in runtime_name.CASES:
        return runtime_name.PREREQUISITES
    if case_id in open_receiver.CASES:
        return open_receiver.PREREQUISITES
    if case_id == signal_dispatch.CASE:
        return signal_dispatch.PREREQUISITES
    if case_id == typed_receiver.CASE:
        return typed_receiver.PREREQUISITES
    if case_id == parallel_dispatch.CASE:
        return parallel_dispatch.PREREQUISITES
    if case_id == parameter_contract.CASE:
        return parameter_contract.PREREQUISITES
    if case_id in registry_dispatch.CASES:
        return registry_dispatch.PREREQUISITES
    if case_id == subclass_registry.CASE:
        return subclass_registry.PREREQUISITES
    if case_id == FASTAPI_CASE:
        return [
            "Original generated wrapper chain", "Reference abstract analysis-step limit",
            "Native incomplete-coverage and route-evidence control",
        ]
    if case_id == IMPORT_CASE:
        return [f"{IMPORT_SOURCE}:20", f"{IMPORT_SOURCE}:22", "installed-sdk", "grep-verification-disabled"]
    return [
        f"{RECEIVER_SOURCE}:22", "installed-sdk", "runtime-trace-disabled",
        "grep-verification" if RECEIVER_CASES[case_id] else "grep-verification-disabled",
    ]


def replacement_evidence(case_id, result):
    """Return the assertions actually supported by the candidate observations."""
    try:
        return _replacement_evidence(case_id, result)
    except (AttributeError, KeyError, TypeError):
        return []


def _replacement_evidence(case_id, result):
    replacement = result.get("replacement_evidence")
    if not isinstance(replacement, dict):
        return []
    details = contract(case_id)
    if details is None:
        return []
    if case_id in mixed_registry.CASES:
        if (
            result.get("original_candidate_status") != "blocked"
            or result.get("original_candidate_assertions") != []
            or result.get("candidate_failed_assertion") is not None
        ):
            return []
        benchmark = result["benchmark"]
        return mixed_registry.assertions(case_id, replacement, benchmark.get("candidate", benchmark))
    if case_id in unnamed_receiver.CASES:
        expected = unnamed_receiver.FROZEN_TEST if case_id == unnamed_receiver.TEST else []
        if (result.get("original_candidate_status") != "blocked"
            or result.get("original_candidate_assertions") != expected
            or result.get("candidate_failed_assertion") is not None):
            return []
        if case_id == unnamed_receiver.BENCHMARK:
            benchmark = result["benchmark"]
            if not unnamed_receiver.unscored_original(benchmark.get("candidate", benchmark)):
                return []
        return unnamed_receiver.assertions(case_id, replacement)
    if case_id == FASTAPI_CASE:
        if (
            result.get("original_candidate_status") != "blocked"
            or result.get("original_candidate_assertions") != []
            or result.get("candidate_failed_assertion") is not None
        ):
            return []
        return fastapi_assertions(replacement, result.get("native_test"))
    _, _, frozen, _ = details
    if case_id == property_provider.CASE:
        if (result.get("original_candidate_status") != "failed"
            or result.get("candidate_failed_assertion") != frozen[1]
            or result.get("original_candidate_assertions") != frozen[:1]):
            return []
        return property_provider.assertions(replacement)
    if case_id == assigned_receiver.CASE:
        if (result.get("original_candidate_status") != "failed"
            or result.get("candidate_failed_assertion") != frozen[-1]
            or result.get("original_candidate_assertions") != frozen):
            return []
        return assigned_receiver.assertions(replacement)
    if case_id == enum_method.CASE:
        if (result.get("original_candidate_status") != "failed"
            or result.get("candidate_failed_assertion") != frozen[0]
            or result.get("original_candidate_assertions") != []):
            return []
        return enum_method.assertions(replacement)
    if case_id in opaque_callback.CASES:
        if (result.get("original_candidate_status") != "failed"
            or result.get("candidate_failed_assertion") != frozen[0]
            or result.get("original_candidate_assertions") != []):
            return []
        return opaque_callback.assertions(replacement)
    if case_id in runtime_name.CASES:
        if (result.get("original_candidate_status") != "failed"
            or result.get("candidate_failed_assertion") != frozen[0]
            or result.get("original_candidate_assertions") != []):
            return []
        return runtime_name.assertions(case_id, replacement)
    if case_id in open_receiver.CASES:
        if (result.get("original_candidate_status") != "failed"
            or result.get("candidate_failed_assertion") != frozen[0]
            or result.get("original_candidate_assertions") != []):
            return []
        return open_receiver.assertions(case_id, replacement)
    if case_id == signal_dispatch.CASE:
        if (result.get("original_candidate_status") != "failed"
            or result.get("candidate_failed_assertion") != frozen[-1]
            or result.get("original_candidate_assertions") != frozen[:-1]):
            return []
        return signal_dispatch.assertions(replacement)
    if case_id == typed_receiver.CASE:
        if (result.get("original_candidate_status") != "failed"
            or result.get("candidate_failed_assertion") != frozen[0]
            or result.get("original_candidate_assertions") != []):
            return []
        return typed_receiver.assertions(replacement)
    if case_id == parallel_dispatch.CASE:
        if (result.get("original_candidate_status") != "failed"
            or result.get("candidate_failed_assertion") != frozen[0]
            or result.get("original_candidate_assertions") != []):
            return []
        return parallel_dispatch.assertions(replacement)
    if case_id == parameter_contract.CASE:
        if (result.get("original_candidate_status") != "failed"
            or result.get("candidate_failed_assertion") != frozen[0]
            or result.get("original_candidate_assertions") != []):
            return []
        return parameter_contract.assertions(replacement)
    if case_id in registry_dispatch.CASES:
        if (result.get("original_candidate_status") != "failed"
            or result.get("candidate_failed_assertion") != frozen[-1]
            or result.get("original_candidate_assertions") != frozen[:-1]):
            return []
        return registry_dispatch.assertions(case_id, replacement)
    if case_id == subclass_registry.CASE:
        if (result.get("original_candidate_status") != "failed"
            or result.get("candidate_failed_assertion") != frozen[0]
            or result.get("original_candidate_assertions") != []):
            return []
        return subclass_registry.assertions(replacement)
    if case_id == IMPORT_CASE:
        if (
            result.get("original_candidate_status") != "failed"
            or result.get("candidate_failed_assertion") != frozen[0]
            or result.get("original_candidate_assertions") != []
        ):
            return []
        return import_assertions(replacement)
    if (
        result.get("original_candidate_status") != "passed"
        or result.get("original_candidate_assertions") != frozen
        or result.get("candidate_failed_assertion") is not None
    ):
        return []
    return receiver_assertions(replacement, RECEIVER_CASES[case_id])


def exact_coverage(report, paths, issues, grep):
    diagnostic_sites = sorted(map(list, issues))
    return (
        report["selected_paths"] == sorted(paths)
        and report["coverage_status"] == ("incomplete" if issues else "complete")
        and report["selected_files"] == len(paths) == report["extracted_files"]
        and sorted(report["coverage_issues"]) == diagnostic_sites
        and sorted(report["public_errors"]) == diagnostic_sites
        and report["grep_enabled"] is grep
    )


def import_assertions(observed):
    if observed["fixture_sha256"] != IMPORT_FIXTURE:
        return []
    original = observed["original"]
    loaded = observed["loaded"]
    unloaded = observed["unloaded"]
    candidate = "extensions.Extension"
    issues = [("unresolved_call", "app.py", line, col) for line, col in ((4, 5), (5, 12), (6, 10))]
    checks = [
        exact_coverage(original, IMPORT_FIXTURE, issues, False)
        and original["evidence"].get("app.discover") == [["direct_call", "certain"]],
        original["abstentions"] == [["unresolved_subclass_candidate", "extensions.py", 2, candidate]]
        and candidate not in original["unused_classes"]
        and not original["evidence"].get(candidate),
        exact_coverage(loaded, IMPORT_FIXTURE, [], False)
        and loaded["evidence"].get(candidate) == [["subclass_discovery", "possible"]]
        and candidate not in loaded["unused_classes"]
        and not loaded["abstentions"],
        exact_coverage(unloaded, IMPORT_FIXTURE, [], False)
        and unloaded["unused_classes"] == [candidate]
        and not unloaded["evidence"].get(candidate)
        and not unloaded["abstentions"],
        observed["runtime"] == [candidate],
    ]
    return [name for name, passed in zip(IMPORT_ASSERTIONS, checks, strict=True) if passed]


def receiver_assertions(observed, grep):
    if observed["fixture_sha256"] != RECEIVER_FIXTURE:
        return []
    original = observed["original"]
    issues = [("unresolved_call", "gateway.py", 4, 12)]
    targets = [f"{package}.tasks.decode_packet" for package in ("north", "south")]
    checks = [
        exact_coverage(original, RECEIVER_FIXTURE, issues, grep)
        and original["evidence"].get("gateway.dispatch") == [["public_export", "certain"]],
        sorted(original["abstentions"]) == [
            ["unresolved_receiver_candidate", f"{package}/tasks.py", 1, target]
            for package, target in zip(("north", "south"), targets, strict=True)
        ]
        and not any(name in original["unused_functions"] or original["evidence"].get(name) for name in targets),
    ]
    for package, yes, no in (("north", *targets), ("south", *reversed(targets))):
        report = observed[package]
        checks.append(
            exact_coverage(report, RECEIVER_FIXTURE, [], grep)
            and report["evidence"].get(yes) == [["direct_call", "certain"]]
            and report["unused_functions"] == [no]
            and not report["abstentions"]
        )
    checks.append(observed["runtime"] == [3, 1, 20])
    return [name for name, passed in zip(RECEIVER_ASSERTIONS, checks, strict=True) if passed]


def fastapi_assertions(observed, native_test):
    if not isinstance(native_test, dict):
        return []
    argv = native_test.get("argv")
    if (
        not isinstance(argv, list)
        or argv[1:4] != ["--ignored", "--exact", FASTAPI_TEST]
        or native_test.get("fixture_sha256") != {"app.py": FASTAPI_FIXTURE}
        or native_test.get("returncode") != 0
        or f"test {FASTAPI_TEST} ... ok" not in native_test.get("stdout", "").splitlines()
    ):
        return []
    capped = observed["capped"]
    sufficient = observed["sufficient"]
    control = native_test.get("sufficient_control", {})
    if (
        capped != native_test.get("exception_control")
        or sufficient != control.get("observation")
        or control.get("returncode") != 0
        or f"test {FASTAPI_TEST} ... ok" not in control.get("stdout", "").splitlines()
    ):
        return []
    checks = [
        capped["complete"] is False
        and capped["incomplete_reason"] == "call_event_budget"
        and capped["call_events"] == 200
        and capped["issues"] == [{
            "kind": "analysis_limit",
            "path": "app.py",
            "message": "FastAPI initializer call-event budget exceeded",
        }],
        capped["roots"] == [] and capped["callback_parameters"] == capped["injected_parameters"] == 0
        and capped["fastapi_registrations"] == []
        and capped["flask_registrations"] == [["app.foreign_route", "certain"]],
        sufficient["complete"] is True and sufficient["incomplete_reason"] is None
        and sufficient["issues"] == [] and 200 < sufficient["call_events"] < 100_000
        and sufficient["roots"] == [["app.py", 7]]
        and sufficient["fastapi_registrations"] == [["app.real_route", "certain"]]
        and sufficient["flask_registrations"] == [["app.foreign_route", "certain"]],
    ]
    return [name for name, passed in zip(FASTAPI_ASSERTIONS, checks, strict=True) if passed]


def sdk_observations(case_id, path, options, original, scan, python):
    """Measure the original scan and the controls on the same installed SDK."""
    path = Path(path).resolve()
    if case_id == assigned_receiver.CASE:
        return assigned_receiver.observe(path, options, original, scan, python)
    if case_id == enum_method.CASE:
        return enum_method.observe(path, options, original, scan, python)
    if case_id in opaque_callback.CASES:
        return opaque_callback.observe(case_id, path, options, original, scan, python)
    if case_id == property_provider.CASE:
        return property_provider.observe(path, options, original, scan, python)
    if case_id in runtime_name.CASES:
        return runtime_name.observe(case_id, path, options, original, scan, python)
    if case_id in open_receiver.CASES:
        return open_receiver.observe(case_id, path, options, original, scan, python)
    if case_id == signal_dispatch.CASE:
        return signal_dispatch.observe(path, options, original, scan, python)
    if case_id == typed_receiver.CASE:
        return typed_receiver.observe(path, options, original, scan, python)
    if case_id == parallel_dispatch.CASE:
        return parallel_dispatch.observe(path, options, original, scan, python)
    if case_id == parameter_contract.CASE:
        return parameter_contract.observe(path, options, original, scan, python)
    if case_id == unnamed_receiver.TEST:
        sources = {file.relative_to(path).as_posix(): file.read_bytes() for file in path.rglob("*.py")}
        return unnamed_receiver.observe(case_id, sources, options, original, scan, python)
    if case_id in registry_dispatch.CASES:
        return registry_dispatch.observe(case_id, path, options, original, scan, python)
    if case_id == subclass_registry.CASE:
        return subclass_registry.observe(path, options, original, scan, python)
    if case_id == IMPORT_CASE:
        source = "app.py"
        fixture = IMPORT_FIXTURE
        expected_options = {"conf": 0, "grep_verify": False, "grep_cache": False}
        controls = {
            "loaded": "from base import Plugin\nimport extensions\nPlugin.__subclasses__()\n",
            "unloaded": "from base import Plugin\nPlugin.__subclasses__()\n",
        }
        runtime = """
import app
print(json.dumps([child.__module__ + "." + child.__qualname__
                  for child in app.Plugin.__subclasses__()]))
"""
        input_text = "extensions\n"
    else:
        source = "gateway.py"
        fixture = RECEIVER_FIXTURE
        expected_options = {"trace_file": False, "grep_verify": RECEIVER_CASES[case_id]}
        controls = {
            package: f"import {package}.tasks\n{package}.tasks.decode_packet(2)\n"
            for package in ("north", "south")
        }
        runtime = """
from types import SimpleNamespace
import gateway
import north.tasks as north
import south.tasks as south
external = SimpleNamespace(decode_packet=lambda value: value * 10)
print(json.dumps([gateway.dispatch(backend) for backend in (north, south, external)]))
"""
        input_text = ""
    sources = {item.relative_to(path).as_posix(): item.read_bytes()
               for item in path.rglob("*.py") if item.is_file()}
    fixture_hashes = {name: hashlib.sha256(content).hexdigest() for name, content in sources.items()}
    if options != expected_options or fixture_hashes != fixture:
        raise ValueError("the replacement must exercise the original fixture and options")
    observed = {"fixture_sha256": fixture_hashes, "original": summarize(original)}
    with TemporaryDirectory(prefix="skarmory-replacement-control-") as directory:
        project = Path(directory)
        for file, content in sources.items():
            target = project / file
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_bytes(content)
        # Only the reviewed synthetic source bytes enter the runtime process.
        runtime_code = "import json, sys\nsys.path.insert(0, sys.argv[1])\n" + runtime
        control = subprocess.run(
            [str(python), "-I", "-B", "-c", runtime_code, str(project)],
            input=input_text, capture_output=True, text=True, check=False, timeout=20,
        )
        observed["runtime"] = json.loads(control.stdout) if not control.returncode and not control.stderr else None
        for name, content in controls.items():
            (project / source).write_text(content, encoding="utf-8")
            observed[name] = summarize(scan(project, options))
    return observed


def summarize(report):
    """Keep the coverage, evidence and findings used by the checker."""
    coverage = report["coverage"]
    return {
        "selected_paths": report["selected_paths"],
        "coverage_status": coverage["status"],
        "selected_files": coverage["selected_files"],
        "extracted_files": coverage["extracted_files"],
        "coverage_issues": [[issue[key] for key in ("kind", "path", "line", "column")]
                            for issue in coverage["issues"]],
        "public_errors": [[issue[key] for key in ("kind", "file", "line", "column")]
                          for issue in report["analysis_errors"]],
        "grep_enabled": report["analysis_summary"]["grep_verify"]["enabled"],
        "abstentions": [[issue.get(key) for key in ("kind", "path", "line", "full_name")]
                        for issue in report["dead_code_abstentions"]],
        "evidence": {
            symbol["qualified_name"]: sorted([row["kind"], row["certainty"]] for row in symbol["evidence"])
            for symbol in report["dead_code_evidence"]["symbols"]
        },
        **{key: sorted(item["full_name"] for item in report[key])
           for key in ("unused_classes", "unused_functions")},
    }
