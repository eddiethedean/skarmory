"""Run pinned pytest and benchmark cases against Skylos and candidate artifacts."""

import argparse
import ast
import hashlib
import json
import os
import platform
import subprocess
import sys
from contextlib import ExitStack
from pathlib import Path
from tempfile import TemporaryDirectory
from types import SimpleNamespace

from phase03_cli import (
    CLEANUP_CASES,
    CONTROL_PAIR_CASES,
    METHOD_SOURCE,
    SDK_CLI_PARITY_CASE,
    WORKFLOW_SOURCES,
    CleanupCaseCli,
    GrepParityCli,
    PairedSourceCli,
    WorkflowCaseCli,
)
from phase03_cleanup_execution import CLEANUP_EXECUTION_CASES, CleanupExecutionCli
from phase03_config import (
    CASE as CONFIG_RECOVERY_CASE,
    OMITTED_ASSERTION as CONFIG_OMITTED_ASSERTION,
    PREREQUISITE as CONFIG_RECOVERY_PROOF,
    candidate_options as config_recovery_options,
    candidate_test as config_recovery_test,
    validate_scope as validate_config_recovery_scope,
    verify_recovery as verify_config_recovery,
)
from phase03_dependencies import (
    DECLARATION_CASE,
    DECLARATION_PREREQUISITES,
    UNUSED_DEPENDENCY_PREREQUISITE,
    UNUSED_DEPENDENCY_SOURCES,
    dependency_declarations,
    unused_dependencies,
)
from phase03_engine import (
    CLICK_CASE, CLICK_OMITTED, INCLUDE_SOURCE, engine_case, registered_engine_case, traced_engine_case,
)
from phase03_core_discovery import CASES as DISCOVERY_CASES, VARIANT as DISCOVERY_VARIANT
from phase03_core_package import (
    CASE as FROZEN_PACKAGE_CASE, compare_frozen_package, replay_frozen_package,
)
from phase03_core_smoke import PREFIX as CORE_SMOKE_PREFIX, replay_core_smoke
from phase03_factory import ACTIVE_PROXY_CASE, BOUNDED_FACTORY_CASES, PROXY_CASES, RECEIVER_ESCAPE_CASES
from phase03_factory import METHOD_CASES as FACTORY_METHOD_CASES
from phase03_factory import PREREQUISITE as FACTORY_METHOD_EXECUTION
from phase03_factory import (
    verify_active_proxy, verify_bounded_factory, verify_dormant_proxy, verify_factory_method, verify_receiver_escape,
)
from phase03_framework import framework_report, patch_framework_analysis
from phase03_provider_runtime import (
    PREREQUISITES as PROVIDER_RUNTIME_PREREQUISITES,
    SQLITE_CASE, provider_prerequisite, verify_provider_runtime,
)
from phase03_fastapi import CASES as FASTAPI_CASES
from phase03_fastapi import (
    IMPORT_SCOPE_CASE,
    IMPORT_SCOPE_PREREQUISITES,
    LIVE_ROUTER,
    import_scope_prerequisites,
    import_scope_report,
    prove_live_router,
    verify_wheels,
)
from phase03_framework_corpus import MANIFEST as CORPUS_SOURCE
from phase03_framework_corpus import (
    CLASS_CORPUS, FORWARD_TYPE_CORPUS, class_corpus_evidence, corpus_assertions,
    forward_type_corpus_evidence, framework_cases, score_corpus,
)
from phase03_registry import verify_cache_and_workers
from phase03_qualification_benchmarks import (
    MANIFEST_CASES, MIXED_REGISTRY_CASES, PROTOCOL_FIELD_CASES, TYPE_WRAPPER_CASES, WRAPPER_CASES, BenchmarkWrapper,
    TypeRegistryWrapper, run_manifest_cases,
)
from phase03_qualification_controls import (
    ACCELERATOR_CASE,
    ACCELERATOR_VARIANT,
    EMPTY_SCOPE,
    PACKAGE_CLI_CASES,
    SDK_CONTROL_CASES,
    AcceleratorReplay,
    ControlReplay,
    PackageIdentityCli,
    verify_reference_accelerator,
)
from phase03_qualification_sdk import (
    DOCUMENTATION_SOURCE_PROOF,
    IMPORT_BINDING_CACHE_WORKER,
    MODULE_LOADER_SOURCE,
    MODULE_LOADER_TARGET_OWNERSHIP,
    MODULE_LOADER_FIXTURE_PREREQUISITE,
    PROJECT_VENV_FIXTURE_PREREQUISITE,
    PROJECT_VENV_REPORT_CASE,
    PROJECT_VENV_REPORT_PROOF,
    RETAINED_RECEIVER,
    SDK_SOURCE_ADMISSION,
    STUB_SOURCE,
    STUB_SOURCE_PROOF,
    SYNTAX_ERROR_SOURCES,
    generated_import_fixture_prerequisite,
    module_loader_case_requires_incomplete,
    patch_sdk_analysis,
    qualification_report,
    validate_sdk_scope,
)
from phase03_type_parameters import SDK_PROOF as TYPE_PARAMETER_SDK_PROOF
from phase03_dispatch import DISPATCH_PROOF, FINITE_FIXTURES, FINITE_SOURCE, UNRESOLVED_RECEIVER, dispatch_receipt
from phase03_registry import (
    PINNED_INPUTS as REGISTRY_INPUTS, SDK_PREFIX as REGISTRY_PREFIX, SDK_PROOF as REGISTRY_PROOF,
    TRACE_CASE as REGISTRY_TRACE, TRACE_INPUTS as REGISTRY_TRACE_INPUTS, TRACE_PROOF as REGISTRY_TRACE_PROOF,
    TYPE_INPUTS, TYPE_PROOF, TYPE_SDK_ABSTENTIONS, TYPE_SDK_CASES, TraceRegistryReplay,
)
from phase03_wildcards import (
    FROZEN_CAPTURE as WILDCARD_CAPTURE,
    FROZEN_OPTIONS as WILDCARD_OPTIONS,
    SDK_PROOF as WILDCARD_PROOF,
    SOURCE as WILDCARD_SOURCE,
)

PORT = "tests/conformance/run_phase03_seed.py"
WORKER_TIMEOUT_SECONDS = 300
SDK_REFERENCE_TIMEOUT_SECONDS = 420
FROZEN_PACKAGE_REFERENCE_TIMEOUT_SECONDS = 1_200
BENCHMARK_SOURCE = "benchmarks/dead_code/manifest.json"
BENCHMARK_ID = "basic-unused-symbols"
BENCHMARK_CASE = f"{BENCHMARK_SOURCE}::{BENCHMARK_ID}"
ROOT = Path(__file__).resolve().parents[2]
SCRIPT = Path(__file__).resolve()
SOURCE_EDIT_CACHE = "installed-sdk-source-edit-cache-reuse"
REACHABILITY_QA_SOURCE = "test/test_reachability_integration_qa.py"
METHOD_CACHE_CASE = f"{METHOD_SOURCE}::test_cache_tracks_adding_and_removing_method_roots"
METHOD_CACHE = "installed-sdk-method-root-cache-equivalence"
FUNCTION_CACHE_CASE = f"{REACHABILITY_QA_SOURCE}::test_grep_cache_observes_adding_and_removing_a_real_caller"
FUNCTION_CACHE = "installed-sdk-function-root-cache-equivalence"
CONFIG_CACHE_CASE = f"{REACHABILITY_QA_SOURCE}::test_external_configuration_rescue_revives_callees_in_the_same_scan"
CONFIG_CACHE = "installed-sdk-config-root-cache-equivalence"
# Number of selected Python files and observed hit counts; None denotes an uncached scan.
FACT_CACHE_CASES = {
    METHOD_CACHE_CASE: (METHOD_CACHE, 1, (None, 0, 1, None, 0, 1, None, 1, 1)),
    FUNCTION_CACHE_CASE: (FUNCTION_CACHE, 2, (None, 0, 2, None, 1, 2, None, 2, 2)),
    CONFIG_CACHE_CASE: (CONFIG_CACHE, 2, (None, 0, 2)),
}
FACT_CACHE_PROOFS = {prerequisite for prerequisite, _, _ in FACT_CACHE_CASES.values()}
CHANGED_FILE_CASES = {
    f"{METHOD_SOURCE}::test_partial_scan_does_not_prove_method_cycles_dead[changed-file]",
    *(f"{REACHABILITY_QA_SOURCE}::test_partial_scope_does_not_invent_an_unreachable_group[changed-file-{grep}]"
      for grep in (False, True)),
}
CHANGED_FILE_SCOPE = "installed-sdk-changed-file-scope"
SDK_CLI_PARITY = "installed-sdk-native-cli-parity"
SDK_QUALIFICATION_CONTROLS = "installed-sdk-qualification-controls"
SDK_ACCELERATOR_PARITY = "installed-sdk-qualification-accelerator-parity"
REFERENCE_ACCELERATOR = "pinned-skylos-accelerator"
CLI_PACKAGE_IDENTITY = "native-cli-package-identity"
EMPTY_SCOPE_ASSERTION = "test/test_grep_verify.py:3305"
JSON_PROVIDER_CASE = "test/test_provider_method_precision.py::test_stdlib_module_call_does_not_consume_a_unique_local_method["
PROVIDER_METHOD_EVIDENCE = "native-provider-method-evidence"
PROJECT_VENV_CASE = (
    "test/test_framework_class_attr_liveness.py::test_project_venv_site_packages_are_external_search_dirs"
)
THIRD_PARTY_CASE = (
    "test/test_dead_code_framework_overrides.py::test_third_party_overrides_read_from_site_packages"
)
EXPECTED_COVERAGE_CASES = {
    RETAINED_RECEIVER: {("unresolved_call", "app.py")},
    **{case: {("parse_error", source)} for case, source in SYNTAX_ERROR_SOURCES.items()},
    "test/test_public_api_binding_precision.py::test_empty_string_does_not_document_an_attribute": {
        ("unresolved_export", "lib/exports.py"),
    },
    "test/test_public_api_binding_precision.py::test_unicode_attribute_comment_uses_ast_byte_offsets": {
        ("unresolved_export", "lib/exports.py"),
    },
}
LOCAL_ALL_CASE = (
    "test/test_public_api_binding_precision.py::"
    "test_local_or_annotation_only_all_does_not_hide_public_documentation["
)
MODULE_EXPORT_CASE = (
    "test/test_public_api_binding_precision.py::"
    "test_module_export_bindings_cannot_be_widened_by_attribute_docs["
)


