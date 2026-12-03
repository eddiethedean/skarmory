"""Stage pinned fixtures and verify their exact Rust engine ports."""

import argparse
import ast
import hashlib
import json
import re
import runpy
import subprocess
import sys
from collections import defaultdict
from itertools import product
from pathlib import Path
from tempfile import TemporaryDirectory
from types import SimpleNamespace
from unittest.mock import patch

from phase03_confidence import (
    ASSERTIONS as CONFIDENCE_ASSERTIONS, CASE as CONFIDENCE_CASE, PROOF as CONFIDENCE_PROOF,
    SOURCE as CONFIDENCE_SOURCE, TEST as CONFIDENCE_TEST, replay_confidence_threshold,
)
from phase03_uncertainty import (
    CASES as UNCERTAINTY_CASES, PROOF as UNCERTAINTY_PROOF, SOURCE as UNCERTAINTY_SOURCE,
    TEST as UNCERTAINTY_TEST, replay_uncertainty,
)
from phase03_source_admission import (
    CASES as SOURCE_ADMISSION_CASES, SOURCE as SOURCE_ADMISSION_SOURCE, replay_source_admission,
)
from phase03_module_graph import (
    CASES as MODULE_GRAPH_CASES, PROOF as MODULE_GRAPH_PROOF, SOURCE as MODULE_GRAPH_SOURCE,
    TEST as MODULE_GRAPH_TEST, replay_module_graph,
)
from phase03_core_discovery import (
    CASES as CORE_DISCOVERY_CASES,
    SOURCE as CORE_DISCOVERY_SOURCE,
    TEST as CORE_DISCOVERY_TEST,
    replay_core_discovery,
)
from phase03_core_reachability import (
    ENGINE_PROOF as CORE_REACHABILITY_PROOF,
    SOURCE as CORE_REACHABILITY_SOURCE,
    engine_assertions as core_reachability_assertions,
    engine_test as core_reachability_test,
    replay_core_engine,
)

from phase03_type_parameters import (
    ENGINE_CASES as TYPE_PARAMETER_CASES,
    ENGINE_PROOF as TYPE_PARAMETER_PROOF,
    ENGINE_TEST as TYPE_PARAMETER_TEST,
    SOURCE as TYPE_PARAMETER_SOURCE,
    replay_type_parameter_engine,
)
from phase03_wildcards import SOURCE as WILDCARD_SOURCE
from phase03_class_engine import (
    PROOF as CLASS_BINDING_PROOF, TEST as CLASS_BINDING_TEST, class_engine_case, replay_class_engine,
)
from phase03_dispatch_engine import (
    ENGINE_CASES as DISPATCH_ENGINE_CASES, ENGINE_PROOF as DISPATCH_ENGINE_PROOF,
    ENGINE_TEST as DISPATCH_ENGINE_TEST, replay_dispatch_engine,
)
from phase03_public_api_engine import (
    ENGINE_PROOF as PUBLIC_API_ENGINE_PROOF,
    ENGINE_TEST as PUBLIC_API_ENGINE_TEST,
    public_api_engine_case,
    replay_public_api_engine,
)
from phase03_registry import (
    ENGINE_CASES as REGISTRY_CASES, ENGINE_PROOF as REGISTRY_PROOF,
    ENGINE_TEST as REGISTRY_TEST, PINNED_INPUTS as REGISTRY_INPUTS,
    SOURCE as REGISTRY_SOURCE, TYPE_ENGINE_CASES, TYPE_PROOF,
    replay_engine as replay_registry, replay_type_engine,
)