def expected_public_api_coverage(case_id):
    unresolved_fixture_export = {("unresolved_export", "lib/exports.py")}
    if case_id.startswith(LOCAL_ALL_CASE):
        return unresolved_fixture_export
    if case_id.startswith(MODULE_EXPORT_CASE):
        if "from .exports import __all__" in case_id:
            return unresolved_fixture_export | {("opaque_exports", "lib/impl.py")}
        if "(__all__ :=" in case_id or "__all__ = [\"visible\"]" in case_id:
            return unresolved_fixture_export | {("unresolved_export", "lib/impl.py")}
        return unresolved_fixture_export
    return None


EXPECTED_COVERAGE_PREREQUISITE = "expected-public-api-uncertainty"



# Run in an isolated interpreter so the candidate never imports the Skylos
# checkout or the Skarmory source tree. Check the installed package against the
# exact wheel before letting the original assertions exercise its SDK.
CHECK_WHEEL = """
from pathlib import Path, PurePosixPath
import platform
import sys
from zipfile import ZipFile

expected = sys.argv[2]
observed = f"{sys.platform}-{platform.machine()}-cp{sys.version_info.major}{sys.version_info.minor}"
implementation = platform.python_implementation()
if implementation != "CPython" or observed != expected:
    raise SystemExit(f"Required candidate SDK platform {expected}, found {implementation} {observed}")

import skarmory
from skarmory import _native

root = Path(skarmory.__file__).resolve().parent.parent
native = Path(_native.__file__).resolve().relative_to(root).as_posix()
with ZipFile(sys.argv[1]) as wheel:
    files = [
        info for info in wheel.infolist()
        if info.filename.startswith("skarmory/") and not info.is_dir()
    ]
    if native not in {info.filename for info in files}:
        raise SystemExit("Installed native extension is absent from the candidate wheel")
    for info in files:
        path = root.joinpath(*PurePosixPath(info.filename).parts)
        if path.read_bytes() != wheel.read(info):
            raise SystemExit(f"Installed package differs from the wheel: {info.filename}")
"""
SCAN = """
import json
import sys
from skarmory.compat.skylos import analyze
path, options, *external_paths = json.load(sys.stdin)
if external_paths:
    [dependency_paths] = external_paths
    sys.path[:0] = dependency_paths
report = analyze(path, **options)
if external_paths and "fakelib" in sys.modules:
    raise SystemExit("static dependency lookup imported the fixture library")
print(report)
"""


def environment():
    env = {
        name: value for name, value in os.environ.items()
        if not name.startswith(("SKYLOS_", "PYTEST_", "PYTHON"))
    }
    env.update(PYTEST_DISABLE_PLUGIN_AUTOLOAD="1", PYTHONHASHSEED="0")
    return env


def check_candidate_wheel(sdk_python, artifact, expected_platform, cwd, env):
    result = subprocess.run(
        [str(sdk_python), "-I", "-c", CHECK_WHEEL, str(artifact), expected_platform],
        cwd=cwd, env=env, text=True, capture_output=True, timeout=60, check=False,
    )
    if result.returncode:
        raise ValueError(result.stderr.strip() or "candidate SDK wheel validation failed")


def scan_candidate(sdk_python, path, options, dependency_paths=()):
    def json_value(value):
        if isinstance(value, os.PathLike):
            return os.fspath(value)
        if isinstance(value, dict):
            return {key: json_value(item) for key, item in value.items()}
        if isinstance(value, (set, frozenset)):
            return sorted(json_value(item) for item in value)
        if isinstance(value, (list, tuple)):
            return [json_value(item) for item in value]
        return value

    inputs = [path, {**options, "profile": "skylos-0.3"}]
    if dependency_paths:
        inputs.append(dependency_paths)
    return subprocess.run(
        [str(sdk_python), "-I", "-c", SCAN],
        input=json.dumps(json_value(inputs)),
        cwd=Path(path) if Path(path).is_dir() else Path(path).parent,
        env=environment(), text=True, capture_output=True, timeout=60,
        check=True,
    ).stdout


def proved_changed_file_scope(report, full, project, changed_files):
    if report.get("report_scope") != "changed_files" or not changed_files:
        return False
    project = Path(project).resolve()
    requested = {(project / file).resolve() for file in changed_files}
    if not all(path.is_relative_to(project) for path in requested):
        return False
    selected = {path.relative_to(project).as_posix() for path in requested}
    return (
        report["selected_paths"] == full["selected_paths"]
        and report["coverage"] == full["coverage"]
        and selected < set(full["selected_paths"])
        and all(
            finding["file"] in selected
            for name, findings in report.items() if name.startswith("unused_") and isinstance(findings, list)
            for finding in findings
        )
    )



def proved_changed_file_projection(sdk_python, grep_verify):
    # Keep the pinned fixtures intact and exercise projection in a separate
    # project with real findings on both sides of the requested file set.
    with TemporaryDirectory(prefix="skarmory-changed-file-control-") as directory:
        project = Path(directory)
        selected = project / "selected.py"
        selected.write_text("def selected_unused(): return 1\n", encoding="utf-8")
        (project / "outside.py").write_text("def outside_unused(): return 2\n", encoding="utf-8")
        options = {"grep_verify": grep_verify, "trace_file": False, "coverage_file": False}
        selection = [selected]
        full = json.loads(scan_candidate(sdk_python, project, options))
        projected = json.loads(scan_candidate(sdk_python, project, {**options, "changed_files": selection}))
        inside = ("selected.py", "selected.selected_unused")
        outside = ("outside.py", "outside.outside_unused")
        return (
            full["coverage"]["status"] == "complete"
            and proved_changed_file_scope(projected, full, project, selection)
            and projected["dead_code_evidence"] == full["dead_code_evidence"]
            and {(row["file"], row["full_name"]) for row in full["unused_functions"]} == {inside, outside}
            and {(row["file"], row["full_name"]) for row in projected["unused_functions"]} == {inside}
        )


def proved_json_provider_dispatch(sdk_python, path, options, report):
    target = "invoice.Invoice.dump"
    selected = ["app.py", "invoice.py"]

    def unused(candidate):
        return any(row["full_name"] == target for row in candidate["unused_functions"])

    def called(candidate):
        return any(
            row["qualified_name"] == target
            and {"kind": "direct_call", "certainty": "certain"} in row["evidence"]
            for row in candidate["dead_code_evidence"]["symbols"]
        )

    if report["selected_paths"] != selected or not unused(report) or called(report):
        return False
    # Repeat the real SDK scan on an independent control that differs by
    # one call on the known receiver. The original pytest fixture is intact.
    with TemporaryDirectory(prefix="skarmory-json-dispatch-control-") as directory:
        project = Path(directory)
        for file in selected:
            (project / file).write_bytes((Path(path) / file).read_bytes())
        with (project / "app.py").open("ab") as source:
            source.write(b"\ninvoice.dump({})\n")
        control = json.loads(scan_candidate(sdk_python, project, options))
    return (
        control["coverage"]["status"] == "complete"
        and control["selected_paths"] == selected
        and not unused(control)
        and called(control)
    )


def port_cases(args):
    from check_dead_code_gate import read_inventory

    inventory, digest, variants, expected = read_inventory(args.inventory)
    if args.variant not in expected:
        raise ValueError(f"not a required Phase 0.3 variant: {args.variant}")
    variant = variants[args.variant]
    layer = variant["layer"]
    accelerator = args.variant in {ACCELERATOR_VARIANT, DISCOVERY_VARIANT}
    backend = "python-and-skylos-fast" if accelerator else "python"
    if layer not in {"sdk", "cli", "engine"} or variant["backend"] != backend:
        raise ValueError("the seed runner requires a Python backend SDK, CLI, or engine variant")
    port = "diagnostic_port" if args.diagnostics else "port"
    cases = {key: case for key, case in expected[args.variant].items() if case.get(port) == PORT}
    if not cases:
        raise ValueError(f"no seed port mappings for {args.variant}")
    if any(registered_engine_case(key, case) != (layer == "engine") for key, case in cases.items()):
        raise ValueError("a mapped engine case requires a registered native port and engine variant")
    if layer == "cli" and any(
        key not in CONTROL_PAIR_CASES and key not in PACKAGE_CLI_CASES
        and key not in CLEANUP_CASES and key not in CLEANUP_EXECUTION_CASES
        and case["source"] not in WORKFLOW_SOURCES
        for key, case in cases.items()
    ):
        raise ValueError("missing native CLI adapter for a mapped case")
    if layer == "sdk" and args.sdk_python is None:
        raise ValueError("--sdk-python is required for the SDK variant")
    accelerator_wheel = getattr(args, "accelerator_wheel", None)
    reference_go_engine = getattr(args, "reference_go_engine", None)
    if reference_go_engine is not None and FROZEN_PACKAGE_CASE not in cases:
        raise ValueError("--reference-go-engine is only supported by the frozen package diagnostic")
    accelerator_sdk_cases = {FROZEN_PACKAGE_CASE} if args.diagnostics else {ACCELERATOR_CASE}
    if args.variant == ACCELERATOR_VARIANT and (layer != "sdk" or set(cases) != accelerator_sdk_cases):
        raise ValueError("the accelerator SDK variant requires its exact case")
    if args.variant == DISCOVERY_VARIANT and (layer != "engine" or set(cases) != DISCOVERY_CASES.keys()):
        raise ValueError("the accelerator engine variant requires its exact discovery cases")
    if accelerator and accelerator_wheel is None:
        raise ValueError("the accelerator variant requires --accelerator-wheel")
    if not accelerator and (
        ({ACCELERATOR_CASE, FROZEN_PACKAGE_CASE} | DISCOVERY_CASES.keys()) & cases.keys()
        or accelerator_wheel is not None
    ):
        raise ValueError("the accelerator cases and wheel require an accelerator variant")
    for key, case in cases.items():
        prerequisites = set(case["prerequisites"])
        if (SDK_QUALIFICATION_CONTROLS in prerequisites) != (key in SDK_CONTROL_CASES):
            raise ValueError(f"{key}: unexpected SDK qualification control")
        if (CLI_PACKAGE_IDENTITY in prerequisites) != (key in PACKAGE_CLI_CASES):
            raise ValueError(f"{key}: unexpected CLI package-identity control")
        if prerequisites.intersection({REFERENCE_ACCELERATOR, SDK_ACCELERATOR_PARITY}) != (
            {REFERENCE_ACCELERATOR, SDK_ACCELERATOR_PARITY} if args.variant == ACCELERATOR_VARIANT else set()
        ):
            raise ValueError(f"{key}: missing or unexpected accelerator evidence requirement")
        if (key in SDK_CONTROL_CASES or SDK_SOURCE_ADMISSION in prerequisites) and layer != "sdk":
            raise ValueError(f"{key}: source admission control requires the installed SDK")
        if key in PACKAGE_CLI_CASES and layer != "cli":
            raise ValueError(f"{key}: package-identity control requires the native CLI")
        if SDK_SOURCE_ADMISSION in prerequisites:
            validate_sdk_scope(case)
        if (STUB_SOURCE_PROOF in prerequisites) != (case.get("source") == STUB_SOURCE and layer == "sdk"):
            raise ValueError(f"{key}: unexpected stub source qualification")
        if (WILDCARD_PROOF in prerequisites) != (case.get("source") == WILDCARD_SOURCE and layer == "sdk"):
            raise ValueError(f"{key}: unexpected wildcard SDK proof")
        if WILDCARD_PROOF in prerequisites and not {WILDCARD_OPTIONS, SDK_SOURCE_ADMISSION} <= prerequisites:
            raise ValueError(f"{key}: wildcard replay requires the pinned options and exact source scope")
        if (SDK_CLI_PARITY in case["prerequisites"]) != (key == SDK_CLI_PARITY_CASE):
            raise ValueError("missing native CLI adapter for a mapped SDK parity case")
        runtime_proof = provider_prerequisite(key)
        required_runtime = PROVIDER_RUNTIME_PREREQUISITES & set(case["prerequisites"])
        if required_runtime != ({runtime_proof} if runtime_proof and not args.diagnostics else set()):
            raise ValueError(f"{key}: missing or unexpected provider runtime prerequisite")
        if required_runtime and getattr(args, "provider_runtime_python", None) is None:
            raise ValueError(f"{key}: --provider-runtime-python is required")
        provider_control = (
            key.startswith(JSON_PROVIDER_CASE) or key in PROXY_CASES or key == ACTIVE_PROXY_CASE
            or key in BOUNDED_FACTORY_CASES or key in RECEIVER_ESCAPE_CASES
        )
        if provider_control and PROVIDER_METHOD_EVIDENCE not in case["prerequisites"]:
            raise ValueError("the provider cases require the native method evidence control")
        if (FACTORY_METHOD_EXECUTION in case["prerequisites"]) != (key in FACTORY_METHOD_CASES):
            raise ValueError("the source factory method adapter requires its paired evidence control")
    if SDK_CLI_PARITY_CASE in cases and (
        layer != "sdk" or getattr(args, "native_cli", None) is None
    ):
        raise ValueError("the mixed SDK parity case requires --native-cli and the SDK variant")
    if any(
        CHANGED_FILE_SCOPE in case["prerequisites"] and (layer != "sdk" or key not in CHANGED_FILE_CASES)
        for key, case in cases.items()
    ):
        raise ValueError("missing native SDK adapter for a mapped changed-file case")
    for key, case in cases.items():
        proofs = FACT_CACHE_PROOFS & set(case["prerequisites"])
        expected_proof = {FACT_CACHE_CASES[key][0]} if key in FACT_CACHE_CASES else set()
        if proofs != expected_proof or (proofs and layer != "sdk"):
            raise ValueError("missing native SDK adapter for a mapped fact-cache case")
        if key == CONFIG_RECOVERY_CASE or CONFIG_RECOVERY_PROOF in case["prerequisites"]:
            if key != CONFIG_RECOVERY_CASE or layer != "sdk":
                raise ValueError("the malformed-config port requires its pinned SDK case")
            validate_config_recovery_scope(case)
    if any(
        UNUSED_DEPENDENCY_PREREQUISITE in case["prerequisites"]
        and (layer != "sdk" or case["source"] not in UNUSED_DEPENDENCY_SOURCES)
        for case in cases.values()
    ):
        raise ValueError("missing native SDK adapter for a mapped dependency case")
    if layer != "sdk" and any(case["source"] == CORPUS_SOURCE for case in cases.values()):
        raise ValueError("the framework corpus requires a native SDK variant")
    if any(
        IMPORT_SCOPE_PREREQUISITES & set(case["prerequisites"])
        and (layer != "sdk" or not key.startswith(IMPORT_SCOPE_CASE))
        for key, case in cases.items()
    ):
        raise ValueError("missing native SDK adapter for a mapped FastAPI import case")
    live_router_cases = {
        key for key, case in cases.items() if LIVE_ROUTER in case["prerequisites"]
    }
    if live_router_cases and (layer != "sdk" or set(cases) != FASTAPI_CASES
                              or live_router_cases != FASTAPI_CASES):
        raise ValueError("the live-router variant must contain the eight pinned FastAPI cases")
    return inventory, digest, variant, cases


class AssertionTrace:
    """Record source lines only as they finish without raising an exception."""

    def __init__(self, root, sources):
        self.sources = {str((root / source).resolve()): source for source in sources}
        self.assertion_ends = {}
        for filename, source in self.sources.items():
            path = Path(filename)
            if not path.is_file():
                continue
            for node in ast.walk(ast.parse(path.read_bytes(), filename=filename)):
                if isinstance(node, ast.Assert) and node.lineno != node.test.end_lineno:
                    start = f"{source}:{node.lineno}"
                    end = f"{source}:{node.test.end_lineno}"
                    self.assertion_ends[end] = start
        self.pending = {}
        self.completed = set()

    def __call__(self, frame, event, _arg):
        source = self.sources.get(frame.f_code.co_filename)
        if source is None:
            return None
        if event == "exception":
            self.pending.pop(frame, None)
            failed = self.assertion_ends.get(f"{source}:{frame.f_lineno}")
            if failed is not None:
                self.completed.discard(failed)
        elif event in {"line", "return"}:
            if frame in self.pending:
                line = self.pending.pop(frame)
                self.completed.add(line)
                if line in self.assertion_ends:
                    self.completed.add(self.assertion_ends[line])
            if event == "line":
                self.pending[frame] = f"{source}:{frame.f_lineno}"
        return self


class FactCacheReplay:
    """Compare each pinned source state with the corresponding uncached report."""

    def __init__(self, cache_path, file_count, expected_hits):
        self.cache_path = cache_path
        self.file_count = file_count
        self.expected_hits = expected_hits
        self.observed = 0
        self.uncached_report = None

    def options(self, options):
        if self.observed >= len(self.expected_hits):
            raise ValueError("the pinned fact-cache case made extra scans")
        cache_enabled = self.expected_hits[self.observed] is not None
        if options.get("grep_cache") is not cache_enabled:
            raise ValueError("the pinned fact-cache sequence changed")
        if cache_enabled:
            return {**options, "cache_dir": self.cache_path, "workers": 2}
        return options

    def observe(self, report):
        hits = self.expected_hits[self.observed]
        cache = report.get("cache")
        normalized = {key: value for key, value in report.items() if key != "cache"}
        if hits is None:
            if cache is not None:
                raise ValueError("the uncached control returned cache statistics")
            self.uncached_report = normalized
        else:
            misses = self.file_count - hits
            expected = {"hits": hits, "misses": misses, "writes": misses, "write_failures": 0}
            if cache != expected or normalized != self.uncached_report:
                raise ValueError("cached state or report differs from the uncached control")
        self.observed += 1

    @property
    def proved(self):
        return self.observed == len(self.expected_hits)


def case_assertion_sources(upstream, cases):
    sources_by_case = {}
    assertions_by_source = {}
    for key, case in cases.items():
        sources = {case["source"]}
        for assertion in case["assertions"]:
            source, _, _ = assertion.rpartition(":")
            if source not in assertions_by_source:
                path = (upstream / source).resolve()
                if not source or not path.is_relative_to(upstream):
                    raise ValueError(f"{key}: invalid assertion source {source!r}")
                tree = ast.parse(path.read_text(encoding="utf-8"))
                assertions_by_source[source] = {
                    f"{source}:{node.lineno}"
                    for node in ast.walk(tree)
                    if (
                        isinstance(node, ast.Assert) or (
                            source == INCLUDE_SOURCE and isinstance(node, ast.With)
                            and any(
                                isinstance(item.context_expr, ast.Call)
                                and ast.unparse(item.context_expr.func) == "pytest.raises"
                                for item in node.items
                            )
                        )
                    ) and f"{source}:{node.lineno}" != EMPTY_SCOPE_ASSERTION
                }
                if source == EMPTY_SCOPE_ASSERTION.rpartition(":")[0] and any(
                    isinstance(node, ast.Expr)
                    and f"{source}:{node.lineno}" == EMPTY_SCOPE_ASSERTION
                    and ast.unparse(node) == "mock_grep.assert_not_called()"
                    for node in ast.walk(tree)
                ):
                    assertions_by_source[source].add(EMPTY_SCOPE_ASSERTION)
            if assertion not in assertions_by_source[source] or (
                assertion == EMPTY_SCOPE_ASSERTION and key != EMPTY_SCOPE
            ):
                raise ValueError(f"{key}: inventory points outside original assertions")
            sources.add(source)
        sources_by_case[key] = sources
    return sources_by_case


def benchmark_assertions(summary, assertions):
    cases = summary["cases"]
    if len(cases) != 1 or cases[0]["id"] != BENCHMARK_ID or summary["skipped_cases"]:
        raise ValueError("the original benchmark case did not run exactly once")
    result = cases[0]
    complete = result["scored"] and result["analysis_status"] == "complete"
    passed = (
        complete,
        complete and result["true_positives"] == 5 and result["false_negatives"] == 0,
        complete and result["true_negatives"] == 3 and result["false_positives"] == 0,
        complete and result["elapsed_seconds"] <= 5.0,
    )
    reached = [label for label, verified in zip(assertions, passed, strict=True) if verified]
    return result, reached