SOURCE = "test/test_cleanup_execution.py"
CASE = f"{SOURCE}::test_source_removed_after_rescan_preserves_the_incomplete_receipt"
ASSERTIONS = [f"{SOURCE}:{line}" for line in range(387, 392)]
PREREQUISITES = [f"{SOURCE}:372", "native-core-cleanup-removal"]
TEST = "phase02::cleanup::tests::pinned_source_removed_after_comparison_preserves_receipts"
IMPORT_ROOT_SOURCE = "test/test_fastapi_nested_projects.py"
IMPORT_ROOT_TEST = "test_import_roots_name_package_and_project_roots"
IMPORT_ROOT_CASE = f"{IMPORT_ROOT_SOURCE}::{IMPORT_ROOT_TEST}"
IMPORT_ROOT_ASSERTIONS = [f"{IMPORT_ROOT_SOURCE}:{line}" for line in (209, 212, 216, 217)]
IMPORT_ROOT_PREREQUISITES = [
    "original regular package and source-layout roots",
    "tool-only manifest control",
]
BOM_SOURCE = "test/test_utf8_bom_sources.py"
BOM_FUNCTION = "test_ast_cache_parses_a_bom_python_file"
BOM_CASE = f"{BOM_SOURCE}::{BOM_FUNCTION}"
BOM_ASSERTIONS = [f"{BOM_SOURCE}:{line}" for line in (39, 89, 90)]
BOM_PROOF = "native-bom-source-and-facts-cache"
BOM_TEST = "preview_source::tests::pinned_bom_source_uses_normalized_facts_cache"
INCLUDE_SOURCE = "test/test_fastapi_import_scope_boundaries.py"
INCLUDE_BUDGET_CASE = f"{INCLUDE_SOURCE}::test_possible_include_graph_honors_abstract_step_budget"
INCLUDE_CYCLE_CASE = f"{INCLUDE_SOURCE}::test_possible_include_graph_retains_cycles_and_rejects_uncalled_owner"
INCLUDE_TEST = "phase02::analysis::fastapi::tests::pinned_fastapi_include_graph"
INCLUDE_CASES = {
    INCLUDE_BUDGET_CASE: (
        [f"{INCLUDE_SOURCE}:{line}" for line in (76, 78, 79)],
        ["original twenty-edge router graph and bounded step limit"],
    ),
    INCLUDE_CYCLE_CASE: (
        [f"{INCLUDE_SOURCE}:95"],
        ["original router graph with cycle and uncalled owner"],
    ),
}
TRUTH_SOURCE = "test/test_fastapi_truth_cycles.py"
TRUTH_FUNCTION = "test_acyclic_truth_alias_preserves_short_circuit_parity"
TRUTH_REASSIGNMENT_FUNCTION = "test_cyclic_truth_alias_is_uncertain_registration"
TRUTH_TEST = "phase02::analysis::tests::pinned_fastapi_truth_chain"
TRUTH_ASSERTIONS = {
    TRUTH_FUNCTION: [f"{TRUTH_SOURCE}:{line}" for line in (23, 65, 66)],
    TRUTH_REASSIGNMENT_FUNCTION: [f"{TRUTH_SOURCE}:{line}" for line in (23, 44, 45, 46)],
}
TRUTH_PREREQUISITES = [
    "Native FastAPI route registration index",
    "Original synthesized Python route fixture",
]
TRUTH_REASSIGNMENTS = (
    "flag = True\nflag = not flag\n",
    "first = True\nsecond = not first\nfirst = second\nflag = first\n",
)
TRUTH_CONDITIONS = (
    "flag and app.add_api_route('/', endpoint)",
    "flag or app.add_api_route('/', endpoint)",
    "app.add_api_route('/', endpoint) if flag else None",
)
TRUTH_CASES = {
    f"{TRUTH_SOURCE}::{TRUTH_FUNCTION}[{operator}-{initial}-{length}]": (
        TRUTH_FUNCTION, (length, initial, operator),
    )
    for length, initial, operator in product((0, 1, 2, 1100, 1101), (False, True), ("and", "or"))
}
TRUTH_CASES.update({
    f"{TRUTH_SOURCE}::{TRUTH_REASSIGNMENT_FUNCTION}"
    f"[{condition}-{assignments.encode('unicode_escape').decode('ascii')}]": (
        TRUTH_REASSIGNMENT_FUNCTION, (assignments, condition),
    )
    for assignments, condition in product(TRUTH_REASSIGNMENTS, TRUTH_CONDITIONS)
})
BUDGET_SOURCE = "test/test_fastapi_route_precision.py"
BUDGET_FUNCTION = "test_abstract_call_budget_bounds_acyclic_source_expansion"
BUDGET_CASE = f"{BUDGET_SOURCE}::{BUDGET_FUNCTION}"
BUDGET_TEST = "phase02::analysis::tests::pinned_fastapi_initializer_call_budget"
BUDGET_ASSERTIONS = [f"{BUDGET_SOURCE}:{line}" for line in range(332, 338)]
BUDGET_PREREQUISITES = [
    "Original generated wrapper chain",
    "Reference abstract analysis-step and call-event limits",
    "Native engine call-work evidence",
]
CLICK_FUNCTION = "test_non_fastapi_click_scan_survives_reassigned_truth_alias"
CLICK_CASE = f"{TRUTH_SOURCE}::{CLICK_FUNCTION}"
CLICK_CONTROL = "phase02::analysis::tests::pinned_click_dead_code_control"
CLICK_ASSERTIONS = [f"{TRUTH_SOURCE}:{line}" for line in (90, 91, 93)]
CLICK_OMITTED = f"{TRUTH_SOURCE}:88"
CLICK_PREREQUISITES = [
    "Original Click fixture", "Original combined scan options",
    "Native Click declaration and dormant-call control",
]
CLICK_FIXTURE_SHA256 = "9d8c60e2c4884f5098b9b59b46a7f8b68db9049c63bb4955d8e6e0173c19f6df"
LEGACY_FALLBACK = "test_incomplete_fastapi_proofs_preserve_all_legacy_hints"
LEGACY_CASE = f"{BUDGET_SOURCE}::{LEGACY_FALLBACK}"
EXCEPTION_CONTROLS = {
    LEGACY_CASE: (
        BUDGET_SOURCE, LEGACY_FALLBACK, BUDGET_TEST,
        [f"{BUDGET_SOURCE}:{line}" for line in (349, 351, 352, 353, 357, 358, 359)],
        ["Original generated wrapper chain", "Reference abstract analysis-step limit",
         "Native incomplete-coverage and route-evidence control"],
    ),
}
EXTERNAL_CLASS_SOURCE = "test/test_dead_code_framework_overrides.py"
EXTERNAL_VENDORED_SOURCE = "test/test_framework_class_attr_liveness.py"
EXTERNAL_VENDORED = f"{EXTERNAL_VENDORED_SOURCE}::test_vendored_site_packages_inside_scan_still_excluded"
EXTERNAL_INSIDE = f"{EXTERNAL_CLASS_SOURCE}::test_site_packages_inside_the_scan_root_is_not_external"
EXTERNAL_INDEX = f"{EXTERNAL_CLASS_SOURCE}::test_index_follows_reexports_aliases_and_stops_on_cycles"
EXTERNAL_TEST = "phase02::external_classes::tests::pinned_external_class_metadata"
EXTERNAL_CASES = {
    EXTERNAL_VENDORED: (
        EXTERNAL_VENDORED_SOURCE, [f"{EXTERNAL_VENDORED_SOURCE}:200"], [],
    ),
    EXTERNAL_INSIDE: (
        EXTERNAL_CLASS_SOURCE, [f"{EXTERNAL_CLASS_SOURCE}:{line}" for line in (25, 163, 165)],
        [f"{EXTERNAL_CLASS_SOURCE}:25"],
    ),
    EXTERNAL_INDEX: (
        EXTERNAL_CLASS_SOURCE, [f"{EXTERNAL_CLASS_SOURCE}:{line}" for line in (25, 184, 187, 190, 193, 194, 195, 196)],
        [f"{EXTERNAL_CLASS_SOURCE}:25"],
    ),
}
MODULE_LOADER_SOURCE = "test/test_module_loader_proofs.py"
MODULE_LOADER_PREREQUISITE = (
    "Generated loader and plugin projects or original inline Python AST, preserving loader ordering, "
    "implementation binding and retained target controls."
)
MODULE_LOADER_PREREQUISITES = [MODULE_LOADER_PREREQUISITE, "native-file-loader-discovery-controls"]
MODULE_LOADER_TEST = "phase02::analysis::tests::pinned_module_loader_analysis"
MODULE_LOADER_CASES = {
    f"{MODULE_LOADER_SOURCE}::test_actual_file_loader_joins_path_spec_and_module": [
        f"{MODULE_LOADER_SOURCE}:41"
    ],
    f"{MODULE_LOADER_SOURCE}::test_early_conditional_return_is_not_unconditional_execution": [
        f"{MODULE_LOADER_SOURCE}:83"
    ],
    **{
        f"{MODULE_LOADER_SOURCE}::test_escaped_or_replaced_spec_is_not_a_contract[{mutation}]": [
            f"{MODULE_LOADER_SOURCE}:58"
        ]
        for mutation in (
            "opaque(module=module)",
            'opaque(payload={"spec": spec})',
            "opaque(spec=spec)",
            "spec.loader = external_loader",
        )
    },
    f"{MODULE_LOADER_SOURCE}::test_execution_uses_the_module_created_from_that_spec": [
        f"{MODULE_LOADER_SOURCE}:68"
    ],
    f"{MODULE_LOADER_SOURCE}::test_first_return_controls_the_returned_module_proof": [
        f"{MODULE_LOADER_SOURCE}:76"
    ],
    f"{MODULE_LOADER_SOURCE}::test_metadata_without_execution_is_not_a_load": [
        f"{MODULE_LOADER_SOURCE}:62"
    ],
    f"{MODULE_LOADER_SOURCE}::test_missing_required_argument_is_not_a_source_invocation": [
        f"{MODULE_LOADER_SOURCE}:96", f"{MODULE_LOADER_SOURCE}:97"
    ],
    f"{MODULE_LOADER_SOURCE}::test_parameter_shadowing_a_closure_variable_is_not_a_bound_receiver": [
        f"{MODULE_LOADER_SOURCE}:108"
    ],
    f"{MODULE_LOADER_SOURCE}::test_provider_escape_before_execution_invalidates_contract": [
        f"{MODULE_LOADER_SOURCE}:90"
    ],
    f"{MODULE_LOADER_SOURCE}::test_targeted_loader_query_is_not_starved_by_previous_startup_work": [
        f"{MODULE_LOADER_SOURCE}:151"
    ],
}
PROJECT_VENV_SOURCE = "test/test_project_venv_sources.py"
PROJECT_VENV_REQUIREMENT = (
    "Create exact fake local site-packages trees and stale/host sibling controls. "
    "prove a directory symlink in the symlink case. Layout parameters use synthetic paths on the same OS."
)
PROJECT_VENV_CASES = {
    f"{PROJECT_VENV_SOURCE}::test_arbitrary_site_packages_under_environment_name_stays_vendored":
        [f"{PROJECT_VENV_SOURCE}:159"],
    f"{PROJECT_VENV_SOURCE}::test_empty_preferred_environment_falls_back_to_installed_environment":
        [f"{PROJECT_VENV_SOURCE}:63"],
    f"{PROJECT_VENV_SOURCE}::test_environment_sites_have_stable_order":
        [f"{PROJECT_VENV_SOURCE}:74"],
    f"{PROJECT_VENV_SOURCE}::test_project_environment_is_authoritative_over_scanner_and_stale_environments":
        [f"{PROJECT_VENV_SOURCE}:{line}" for line in (110, 111, 112, 113, 114, 115, 118)],
    **{
        f"{PROJECT_VENV_SOURCE}::test_project_environment_priority_uses_only_one_environment"
        f"[environments{index}-{environment}]": [
            f"{PROJECT_VENV_SOURCE}:43",
            *([f"{PROJECT_VENV_SOURCE}:46"] if index < 3 else []),
        ]
        for index, environment in enumerate((".venv", "venv", "env", ".env"))
    },
    **{
        f"{PROJECT_VENV_SOURCE}::test_project_environment_supports_posix_and_windows_layouts[{layout}]":
            [f"{PROJECT_VENV_SOURCE}:56"]
        for layout in ("Lib/site-packages", "lib/python3.11/site-packages", "lib/site-packages")
    },
    f"{PROJECT_VENV_SOURCE}::test_project_environment_symlink_keeps_dependency_sources": [
        f"{PROJECT_VENV_SOURCE}:148", f"{PROJECT_VENV_SOURCE}:149",
    ],
    f"{PROJECT_VENV_SOURCE}::test_project_root_environment_precedes_nested_module_environment":
        [f"{PROJECT_VENV_SOURCE}:128", f"{PROJECT_VENV_SOURCE}:129"],
}
PROJECT_VENV_SYMLINK = f"{PROJECT_VENV_SOURCE}::test_project_environment_symlink_keeps_dependency_sources"
PROJECT_VENV_AUTHORITY = (
    f"{PROJECT_VENV_SOURCE}::test_project_environment_is_authoritative_over_scanner_and_stale_environments"
)
PROJECT_VENV_NESTED = f"{PROJECT_VENV_SOURCE}::test_project_root_environment_precedes_nested_module_environment"
for _key, _assertions in PROJECT_VENV_CASES.items():
    _prerequisites = [PROJECT_VENV_REQUIREMENT, "native-project-venv-source-selection"]
    if _key == PROJECT_VENV_SYMLINK:
        _prerequisites.insert(0, f"{PROJECT_VENV_SOURCE}:139")
    EXTERNAL_CASES[_key] = (PROJECT_VENV_SOURCE, _assertions, _prerequisites)
LAZY_SOURCE = "test/test_dead_code_proof_regressions.py"
LAZY_GUARD_FUNCTION = "test_lazy_guard_proof_returns_the_actual_target"
LAZY_SHADOW_FUNCTION = "test_local_importlib_provider_does_not_prove_lazy_export"
LAZY_TABLE_MUTATION_FUNCTION = "test_mutated_or_escaped_lazy_table_is_not_proof"
LAZY_TABLE_PARENT_FUNCTION = "test_dotted_builtin_import_without_fromlist_returns_parent_module"
LAZY_TEST = "phase02::analysis::tests::pinned_lazy_export_guard"
LAZY_CASES = {
    f"{LAZY_SOURCE}::{LAZY_GUARD_FUNCTION}[{guard}]": (LAZY_GUARD_FUNCTION, (guard,), 511, [])
    for guard in ('name == "Thing"', "name in __all__")
}
LAZY_CASES[f"{LAZY_SOURCE}::{LAZY_SHADOW_FUNCTION}"] = (
    LAZY_SHADOW_FUNCTION, (), 556, [f"{LAZY_SOURCE}:544"],
)
LAZY_CASES.update({
    f"{LAZY_SOURCE}::{LAZY_TABLE_MUTATION_FUNCTION}[{mutation}]": (
        LAZY_TABLE_MUTATION_FUNCTION, (mutation,), 531, [],
    )
    for mutation in ('_LAZY["Thing"] = ("pkg.other", "Other")', "rewrite(_LAZY)", "other = _LAZY")
})
LAZY_CASES[f"{LAZY_SOURCE}::{LAZY_TABLE_PARENT_FUNCTION}"] = (LAZY_TABLE_PARENT_FUNCTION, (), 540, [])
DEPRECATION_SOURCE = "test/test_dead_code_proof_regressions.py"
DEPRECATION_TEST = "phase02::analysis::deprecation::tests::pinned_deprecation_facts"
DEPRECATION_ALIAS = f"{DEPRECATION_SOURCE}::test_aliased_pep702_decorator_is_resolved"
DEPRECATION_SHADOW = f"{DEPRECATION_SOURCE}::test_deprecation_cache_notices_new_provider_shadow"
DEPRECATION_CASES = {
    DEPRECATION_ALIAS: ("test_aliased_pep702_decorator_is_resolved", [127], 120),
    DEPRECATION_SHADOW: ("test_deprecation_cache_notices_new_provider_shadow", [137, 141], 131),
}
ENTRYPOINT_SOURCE = "test/test_analyzer.py"
ENTRYPOINT_SUITE = "TestConfiguredDeadCodeEntrypoints"
ENTRYPOINT_FUNCTION = "test_configured_class_entrypoint_matches_path_and_base"
ENTRYPOINT_CASE = f"{ENTRYPOINT_SOURCE}::{ENTRYPOINT_SUITE}::{ENTRYPOINT_FUNCTION}"
ENTRYPOINT_TEST = "phase02::analysis::tests::pinned_configured_class_entrypoint"
ENTRYPOINT_ASSERTIONS = [f"{ENTRYPOINT_SOURCE}:{line}" for line in (3553, 3554, 3555)]
WILDCARD_NO_STAR = "test_no_star_project_does_not_construct_a_wildcard_index"
WILDCARD_INDEX_CASE = f"{WILDCARD_SOURCE}::{WILDCARD_NO_STAR}"
WILDCARD_INDEX_TEST = "phase02::wildcards::tests::pinned_no_star_elides_index"
WILDCARD_INDEX_ASSERTIONS = [f"{WILDCARD_SOURCE}:35"]
WILDCARD_INDEX_PREREQUISITES = ["native-wildcard-index-admission"]
WILDCARD_FACTORY_FUNCTION = "test_unindexed_static_factory_follows_exact_retained_caller"
WILDCARD_FACTORY_TEST = "phase02::wildcards::tests::pinned_retained_caller_proves_provider_binding"
WILDCARD_FACTORY_ASSERTIONS = [f"{WILDCARD_SOURCE}:91"]
WILDCARD_FACTORY_PREREQUISITES = ["native-wildcard-retained-caller"]
_WILDCARD_FACTORY_PARAMETERS = (
    ("return Factory.create_store()", "", False, True),
    ("return Factory.create_store()", "", True, False),
    ("if False:\n        return Factory.create_store()", "", False, False),
    ("return None\n    Factory.create_store()", "", False, False),
    ("return Factory.create_store()", "Factory", False, False),
    ("Factory=other\n    return Factory.create_store()", "", False, False),
    ("return False and Factory.create_store()", "", False, False),
    ("return (Factory.create_store() for _ in [])", "", False, False),
)
WILDCARD_FACTORY_CASES = {
    f"{WILDCARD_SOURCE}::{WILDCARD_FACTORY_FUNCTION}["
    f"{body.encode('unicode_escape').decode('ascii')}-{arguments}-{dead}-{live}]": (body, arguments, dead, live)
    for body, arguments, dead, live in _WILDCARD_FACTORY_PARAMETERS
}
TRACED_ENGINE_CASES = {
    *INCLUDE_CASES, *TRUTH_CASES, *EXTERNAL_CASES, *LAZY_CASES, *DEPRECATION_CASES,
    BUDGET_CASE, CLICK_CASE, ENTRYPOINT_CASE, WILDCARD_INDEX_CASE, *WILDCARD_FACTORY_CASES,
    *REGISTRY_CASES, *TYPE_ENGINE_CASES, *DISPATCH_ENGINE_CASES, *MODULE_LOADER_CASES,
    *TYPE_PARAMETER_CASES, *CORE_DISCOVERY_CASES, *MODULE_GRAPH_CASES, *SOURCE_ADMISSION_CASES,
    CONFIDENCE_CASE, BOM_CASE, *UNCERTAINTY_CASES,
}
ENGINE_CASES = {CASE, IMPORT_ROOT_CASE, *TRACED_ENGINE_CASES, *EXCEPTION_CONTROLS}
ROOT = Path(__file__).resolve().parents[2]