def run_basic_benchmark(args, case):
    from unittest.mock import patch

    from skylos.benchmarks import dead_code

    original = dead_code.analyze
    fixture = "benchmarks/dead_code/fixtures/basic_unused_symbols"
    tracked = subprocess.check_output(
        ["git", "ls-files", "-z", "--", fixture], cwd=args.upstream,
    ).decode("utf-8").split("\0")
    expected = {
        Path(name).relative_to(fixture).as_posix(): (args.upstream / name).read_bytes()
        for name in tracked if name
    }
    if not expected:
        raise ValueError("the benchmark's pinned fixture tree is empty or missing")

    candidate = args.mode == "candidate"
    calls = 0
    prerequisites = dict.fromkeys(case["prerequisites"], "blocked")

    def analyze(path, **options):
        nonlocal calls
        calls += 1
        folder = Path(path)
        actual = {
            item.relative_to(folder).as_posix(): item.read_bytes()
            for item in folder.rglob("*") if item.is_file()
        }
        if actual != expected:
            raise ValueError("the staged benchmark inputs differ from the tracked fixtures")
        if options != {
            "conf": 0, "enable_quality": False, "enable_danger": False,
            "enable_secrets": False, "grep_verify": True,
        }:
            raise ValueError("the pinned benchmark options changed")
        prerequisites["tracked fixture tree available"] = "passed"
        if not candidate:
            return original(path, **options)
        # The Skarmory SDK has no danger or secrets options. Both are disabled.
        del options["enable_danger"], options["enable_secrets"]
        raw = scan_candidate(args.sdk_python, path, options)
        report = json.loads(raw)
        prerequisites["installed-sdk"] = "passed"
        if report["analysis_summary"]["grep_verify"]["enabled"] is True:
            prerequisites["grep-verification"] = "passed"
        if set(report["selected_paths"]) != expected.keys():
            prerequisites["tracked fixture tree available"] = "blocked"
        if report["confidence_threshold"] == 0:
            prerequisites["confidence=0"] = "passed"
        return raw

    with patch.object(dead_code, "analyze", analyze):
        summary = dead_code.run_manifest(
            args.upstream / BENCHMARK_SOURCE, selected_cases={BENCHMARK_ID},
            scanner="skylos", strict_labels=False,
        )
    if calls != 1:
        raise ValueError("the original benchmark must analyze the fixture exactly once")
    result, reached = benchmark_assertions(summary, case["assertions"])
    passed = not summary["failure_count"] and reached == case["assertions"]
    if candidate:
        passed = passed and all(value == "passed" for value in prerequisites.values())
    return {
        "status": "passed" if passed else "failed",
        "assertions": reached,
        "prerequisites": prerequisites,
        "benchmark": result,
    }


def run_framework_corpus_cases(args, cases):
    from check_dead_code_gate import sha256
    from phase03_review_assertions import observe_review
    from skylos.benchmarks import corpus_ci

    manifest = args.upstream / CORPUS_SOURCE
    original = corpus_ci.load_manifest(manifest)
    selected = framework_cases(original)
    originals = {case["id"]: case for case in original["cases"] if case["id"] in selected}

    results = {}
    for key, case in cases.items():
        prefix, separator, case_id = key.partition("::")
        if prefix != CORPUS_SOURCE or not separator or case_id not in originals:
            raise ValueError(f"{key}: inventory points outside the pinned framework corpus")
        expected = corpus_assertions(originals[case_id])
        if expected != case["assertions"]:
            raise ValueError(f"{key}: inventory changes the original framework corpus assertions")
        fixtures = {name: args.upstream / name for name in case["fixtures"]}
        fixture_hashes = {name: sha256(path) for name, path in fixtures.items()}
        fixture_root = (manifest.parent / originals[case_id]["path"]).resolve()
        scanned = 0
        class_binding_proved = False
        review = case.get("runtime_review")
        runtime_results = []

        def scan(path, options):
            nonlocal scanned, class_binding_proved
            scanned += 1
            def read(scope):
                return json.loads(scan_candidate(args.sdk_python, scope, options))

            report = read(path)
            if case_id in CLASS_CORPUS or case_id == FORWARD_TYPE_CORPUS:
                scope = Path(path).resolve()
                if case_id in CLASS_CORPUS:
                    class_binding_proved = (
                        list(fixtures.values()) == [fixture_root] and scope.name == fixture_root.name
                        and scope.is_file() and sha256(scope) == next(iter(fixture_hashes.values()))
                        and class_corpus_evidence(case_id, scope, report)
                    )
                else:
                    expected_paths = {file.relative_to(fixture_root).as_posix(): fixture_hashes[name]
                                      for name, file in fixtures.items()}
                    class_binding_proved = (
                        set(report["selected_paths"]) == expected_paths.keys()
                        and all(sha256(scope / file) == digest for file, digest in expected_paths.items())
                        and forward_type_corpus_evidence(report)
                    )
                if class_binding_proved:
                    verify_cache_and_workers(scope, options, report, lambda target, replay_options: json.loads(
                        scan_candidate(args.sdk_python, target, replay_options)
                    ))
            if review:
                runtime_results.append(observe_review(report, path, review["assertions"], read))
            return report

        summary = score_corpus(
            corpus_ci, manifest, {case_id}, scan if args.mode == "candidate" else None,
        )
        if any(sha256(path) != fixture_hashes[name] for name, path in fixtures.items()):
            raise ValueError(f"{key}: fixture bytes changed during corpus execution")
        if summary["case_count"] != 1 or summary["cases"][0]["id"] != case_id:
            raise ValueError(f"{key}: the original scorer did not run exactly the mapped case")
        outcome = summary["cases"][0]
        prerequisites = {
            name: "passed" if (
                name == "pinned-framework-corpus" and outcome["analyzed_source_count"]
                or name == "installed-sdk" and scanned == 1
                or name == "native-class-corpus-evidence" and class_binding_proved
            ) else "blocked"
            for name in case["prerequisites"]
        }
        executed = outcome["scored"] and outcome["checked_expectation_count"] == len(expected)
        failed = {
            f"{failure['mode']}:{failure['category']}:{failure['expected']}"
            for failure in outcome["failures"]
        }
        reached = [label for label in expected if executed and label not in failed]
        passed = executed and not failed and (
            args.mode == "reference"
            or all(status == "passed" for status in prerequisites.values())
        )
        results[key] = {
            "status": "passed" if passed else "failed",
            "assertions": reached,
            "prerequisites": prerequisites,
            "fixture_sha256": fixture_hashes,
            "corpus": outcome,
        }
        if len(runtime_results) == 1:
            results[key]["reviewed_runtime"] = runtime_results[0]
    return results


def pytest_worker(args):
    import phase03_property_provider_review as property_provider
    from check_dead_code_gate import matches_reviewed_failure
    from phase03_replacement import (
        assigned_receiver, opaque_callback, open_receiver, parallel_dispatch,
        replacement_evidence, runtime_name, sdk_observations, unnamed_receiver,
    )
    from phase03_review_assertions import observe_review

    _, _, variant, cases = port_cases(args)
    accelerator = args.variant in {ACCELERATOR_VARIANT, DISCOVERY_VARIANT}
    sys.path.insert(0, str(args.upstream))
    if accelerator:
        import tomllib
        from phase03_reference import BASELINE

        lock_digest = tomllib.loads(BASELINE.read_text(encoding="utf-8"))["accelerator"]["lockfile_sha256"]
        verify_reference_accelerator(args.upstream, args.accelerator_wheel, lock_digest)
    if args.mode == "candidate" and variant["layer"] == "engine":
        env = environment()
        results = {
            key: engine_case(
                args, key, case, env,
                AssertionTrace(args.upstream, {case["source"]}) if traced_engine_case(key, case) else None,
            )
            for key, case in cases.items()
        }
        args.output.write_text(json.dumps(results), encoding="utf-8")
        return int(any(result["status"] != "passed" for result in results.values()))

    import pytest

    benchmark = cases.pop(BENCHMARK_CASE, None)
    manifest_cases = {key: cases.pop(key) for key in tuple(cases) if key in MANIFEST_CASES}
    smoke_cases = {key: cases.pop(key) for key in tuple(cases) if key.startswith(CORE_SMOKE_PREFIX)}
    frozen_package = cases.pop(FROZEN_PACKAGE_CASE, None)
    corpus = {key: case for key, case in cases.items() if case["source"] == CORPUS_SOURCE}
    cases = {key: case for key, case in cases.items() if key not in corpus}
    if not accelerator:
        sys.modules["skylos_fast"] = None
    from skylos.core.fast import FAST_AVAILABLE

    if FAST_AVAILABLE != accelerator:
        raise RuntimeError(f"reference backend did not match the required {variant['backend']} variant")
    assertion_sources = case_assertion_sources(args.upstream, cases)

    live_router = bool(cases) and set(cases) == FASTAPI_CASES and all(
        LIVE_ROUTER in case["prerequisites"] for case in cases.values()
    )
    router_policy = None
    if live_router:
        wheels = verify_wheels(args.fastapi_wheels, variant["environment"])
        if args.mode == "candidate":
            router_policy = args.output.with_name("fastapi-router-mode.toml").resolve()
            router_policy.write_text(
                'root = true\n[dead_code]\nfastapi_router_mode = "live"\n', encoding="utf-8"
            )

    class Capture:
        def __init__(self):
            self.outcomes = {}
            self.lines = {}
            self.failed_assertions = {}
            self.diagnostic_failures = {}
            self.scans = set()
            self.dependency_declarations = set()
            self.grep_scans = set()
            self.grep_disables = set()
            self.trace_imports = set()
            self.trace_disables = set()
            self.trace_rejections = set()
            self.unittest_evidence = set()
            self.framework_evidence = set()
            self.live_router_receipts = set()
            self.source_edit_cache = set()
            self.fact_cache_replays = set()
            self.changed_file_scopes = set()
            self.config_recoveries = set()
            self.sdk_cli_parity = set()
            self.provider_method_proofs = set()
            self.provider_runtime_proofs = set()
            self.import_scope_prerequisites = {}
            self.runtime_results = {}
            self.replacements = {}
            self.qualification_proofs = {}
            self.benchmark_scans = {}
            self.registry_traces = {}
            self.dispatch_proofs = {}
            self.expected_coverage = {}

        @pytest.hookimpl(wrapper=True)
        def pytest_runtest_call(self, item):
            key = item.nodeid
            case = cases[key]
            review = case.get("runtime_review")
            trace = AssertionTrace(args.upstream, assertion_sources[key])
            old_trace = sys.gettrace()
            cache_path = None
            scans_with_cache = []
            fact_cache = None
            parity_cli = None
            qualification = set()
            control = None
            wrapper = None
            accelerator_replay = None
            registry_trace = None

            def scan_raw(path, options):
                return scan_candidate(args.sdk_python, path, options)

            def scan(path, options):
                return json.loads(scan_raw(path, options))

            def analyze(path, **options):
                runtime = provider_prerequisite(key)
                dependency_root = None
                if runtime in case["prerequisites"]:
                    dependency_root = verify_provider_runtime(
                        args.provider_runtime_python, path, runtime, environment(),
                    )
                    self.provider_runtime_proofs.add(key)
                if key == CONFIG_RECOVERY_CASE:
                    options = config_recovery_options(path, options)
                if fact_cache is not None:
                    if key == CONFIG_CACHE_CASE and not fact_cache.observed:
                        # The original stable-input case only requests cache-enabled scans.
                        uncached = scan_candidate(args.sdk_python, path, {**options, "grep_cache": False})
                        fact_cache.observe(json.loads(uncached))
                    options = fact_cache.options(options)
                if router_policy is not None:
                    if options.get("config_file") is not None:
                        pytest.fail("the original case already supplies a configuration")
                    prove_live_router(path, wheels, environment())
                    options["config_file"] = router_policy
                if cache_path is not None:
                    if options.get("cache_dir") is not None:
                        pytest.fail("the original source-edit case already selects a cache")
                    options["cache_dir"] = cache_path
                if key == THIRD_PARTY_CASE:
                    workspace = item.funcargs["tmp_path"]
                    dependency_paths = tuple(
                        entry for entry in sys.path
                        if isinstance(entry, str) and Path(entry).is_relative_to(workspace)
                    )
                    if not dependency_paths:
                        pytest.fail("the original fixture supplied no dependency path")
                    scanned = scan_candidate(args.sdk_python, path, options, dependency_paths)
                elif key == SQLITE_CASE and dependency_root is not None:
                    scanned = scan_candidate(args.sdk_python, path, options, (dependency_root,))
                else:
                    scanned = scan_candidate(args.sdk_python, path, options)
                report = json.loads(scanned)
                if "reviewed_replacement" in case:
                    if key in self.replacements:
                        pytest.fail("a replacement requires exactly one original candidate scan")
                    self.replacements[key] = sdk_observations(
                        key, path, options, report,
                        lambda project, settings: json.loads(scan_candidate(args.sdk_python, project, settings)),
                        args.sdk_python,
                    )
                elif review:
                    def scan_scope(scope):
                        return json.loads(scan_candidate(args.sdk_python, scope, options))

                    runtime = observe_review(report, path, review["assertions"], scan_scope)
                    if "reviewed_exception" in case:
                        root = Path(path).resolve()
                        sources = {
                            source.relative_to(root).as_posix(): hashlib.sha256(source.read_bytes()).hexdigest()
                            for source in root.rglob("*.py")
                        }
                        runtime["fixture_sha256"] = hashlib.sha256(
                            json.dumps(sources, sort_keys=True).encode()
                        ).hexdigest()
                    self.runtime_results.setdefault(key, []).append(runtime)
                elif report["coverage"]["status"] != "complete":
                    expected = EXPECTED_COVERAGE_CASES.get(key) or expected_public_api_coverage(key)
                    observed = {
                        (issue.get("kind"), Path(issue.get("path", "")).as_posix())
                        for issue in report["coverage"].get("issues", ())
                    }
                    if expected is not None and observed == expected:
                        self.expected_coverage[key] = report["coverage"]
                    elif module_loader_case_requires_incomplete(key) or key == PROJECT_VENV_REPORT_CASE:
                        # These two source controls intentionally retain a
                        # bounded abstention while still proving their exact
                        # ownership or selected-environment findings below.
                        self.expected_coverage[key] = report["coverage"]
                    elif key not in TYPE_SDK_ABSTENTIONS and key != UNRESOLVED_RECEIVER:
                        pytest.fail(f"candidate scan incomplete: {report['coverage']}")
                if key == CONFIG_RECOVERY_CASE:
                    verify_config_recovery(path, report)
                    self.config_recoveries.add(key)
                elif parity_cli is not None:
                    parity_cli.verify_sdk(path, options, report)
                    self.sdk_cli_parity.add(key)
                if key.startswith(JSON_PROVIDER_CASE):
                    if not proved_json_provider_dispatch(args.sdk_python, path, options, report):
                        pytest.fail("the native provider control did not distinguish an actual method call")
                    self.provider_method_proofs.add(key)
                if key in PROXY_CASES:
                    if not verify_dormant_proxy(
                        key, path, options, report,
                        lambda project, settings: scan_candidate(args.sdk_python, project, settings),
                    ):
                        pytest.fail("the dormant proxy control did not distinguish an active source call")
                    self.provider_method_proofs.add(key)
                if key == ACTIVE_PROXY_CASE:
                    if not verify_active_proxy(
                        path, options, report,
                        lambda project, settings: scan_candidate(args.sdk_python, project, settings),
                    ):
                        pytest.fail("native proxy evidence did not distinguish possible and definite execution")
                    self.provider_method_proofs.add(key)
                if key in BOUNDED_FACTORY_CASES:
                    if not verify_bounded_factory(
                        key, path, options, report,
                        lambda project, settings: scan_candidate(args.sdk_python, project, settings),
                    ):
                        pytest.fail("native factory evidence did not distinguish the selected providers")
                    self.provider_method_proofs.add(key)
                if key in RECEIVER_ESCAPE_CASES:
                    if not verify_receiver_escape(
                        key, path, options, report,
                        lambda project, settings: scan_candidate(args.sdk_python, project, settings),
                    ):
                        pytest.fail("native receiver publication did not distinguish independent execution")
                    self.provider_method_proofs.add(key)
                if FACTORY_METHOD_EXECUTION in case["prerequisites"]:
                    if not verify_factory_method(
                        key, path, options, report,
                        lambda project, settings: scan_candidate(args.sdk_python, project, settings),
                    ):
                        pytest.fail("source provider method evidence did not match the execution controls")
                    self.provider_method_proofs.add(key)
                if CHANGED_FILE_SCOPE in case["prerequisites"]:
                    full = json.loads(scan_candidate(
                        args.sdk_python, path,
                        {name: value for name, value in options.items() if name != "changed_files"},
                    ))
                    if not proved_changed_file_scope(report, full, path, options.get("changed_files")):
                        pytest.fail("changed-file report did not preserve whole-project analysis")
                    if not proved_changed_file_projection(args.sdk_python, options.get("grep_verify", True)):
                        pytest.fail("changed-file reporting did not project the positive control findings")
                    self.changed_file_scopes.add(key)
                self.scans.add(key)
                if fact_cache is not None:
                    fact_cache.observe(report)
                if cache_path is not None:
                    cache = report.get("cache")
                    if not cache or cache["write_failures"] or cache["writes"] != cache["misses"]:
                        pytest.fail(f"candidate could not cache every selected source: {cache}")
                    if not scans_with_cache and cache["misses"] < 2:
                        pytest.fail(f"source-edit case expected a fresh cache: {cache}")
                    if len(scans_with_cache) == 1:
                        initial = scans_with_cache[0]
                        selected = initial["hits"] + initial["misses"]
                        if cache["misses"] != 1 or cache["hits"] != selected - 1:
                            pytest.fail(f"source-edit case expected only the edited file to miss: {cache}")
                        uncached = json.loads(scan_candidate(
                            args.sdk_python, path, {**options, "cache_dir": None},
                        ))
                        if {**report, "cache": None} != {**uncached, "cache": None}:
                            pytest.fail("cached and uncached reports differ after the source edit")
                    scans_with_cache.append(cache)
                if router_policy is not None and str(router_policy) in report["config_sources"]:
                    self.live_router_receipts.add(key)
                grep_enabled = report["analysis_summary"]["grep_verify"]["enabled"]
                if grep_enabled is True:
                    self.grep_scans.add(key)
                if options.get("grep_verify") is False and grep_enabled is False:
                    self.grep_disables.add(key)
                if any(
                    evidence["kind"] == "runtime_trace"
                    for evidence in report.get("runtime_evidence", [])
                ):
                    self.trace_imports.add(key)
                if (
                    options.get("trace_file") is False
                    and not report.get("runtime_evidence")
                    and not report.get("runtime_evidence_issues")
                ):
                    self.trace_disables.add(key)
                if any(
                    issue["kind"] == "runtime_evidence_rejected"
                    for issue in report.get("runtime_evidence_issues", [])
                ):
                    self.trace_rejections.add(key)
                if control is not None:
                    projected = control.observe(path, options, report)
                    qualification.add(SDK_SOURCE_ADMISSION)
                    return json.dumps(projected)
                if SDK_SOURCE_ADMISSION in case["prerequisites"]:
                    projected = qualification_report(
                        case, path, options, report, scan,
                        allow_incomplete=(
                            key == property_provider.CASE and key in self.replacements
                            or module_loader_case_requires_incomplete(key)
                            or key == PROJECT_VENV_REPORT_CASE
                        ),
                    )
                    qualification.add(SDK_SOURCE_ADMISSION)
                    if DOCUMENTATION_SOURCE_PROOF in case["prerequisites"]:
                        qualification.add(DOCUMENTATION_SOURCE_PROOF)
                    if TYPE_PARAMETER_SDK_PROOF in case["prerequisites"]:
                        qualification.add(TYPE_PARAMETER_SDK_PROOF)
                    if STUB_SOURCE_PROOF in case["prerequisites"]:
                        qualification.add(STUB_SOURCE_PROOF)
                    qualification.update(
                        generated_import_fixture_prerequisite(case, path, options, report)
                    )
                    if IMPORT_BINDING_CACHE_WORKER in case["prerequisites"]:
                        qualification.add(IMPORT_BINDING_CACHE_WORKER)
                    if case["source"] == MODULE_LOADER_SOURCE:
                        qualification.update((IMPORT_BINDING_CACHE_WORKER, MODULE_LOADER_TARGET_OWNERSHIP))
                    if key == PROJECT_VENV_REPORT_CASE:
                        qualification.update((IMPORT_BINDING_CACHE_WORKER, PROJECT_VENV_REPORT_PROOF))
                    if DISPATCH_PROOF in case["prerequisites"]:
                        qualification.add(DISPATCH_PROOF)
                        if case["source"] == FINITE_SOURCE:
                            qualification.add(FINITE_FIXTURES)
                        self.dispatch_proofs[key] = dispatch_receipt(report, abstention=key == UNRESOLVED_RECEIVER)
                    if key.startswith(REGISTRY_PREFIX):
                        qualification.update((REGISTRY_INPUTS, REGISTRY_PROOF))
                    if key in TYPE_SDK_CASES or key in TYPE_SDK_ABSTENTIONS:
                        qualification.update((TYPE_INPUTS, TYPE_PROOF))
                    if case["source"] == WILDCARD_SOURCE:
                        qualification.update((WILDCARD_OPTIONS, WILDCARD_PROOF))
                        if WILDCARD_CAPTURE in case["prerequisites"]:
                            qualification.add(WILDCARD_CAPTURE)
                    if key == assigned_receiver.CASE:
                        output = json.loads(projected)
                        output["definitions"] = assigned_receiver.indexed_definitions(report)
                        return json.dumps(output)
                    return projected
                if "native-framework-evidence" in case["prerequisites"]:
                    self.framework_evidence.add(key)
                    if "native-unittest-evidence" in case["prerequisites"]:
                        self.unittest_evidence.add(key)
                    return json.dumps(framework_report(
                        report, source=case["source"], project=path,
                    ))
                if "native-unittest-evidence" in case["prerequisites"]:
                    from phase03_framework import unittest_report

                    projected = unittest_report(report)
                    self.unittest_evidence.add(key)
                    return json.dumps(projected)
                return scanned

            cli = None
            with ExitStack() as stack:
                patch = stack.enter_context(pytest.MonkeyPatch.context())
                if args.mode == "candidate":
                    if key == CONFIG_RECOVERY_CASE:
                        patch.setattr(item, "obj", config_recovery_test(item.obj))
                    if key in FACT_CACHE_CASES:
                        _, file_count, expected_hits = FACT_CACHE_CASES[key]
                        directory = stack.enter_context(TemporaryDirectory(prefix="skarmory-pinned-fact-cache-"))
                        fact_cache = FactCacheReplay(directory, file_count, expected_hits)
                    if SOURCE_EDIT_CACHE in case["prerequisites"]:
                        cache_path = stack.enter_context(TemporaryDirectory(
                            prefix="skarmory-pinned-source-edit-cache-",
                        ))
                    if key == PROJECT_VENV_CASE:
                        def project_venv_roots(projects):
                            [project] = projects
                            report = json.loads(analyze(project, conf=60, grep_verify=False, grep_cache=False))
                            return [Path(root) for root in report.get("external_dependency_roots", [])]

                        patch.setattr(item.module, "default_search_dirs", project_venv_roots)
                    if variant["layer"] == "cli":
                        if key in PACKAGE_CLI_CASES:
                            cli = PackageIdentityCli(args.artifact, item.funcargs["tmp_path"], key)
                            patch.setattr(item.module, "subprocess", cli)
                        elif key in CONTROL_PAIR_CASES:
                            cli = PairedSourceCli(args.artifact)
                            patch.setattr(item.module, "subprocess", cli)
                        elif key in CLEANUP_CASES:
                            cli = CleanupCaseCli(
                                args.artifact, item.funcargs["tmp_path"], key,
                                args.upstream / case["source"],
                            )
                            patch.setattr(item.module, "run_cleanup_command", cli.run)
                        elif key in CLEANUP_EXECUTION_CASES:
                            cli = CleanupExecutionCli(
                                args.artifact, item.funcargs["tmp_path"], key,
                                args.upstream / case["source"],
                            )
                            patch.setattr(item.module, "plan_cleanup_edit", cli.plan)
                            patch.setattr(item.module, "apply_cleanup_edit", cli.apply)
                        else:
                            cli = WorkflowCaseCli(args.artifact, item.funcargs["tmp_path"], key)
                            patch.setattr(item.module.cli, "main", cli.run)
                    elif key in WRAPPER_CASES:
                        wrapper = (
                            TypeRegistryWrapper(key, scan_raw, args.upstream)
                            if key in TYPE_WRAPPER_CASES else BenchmarkWrapper(key, scan_raw)
                        )
                        wrapper.install(patch, item)
                    elif key == REGISTRY_TRACE:
                        directory = stack.enter_context(TemporaryDirectory(prefix="skarmory-registry-trace-"))
                        registry_trace = TraceRegistryReplay(item.funcargs["tmp_path"], Path(directory), scan)
                        registry_trace.install(patch, item)
                    elif key == ACCELERATOR_CASE:
                        accelerator_replay = AcceleratorReplay(
                            item.funcargs["tmp_path"], scan,
                            item.module._run_dead_code_parity_scans_in_subprocess,
                        )
                        patch.setattr(item.module, "_run_dead_code_parity_scans_in_subprocess", accelerator_replay.run)
                    elif (key in opaque_callback.CASES or key in runtime_name.CASES
                          or key in open_receiver.CASES or key == parallel_dispatch.CASE
                          or key == unnamed_receiver.TEST):
                        patch_sdk_analysis(patch, item, analyze)
                    elif SDK_SOURCE_ADMISSION in case["prerequisites"]:
                        if key in SDK_CONTROL_CASES:
                            control = ControlReplay(key, item.funcargs["tmp_path"], scan, args.sdk_python)
                        patch_sdk_analysis(patch, item, analyze)
                    elif key == SDK_CLI_PARITY_CASE:
                        parity_cli = GrepParityCli(args.native_cli, item.funcargs["tmp_path"])
                        patch.setattr(item.module, "subprocess", parity_cli)
                        patch.setattr(item.module, "analyze", analyze)
                    elif key.startswith(IMPORT_SCOPE_CASE):
                        def fastapi_project(_definitions, _parsed, path):
                            def collect():
                                report = json.loads(analyze(path, conf=0, grep_verify=False))
                                self.import_scope_prerequisites[key] = import_scope_prerequisites(
                                    report, path,
                                )
                                return import_scope_report(report, path)

                            return SimpleNamespace(collect=collect)

                        def analyze_instance(_instance, path, thr=60, **options):
                            return analyze(path, conf=thr, **options)

                        patch.setattr(item.module, "FastAPIProject", fastapi_project)
                        patch.setattr(item.module.Skylos, "analyze", analyze_instance)
                    elif "native-framework-evidence" in case["prerequisites"]:
                        patch_framework_analysis(patch, item.module, analyze)
                    elif "shared-framework-fixture" in case["prerequisites"]:
                        from test import web_framework_fixtures

                        patch.setattr(web_framework_fixtures, "analyze", analyze)
                    elif UNUSED_DEPENDENCY_PREREQUISITE in case["prerequisites"]:
                        def scan_rule(path, options):
                            return scan_candidate(args.sdk_python, path, options)

                        def analyze_dependencies(*inputs, **options):
                            findings = unused_dependencies(key, scan_rule, *inputs, **options)
                            self.scans.add(key)
                            return findings

                        patch.setattr(item.module, "scan_unused_dependencies", analyze_dependencies)
                        if key == DECLARATION_CASE:
                            def collect_declarations(path):
                                result = dependency_declarations(scan_rule, path)
                                self.dependency_declarations.add(key)
                                return result

                            patch.setattr(item.module, "_collect_declared_deps", collect_declarations)
                    else:
                        patch.setattr(item.module, "analyze", analyze)
                try:
                    sys.settrace(trace)
                    if args.mode == "candidate" and key == RETAINED_RECEIVER:
                        # The original fixture scans during pytest setup. Replay
                        # its exact source writes at the patched SDK boundary.
                        fixture = item.module.retained_receiver_result.__wrapped__
                        patch.setitem(
                            item.funcargs, "retained_receiver_result",
                            fixture(item.funcargs["tmp_path"]),
                        )
                    return (yield)
                finally:
                    sys.settrace(old_trace)
                    if cli is not None and cli.proved:
                        self.scans.add(key)
                        if key in PACKAGE_CLI_CASES:
                            qualification.add(CLI_PACKAGE_IDENTITY)
                    if control is not None and control.proved:
                        qualification.add(SDK_QUALIFICATION_CONTROLS)
                    if accelerator_replay is not None and accelerator_replay.proved:
                        self.scans.add(key)
                        qualification.update((REFERENCE_ACCELERATOR, SDK_ACCELERATOR_PARITY))
                    if wrapper is not None and wrapper.proved:
                        self.scans.add(key)
                        qualification.update(wrapper.prerequisites)
                        self.benchmark_scans[key] = wrapper.observed
                    if registry_trace is not None and registry_trace.observed is not None:
                        self.scans.add(key)
                        qualification.update((REGISTRY_TRACE_INPUTS, REGISTRY_TRACE_PROOF))
                        self.registry_traces[key] = registry_trace.observed
                    self.qualification_proofs[key] = qualification
                    if len(scans_with_cache) == 2:
                        self.source_edit_cache.add(key)
                    if fact_cache is not None and fact_cache.proved:
                        self.fact_cache_replays.add(key)
                    self.lines[key] = trace.completed

        def pytest_runtest_makereport(self, item, call):
            if args.diagnostics and call.excinfo is not None:
                self.diagnostic_failures[item.nodeid] = call.excinfo.exconly()
            if (
                call.when == "call"
                and call.excinfo
                and call.excinfo.errisinstance(AssertionError)
            ):
                case = cases[item.nodeid]
                failure = call.excinfo.traceback[-1]
                path = failure.path.resolve()
                if path.is_relative_to(args.upstream):
                    source = path.relative_to(args.upstream).as_posix()
                    assertion = f"{source}:{failure.lineno + 1}"
                    if assertion in case["assertions"] or (
                        args.mode == "candidate" and matches_reviewed_failure(case, assertion)
                    ):
                        self.failed_assertions[item.nodeid] = assertion

        def pytest_runtest_logreport(self, report):
            key = report.nodeid
            if report.when != "call" and not report.passed:
                self.outcomes[key] = "error" if report.failed else (
                    "xfailed" if hasattr(report, "wasxfail") else "skipped"
                )
            elif report.skipped:
                self.outcomes[key] = "xfailed" if hasattr(report, "wasxfail") else "skipped"
            elif report.failed:
                self.outcomes[key] = (
                    "xpassed" if report.longreprtext.startswith("[XPASS(strict)]") else "failed"
                )
            elif report.when == "call":
                self.outcomes[key] = "xpassed" if hasattr(report, "wasxfail") else "passed"

    capture = Capture()
    pytest_args = ["-q", "-p", "no:cacheprovider", *cases]
    if args.mode == "candidate":
        pytest_args.insert(0, "--runxfail")
    status = pytest.main(pytest_args, plugins=[capture]) if cases else 0
    report = {}
    for key, case in cases.items():
        lines = capture.lines.get(key, set())
        prerequisites = {}
        for required in case["prerequisites"]:
            proven = required in lines or required in capture.qualification_proofs.get(key, ())
            if required == "installed-sdk":
                proven = args.mode == "candidate"
            elif required in {
                "native-cli-control-pair", "native-cli-workflow", "native-cli-cleanup",
                "native-cli-cleanup-execution",
            }:
                proven = key in capture.scans
            elif required == "shared-framework-fixture":
                proven = key in capture.scans
            elif required == MODULE_LOADER_FIXTURE_PREREQUISITE:
                proven = MODULE_LOADER_TARGET_OWNERSHIP in capture.qualification_proofs.get(key, ())
            elif required == PROJECT_VENV_FIXTURE_PREREQUISITE:
                proven = PROJECT_VENV_REPORT_PROOF in capture.qualification_proofs.get(key, ())
            elif required == UNUSED_DEPENDENCY_PREREQUISITE:
                proven = key in capture.scans
            elif required in DECLARATION_PREREQUISITES:
                proven = key in capture.dependency_declarations
            elif required == "native-framework-evidence":
                proven = key in capture.framework_evidence
            elif required in IMPORT_SCOPE_PREREQUISITES:
                proven = required in capture.import_scope_prerequisites.get(key, ())
            elif required == LIVE_ROUTER:
                proven = key in capture.live_router_receipts
            elif required == "native-unittest-evidence":
                proven = key in capture.unittest_evidence
            elif required == "grep-verification":
                proven = key in capture.grep_scans
            elif required == EXPECTED_COVERAGE_PREREQUISITE:
                proven = key in capture.expected_coverage
            elif required == "grep-verification-disabled":
                proven = key in capture.grep_disables
            elif required == "runtime-trace-import":
                proven = key in capture.trace_imports
            elif required == "runtime-trace-disabled":
                proven = key in capture.trace_disables
            elif required == SOURCE_EDIT_CACHE:
                proven = key in capture.source_edit_cache
            elif required in FACT_CACHE_PROOFS:
                proven = key in capture.fact_cache_replays
            elif required == CHANGED_FILE_SCOPE:
                proven = key in capture.changed_file_scopes
            elif required == CONFIG_RECOVERY_PROOF:
                proven = key in capture.config_recoveries
            elif required == SDK_CLI_PARITY:
                proven = key in capture.sdk_cli_parity
            elif required in {PROVIDER_METHOD_EVIDENCE, FACTORY_METHOD_EXECUTION}:
                proven = key in capture.provider_method_proofs
            elif required in PROVIDER_RUNTIME_PREREQUISITES:
                proven = key in capture.provider_runtime_proofs
            elif required == "runtime-trace-rejected":
                proven = key in capture.trace_rejections
            prerequisites[required] = "passed" if proven else "blocked"
        reached = [assertion for assertion in case["assertions"] if assertion in lines]
        outcome = capture.outcomes.get(key, "error")
        if (
            key == CONFIG_RECOVERY_CASE
            and outcome == "passed"
            and (CONFIG_OMITTED_ASSERTION in lines) != (args.mode == "reference")
        ):
            outcome = "blocked"
        if key == CLICK_CASE and outcome == "passed" and CLICK_OMITTED not in lines:
            outcome = "blocked"
        proved = (
            key in capture.scans
            and all(value == "passed" for value in prerequisites.values())
            and reached == case["assertions"]
        )
        if args.mode == "candidate" and outcome == "passed":
            if not proved or key == unnamed_receiver.TEST and (
                capture.replacements.get(key, {}).get("original", {}).get("coverage", {}).get("status") == "incomplete"
            ):
                outcome = "blocked"
        report[key] = {
            "status": outcome,
            "assertions": reached,
            "failed_assertion": capture.failed_assertions.get(key),
            "prerequisites": prerequisites,
        }
        if args.mode == "candidate" and "reviewed_replacement" in case:
            row = report[key]
            row["original_candidate_status"] = outcome
            row["original_candidate_assertions"] = reached
            row["candidate_failed_assertion"] = row["failed_assertion"]
            row["replacement_evidence"] = capture.replacements.get(key)
            row["assertions"] = replacement_evidence(key, row)
            row["status"] = "passed" if (
                key in capture.scans
                and all(result == "passed" for result in prerequisites.values())
                and row["assertions"] == case["reviewed_replacement"]["assertions"]
            ) else "blocked"
        if key == CLICK_CASE and args.mode == "reference" and CLICK_OMITTED in lines:
            report[key]["completed_combined_assertion"] = CLICK_OMITTED
        if key in capture.diagnostic_failures:
            report[key]["diagnostic_failure"] = capture.diagnostic_failures[key]
        if key in capture.expected_coverage:
            report[key]["expected_coverage"] = capture.expected_coverage[key]
        if key in capture.benchmark_scans:
            report[key]["benchmark_scans"] = capture.benchmark_scans[key]
        if key in capture.registry_traces:
            report[key]["registry_trace"] = capture.registry_traces[key]
        if key in capture.dispatch_proofs:
            report[key]["dispatch"] = capture.dispatch_proofs[key]
        runtime_results = capture.runtime_results.get(key, ())
        if len(runtime_results) == 1 and (
            outcome == "passed" or outcome == "failed" and key in capture.failed_assertions
        ):
            report[key]["reviewed_runtime"] = runtime_results[0]
    if benchmark is not None:
        report[BENCHMARK_CASE] = run_basic_benchmark(args, benchmark)
    corpus_results = run_framework_corpus_cases(args, corpus)
    report.update(corpus_results)
    manifest_results = run_manifest_cases(args, manifest_cases, scan_candidate)
    report.update(manifest_results)
    smoke_results = replay_core_smoke(args, smoke_cases, scan_candidate) if smoke_cases else {}
    report.update(smoke_results)
    if frozen_package is not None:
        report[FROZEN_PACKAGE_CASE] = replay_frozen_package(
            args, frozen_package, scan_candidate,
            AssertionTrace(args.upstream, {frozen_package["source"]}),
        )
    args.output.write_text(json.dumps(report), encoding="utf-8")
    return int(status) or int(
        benchmark is not None and report[BENCHMARK_CASE]["status"] != "passed"
        or any(result["status"] != "passed" for result in (
            *corpus_results.values(), *manifest_results.values(), *smoke_results.values(),
        ))
        or frozen_package is not None and report[FROZEN_PACKAGE_CASE]["status"] != "passed"
    )