def traced_engine_case(key, case):
    return (
        key in TRACED_ENGINE_CASES
        or class_engine_case(key, case)
        or public_api_engine_case(key, case)
        or core_reachability_assertions(key) is not None
    )


def registered_engine_case(key, case):
    return (
        key in ENGINE_CASES
        or class_engine_case(key, case)
        or public_api_engine_case(key, case)
        or core_reachability_assertions(key) is not None
    )


def locate_test_artifact(messages, source):
    executables = []
    for line in messages:
        row = json.loads(line)
        target = row.get("target", {})
        if (
            row.get("reason") == "compiler-artifact" and row.get("profile", {}).get("test") is True
            and target.get("name") == "skarmory_core" and target.get("kind") == ["lib"]
            and Path(target["src_path"]).resolve() == source.resolve() and row.get("executable")
        ):
            executables.append(Path(row["executable"]).resolve())
    if len(executables) != 1 or not executables[0].is_file():
        raise ValueError("Cargo must report exactly one built skarmory_core library test executable")
    return executables[0]


def passed_exact_test(completed, test=TEST):
    return (
        completed.returncode == 0 and not completed.stderr.strip()
        and re.fullmatch(
            rf"running 1 test\ntest {re.escape(test)} \.\.\. ok\n\n"
            r"test result: ok\. 1 passed; 0 failed; 0 ignored; 0 measured; "
            r"\d+ filtered out; finished in \d+(?:\.\d+)?s",
            completed.stdout.strip(),
        ) is not None
    )


def stage_import_roots(source, fixture):
    class StagedFixture(Exception):
        pass

    def stage_complete(root):
        if root != fixture:
            raise ValueError("the reference fixture must write to the staged root")
        raise StagedFixture

    original = source[IMPORT_ROOT_TEST]
    with patch.dict(original.__globals__, {"PythonImportRoots": stage_complete}):
        try:
            original(fixture)
        except StagedFixture:
            return
    raise ValueError("the pinned import-root fixture did not construct its project")


def replay_include_graph(key, source, fixture, argv, env, trace):
    import pytest

    upstream = source["fastapi_liveness"]
    default_limit = upstream._MAX_ANALYSIS_STEPS
    graph_file = fixture / "include-graph.json"
    native_report = fixture / "include-report.json"
    stages = []

    class Project:
        def __init__(self, definitions, parsed, root):
            if definitions or parsed or root != fixture:
                raise ValueError("the pinned include fixture must build its graph directly")
            self.active_objects = set()
            self.possible_includes = []
            self.includes = defaultdict(set)
            self.report = SimpleNamespace()

        def _possibly_included(self):
            if stages or any(edge.owner_key != edge.owner for edge in self.possible_includes):
                raise ValueError("unexpected invocation or owner key in the pinned include graph")
            edges = [
                {"receiver": edge.receiver, "child": edge.child, "owner": edge.owner}
                for edge in self.possible_includes
            ]
            edges.extend(
                {"receiver": receiver, "child": child, "owner": None}
                for receiver, children in sorted(self.includes.items()) for child in sorted(children)
            )
            limit = upstream._MAX_ANALYSIS_STEPS
            graph_file.write_text(json.dumps({
                "roots": sorted(self.active_objects),
                "edges": edges,
                "limit": None if limit == default_limit else limit,
            }), encoding="utf-8")
            fixtures = {graph_file.name: hashlib.sha256(graph_file.read_bytes()).hexdigest()}
            outcome = subprocess.run(
                argv,
                env={
                    **env,
                    "SKARMORY_PHASE03_FASTAPI_INCLUDE_FIXTURE": str(graph_file),
                    "SKARMORY_PHASE03_FASTAPI_INCLUDE_REPORT": str(native_report),
                },
                capture_output=True, text=True, timeout=60, check=False,
            )
            stages.append((outcome, fixtures))
            if not passed_exact_test(outcome, INCLUDE_TEST):
                raise ValueError("the named native include graph test failed")
            result = json.loads(native_report.read_text(encoding="utf-8"))
            self.report.complete = result["status"] == "complete"
            if result["status"] == "incomplete":
                self.report.incomplete_reason = result["reason"]
                raise source["FastAPIAnalysisLimit"](result["reason"])
            if not self.report.complete:
                raise ValueError("unexpected native include graph status")
            return set(result["reachable"])

    original = source[key.split("::")[1]]
    previous_trace = sys.gettrace()
    failure = None
    try:
        with patch.dict(original.__globals__, {"FastAPIProject": Project}):
            with pytest.MonkeyPatch.context() as monkeypatch:
                sys.settrace(trace)
                if key == INCLUDE_BUDGET_CASE:
                    original(fixture, monkeypatch)
                else:
                    original(fixture)
    except (AssertionError, ValueError, OSError, pytest.fail.Exception,
            source["FastAPIAnalysisLimit"]) as error:
        failure = str(error)
    finally:
        sys.settrace(previous_trace)
    if len(stages) != 1:
        raise ValueError("the original include fixture did not invoke the native graph exactly once")
    outcome, fixtures = stages[0]
    result = json.loads(native_report.read_text(encoding="utf-8")) if native_report.is_file() else None
    return outcome, fixtures, {"graph": result, "assertion_error": failure}


def replay_truth_chain(key, source, fixture, argv, env, trace):
    source_path = fixture / "app.py"
    native_report = fixture / "truth-report.json"
    stages = []

    class Project:
        def __init__(self, definitions, parsed, root):
            if definitions or root != fixture or len(parsed) != 1 or parsed[0].path != source_path:
                raise ValueError("the original truth fixture must parse its staged app.py")

        def collect(self):
            if stages:
                raise ValueError("the original truth fixture must invoke native analysis once")
            fixtures = {source_path.name: hashlib.sha256(source_path.read_bytes()).hexdigest()}
            outcome = subprocess.run(
                argv,
                env={
                    **env,
                    "SKARMORY_PHASE03_FASTAPI_TRUTH_FIXTURE": str(source_path),
                    "SKARMORY_PHASE03_FASTAPI_TRUTH_REPORT": str(native_report),
                },
                capture_output=True, text=True, timeout=60, check=False,
            )
            stages.append((outcome, fixtures))
            if not passed_exact_test(outcome, TRUTH_TEST):
                raise ValueError("the named native truth-chain test failed")
            report = json.loads(native_report.read_text(encoding="utf-8"))
            return SimpleNamespace(
                complete=report["complete"],
                incomplete_reason=report["issues"],
                candidates={(str(fixture / path), line) for path, line in report["candidates"]},
                roots={(str(fixture / path), line) for path, line in report["roots"]},
                uncertain={(str(fixture / path), line) for path, line in report["uncertain"]},
            )

    function, arguments = TRUTH_CASES[key]
    original = source[function]
    if function == TRUTH_REASSIGNMENT_FUNCTION:
        # The reviewed overlay keeps the original node IDs while replacing
        # their source inputs. Get the actual fixture from its decorator.
        [mark] = [
            mark for mark in original.pytestmark
            if mark.name == "parametrize" and mark.args[0] == "assignments"
        ]
        assignments = mark.args[1]
        fixture_by_id = dict(zip(mark.kwargs.get("ids", assignments), assignments, strict=True))
        original_id, condition = arguments
        arguments = (fixture_by_id[original_id], condition)
    previous_trace = sys.gettrace()
    failure = None
    try:
        with patch.dict(original.__globals__, {"FastAPIProject": Project}):
            sys.settrace(trace)
            original(fixture, *arguments)
    except (AssertionError, ValueError, OSError) as error:
        failure = str(error)
    finally:
        sys.settrace(previous_trace)
    if len(stages) != 1:
        raise ValueError("the original truth fixture did not invoke native analysis exactly once")
    outcome, fixtures = stages[0]
    report = json.loads(native_report.read_text(encoding="utf-8")) if native_report.is_file() else None
    return outcome, fixtures, {"truth": report, "assertion_error": failure}


def replay_initializer_budget(source, fixture, argv, env, trace):
    import pytest
    from skylos.deadcode import fastapi_liveness

    input_path = fixture / "app.py"
    report_path = fixture / "budget-report.json"
    stages = []

    def collect(definitions, parsed, root):
        if stages or not definitions or root != fixture or len(parsed) != 1 or parsed[0].path != input_path:
            raise ValueError("the original initializer must parse and analyze the staged app.py once")
        if fastapi_liveness._MAX_ANALYSIS_STEPS != 100_000 or fastapi_liveness._MAX_CALL_EVENTS != 40:
            raise ValueError("the original initializer must apply both reviewed work limits")
        digest = hashlib.sha256(input_path.read_bytes()).hexdigest()
        outcome = subprocess.run(
            argv,
            env={
                **env,
                "SKARMORY_PHASE03_FASTAPI_BUDGET_FIXTURE": str(input_path),
                "SKARMORY_PHASE03_FASTAPI_BUDGET_REPORT": str(report_path),
                "SKARMORY_PHASE03_FASTAPI_CALL_LIMIT": str(fastapi_liveness._MAX_CALL_EVENTS),
            },
            capture_output=True, text=True, timeout=60, check=False,
        )
        stages.append((outcome, {input_path.name: digest}))
        if not passed_exact_test(outcome, BUDGET_TEST):
            raise ValueError("the named native initializer budget test failed")
        result = json.loads(report_path.read_text(encoding="utf-8"))
        count = result["call_events"]
        if not isinstance(count, int) or count < 0 or count > fastapi_liveness._MAX_CALL_EVENTS:
            raise ValueError("the native call-event count is outside its configured limit")
        return SimpleNamespace(
            complete=result["complete"],
            incomplete_reason=result["incomplete_reason"],
            project=SimpleNamespace(calls=range(count)),
            roots=result["roots"],
            callback_parameters=range(result["callback_parameters"]),
            injected_parameters=range(result["injected_parameters"]),
        )

    previous_trace = sys.gettrace()
    failure = None
    try:
        with pytest.MonkeyPatch.context() as monkeypatch:
            monkeypatch.setattr(fastapi_liveness, "collect_fastapi_liveness", collect)
            sys.settrace(trace)
            source[BUDGET_FUNCTION](fixture, monkeypatch)
    except (AssertionError, ValueError, OSError) as error:
        failure = str(error)
    finally:
        sys.settrace(previous_trace)
    if len(stages) != 1:
        raise ValueError("the original initializer fixture did not invoke native analysis exactly once")
    outcome, fixtures = stages[0]
    result = json.loads(report_path.read_text(encoding="utf-8")) if report_path.is_file() else None
    return outcome, fixtures, {"initializer_budget": result, "assertion_error": failure}


def replay_external_classes(key, source, fixture, argv, env, trace):
    import pytest

    reports = []

    def build(project, paths, targets):
        paths = [Path(path) for path in paths if Path(path).is_relative_to(fixture)]
        fixtures = {
            path.relative_to(fixture).as_posix(): hashlib.sha256(path.read_bytes()).hexdigest()
            for path in sorted(fixture.rglob("*")) if path.is_file()
        }
        with TemporaryDirectory(prefix="skarmory-external-metadata-") as metadata:
            request = Path(metadata) / "selection.json"
            response = Path(metadata) / "index.json"
            request.write_text(json.dumps({
                "project": str(project) if project else None,
                "paths": [str(path) for path in paths],
                "queries": dict.fromkeys(targets, []),
            }), encoding="utf-8")
            outcome = subprocess.run(
                argv, capture_output=True, text=True, timeout=60, check=False,
                env={
                    **env,
                    "SKARMORY_PHASE03_EXTERNAL_REQUEST": str(request),
                    "SKARMORY_PHASE03_EXTERNAL_RESPONSE": str(response),
                },
            )
            if not passed_exact_test(outcome, EXTERNAL_TEST):
                reports.append((outcome, fixtures, None))
                raise ValueError("the named native dependency metadata test failed")
            report = json.loads(response.read_text(encoding="utf-8"))
        reports.append((outcome, fixtures, report))
        return report

    def search_dirs(projects):
        if len(projects) != 1 and key != PROJECT_VENV_NESTED:
            raise ValueError("the original case must select exactly one project")
        return [Path(root) for root in build(projects[0], sys.path, [])["roots"]]

    class Index:
        def __init__(self, paths):
            targets = ["fakelib.HTMLRenderer"]
            if key == EXTERNAL_INDEX:
                targets.extend(["aliased.Renderer", "cyclic.Loop", "not_installed.Thing"])
            elif key == PROJECT_VENV_SYMLINK:
                targets = ["symlink_contract.Hooks"]
            elif key == PROJECT_VENV_AUTHORITY:
                targets = [
                    "skylos_venv_contract_lib.hooks.Hooks",
                    "skylos_venv_contract_lib.missing.Missing",
                ]
            self.classes = build(None, paths, targets)["classes"]

        def defining_class(self, target, member):
            return (self.classes[target] or {}).get(member)

        def mro_members(self, target):
            return self.classes[target]

    _, function = key.split("::", 1)
    function = function.split("[", 1)[0]
    original = source[function]
    previous_trace = sys.gettrace()
    failure = None
    try:
        with pytest.MonkeyPatch.context() as monkeypatch:
            with patch.dict(original.__globals__, {
                "default_search_dirs": search_dirs, "ExternalClassIndex": Index,
            }):
                sys.settrace(trace)
                values = {
                    "tmp_path": fixture,
                    "monkeypatch": monkeypatch,
                    **_pytest_case_arguments(source, function, key),
                }
                parameters = original.__code__.co_varnames[:original.__code__.co_argcount]
                original(*(values[name] for name in parameters))
    except (AssertionError, ValueError, OSError) as error:
        failure = str(error)
    finally:
        sys.settrace(previous_trace)
    if not reports:
        raise ValueError("the original dependency fixture did not use native metadata")
    expected_uses = 3 if key == EXTERNAL_INSIDE else (
        2 if key in {PROJECT_VENV_SYMLINK, PROJECT_VENV_AUTHORITY} else 1
    )
    if not failure and len(reports) != expected_uses:
        raise ValueError("the original dependency fixture must use the expected native metadata operations")
    outcome, fixtures, _report = reports[-1]
    return outcome, fixtures, {
        "metadata": [report for _, _, report in reports], "assertion_error": failure,
    }


def _pytest_case_arguments(source, function_name, case_id):
    suffix = case_id.partition("[")[2].removesuffix("]")
    if not suffix:
        return {}
    tree = ast.parse(Path(source["__file__"]).read_bytes())
    function = next(
        node for node in tree.body
        if isinstance(node, (ast.FunctionDef, ast.AsyncFunctionDef)) and node.name == function_name
    )
    for decorator in function.decorator_list:
        if not isinstance(decorator, ast.Call) or ast.unparse(decorator.func) != "pytest.mark.parametrize":
            continue
        names = ast.literal_eval(decorator.args[0])
        names = (names,) if isinstance(names, str) else tuple(names)
        choices = ast.literal_eval(decorator.args[1])
        if names == ("environments", "chosen"):
            match = re.fullmatch(r"environments(\d+)-(.+)", suffix)
            if match is None:
                raise ValueError(f"cannot select the pinned project environment parameter: {case_id}")
            row = choices[int(match.group(1))]
            if row[1] != match.group(2):
                raise ValueError(f"project environment parameter ID changed: {case_id}")
            return dict(zip(names, row, strict=True))
        if len(names) == 1:
            for choice in choices:
                if choice == suffix:
                    return {names[0]: choice}
        raise ValueError(f"cannot bind the pinned parameter values for {case_id}")
    raise ValueError(f"parameterized candidate has no matching pinned parameters: {case_id}")