def write_receipt(args):
    from check_dead_code_gate import sha256, validate_revision

    inventory, digest, variant, cases = port_cases(args)
    revision = inventory["reference_revision"]
    validate_revision(args.candidate_revision, "candidate revision")
    artifact_digest = sha256(args.artifact)
    native_cli = args.native_cli if SDK_CLI_PARITY_CASE in cases else None
    native_cli_digest = sha256(native_cli) if native_cli is not None else None
    accelerator_wheel = getattr(args, "accelerator_wheel", None)
    reference_go_engine = getattr(args, "reference_go_engine", None)
    reference_go_digest = sha256(reference_go_engine) if reference_go_engine is not None else None
    accelerator_digest = sha256(accelerator_wheel) if accelerator_wheel is not None else None
    accelerator_lock_digest = sha256(args.upstream / "rust/Cargo.lock") if accelerator_wheel is not None else None
    env = environment()
    with TemporaryDirectory(prefix="skarmory-phase03-") as temporary:
        work = Path(temporary).resolve()
        # Original fixture assertions compare absolute manifest paths. Use the
        # same real temp root for both analyzers so a host alias such as
        # /var -> /private/var does not change the spelling of fixture paths.
        env["TMPDIR"] = str(work)
        commands = {}
        reports = {}
        errors = []
        common = [
            sys.executable, str(SCRIPT), "--upstream", str(args.upstream), "--inventory",
            str(args.inventory), "--variant", args.variant, "--artifact", str(args.artifact),
        ]
        if args.sdk_python is not None:
            common.extend(("--sdk-python", str(args.sdk_python)))
        if getattr(args, "provider_runtime_python", None) is not None:
            common.extend(("--provider-runtime-python", str(args.provider_runtime_python)))
        if args.fastapi_wheels is not None:
            common.extend(("--fastapi-wheels", str(args.fastapi_wheels)))
        if native_cli is not None:
            common.extend(("--native-cli", str(native_cli)))
        if accelerator_wheel is not None:
            common.extend(("--accelerator-wheel", str(accelerator_wheel)))
        if args.diagnostics:
            common.append("--diagnostics")
        for mode in ("reference", "candidate"):
            output = work / (mode + ".json")
            command = [*common, "--mode", mode]
            if mode == "reference" and reference_go_engine is not None:
                command.extend(("--reference-go-engine", str(reference_go_engine)))
            commands[mode] = [*command, "--output", str(output)]

        try:
            platform_id = f"{sys.platform}-{platform.machine()}-cp{sys.version_info.major}{sys.version_info.minor}"
            if platform.python_implementation() != "CPython" or variant["platform"] != platform_id:
                raise ValueError(f"required platform {variant['platform']}, found {platform_id}")
            head = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=args.upstream, text=True)
            if head.strip() != revision:
                raise ValueError("Skylos checkout is at the wrong revision")
            if subprocess.check_output(["git", "status", "--porcelain"], cwd=args.upstream, text=True):
                raise ValueError("Skylos checkout has uncommitted changes")
            lock_digest = hashlib.sha256((args.upstream / "uv.lock").read_bytes()).hexdigest()
            if lock_digest not in variant["environment"]:
                raise ValueError("upstream lock digest differs from the inventory")
        except (OSError, ValueError, subprocess.SubprocessError) as error:
            errors.append(str(error))
        else:
            for mode, command in commands.items():
                try:
                    if mode == "candidate" and variant["layer"] == "sdk":
                        check_candidate_wheel(
                            args.sdk_python, args.artifact, variant["platform"], work, env,
                        )
                    timeout = (
                        SDK_REFERENCE_TIMEOUT_SECONDS
                        if mode == "reference" and variant["layer"] == "sdk" and args.fastapi_wheels is None
                        else WORKER_TIMEOUT_SECONDS
                    )
                    if mode == "reference" and FROZEN_PACKAGE_CASE in cases:
                        timeout = FROZEN_PACKAGE_REFERENCE_TIMEOUT_SECONDS
                    run = subprocess.run(command, cwd=args.upstream, env=env, timeout=timeout, check=False)
                    if run.returncode not in {0, 1}:
                        raise ValueError(f"{mode} conformance runner exited {run.returncode}")
                    reports[mode] = json.loads(Path(command[-1]).read_text(encoding="utf-8"))
                except (OSError, ValueError, subprocess.SubprocessError) as error:
                    errors.append(f"{mode}: {error}")

    if sha256(args.artifact) != artifact_digest:
        errors.append("candidate artifact changed during execution")
    if native_cli is not None and sha256(native_cli) != native_cli_digest:
        errors.append("companion native CLI artifact changed during execution")
    if accelerator_wheel is not None and (
        sha256(accelerator_wheel) != accelerator_digest
        or sha256(args.upstream / "rust/Cargo.lock") != accelerator_lock_digest
    ):
        errors.append("reference accelerator wheel or lock changed during execution")
    if reference_go_engine is not None and sha256(reference_go_engine) != reference_go_digest:
        errors.append("frozen reference Go engine changed during execution")
    results = []
    for case_id, case in cases.items():
        reference = reports.get("reference", {}).get(case_id, {})
        candidate = reports.get("candidate", {}).get(case_id, {})
        if reference.get("status") == "passed" and reference["assertions"] != case["assertions"]:
            errors.append(f"{case_id}: reference passed before all mapped assertions ran")
        result = {
            "case_id": case_id,
            "reference_status": reference.get("status", "error"),
            "reference_assertions": reference.get("assertions", []),
            "reference_failed_assertion": reference.get("failed_assertion"),
            "status": candidate.get("status", "error"),
            "assertions": candidate.get("assertions", []),
            "prerequisites": candidate.get(
                "prerequisites", dict.fromkeys(case["prerequisites"], "blocked")
            ),
        }
        if "manifest_failure" in reference:
            result["reference_failure"] = reference["manifest_failure"]
        if "manifest_failure" in candidate:
            result["candidate_failure"] = candidate["manifest_failure"]
        if "completed_combined_assertion" in reference:
            result["reference_completed_combined_assertion"] = reference["completed_combined_assertion"]
        if args.diagnostics:
            expected_reference = "xfailed" if "reference_xfail" in case else "passed"
            captured_incomplete_reference = (
                case_id == FROZEN_PACKAGE_CASE
                and result["reference_status"] == "blocked"
                and result["reference_assertions"] == case["assertions"]
                and "frozen_package" in reference
            )
            reference_recorded = result["reference_status"] == expected_reference or captured_incomplete_reference
            if not reference_recorded or result["status"] not in {"failed", "blocked", "passed"}:
                errors.append(f"{case_id}: missing or non-executed diagnostic result")
            if "diagnostic_failure" in candidate:
                result["candidate_failure"] = candidate["diagnostic_failure"]
        if "benchmark_scans" in candidate:
            result["benchmark_scans"] = candidate["benchmark_scans"]
        for field in ("registry_proof", "registry_trace", "dispatch", "class_protocol"):
            if field in candidate:
                result[field] = candidate[field]
        if "reviewed_runtime" in candidate:
            result["reviewed_runtime"] = candidate["reviewed_runtime"]
            if candidate.get("failed_assertion"):
                result["candidate_failed_assertion"] = candidate["failed_assertion"]
        if "reviewed_replacement" in case:
            for field in (
                "replacement_evidence", "original_candidate_status",
                "original_candidate_assertions", "candidate_failed_assertion",
            ):
                result[field] = candidate.get(field)
        if (case_id == BENCHMARK_CASE or case_id in MIXED_REGISTRY_CASES or case_id in PROTOCOL_FIELD_CASES
                or case_id in MANIFEST_CASES and case["source"] == BENCHMARK_SOURCE):
            result["benchmark"] = {
                "reference": reference.get("benchmark"),
                "candidate": candidate.get("benchmark"),
            }
        if case["source"] == CORPUS_SOURCE or case_id in MANIFEST_CASES:
            fixture_hashes = candidate.get("fixture_sha256")
            if fixture_hashes and fixture_hashes == reference.get("fixture_sha256"):
                result["fixture_sha256"] = fixture_hashes
            else:
                errors.append(f"{case_id}: missing or different reference and candidate fixture hashes")
        if case["source"] == CORPUS_SOURCE:
            result["corpus"] = {
                "reference": reference.get("corpus"),
                "candidate": candidate.get("corpus"),
            }
        if case_id.startswith(CORE_SMOKE_PREFIX):
            result["smoke"] = {
                "reference": reference.get("smoke"),
                "candidate": candidate.get("smoke"),
            }
            original_hashes = (reference.get("smoke") or {}).get("fixture_sha256")
            candidate_hashes = (candidate.get("smoke") or {}).get("fixture_sha256")
            if not original_hashes or original_hashes != candidate_hashes:
                errors.append(f"{case_id}: standalone source bytes differ between replays")
        if case_id == FROZEN_PACKAGE_CASE:
            original_package = reference.get("frozen_package")
            candidate_package = candidate.get("frozen_package")
            result["frozen_package"] = {"reference": original_package, "candidate": candidate_package}
            if reference.get("reference_failure"):
                result["reference_failure"] = reference["reference_failure"]
            try:
                parity = compare_frozen_package(original_package, candidate_package)
            except ValueError as error:
                errors.append(f"{case_id}: {error}")
            else:
                result["frozen_package"]["candidate_python_findings_match"] = parity
                if parity is not None and result["reference_status"] == "passed":
                    result["status"] = "passed" if parity else "failed"
                    if parity:
                        result["assertions"] = case["assertions"]
                        result["prerequisites"] = dict.fromkeys(case["prerequisites"], "passed")
        if registered_engine_case(case_id, case):
            result["native_test"] = candidate.get("native_test")
        if (case_id == SDK_CLI_PARITY_CASE
                and result["prerequisites"].get(SDK_CLI_PARITY) == "passed"):
            result["native_cli_sha256"] = native_cli_digest
        results.append(result)
    receipt = {
        "schema_version": 1,
        "reference_revision": revision,
        "candidate_revision": args.candidate_revision,
        "inventory_sha256": digest,
        "variant": args.variant,
        "environment": variant["environment"],
        "artifact_sha256": artifact_digest,
        "runner_status": "error" if errors else "passed",
        "runner_errors": errors,
        "reference_command": commands["reference"],
        "candidate_command": commands["candidate"],
        "results": results,
    }
    if args.diagnostics:
        receipt["diagnostic_only"] = True
    if accelerator_wheel is not None:
        receipt["reference_accelerator_sha256"] = accelerator_digest
        receipt["reference_accelerator_lock_sha256"] = accelerator_lock_digest
    if reference_go_digest is not None:
        receipt["reference_go_engine_sha256"] = reference_go_digest
    args.output.write_text(json.dumps(receipt, indent=2) + "\n", encoding="utf-8")
    for error in errors:
        print(error, file=sys.stderr)
    # Leave reconciliation and the publication verdict to the gate.
    return int(args.diagnostics and bool(errors))