def replay_module_loader(key, source, fixture, argv, env, trace):
    """Run the pinned loader assertions against observations from the Rust graph."""
    import pytest

    stages = []

    def run_native(files):
        stage_root = fixture / f"module-loader-{len(stages)}"
        stage_root.mkdir()
        hashes = {}
        for relative, text in files.items():
            path = stage_root / relative
            path.parent.mkdir(parents=True, exist_ok=True)
            content = text.encode("utf-8")
            path.write_bytes(content)
            hashes[relative] = hashlib.sha256(content).hexdigest()
        report_path = fixture / f"module-loader-{len(stages)}.json"
        outcome = subprocess.run(
            argv,
            env={
                **env,
                "SKARMORY_PHASE03_MODULE_LOADER_FIXTURE": str(stage_root),
                "SKARMORY_PHASE03_MODULE_LOADER_REPORT": str(report_path),
            },
            capture_output=True, text=True, timeout=60, check=False,
        )
        if not passed_exact_test(outcome, MODULE_LOADER_TEST):
            stages.append((outcome, hashes, None))
            raise ValueError("the named native module loader test failed")
        observation = json.loads(report_path.read_text(encoding="utf-8"))
        stages.append((outcome, hashes, observation))
        return observation

    def contract(source_text):
        files = {
            "loader.py": source_text,
            "app.py": (
                "from pathlib import Path\n"
                "from loader import load\n"
                "load(Path(__file__).parent / 'plugins' / 'active.py')\n"
            ),
            "plugins/active.py": "class Active:\n    pass\n",
        }
        observation = run_native(files)
        matches = [
            row for row in observation["module_loader_contracts"]
            if row[0] == "loader.load"
        ]
        if not matches:
            return None
        if len(matches) != 1:
            raise ValueError("the native graph must report one strict loader contract")
        return "path", matches[0][2]

    def supplied_arguments(function, args, kwargs):
        function_source = ast.unparse(function.node) + "\n"
        rendered = [ast.unparse(ast.Constant(value)) for value in args]
        rendered.extend(f"{name}={ast.unparse(ast.Constant(value))}" for name, value in kwargs.items())
        files = {
            "loader.py": function_source,
            "app.py": "from loader import load\nload(" + ", ".join(rendered) + ")\n",
        }
        observation = run_native(files)
        matches = [
            row for row in observation["direct_argument_audit"]
            if row[0] == "loader.load"
        ]
        if len(matches) != 1:
            raise ValueError("the native graph must audit one direct loader call")
        _, bound, values = matches[0]
        if not bound:
            return None
        result = {}
        for name, description in values.items():
            if description.startswith("text:"):
                result[name] = description.removeprefix("text:")
            elif description.startswith("path:"):
                result[name] = Path(description.removeprefix("path:"))
            else:
                raise ValueError(f"unsupported pinned loader argument value: {description!r}")
        return result

    class NativeModuleExecutionProof:
        def __init__(self, report):
            self.report = report
            self.index = SimpleNamespace(total_steps=0, contexts=lambda: iter(()))
            self.loaded = set()

        def collect(self, keys):
            if keys != {"app.discover"} or self.index.total_steps <= 1_000_000:
                raise ValueError("the pinned targeted loader query must retain its exhausted startup budget")
            if tuple(self.index.contexts()):
                raise ValueError("the pinned targeted loader query must not replay startup contexts")
            root = Path(self.report.project_root).resolve()
            files = {}
            for module_path, module in self.report.index.modules.items():
                path = Path(module_path).resolve()
                relative = path.relative_to(root).as_posix()
                files[relative] = ast.unparse(module.tree) + "\n"
            app = files.get("app.py")
            if app is None or "def discover" not in app:
                raise ValueError("the pinned targeted loader fixture must retain app.discover")
            files["app.py"] = app + "\ndiscover()\n"
            native_root = fixture / f"module-loader-{len(stages)}"
            observation = run_native(files)
            public = observation
            if public["coverage"]["status"] != "complete":
                raise ValueError("the targeted loader scan must report complete coverage")
            if public["selected_paths"] != ["app.py", "loader.py", "plugins/active.py"]:
                raise ValueError("the targeted loader scan changed its selected source scope")
            targets = {
                (caller, path)
                for caller, path in public.get("module_loader_targets", ())
            }
            if targets != {("app.discover", "plugins/active.py")}:
                raise ValueError(f"the targeted loader query selected unexpected files: {targets}")
            self.loaded = {
                (root / path).resolve()
                for caller, path in targets if caller == "app.discover"
            }

    function_name = key.split("::", 1)[1].split("[", 1)[0]
    original = source[function_name]
    previous_trace = sys.gettrace()
    failure = None
    try:
        with pytest.MonkeyPatch.context() as monkeypatch:
            with patch.dict(original.__globals__, {
                "_contract": contract,
                "_supplied_arguments": supplied_arguments,
                "ModuleExecutionProof": NativeModuleExecutionProof,
            }):
                sys.settrace(trace)
                values = _pytest_case_arguments(source, function_name, key)
                parameters = original.__code__.co_varnames[:original.__code__.co_argcount]
                if function_name == "test_targeted_loader_query_is_not_starved_by_previous_startup_work":
                    values.update(tmp_path=fixture, monkeypatch=monkeypatch)
                original(*(values[name] for name in parameters))
    except (AssertionError, ValueError, OSError) as error:
        failure = str(error)
    finally:
        sys.settrace(previous_trace)
    if not stages:
        raise ValueError(f"the pinned module loader assertion did not call the native graph: {failure}")
    outcome, hashes, observation = stages[-1]
    return outcome, hashes, {
        "module_loader": observation,
        "native_replays": len(stages),
        "assertion_error": failure,
    }


def replay_lazy_export_guard(key, source, fixture, argv, env, trace):
    function, arguments, _, _ = LAZY_CASES[key]
    original = source[function]
    app_path = fixture / "app.py"
    shadow_path = fixture / "importlib.py"
    control_path = fixture / "lazy-table-control.py"
    report_path = fixture / "lazy-export-report.json"
    shadowed = function == LAZY_SHADOW_FUNCTION
    table_rejected = function in {LAZY_TABLE_MUTATION_FUNCTION, LAZY_TABLE_PARENT_FUNCTION}
    expected_complete = not (shadowed or table_rejected)
    parsed = None
    stage = None
    report = None

    def capture_parse(text):
        nonlocal parsed
        if parsed is not None or not isinstance(text, str):
            raise ValueError("the original proof must parse one Python source string")
        parsed = ast.parse(text)
        app_path.write_bytes(text.encode("utf-8"))
        if table_rejected:
            if function == LAZY_TABLE_MUTATION_FUNCTION:
                old, new = f"\n{arguments[0]}\n", "\n"
            else:
                old, new = "__import__(module)", "__import__(module, fromlist=[attr])"
            if text.count(old) != 1:
                raise ValueError("the original table fixture must contain its one expected defect")
            control_path.write_bytes(text.replace(old, new, 1).encode("utf-8"))
        return parsed

    def prove(tree, filename):
        nonlocal stage, report
        if (stage is not None or parsed is None or tree is not parsed
                or Path(filename) != app_path or shadow_path.is_file() != shadowed):
            raise ValueError("the original proof must use its staged source and provider fixture")
        inputs = [app_path]
        if shadowed:
            inputs.append(shadow_path)
        if table_rejected:
            inputs.append(control_path)
        fixtures = {path.name: hashlib.sha256(path.read_bytes()).hexdigest() for path in inputs}
        outcome = subprocess.run(
            argv, capture_output=True, text=True, timeout=60, check=False,
            env={
                **env,
                "SKARMORY_PHASE03_LAZY_EXPORT_FIXTURE": str(app_path),
                "SKARMORY_PHASE03_LAZY_EXPORT_REPORT": str(report_path),
            },
        )
        stage = outcome, fixtures
        if not passed_exact_test(outcome, LAZY_TEST):
            raise ValueError("the named native lazy export guard test failed")
        report = json.loads(report_path.read_text(encoding="utf-8"))
        if (not isinstance(report, dict) or not isinstance(report.get("exports"), dict)
                or report.get("complete") is not expected_complete
                or report.get("unresolved") is not (shadowed or table_rejected)):
            raise ValueError("native analysis must prove the target or report the unproven lookup")
        return report["exports"]

    previous_trace = sys.gettrace()
    failure = None
    try:
        with patch.dict(original.__globals__, {
            "ast": SimpleNamespace(parse=capture_parse), "proven_lazy_exports": prove,
        }):
            sys.settrace(trace)
            original(fixture, *arguments)
    except (AssertionError, ValueError, OSError) as error:
        failure = str(error)
    finally:
        sys.settrace(previous_trace)
    if stage is None:
        raise ValueError("the original lazy export proof did not invoke native analysis")
    outcome, fixtures = stage
    return outcome, fixtures, {"lazy_exports": report, "assertion_error": failure}


def replay_deprecation_facts(key, source, fixture, argv, env, trace):
    original = source[DEPRECATION_CASES[key][0]]
    snapshots = []
    project = fixture / "project"
    project.mkdir()
    report_path = fixture / "deprecation-report.json"

    def native_facts(filename):
        shadow_expected = key == DEPRECATION_SHADOW and len(snapshots) == 1
        if len(snapshots) >= (2 if key == DEPRECATION_SHADOW else 1):
            raise ValueError("the original test performed an extra deprecation lookup")
        source_path = project / "app.py"
        shadow_path = project / "warnings.py"
        if (Path(filename).resolve() != source_path or not source_path.is_file()
                or shadow_path.is_file() != shadow_expected):
            raise ValueError("the original deprecation lookup must use the staged project sources")
        files = sorted(project.glob("*.py"))
        fixtures = {path.name: hashlib.sha256(path.read_bytes()).hexdigest() for path in files}
        if snapshots and snapshots[0][1]["app.py"] != fixtures["app.py"]:
            raise ValueError("the provider shadow control must keep the original application bytes")
        report_path.unlink(missing_ok=True)
        outcome = subprocess.run(
            argv, capture_output=True, text=True, timeout=60, check=False,
            env={
                **env,
                "SKARMORY_PHASE03_DEPRECATION_FIXTURE": str(project),
                "SKARMORY_PHASE03_DEPRECATION_REPORT": str(report_path),
            },
        )
        snapshots.append((outcome, fixtures, None))
        if not passed_exact_test(outcome, DEPRECATION_TEST):
            raise ValueError("the named native deprecation facts test failed")
        report = json.loads(report_path.read_text(encoding="utf-8"))
        snapshots[-1] = outcome, fixtures, report
        if report["cache"] != {"hits": int(shadow_expected), "misses": 1,
                             "writes": 1, "write_failures": 0}:
            raise ValueError("native analysis did not reuse the application facts with the new provider")
        # The pinned assertions use only the function component of the facts.
        return None, frozenset(map(tuple, report["functions"]))

    previous_trace = sys.gettrace()
    failure = None
    try:
        with patch.dict(original.__globals__, {"deprecation_facts": native_facts}):
            sys.settrace(trace)
            original(project)
    except (AssertionError, ValueError, OSError) as error:
        failure = str(error)
    finally:
        sys.settrace(previous_trace)
    if not snapshots:
        raise ValueError("the original deprecation proof did not invoke native analysis")
    outcome, fixtures, _ = snapshots[-1]
    return outcome, fixtures, {
        "snapshots": [{"fixture_sha256": hashes, "report": report} for _, hashes, report in snapshots],
        "assertion_error": failure,
    }


def click_dead_code_test(original):
    """Keep the original dead-code assertions and their source locations."""
    filename = original.__code__.co_filename
    tree = ast.parse(Path(filename).read_bytes(), filename=filename)
    [test] = [node for node in tree.body
              if isinstance(node, ast.FunctionDef) and node.name == CLICK_FUNCTION]
    assertions = {f"{TRUTH_SOURCE}:{node.lineno}": node
                  for node in test.body if isinstance(node, ast.Assert)}
    if assertions.keys() != {*CLICK_ASSERTIONS, CLICK_OMITTED}:
        raise ValueError("the pinned Click test changed its assertion locations")
    combined = assertions[CLICK_OMITTED]
    [expected] = ast.parse('assert not result.get("analysis_errors")').body
    if ast.dump(combined) != ast.dump(expected):
        raise ValueError("the pinned combined-analysis assertion changed")
    # The combined no-errors assertion also requires danger, secrets and
    # general quality analysis, which are outside the Phase 0.3 profile.
    test.body.remove(combined)
    namespace = {}
    unit = ast.Module(body=[test], type_ignores=[])
    exec(compile(unit, filename, "exec", optimize=0), original.__globals__, namespace)
    return namespace[CLICK_FUNCTION]


def replay_click_dead_code(source, fixture, argv, env, trace):
    original = source[CLICK_FUNCTION]
    test = click_dead_code_test(original)
    input_path = fixture / "app.py"
    report_path = fixture / "click-dead-code.json"
    scanned = []

    class Analyzer:
        def analyze(self, path, **options):
            if Path(path) != fixture or options != {
                "thr": 0, "grep_verify": False, "enable_danger": True,
                "enable_secrets": True, "enable_quality": True,
            }:
                raise ValueError("the original Click fixture must request the reviewed combined scan")
            if hashlib.sha256(input_path.read_bytes()).hexdigest() != CLICK_FIXTURE_SHA256:
                raise ValueError("the original Click fixture changed")
            outcome = subprocess.run(argv, env={
                **env,
                "SKARMORY_PHASE03_CLICK_CONTROL_FIXTURE": str(input_path),
                "SKARMORY_PHASE03_CLICK_CONTROL_REPORT": str(report_path),
            }, capture_output=True, text=True, timeout=60, check=False)
            report = json.loads(report_path.read_bytes()) if report_path.is_file() else None
            scanned.append((outcome, report, options))
            if not passed_exact_test(outcome, CLICK_CONTROL):
                raise ValueError("the named native Click control failed")
            if (report is None or report["complete"] is not True
                    or report["entry_declarations"] != ["possible"]
                    or report["entry_called"] is not False):
                raise ValueError("Click requires a declaration and complete coverage of its dormant call")
            # Project the declaration into the legacy heuristic field.
            self.defs = {"app.entry": SimpleNamespace(
                name="app.entry", heuristic_refs={"framework_root": 1.0},
            )}
            return json.dumps({
                "unused_functions": [{"full_name": name} for name in report["unused"]],
            })

    previous_trace = sys.gettrace()
    failure = None
    try:
        with patch.dict(original.__globals__, {"Skylos": Analyzer}):
            sys.settrace(trace)
            test(fixture)
    except (AssertionError, ValueError, OSError) as error:
        failure = str(error)
    finally:
        sys.settrace(previous_trace)
    if len(scanned) != 1:
        raise ValueError(f"the pinned Click test did not analyze its original fixture exactly once: {failure}")
    outcome, report, options = scanned[0]
    fixtures = {input_path.name: hashlib.sha256(input_path.read_bytes()).hexdigest()}
    if fixtures[input_path.name] != CLICK_FIXTURE_SHA256 or CLICK_OMITTED in trace.completed:
        raise ValueError("the Click port changed the original fixture or ran an omitted assertion")
    return outcome, fixtures, {
        "click_dead_code": report, "original_scan_options": options, "assertion_error": failure,
    }


def replay_exception_control(key, source, fixture, argv, env, reviewed_replacement=False):
    import pytest
    from skylos.deadcode import fastapi_liveness

    class FixtureStaged(Exception):
        pass

    _, function, _, _, _ = EXCEPTION_CONTROLS[key]
    original = source[function]
    input_path = fixture / "app.py"
    report_path = fixture / "exception-control.json"

    def stage(path, **options):
        if Path(path) != fixture or not input_path.is_file():
            raise ValueError("approved exception did not stage the original app.py")
        if options != {"thr": 80, "grep_verify": False} or fastapi_liveness._MAX_ANALYSIS_STEPS != 200:
            raise ValueError("the original FastAPI fixture must set the reviewed analysis-step limit")
        raise FixtureStaged

    try:
        with patch.dict(original.__globals__, {"Skylos": lambda: SimpleNamespace(analyze=stage)}):
            with pytest.MonkeyPatch.context() as monkeypatch:
                original(fixture, monkeypatch)
    except FixtureStaged:
        pass
    else:
        raise ValueError("approved exception did not reach the original scan boundary")
    fixture_env = {
        "SKARMORY_PHASE03_FASTAPI_BUDGET_FIXTURE": str(input_path),
        "SKARMORY_PHASE03_FASTAPI_BUDGET_REPORT": str(report_path),
        "SKARMORY_PHASE03_FASTAPI_CALL_LIMIT": "200",
    }
    fixtures = {input_path.name: hashlib.sha256(input_path.read_bytes()).hexdigest()}
    outcome = subprocess.run(argv, env={**env, **fixture_env}, capture_output=True,
                             text=True, timeout=60, check=False)
    observations = json.loads(report_path.read_text(encoding="utf-8")) if report_path.is_file() else None
    details = {"exception_control": observations}
    if reviewed_replacement:
        report_path.unlink(missing_ok=True)
        sufficient = subprocess.run(
            argv, env={**env, **fixture_env, "SKARMORY_PHASE03_FASTAPI_CALL_LIMIT": "100000"},
            capture_output=True, text=True, timeout=60, check=False,
        )
        if not passed_exact_test(sufficient, BUDGET_TEST) or not report_path.is_file():
            raise ValueError("the same fixture did not pass the sufficient-budget native control")
        details["sufficient_control"] = {
            "returncode": sufficient.returncode,
            "stdout": sufficient.stdout,
            "observation": json.loads(report_path.read_bytes()),
        }
    return outcome, fixtures, details


def replay_configured_entrypoint(source, fixture, argv, env, trace):
    suite = source[ENTRYPOINT_SUITE]
    original = getattr(suite, ENTRYPOINT_FUNCTION)
    stage = None
    suppression = None
    project = fixture / "project"
    report_path = fixture / "entrypoint-report.json"

    def apply(analyzer, definition, _test_visitor, _framework_visitor, config):
        nonlocal stage, suppression
        if stage is not None or definition.type != "class":
            raise ValueError("the pinned penalty case must select one class")
        path = definition.filename.relative_to(analyzer._project_root)
        [qualified_base] = definition.base_classes
        provider, base = qualified_base.rsplit(".", 1)
        parts = (*path.with_suffix("").parts, definition.simple_name, provider, base)
        if (path.suffix != ".py" or not all(part.isidentifier() for part in parts)
                or definition.name != ".".join(parts[:-2])):
            raise ValueError("the pinned class must have a source path and a qualified base")
        [selector] = config["dead_code"]["entrypoints"]
        if set(selector) != {"type", "name", "path", "base_classes", "reason"}:
            raise ValueError("unexpected selector fields in the pinned penalty case")
        definition_path = project / path
        definition_path.parent.mkdir(parents=True)
        definition_path.write_text(
            f"import {provider}\nclass {definition.simple_name}({qualified_base}): pass\n",
            encoding="utf-8",
        )
        (project / f"{provider}.py").write_text(f"class {base}: pass\n", encoding="utf-8")
        config_path = project / "pyproject.toml"
        config_path.write_text(
            "[[tool.skylos.dead_code.entrypoints]]\n"
            + "".join(f"{key} = {json.dumps(value)}\n" for key, value in selector.items()),
            encoding="utf-8",
        )
        fixtures = {
            path.relative_to(project).as_posix(): hashlib.sha256(path.read_bytes()).hexdigest()
            for path in sorted(project.rglob("*")) if path.is_file()
        }
        outcome = subprocess.run(
            argv, capture_output=True, text=True, timeout=60, check=False,
            env={
                **env,
                "SKARMORY_PHASE03_ENTRYPOINT_FIXTURE": str(project),
                "SKARMORY_PHASE03_ENTRYPOINT_REPORT": str(report_path),
            },
        )
        stage = outcome, fixtures
        if not passed_exact_test(outcome, ENTRYPOINT_TEST):
            raise ValueError("the named native entrypoint test failed")
        report = json.loads(report_path.read_text(encoding="utf-8"))
        if report["coverage"]["status"] != "complete":
            raise ValueError("the staged class selection requires complete native analysis")
        [suppression] = [
            edge["suppression"]
            for symbol in report["dead_code_evidence"]["symbols"]
            if symbol["qualified_name"] == definition.name and symbol["file"] == path.as_posix()
            for edge in symbol["evidence"]
            if edge["kind"] == "configured_entrypoint" and "suppression" in edge
        ]
        definition.confidence = suppression["confidence"]
        definition.skip_reason = suppression["reason"]
        definition.suppression_code = suppression["suppression_code"]

    previous_trace = sys.gettrace()
    failure = None
    try:
        with patch.dict(original.__wrapped__.__globals__, {"apply_penalties": apply}):
            sys.settrace(trace)
            original(
                suite(),
                mock_definition=source["mock_definition"].__wrapped__(),
                mock_test_aware_visitor=source["mock_test_aware_visitor"].__wrapped__(),
                mock_framework_aware_visitor=source["mock_framework_aware_visitor"].__wrapped__(),
            )
    except (AssertionError, ValueError, OSError) as error:
        failure = str(error)
    finally:
        sys.settrace(previous_trace)
    if stage is None:
        raise ValueError("the original penalty case did not invoke native analysis")
    outcome, fixtures = stage
    return outcome, fixtures, {"entrypoint_suppression": suppression, "assertion_error": failure}