def main():
    sys.path.insert(0, str(ROOT / "scripts"))
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--upstream", required=True, type=Path)
    parser.add_argument("--inventory", required=True, type=Path)
    parser.add_argument("--variant", required=True)
    parser.add_argument("--sdk-python", type=Path)
    parser.add_argument("--provider-runtime-python", type=Path)
    parser.add_argument("--native-cli", type=Path)
    parser.add_argument("--fastapi-wheels", type=Path)
    parser.add_argument("--accelerator-wheel", type=Path)
    parser.add_argument("--reference-go-engine", type=Path)
    parser.add_argument("--artifact", required=True, type=Path)
    parser.add_argument("--candidate-revision")
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument("--diagnostics", action="store_true", help="Replay diagnostic ports without release credit")
    parser.add_argument("--mode", choices=("reference", "candidate"), help=argparse.SUPPRESS)
    args = parser.parse_args()
    args.upstream = args.upstream.resolve()
    for name in (
        "inventory", "sdk_python", "provider_runtime_python", "native_cli", "fastapi_wheels",
        "accelerator_wheel", "reference_go_engine", "output", "artifact",
    ):
        path = getattr(args, name)
        if path is not None:
            # Preserve the venv interpreter symlink and its sys.prefix.
            setattr(args, name, path.absolute())
    if not args.mode and args.candidate_revision is None:
        parser.error("--candidate-revision is required for a receipt")
    try:
        return pytest_worker(args) if args.mode else write_receipt(args)
    except (OSError, ValueError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    raise SystemExit(main())