def replay_wildcard_index(source, fixture, argv, env, trace):
    import pytest
    from skylos.deadcode import wildcard_provider_imports

    outcome = None

    def native_reads(definitions, report):
        nonlocal outcome
        if outcome is not None or definitions or not report.complete:
            raise ValueError("The pinned wildcard fixture changed its index admission contract")
        parsed = report.index.modules
        if set(parsed) != {Path("loads.py")}:
            raise ValueError("The pinned no-star index fixture changed its module")
        (fixture / "loads.py").write_text(ast.unparse(parsed[Path("loads.py")].tree) + "\n", encoding="utf-8")
        (fixture / "provider.py").write_text("VALUE = 1\n", encoding="utf-8")
        outcome = subprocess.run(
            argv, env={**env, "SKARMORY_PHASE03_WILDCARD_FIXTURE": str(fixture)},
            capture_output=True, text=True, timeout=60, check=False,
        )
        if not passed_exact_test(outcome, WILDCARD_INDEX_TEST):
            raise ValueError("The native wildcard index admission test failed")
        return set()

    previous_trace = sys.gettrace()
    failure = None
    try:
        with pytest.MonkeyPatch.context() as monkeypatch:
            monkeypatch.setattr(wildcard_provider_imports, "wildcard_provider_import_reads", native_reads)
            sys.settrace(trace)
            source[WILDCARD_NO_STAR](monkeypatch)
    except (AssertionError, ValueError, OSError) as error:
        failure = str(error)
    finally:
        sys.settrace(previous_trace)
    if outcome is None:
        raise ValueError(f"The pinned wildcard fixture did not call the native port: {failure}")
    hashes = {path.name: hashlib.sha256(path.read_bytes()).hexdigest() for path in sorted(fixture.iterdir())}
    return outcome, hashes, {"assertion_error": failure}


def replay_wildcard_factory(key, source, fixture, argv, env, trace):
    from skylos.deadcode import wildcard_provider_imports

    original = source[WILDCARD_FACTORY_FUNCTION]
    [parameters] = original.pytestmark
    if parameters.name != "parametrize" or tuple(parameters.args[1]) != _WILDCARD_FACTORY_PARAMETERS:
        raise ValueError("The frozen wildcard caller variants changed")
    body, arguments, dead, live = WILDCARD_FACTORY_CASES[key]
    outcome = None
    proof = None
    hashes = {}

    def native_reads(definitions, report):
        nonlocal outcome, proof
        if outcome is not None or not report.complete or set(definitions) != {
            "provider.config", "consumer.Factory.create_store",
        }:
            raise ValueError("The pinned factory fixture changed its binding contract")
        caller = sys._getframe(1).f_locals
        modules = report.index.modules
        if set(modules) != {Path("consumer.py"), Path("provider.py")} or (
            ast.dump(ast.parse(caller["source"])) != ast.dump(modules[Path("consumer.py")].tree)
        ):
            raise ValueError("The pinned factory fixture changed its original consumer source")
        provider = definitions["provider.config"]
        if (provider.filename, provider.line, provider.type) != (Path("provider.py"), 1, "import"):
            raise ValueError("The pinned factory fixture changed the expected provider import")
        retained = report.proven_reachable_keys == {"consumer.run"} and not report.unreachable_keys
        if retained == dead:
            raise ValueError("The pinned factory fixture changed its caller reachability")
        files = {
            "provider.py": ast.unparse(modules[Path("provider.py")].tree) + "\n",
            "consumer.py": caller["source"],
            "config.py": "VALUE = 'json'\n",
            "app.py": ("from consumer import run\nrun(" + ("0" if arguments else "") + ")\n") if retained else "",
        }
        for name, text in files.items():
            content = text.encode("utf-8")
            (fixture / name).write_bytes(content)
            hashes[name] = hashlib.sha256(content).hexdigest()
        outcome = subprocess.run(
            argv, env={**env, "SKARMORY_PHASE03_WILDCARD_FIXTURE": str(fixture)},
            capture_output=True, text=True, timeout=60, check=False,
        )
        if not passed_exact_test(outcome, WILDCARD_FACTORY_TEST):
            raise ValueError("The native wildcard caller test failed")
        proof = json.loads((fixture / "native-wildcard.json").read_text(encoding="utf-8"))
        if proof["caller_reached"] is not retained:
            raise ValueError("The native caller reachability differs from the frozen index")
        issues = proof["issues"]
        permitted_issue = None
        if arguments or body.startswith("Factory=other"):
            permitted_issue = "unresolved_call"
        elif body == "return (Factory.create_store() for _ in [])":
            permitted_issue = "unresolved_generator_execution"
        if any(row["kind"] != permitted_issue or row["path"] != "consumer.py" for row in issues):
            raise ValueError(f"The native caller fixture has unexpected analysis issues: {issues}")
        return {row[0] for row in proof["provider_reads"]}

    previous_trace = sys.gettrace()
    failure = None
    try:
        with patch.object(wildcard_provider_imports, "wildcard_provider_import_reads", native_reads):
            sys.settrace(trace)
            original(body, arguments, dead, live)
    except (AssertionError, ValueError, OSError) as error:
        failure = str(error)
    finally:
        sys.settrace(previous_trace)
    if outcome is None:
        raise ValueError(f"The pinned factory fixture did not call the native port: {failure}")
    return outcome, hashes, {"assertion_error": failure, "wildcard_binding": proof}


def replay_bom(source, fixture, argv, env, trace):
    import codecs

    original = source[BOM_FUNCTION]
    output = fixture / "decoded.json"
    outcome = None
    hashes = {}

    def load(path, mode):
        nonlocal outcome
        raw = path.read_bytes()
        if outcome is not None or path != fixture / "mod.py" or not raw.startswith(codecs.BOM_UTF8):
            raise ValueError("The pinned BOM fixture did not provide its original encoded source")
        if mode != source["MODE_STRICT"]:
            raise ValueError("The pinned BOM fixture changed its strict parse mode")
        hashes[path.name] = hashlib.sha256(raw).hexdigest()
        outcome = subprocess.run(
            argv, env={**env, "SKARMORY_BOM_INPUT": str(path), "SKARMORY_BOM_OUTPUT": str(output)},
            capture_output=True, text=True, timeout=60, check=False,
        )
        if not passed_exact_test(outcome, BOM_TEST):
            raise ValueError("Native BOM admission and cache replay failed")
        return json.loads(output.read_text(encoding="utf-8")), True

    previous_trace = sys.gettrace()
    failure = None
    try:
        with patch.dict(original.__globals__, {"load_python_module": load}):
            sys.settrace(trace)
            original(fixture)
    except (AssertionError, ValueError, OSError) as error:
        failure = str(error)
    finally:
        sys.settrace(previous_trace)
    if outcome is None:
        raise ValueError(f"The pinned BOM fixture did not call the native port: {failure}")
    return outcome, hashes, {"assertion_error": failure}


def engine_case(args, key, case, env, trace=None):
    if key == IMPORT_ROOT_CASE:
        source_file = IMPORT_ROOT_SOURCE
        assertions = IMPORT_ROOT_ASSERTIONS
        prerequisites = IMPORT_ROOT_PREREQUISITES
        test = "phase02::analysis::tests::pinned_fastapi_import_roots"
    elif key == CASE:
        source_file, assertions, prerequisites, test = SOURCE, ASSERTIONS, PREREQUISITES, TEST
    elif key == BOM_CASE:
        source_file, assertions, prerequisites, test = BOM_SOURCE, BOM_ASSERTIONS, [BOM_PROOF], BOM_TEST
    elif key in CORE_DISCOVERY_CASES:
        assertions, prerequisites = CORE_DISCOVERY_CASES[key]
        source_file, test = CORE_DISCOVERY_SOURCE, CORE_DISCOVERY_TEST
    elif key in MODULE_GRAPH_CASES:
        source_file, assertions, prerequisites, test = (
            MODULE_GRAPH_SOURCE, MODULE_GRAPH_CASES[key], [MODULE_GRAPH_PROOF], MODULE_GRAPH_TEST,
        )
    elif key in SOURCE_ADMISSION_CASES:
        assertions, omitted, test, proof = SOURCE_ADMISSION_CASES[key]
        source_file, prerequisites = SOURCE_ADMISSION_SOURCE, [proof]
        if case["omitted_assertions"] != omitted:
            raise ValueError(f"{key}: source admission omissions differ from the reviewed scope")
    elif key == CONFIDENCE_CASE:
        source_file, assertions, prerequisites, test = (
            CONFIDENCE_SOURCE, CONFIDENCE_ASSERTIONS, [CONFIDENCE_PROOF], CONFIDENCE_TEST,
        )
    elif key in UNCERTAINTY_CASES:
        source_file, assertions, prerequisites, test = (
            UNCERTAINTY_SOURCE, UNCERTAINTY_CASES[key], [UNCERTAINTY_PROOF], UNCERTAINTY_TEST,
        )
    elif (core_assertions := core_reachability_assertions(key)) is not None:
        source_file, assertions, prerequisites, test = (
            CORE_REACHABILITY_SOURCE, core_assertions, [CORE_REACHABILITY_PROOF], core_reachability_test(key),
        )
    elif key in INCLUDE_CASES:
        assertions, prerequisites = INCLUDE_CASES[key]
        source_file, test = INCLUDE_SOURCE, INCLUDE_TEST
    elif key in TRUTH_CASES:
        source_file, assertions, prerequisites, test = (
            TRUTH_SOURCE, TRUTH_ASSERTIONS[TRUTH_CASES[key][0]], TRUTH_PREREQUISITES, TRUTH_TEST,
        )
    elif key == BUDGET_CASE:
        source_file, assertions, prerequisites, test = (
            BUDGET_SOURCE, BUDGET_ASSERTIONS, BUDGET_PREREQUISITES, BUDGET_TEST,
        )
    elif key == CLICK_CASE:
        source_file, assertions, prerequisites, test = (
            TRUTH_SOURCE, CLICK_ASSERTIONS, CLICK_PREREQUISITES, CLICK_CONTROL,
        )
        if case["omitted_assertions"] != [CLICK_OMITTED]:
            raise ValueError(f"{key}: Click port must omit exactly the combined-analysis assertion")
    elif key in EXTERNAL_CASES:
        source_file, assertions, prerequisites = EXTERNAL_CASES[key]
        test = EXTERNAL_TEST
    elif key in MODULE_LOADER_CASES:
        source_file, assertions, prerequisites, test = (
            MODULE_LOADER_SOURCE, MODULE_LOADER_CASES[key], MODULE_LOADER_PREREQUISITES,
            MODULE_LOADER_TEST,
        )
    elif key in LAZY_CASES:
        _, _, line, prerequisites = LAZY_CASES[key]
        source_file, assertions, test = LAZY_SOURCE, [f"{LAZY_SOURCE}:{line}"], LAZY_TEST
        prerequisites = [*prerequisites, "native-lazy-export-proof"]
    elif key in DEPRECATION_CASES:
        _, lines, fixture = DEPRECATION_CASES[key]
        source_file, test = DEPRECATION_SOURCE, DEPRECATION_TEST
        assertions = [f"{source_file}:{line}" for line in lines]
        prerequisites = [f"{source_file}:{fixture}", "native-deprecation-facts"]
    elif key == ENTRYPOINT_CASE:
        source_file, assertions, prerequisites, test = (
            ENTRYPOINT_SOURCE, ENTRYPOINT_ASSERTIONS, [], ENTRYPOINT_TEST,
        )
    elif key == WILDCARD_INDEX_CASE:
        source_file, assertions, prerequisites, test = (
            WILDCARD_SOURCE, WILDCARD_INDEX_ASSERTIONS, WILDCARD_INDEX_PREREQUISITES, WILDCARD_INDEX_TEST,
        )
    elif key in WILDCARD_FACTORY_CASES:
        source_file, assertions, prerequisites, test = (
            WILDCARD_SOURCE, WILDCARD_FACTORY_ASSERTIONS, WILDCARD_FACTORY_PREREQUISITES, WILDCARD_FACTORY_TEST,
        )
    elif key in REGISTRY_CASES:
        _, _, assertions = REGISTRY_CASES[key]
        source_file, prerequisites, test = REGISTRY_SOURCE, [REGISTRY_INPUTS, REGISTRY_PROOF], REGISTRY_TEST
    elif key in TYPE_ENGINE_CASES:
        source_file, _, _, assertions, inputs = TYPE_ENGINE_CASES[key]
        prerequisites, test = [inputs, TYPE_PROOF], REGISTRY_TEST
    elif key in TYPE_PARAMETER_CASES:
        assertions, _ = TYPE_PARAMETER_CASES[key]
        source_file, prerequisites, test = TYPE_PARAMETER_SOURCE, [TYPE_PARAMETER_PROOF], TYPE_PARAMETER_TEST
    elif key in DISPATCH_ENGINE_CASES:
        _, _, assertions = DISPATCH_ENGINE_CASES[key]
        source_file, prerequisites, test = key.split("::", 1)[0], [DISPATCH_ENGINE_PROOF], DISPATCH_ENGINE_TEST
    elif public_api_engine_case(key, case):
        source_file = key.split("::", 1)[0]
        assertions = case["assertions"]
        prerequisites = [PUBLIC_API_ENGINE_PROOF]
        test = PUBLIC_API_ENGINE_TEST
    elif class_engine_case(key, case):
        source_file, assertions, prerequisites, test = (
            key.split("::", 1)[0], case["assertions"], [CLASS_BINDING_PROOF], CLASS_BINDING_TEST,
        )
    elif key in EXCEPTION_CONTROLS:
        source_file, _, test, assertions, prerequisites = EXCEPTION_CONTROLS[key]
    else:
        raise ValueError(f"missing native engine port for {key}")
    if (case["source"], case["assertions"], case["prerequisites"]) != (
        source_file, assertions, prerequisites,
    ):
        raise ValueError(f"{key}: engine port must cover the reviewed assertion and fixture mapping")
    sys.path.insert(0, str(args.upstream))
    if key not in CORE_DISCOVERY_CASES:
        sys.modules["skylos_fast"] = None
    source = runpy.run_path(str(args.upstream / source_file))
    if trace is not None:
        trace.pending.clear()
        trace.completed.clear()
    argv = [
        str(args.artifact), "--ignored", "--exact", test, "--test-threads=1",
        "--format", "pretty", "--color", "never",
    ]
    with TemporaryDirectory(prefix="skarmory-pinned-engine-") as workspace:
        fixture = Path(workspace).resolve()
        details = {}
        if key in MODULE_LOADER_CASES:
            outcome, fixtures, details = replay_module_loader(key, source, fixture, argv, env, trace)
        elif key == BOM_CASE:
            outcome, fixtures, details = replay_bom(source, fixture, argv, env, trace)
        elif key in CORE_DISCOVERY_CASES:
            outcome, fixtures, details = replay_core_discovery(key, source, fixture, argv, env, trace)
        elif key in MODULE_GRAPH_CASES:
            outcome, fixtures, details = replay_module_graph(key, source, fixture, argv, env, trace)
        elif key in SOURCE_ADMISSION_CASES:
            outcome, fixtures, details = replay_source_admission(key, source, fixture, argv, env, trace)
        elif key == CONFIDENCE_CASE:
            outcome, fixtures, details = replay_confidence_threshold(source, fixture, argv, env, trace)
        elif key in UNCERTAINTY_CASES:
            outcome, fixtures, details = replay_uncertainty(key, source, fixture, argv, env, trace)
        elif core_reachability_assertions(key) is not None:
            outcome, fixtures, details = replay_core_engine(key, source, fixture, argv, env, trace)
        elif key in INCLUDE_CASES:
            outcome, fixtures, details = replay_include_graph(key, source, fixture, argv, env, trace)
        elif key in TRUTH_CASES:
            outcome, fixtures, details = replay_truth_chain(key, source, fixture, argv, env, trace)
        elif key == BUDGET_CASE:
            outcome, fixtures, details = replay_initializer_budget(source, fixture, argv, env, trace)
        elif key == CLICK_CASE:
            outcome, fixtures, details = replay_click_dead_code(source, fixture, argv, env, trace)
        elif key in EXTERNAL_CASES:
            outcome, fixtures, details = replay_external_classes(key, source, fixture, argv, env, trace)
        elif key in LAZY_CASES:
            outcome, fixtures, details = replay_lazy_export_guard(key, source, fixture, argv, env, trace)
        elif key in DEPRECATION_CASES:
            outcome, fixtures, details = replay_deprecation_facts(key, source, fixture, argv, env, trace)
        elif key == ENTRYPOINT_CASE:
            outcome, fixtures, details = replay_configured_entrypoint(source, fixture, argv, env, trace)
        elif key == WILDCARD_INDEX_CASE:
            outcome, fixtures, details = replay_wildcard_index(source, fixture, argv, env, trace)
        elif key in WILDCARD_FACTORY_CASES:
            outcome, fixtures, details = replay_wildcard_factory(key, source, fixture, argv, env, trace)
        elif key in REGISTRY_CASES:
            outcome, fixtures, details = replay_registry(key, source, fixture, argv, env, trace)
        elif key in TYPE_ENGINE_CASES:
            outcome, fixtures, details = replay_type_engine(key, source, fixture, argv, env, trace)
        elif key in TYPE_PARAMETER_CASES:
            outcome, fixtures, details = replay_type_parameter_engine(key, source, fixture, argv, env, trace)
        elif key in DISPATCH_ENGINE_CASES:
            outcome, fixtures, details = replay_dispatch_engine(key, source, fixture, argv, env, trace)
        elif public_api_engine_case(key, case):
            outcome, fixtures, details = replay_public_api_engine(
                key, source, fixture, argv, env, trace,
            )
        elif class_engine_case(key, case):
            outcome, fixtures, details = replay_class_engine(key, source, fixture, argv, env, trace)
        elif key in EXCEPTION_CONTROLS:
            outcome, fixtures, details = replay_exception_control(
                key, source, fixture, argv, env, "reviewed_replacement" in case,
            )
        elif key == CASE:
            # Keep the source inputs and the real pytest command from the
            # upstream fixture. Rust generates its own cleanup findings.
            source["_task"](fixture)
            check = source["_passing_tests"](fixture)
            fixture_env = {
                "SKARMORY_PHASE03_CLEANUP_FIXTURE": str(fixture),
                "SKARMORY_PHASE03_CLEANUP_CHECK": check,
            }
        else:
            stage_import_roots(source, fixture)
            fixture_env = {"SKARMORY_PHASE03_IMPORT_ROOT_FIXTURE": str(fixture)}
        if not traced_engine_case(key, case) and key not in EXCEPTION_CONTROLS:
            fixtures = {
                path.relative_to(fixture).as_posix(): hashlib.sha256(path.read_bytes()).hexdigest()
                for path in sorted(fixture.rglob("*")) if path.is_file()
            }
            outcome = subprocess.run(
                argv, env={**env, **fixture_env},
                capture_output=True, text=True, timeout=60, check=False,
            )
    passed = passed_exact_test(outcome, test)
    if traced_engine_case(key, case):
        passed = passed and details["assertion_error"] is None and set(assertions) <= trace.completed
    sys.stdout.write(outcome.stdout)
    sys.stderr.write(outcome.stderr)
    status = "passed" if passed else "failed"
    if key in EXCEPTION_CONTROLS:
        status = "blocked"
    result = {
        "status": status,
        "assertions": assertions if passed and key not in EXCEPTION_CONTROLS else [],
        "prerequisites": {
            prerequisite: "passed" if passed or key == CASE and index == 0 else "blocked"
            for index, prerequisite in enumerate(prerequisites)
        },
        "native_test": {
            "argv": argv,
            **({"check": check} if key == CASE else {}),
            "fixture_sha256": fixtures,
            **details,
            "returncode": outcome.returncode,
            "stdout": outcome.stdout,
            "stderr": outcome.stderr,
        },
    }
    if "reviewed_replacement" in case:
        from phase03_replacement import replacement_evidence

        native = result["native_test"]
        result.update(
            original_candidate_status="blocked",
            original_candidate_assertions=[],
            candidate_failed_assertion=None,
            replacement_evidence={
                "capped": native["exception_control"],
                "sufficient": native["sufficient_control"]["observation"],
            },
        )
        result["assertions"] = replacement_evidence(key, result)
        result["status"] = "passed" if (
            passed and result["assertions"] == case["reviewed_replacement"]["assertions"]
        ) else "blocked"
    return result


def main():
    parser = argparse.ArgumentParser(description="Locate the engine test binary in Cargo JSON output.")
    parser.add_argument("messages", type=Path)
    args = parser.parse_args()
    try:
        with args.messages.open(encoding="utf-8") as messages:
            print(locate_test_artifact(messages, ROOT / "crates/analysis_core/src/lib.rs"))
    except (OSError, ValueError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
