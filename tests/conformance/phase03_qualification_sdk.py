"""Controls for qualifying the installed SDK against original Skylos fixtures."""

import ast
import codecs
import inspect
import json
import os
from pathlib import Path
from tempfile import TemporaryDirectory
import tomllib
from types import SimpleNamespace

from phase03_core_reachability import SDK_PACKAGE_PREFIX, SDK_PACKAGE_ROOT, native_reachability
from phase03_dispatch import CALLBACK_SOURCE, DISPATCH_PROOF, UNRESOLVED_RECEIVER, callback_definitions, verify_dispatch
from phase03_registry import (
    SDK_PREFIX as REGISTRY_SDK_PREFIX, TYPE_SDK_ABSTENTIONS, TYPE_SDK_CASES, analyzer_definitions,
    type_abstentions, verify_cache_and_workers, verify_sdk_registry, verify_type_evidence,
)
from phase03_wildcards import SOURCE as WILDCARD_SOURCE, patch_wildcard_capture, wildcard_report
from phase03_type_parameters import BRANCH_BASE, CLASS_BOUNDS, SDK_PROOF as TYPE_PARAMETER_SDK_PROOF

SDK_SOURCE_ADMISSION = "installed-sdk-qualification-source-admission"
SYNTAX_ERROR_SOURCES = {
    "test/test_analyzer.py::TestProcFile::test_analyze_marks_syntax_error_incomplete_and_omits_grade":
        "future_syntax.py",
    "test/test_analyzer.py::TestProcFile::test_analyze_marks_ast_compile_error_incomplete_and_omits_grade":
        "duplicate_arguments.py",
}
DOCUMENTATION_SOURCE_PROOF = "installed-sdk-documentation-source-evidence"
STUB_SOURCE = "test/test_python_stub_declarations.py"
STUB_SOURCE_PROOF = "installed-sdk-stub-source-and-declarations"
_STUB_SIBLINGS = f"{STUB_SOURCE}::test_stub_sibling_cannot_replace_runtime_candidates["
REUSED_ANALYZER = "test/test_analyzer.py::TestSkylos::test_instance_can_be_reused_without_leaking_prior_scan_state"
_RUST_SOURCE = "test/test_dead_code_confidence.py"
_RUST_TEST = "test_rust_dead_code_is_experimental_and_hidden_by_default"
_RUST_CASE = f"{_RUST_SOURCE}::{_RUST_TEST}"
_RUST_ASSERTION = 204
_RUST_OMITTED = (205, 207, 208, 214, 215, 216)
_ROLLUP_SOURCE = "test/test_analyzer.py"
_ROLLUP_TEST = "test_analysis_summary_includes_directory_rollups"
_ROLLUP_CASE = f"{_ROLLUP_SOURCE}::TestSkylos::{_ROLLUP_TEST}"
_ROLLUP_ASSERTIONS = (344, 345)
_ROLLUP_OMITTED = (343, 346, 347)
_DOCUMENTED_INSTANCE_CALL = "test/test_dead_code_liveness.py::test_documented_public_method_is_live"
_HIDDEN_PARAMETERS = f"{_RUST_SOURCE}::test_unused_parameters_are_hidden_by_default_with_a_count"
RETAINED_RECEIVER = (
    "test/test_dead_code_uncertainty_output.py::test_retained_receiver_json_reports_uncertainty_and_known_use"
)
_PRAGMA_CASE = "test/test_dispatched_hook_precision.py::test_ignored_unused_method_does_not_protect_its_helper["
_HOOK_CASES = (
    "test/test_dispatched_hook_precision.py::test_dead_magic_method_does_not_protect_its_helper[",
    "test/test_dispatched_hook_precision.py::test_called_constructor_keeps_its_helper[",
)
_PROPERTY_SOURCE = "test/test_python_property_factory_kinds.py"
_CTYPES_SOURCE = "test/test_nested_ctypes_layout.py"
_FUTURE_SOURCE = "test/test_future_callback_decorators.py"
_TYPING_SOURCE = "test/test_typing_protocol_binding_identity.py"
MODULE_LOADER_SOURCE = "test/test_module_loader_proofs.py"
MODULE_LOADER_CASE_PREFIX = f"{MODULE_LOADER_SOURCE}::"
MODULE_LOADER_PROGRESS_PREFIX = (
    f"{MODULE_LOADER_SOURCE}::test_progress_iterator_preserves_only_the_real_provider["
)
MODULE_LOADER_TARGET_OWNERSHIP = "installed-sdk-loader-target-ownership"
IMPORT_BINDING_CACHE_WORKER = "installed-sdk-import-binding-cache-worker-equivalence"
PROJECT_VENV_REPORT_SOURCE = "test/test_project_venv_sources.py"
PROJECT_VENV_REPORT_CASE = (
    f"{PROJECT_VENV_REPORT_SOURCE}::test_virtualenv_selection_preserves_hooks_and_reports_stale_members"
)
PROJECT_VENV_REPORT_PROOF = "installed-sdk-project-venv-report"
BRANCH_IMPORT_FIXTURE = (
    "Generated pkg provider and consumer project. confidence 0. original grep options and no-analysis-errors control."
)
TYPE_CHECKING_IMPORT_FIXTURE = (
    "Generated Python files, including separate providers where specified. original grep toggle and cache disabled."
)
MODULE_LOADER_FIXTURE_PREREQUISITE = (
    "Generated loader and plugin projects or original inline Python AST, preserving loader ordering, implementation binding and retained target controls."
)
PROJECT_VENV_FIXTURE_PREREQUISITE = (
    "Create exact fake local site-packages trees and stale/host sibling controls. prove a directory symlink in the symlink case. Layout parameters use synthetic paths on the same OS."
)
_IGNORE_CASE = (
    "test/test_analyzer.py::TestIgnorePragmas::"
    "test_config_ignore_turns_off_exactly_the_named_rule[SKY-UC001-unreachable]"
)
_UNREACHABLE_RULE = "SKY-UC001"
_UNREACHABLE_LOCATION = ("mod.py", 14)
_SCAN_OPTIONS = {
    "all_advice", "changed_files", "config_file", "enable_quality", "exclude_folders",
    "generated_keep_paths", "grep_cache", "grep_verify", "skip_generated", "trace_file",
}


def validate_sdk_scope(case):
    """Keep the approved Python assertion and the independent deferred Rust assertions."""
    if case["id"] == _RUST_CASE and (
        case["source"] != _RUST_SOURCE
        or case["assertions"] != [f"{_RUST_SOURCE}:{_RUST_ASSERTION}"]
        or case.get("omitted_assertions") != [f"{_RUST_SOURCE}:{n}" for n in _RUST_OMITTED]
        or case.get("audit_deferred_milestone") != "0.8"
    ):
        raise ValueError("The mixed Rust fixture requires its original Python-only scope")
    if case["id"] == _ROLLUP_CASE and (
        case["source"] != _ROLLUP_SOURCE
        or case["assertions"] != [f"{_ROLLUP_SOURCE}:{n}" for n in _ROLLUP_ASSERTIONS]
        or case.get("omitted_assertions") != [f"{_ROLLUP_SOURCE}:{n}" for n in _ROLLUP_OMITTED]
    ):
        raise ValueError("The rollup fixture requires its audited files and dead-code assertions")


def _python_part_of_rust_test(original):
    filename = original.__code__.co_filename
    tree = ast.parse(Path(filename).read_bytes(), filename=filename)
    [test] = [node for node in tree.body if isinstance(node, ast.FunctionDef) and node.name == _RUST_TEST]
    assertions = [node for node in test.body if isinstance(node, ast.Assert)]
    expected = ast.parse('assert "py_dead" in names').body[0]
    if (
        original.__code__.co_firstlineno != test.lineno
        or test.decorator_list
        or tuple(node.lineno for node in assertions) != (_RUST_ASSERTION, *_RUST_OMITTED)
        or ast.dump(assertions[0]) != ast.dump(expected)
    ):
        raise ValueError("The pinned mixed Rust test changed its Python scope")
    # Compile the original fixture setup and assertion at their pinned locations.
    test.body = test.body[:test.body.index(assertions[0]) + 1]
    namespace = {}
    exec(compile(ast.Module(body=[test], type_ignores=[]), filename, "exec", optimize=0),
         original.__globals__, namespace)
    return namespace[_RUST_TEST]


def _dead_code_directory_rollup_test(original):
    filename = original.__code__.co_filename
    tree = ast.parse(Path(filename).read_bytes(), filename=filename)
    [owner] = [node for node in tree.body if isinstance(node, ast.ClassDef) and node.name == "TestSkylos"]
    [test] = [node for node in owner.body if isinstance(node, ast.FunctionDef) and node.name == _ROLLUP_TEST]
    assertions = [node for node in test.body if isinstance(node, ast.Assert)]
    expected = ast.parse('assert api_rollup["files"] == 1\nassert api_rollup["dead_code"] >= 1').body
    if (
        original.__code__.co_firstlineno != test.lineno or test.decorator_list
        or tuple(node.lineno for node in assertions) != tuple(sorted((*_ROLLUP_ASSERTIONS, *_ROLLUP_OMITTED)))
        or [ast.dump(node) for node in assertions if node.lineno in _ROLLUP_ASSERTIONS]
        != [ast.dump(node) for node in expected]
    ):
        raise ValueError("The pinned rollup fixture changed its audited assertions")
    test.body = [node for node in test.body if not isinstance(node, ast.Assert) or node.lineno in _ROLLUP_ASSERTIONS]
    namespace = {}
    exec(compile(ast.Module(body=[test], type_ignores=[]), filename, "exec", optimize=0),
         original.__globals__, namespace)
    return namespace[_ROLLUP_TEST].__get__(original.__self__)


def _candidate_inputs(signature, *args, **kwargs):
    bound = signature.bind(*args, **kwargs)
    bound.apply_defaults()
    original = bound.arguments
    path = original["path"]
    options = {"conf": original.get("conf", original.get("thr", 60))}
    for key, value in original.items():
        if key in _SCAN_OPTIONS:
            options[key] = value
        elif key == "enable_dependency_hallucinations" and not original["enable_ai_defects"]:
            # The upstream default has no effect with the AI-defect family disabled.
            continue
        elif key not in {"self", "path", "conf", "thr"} and value is not False and value is not None:
            raise ValueError(f"Unsupported pinned SDK option {key}")
    if os.environ.get("SKYLOS_ENABLE_VENV_ANALYSIS"):
        raise ValueError("Pinned venv analysis requires a separate source-selection control")
    if jobs := os.environ.get("SKYLOS_JOBS"):
        if not jobs.isascii() or not jobs.isdecimal() or int(jobs) < 1:
            raise ValueError(f"Unsupported pinned SDK worker count {jobs!r}")
        options["workers"] = int(jobs)
    return path, options


def patch_sdk_analysis(patch, item, analyze):
    """Use the installed SDK at the public analyzer boundaries reached by the pinned tests."""
    import skylos.analyzer as reference

    original = reference.analyze
    original_class = reference.Skylos
    public_signature = inspect.signature(original)
    method_signature = inspect.signature(original_class.analyze)
    wildcard = item.nodeid.startswith(f"{WILDCARD_SOURCE}::")
    if wildcard:
        patch_wildcard_capture(patch)

    def analyze_function(*args, **kwargs):
        if wildcard and public_signature.bind(*args, **kwargs).arguments.get("enable_dependency_hallucinations") is not False:
            raise ValueError("The pinned wildcard case must explicitly disable dependency hallucinations")
        path, options = _candidate_inputs(public_signature, *args, **kwargs)
        if item.nodeid.startswith(_STUB_SIBLINGS):
            paths, root = CandidateAnalyzer()._discover_files(path, options.get("exclude_folders"))
            expected = ["api.pyi", "api.py"] if item.callspec.params["stub_first"] else ["api.py", "api.pyi"]
            if root != Path(path) or paths != [root / name for name in expected]:
                raise ValueError("The pinned sibling case did not supply both source paths in its stated order")
        return analyze(path, **options)

    class CandidateAnalyzer:
        def _discover_files(self, path, excludes):
            raise ValueError("The pinned sibling fixture must supply its original collection control")

        def analyze(self, *args, **kwargs):
            path, options = _candidate_inputs(method_signature, self, *args, **kwargs)
            report = analyze(path, **options)
            if item.nodeid.startswith((SDK_PACKAGE_PREFIX, SDK_PACKAGE_ROOT)):
                self._python_reachability_report = native_reachability(json.loads(report), path)
            elif item.nodeid.startswith(_PRAGMA_CASE):
                # The helper enumerates definitions before returning the audited findings.
                self.defs = {
                    key: SimpleNamespace(name=row["name"]) for key, row in json.loads(report)["definitions"].items()
                }
            elif item.nodeid.startswith(REGISTRY_SDK_PREFIX):
                self.defs = analyzer_definitions(json.loads(report))
            elif item.nodeid.startswith(f"{CALLBACK_SOURCE}::"):
                self.defs = callback_definitions(json.loads(report))
            elif item.nodeid.startswith((*_HOOK_CASES, f"{_PROPERTY_SOURCE}::")):
                self.defs = class_binding_definitions(json.loads(report))
            return report

    def reject_original(*args, **kwargs):
        raise ValueError("Pinned fixture called an unadapted Skylos analyzer")

    if item.nodeid == _RUST_CASE:
        patch.setattr(item, "obj", _python_part_of_rust_test(item.obj))
    if item.nodeid == _ROLLUP_CASE:
        patch.setattr(item, "obj", _dead_code_directory_rollup_test(item.obj))
    if item.nodeid == _HIDDEN_PARAMETERS:
        patch.setattr(item.module, "scope_note_lines", lambda report: report["analysis_summary"].get("scope_notes", []))
    for name, value in list(vars(item.module).items()):
        if value is original:
            patch.setattr(item.module, name, analyze_function)
        elif value is original_class:
            patch.setattr(item.module, name, CandidateAnalyzer)
    patch.setattr(reference, "analyze", analyze_function)
    patch.setattr(reference, "Skylos", CandidateAnalyzer)
    if item.nodeid == REUSED_ANALYZER:
        patch.setattr(original_class, "analyze", CandidateAnalyzer.analyze)
    else:
        patch.setattr(original_class, "analyze", reject_original)


def class_binding_definitions(report):
    evidence = {
        (row["file"], row["line"], row["qualified_name"]): row["evidence"]
        for row in report["dead_code_evidence"]["symbols"]
    }
    definitions = {}
    for row in report["definitions"].values():
        descriptor = row.get("declaration") == "property_descriptor"
        definitions[row["name"]] = SimpleNamespace(
            name=row["name"], confidence=row.get("candidate_confidence"), is_descriptor=descriptor,
            references=len(evidence.get((row["file"], row["line"], row["name"]), ())),
            called_by=row.get("dispatch_callers", ()),
            skip_reason="source-proven property descriptor declaration" if descriptor else None,
        )
    return definitions


def verify_constructor_evidence(key, report):
    rows = {row["qualified_name"]: row for row in report["dead_code_evidence"]["symbols"]}
    if key.startswith(_HOOK_CASES[1]):
        for name, line, kind in (("app.Active.__init__", 3, "constructor"), ("app.prepare_value", 1, "direct_call")):
            if (rows[name]["file"], rows[name]["line"]) != ("app.py", line) or {
                "kind": kind, "certainty": "certain",
            } not in rows[name]["evidence"]:
                raise ValueError(f"Native constructor replay did not activate {name}")
    else:
        method = key.split("[", 1)[1].rsplit("-", 1)[0]
        name = f"app.Abandoned.{method}"
        [definition] = [row for row in report["definitions"].values() if row["name"] == name]
        orphan = rows["app.orphan_helper"]
        if ((definition["file"], definition["line"], definition.get("candidate_confidence")) != ("app.py", 3, 0)
                or name in rows or orphan["evidence"] != [{"kind": "no_reachable_callers", "certainty": "certain"}]):
            raise ValueError("A dormant magic method supplied live caller evidence")


def verify_class_binding_evidence(case, report):
    definitions = report["definitions"].values()
    evidence = report["dead_code_evidence"]["symbols"]
    if case["source"] == _CTYPES_SOURCE:
        test = case["id"].split("::", 1)[1].split("[", 1)[0]
        native_layout = test in {
            "test_function_local_fields_inside_a_native_class_remain_reported",
            "test_module_native_layout_retains_the_existing_contract",
            "test_nested_native_layout_keeps_only_the_documented_field",
        }
        native = {
            (row["file"], row["line"], row["qualified_name"])
            for row in evidence
            if row["qualified_name"].endswith("._fields_")
            and {"kind": "framework_class_attribute_declaration", "certainty": "possible"} in row["evidence"]
        }
        declarations = {
            (row["file"], row["line"], row["name"])
            for row in definitions if native_layout and row["name"].endswith(".ACL._fields_")
        }
        if len(declarations) != int(native_layout) or native != declarations or any(file != "paths.py" for file, _, _ in native):
            raise ValueError("Native ctypes field evidence has a different declaration owner")
    elif case["source"] == _FUTURE_SOURCE:
        expected_name = None
        if "registers_only_its_function" in case["id"]:
            expected_name = "app.callback"
        elif case["id"].endswith("::test_executor_member_submit_preserves_registered_callback"):
            expected_name = "app.Runner.run._callback"
        attached = {(row["file"], row["line"], row["name"]) for row in definitions
                    if row.get("declaration") == "future_callback_attachment"}
        expected = {(row["file"], row["line"], row["name"]) for row in definitions
                    if row["name"] == expected_name}
        dispatched = {(row["file"], row["line"], row["qualified_name"]) for row in evidence
                      if any(item["kind"] == "future_callback_dispatch" for item in row["evidence"])}
        if len(expected) != int(expected_name is not None) or attached != expected or dispatched != expected:
            raise ValueError("Native Future evidence attached or dispatched a different callback")
    elif case["source"] == _TYPING_SOURCE:
        protocol_replaced = "typing.Protocol = Parent" in case["id"]
        native_classes = {row["name"] for row in definitions if row.get("declaration") == "typing_protocol"}
        if native_classes != (set() if protocol_replaced else {"app.Repo"}) or any(
            row["name"].rsplit(".", 1)[-1] in {"STALE", "forgotten", "stale"}
            and row.get("declaration") == "typing_protocol_field" for row in definitions
        ):
            raise ValueError("A replaced provider or unrelated binding gained a native typing protocol contract")
    elif case["source"] == _PROPERTY_SOURCE and "test_source_owned_base_class_hooks" in case["id"]:
        metaclass = "class Meta(type)" in case["id"]
        name = "app.Meta.__new__" if metaclass else "app.Base.__init_subclass__"
        kind = "metaclass_creation" if metaclass else "subclass_hook"
        if not any(row["qualified_name"] == name and {"kind": kind, "certainty": "certain"} in row["evidence"]
                   for row in evidence):
            raise ValueError("The source-owned class creation hook did not execute")


def verify_rebound_executor(target, options, scan):
    source = (target / "app.py").read_bytes()
    boundary = b"    def run(self):\n"
    if source.count(boundary) != 1:
        raise ValueError("The pinned executor method no longer has a unique control location")
    with TemporaryDirectory(prefix="skarmory-rebound-executor-") as directory:
        project = Path(directory)
        (project / "app.py").write_bytes(source.replace(boundary, boundary + b"        self._executor = None\n"))
        report = scan(project, options)
        _exact_coverage(project, report, require_complete=False)
        if report["coverage"]["status"] != "incomplete" or any(
            row.get("declaration") == "future_callback_attachment" for row in report["definitions"].values()
        ):
            raise ValueError("A rebound executor supplied a native Future callback")
        verify_cache_and_workers(project, options, report, scan)


def verify_ctypes_conversion_boundary(target, options, scan):
    source = (target / "paths.py").read_bytes()
    empty_constructor = b"ACL().get_value()"
    if source.count(empty_constructor) != 1:
        raise ValueError("The pinned ctypes constructor no longer has a unique control location")
    with TemporaryDirectory(prefix="skarmory-ctypes-conversion-") as directory:
        project = Path(directory)
        (project / "paths.py").write_bytes(source.replace(empty_constructor, b"ACL(object()).get_value()"))
        report = scan(project, options)
        _exact_coverage(project, report, require_complete=False)
        if report["coverage"]["status"] != "incomplete" or not any(
            issue["kind"] == "unresolved_constructor" and issue["path"] == "paths.py"
            and "ctypes field initialization" in issue["message"] for issue in report["coverage"]["issues"]
        ):
            raise ValueError("An explicit ctypes field conversion was reported as a bounded allocation")
        verify_cache_and_workers(project, options, report, scan)


def _exact_coverage(target, report, *, require_complete=True, expected_sources=None, extracted_files=None):
    if expected_sources is not None:
        sources = sorted(expected_sources)
    elif target.is_dir():
        sources = sorted(
            path.relative_to(target).as_posix()
            for path in target.rglob("*")
            if path.suffix in {".py", ".pyi", ".pyw"} and path.is_file()
        )
    elif target.is_file() and target.suffix in {".py", ".pyi", ".pyw"}:
        sources = [target.name]
    else:
        raise ValueError(f"Pinned SDK fixture is not a Python source target: {target}")
    coverage = report["coverage"]
    if (
        not sources or sorted(report["selected_paths"]) != sources
        or coverage["selected_files"] != len(sources)
        or coverage["extracted_files"] != (len(sources) if extracted_files is None else extracted_files)
        or require_complete and (
            coverage["status"] != "complete" or coverage["issues"] or report["analysis_errors"]
        )
    ):
        expected = "complete native coverage" if require_complete else "native coverage of every source"
        raise ValueError(
            f"Expected {expected} for the pinned Python fixture {sources}. "
            f"Found {report['selected_paths']} with {report['coverage']}"
        )


def _verify_rule_scope(target, options, report, scan):
    config = target / "pyproject.toml"
    if (
        tomllib.loads(config.read_text(encoding="utf-8"))
        != {"tool": {"skylos": {"ignore": [_UNREACHABLE_RULE]}}}
        or report["config_sources"] != [str(config)]
        or options.get("enable_quality") is not True
        or options.get("conf") != 0
    ):
        raise ValueError("The pinned rule-ignore fixture did not exercise its original configuration")
    if any(row["rule_id"] == _UNREACHABLE_RULE for row in report["quality"]):
        raise ValueError("The native scan did not honor the pinned SKY-UC001 ignore")
    # Remove only the ignore directive from a copy of the exact original source.
    # Absence in the pinned scan is meaningful only if the same rule runs here.
    with TemporaryDirectory(prefix="skarmory-sdk-qualification-rule-") as directory:
        control = Path(directory).resolve()
        filename, line = _UNREACHABLE_LOCATION
        control_source = control / filename
        control_source.write_bytes((target / filename).read_bytes())
        positive = control / "pyproject.toml"
        positive.write_text("[tool.skylos]\nignore = []\n", encoding="utf-8")
        paired = scan(control, options)
        _exact_coverage(control, paired)
        locations = [
            (Path(row["file"]), row["line"]) for row in paired["quality"]
            if row["rule_id"] == _UNREACHABLE_RULE
        ]
        if (
            paired["config_sources"] != [str(positive)]
            or locations != [(control_source, line)]
        ):
            raise ValueError("The unignored native scan did not report SKY-UC001 at the pinned location")
        if any(
            report[bucket] != paired[bucket] for bucket in ("unused_functions", "unused_classes", "unused_imports")
        ):
            raise ValueError("The pinned SKY-UC001 ignore changed unrelated dead-code findings")


def _module_loader_expected_active_live(key):
    if key.startswith(f"{MODULE_LOADER_SOURCE}::test_imported_source_loader_reaches_only_its_enumerated_folder["):
        return key.endswith("[True]")
    if key.startswith(f"{MODULE_LOADER_SOURCE}::test_nested_registrar_gets_only_the_module_the_loader_returns["):
        return key.endswith("[module]")
    if key.startswith(f"{MODULE_LOADER_SOURCE}::test_discovery_requires_the_loader_call_before_it["):
        return key.endswith("[True]")
    if key.startswith(MODULE_LOADER_PROGRESS_PREFIX):
        return key.endswith("-True]")
    if key == f"{MODULE_LOADER_SOURCE}::test_an_unrelated_reachable_loader_does_not_supply_discovery":
        return False
    raise ValueError(f"No module-loader ownership expectation for {key}")


def _verify_module_loader_ownership(key, report):
    active_live = _module_loader_expected_active_live(key)
    incomplete_expected = module_loader_case_requires_incomplete(key)
    coverage = report["coverage"]
    if incomplete_expected:
        if (
            coverage["status"] != "incomplete"
            or not coverage["issues"]
            or any(
                issue["path"] != "app.py"
                or issue["kind"] not in {
                    "unresolved_call", "unresolved_attribute_write", "unsupported_construct",
                }
                for issue in coverage["issues"]
            )
        ):
            raise ValueError("An unproven progress provider must retain its bounded incomplete coverage")
    elif coverage["status"] != "complete" or coverage["issues"]:
        raise ValueError("A proven progress provider must preserve complete source coverage")
    unused = {row["full_name"] for row in report["unused_classes"]}
    has_unrelated = key.startswith((
        f"{MODULE_LOADER_SOURCE}::test_imported_source_loader_reaches_only_its_enumerated_folder[",
        f"{MODULE_LOADER_SOURCE}::test_nested_registrar_gets_only_the_module_the_loader_returns[",
        MODULE_LOADER_PROGRESS_PREFIX,
    ))
    expected = {"elsewhere.unused.Unused"} if has_unrelated else set()
    if not active_live:
        expected.add("plugins.active.Active")
    if unused != expected:
        raise ValueError(f"Native source loader ownership differs from the pinned case: {unused}")
    active = {
        row["qualified_name"]: row
        for row in report["dead_code_evidence"]["symbols"]
        if row["qualified_name"] == "plugins.active.Active"
    }
    active_discovery = any(
        event.get("kind") == "subclass_discovery"
        for row in active.values()
        for event in row["evidence"]
    )
    if active_live and (len(active) != 1 or not active_discovery):
        raise ValueError("The selected plugin class has no native live evidence")
    if not active_live and active_discovery:
        raise ValueError("An unexecuted or unrelated plugin loader supplied live class evidence")


def module_loader_case_requires_incomplete(key):
    return key.startswith(MODULE_LOADER_PROGRESS_PREFIX) and key.endswith("-False]")


def _verify_project_venv_report(target, report):
    expected_site = (target / ".venv/lib/python3.11/site-packages").resolve()
    stale_site = (target / "venv/lib/python3.11/site-packages").resolve()
    roots = {Path(path).resolve() for path in report.get("external_dependency_roots", ())}
    unused = {row["full_name"] for row in report["unused_functions"]}
    coverage = report["coverage"]
    issues = coverage.get("issues", ())
    if (
        report["selected_paths"] != ["app.py"]
        or roots != {expected_site}
        or stale_site in roots
        or unused != {"app.Handler.removed_hook", "app.Handler.orphan"}
        or coverage["status"] != "incomplete"
        or len(issues) != 1
        or issues[0].get("kind") != "unresolved_subclass_hook"
        or issues[0].get("path") != "app.py"
        or issues[0].get("line") != 3
        or issues[0].get("message")
        != "external package initializer is outside the bounded class model"
    ):
        raise ValueError("The installed SDK report did not preserve project venv ownership and uncertainty")


def verify_public_api_documentation_sources(case, target, report):
    """Check that rendered API evidence points back to the admitted documentation page."""
    target = Path(target).resolve()
    rows = report["dead_code_evidence"]["symbols"]
    documented = {}
    for row in rows:
        events = [event for event in row["evidence"] if event["kind"] == "api_docs_reference"]
        sources = row.get("documentation_sources", [])
        if bool(events) != bool(sources):
            raise ValueError(f"Documentation evidence for {row['qualified_name']} lost its source page")
        if not events:
            continue
        checked = set()
        for source in sources:
            path = Path(source)
            if path.is_absolute() or path.suffix not in {".md", ".rst", ".txt"}:
                raise ValueError(f"Documentation evidence has an invalid source path: {source!r}")
            resolved = (target / path).resolve()
            try:
                relative = resolved.relative_to(target).as_posix()
            except ValueError as error:
                raise ValueError(f"Documentation evidence escapes the admitted project: {source!r}") from error
            if not resolved.is_file():
                raise ValueError(f"Documentation evidence names a missing source page: {source!r}")
            checked.add(relative)
        documented[row["qualified_name"]] = checked

    key = case["id"]
    source = case["source"]
    if source == "test/test_public_api_documentation_precision.py":
        pages = sorted((target / "docs").glob("api.*"))
        if len(pages) != 1 or pages[0].suffix not in {".md", ".rst"} or not pages[0].read_bytes():
            raise ValueError("The pinned documentation fixture did not stage its original API page")
        expected_page = pages[0].relative_to(target).as_posix()
        positive_surface = (
            "::test_real_docs_targets_remain_live_without_rescuing_neighbors[" in key
            or "::test_rendered_markdown_container_roles_remain_supported[" in key
            or "::test_explicit_all_members_selects_undocumented_members[" in key
            or any(
                "::test_mkdocstrings_selection_is_explicit_and_conservative[" in key
                and key.endswith(f"-expected{index}]")
                for index in (0, 3, 5, 6, 11, 12)
            )
        )
        surface = "lib.api.surface_api"
        if positive_surface and documented.get(surface) != {expected_page}:
            raise ValueError("A rendered API target lacks evidence for its actual documentation page")
        if any(paths != {expected_page} for paths in documented.values()):
            raise ValueError("A documentation reference was attributed to a different rendered page")
    elif key.endswith("::test_api_documentation_declares_public_names"):
        expected = {
            "lib.catalog.CATALOG_URL": "docs/api.rst",
            "lib.members.documented_member": "docs/api.rst",
            "lib.roles.linked_function": "docs/api.rst",
            "lib.myst.myst_member": "docs/myst.md",
            "lib.mk.mk_member": "docs/myst.md",
        }
        for name, page in expected.items():
            if documented.get(name) != {page}:
                raise ValueError(f"Rendered API evidence for {name} did not preserve {page}")
        controls = {
            "lib.members._private_member",
            "lib.members.undocumented_member",
            "lib.elsewhere.not_in_docs",
        }
        if controls & documented.keys():
            raise ValueError("Private or unrendered neighboring APIs gained documentation evidence")
    elif key == _DOCUMENTED_INSTANCE_CALL:
        if documented != {"app.App.open_instance_resource": {"docs/config.rst"}}:
            raise ValueError("The documented instance call did not retain its exact source method and page")


def qualification_report(case, path, options, report, scan=None, *, allow_incomplete=False):
    """Prove admission of the exact pinned inputs and project only the required report fields."""
    target = Path(path).resolve()
    key = case["id"]
    cache_worker_verified = False

    def verify_cache_worker_replay():
        nonlocal cache_worker_verified
        if not cache_worker_verified:
            if scan is None:
                raise ValueError("Cache/worker qualification requires the replay scanner")
            verify_cache_and_workers(target, options, report, scan)
            cache_worker_verified = True

    expected_sources = ["app.py"] if key == PROJECT_VENV_REPORT_CASE else None
    syntax_source = SYNTAX_ERROR_SOURCES.get(key)
    if syntax_source is not None:
        expected_sources = [syntax_source]
    stub_fixture = STUB_SOURCE_PROOF in case.get("prerequisites", ())
    if stub_fixture:
        expected_sources = stub_fixture_paths(key)
    _exact_coverage(
        target, report,
        require_complete=not allow_incomplete and syntax_source is None and key not in TYPE_SDK_ABSTENTIONS
        and key not in {UNRESOLVED_RECEIVER, RETAINED_RECEIVER},
        expected_sources=expected_sources,
        extracted_files=0 if syntax_source is not None else None,
    )
    if syntax_source is not None:
        coverage = report["coverage"]
        issues = coverage["issues"]
        if (
            coverage["status"] != "incomplete"
            or [(row["kind"], row["path"], row["line"]) for row in issues]
            != [("parse_error", syntax_source, 1)]
            or issues[0]["column"] < 1
            or any(report[name] for name in (
                "unused_functions", "unused_classes", "unused_imports",
                "unused_variables", "unused_parameters", "unused_files",
            ))
        ):
            raise ValueError("The malformed source must preserve a located native parse error and withhold findings")
    if key == RETAINED_RECEIVER:
        coverage = report["coverage"]
        if coverage["status"] != "incomplete" or not any(
            (issue["kind"], issue["path"], issue["line"]) == ("unresolved_call", "app.py", 3)
            for issue in coverage["issues"]
        ):
            raise ValueError("The opaque receiver call must retain its native coverage diagnostic")
        verify_cache_worker_replay()
    if "grep_verify" in options and (
        report["analysis_summary"]["grep_verify"]["enabled"] is not options["grep_verify"]
    ):
        raise ValueError("Native scan did not preserve the pinned grep setting")
    if TYPE_PARAMETER_SDK_PROOF in case.get("prerequisites", ()):
        verify_type_parameter_fixture(key, target, options, report, scan)
        verify_cache_worker_replay()
    if IMPORT_BINDING_CACHE_WORKER in case.get("prerequisites", ()) and scan is not None:
        if syntax_source is None:
            verify_cache_worker_replay()
        else:
            verify_cache_and_workers(target, options, report, scan, cached_files=0)
    if key == _ROLLUP_CASE:
        verify_cache_worker_replay()
    if stub_fixture:
        verify_cache_worker_replay()
        report = verify_stub_fixture(target, options, report, expected_sources)

    if key.startswith(REGISTRY_SDK_PREFIX):
        verify_sdk_registry(key, target, options, report, scan)
        cache_worker_verified = True
    if key.startswith(_HOOK_CASES) or case["source"] == _PROPERTY_SOURCE:
        if key.startswith(_HOOK_CASES):
            verify_constructor_evidence(key, report)
        else:
            verify_class_binding_evidence(case, report)
        verify_cache_worker_replay()
    if case["source"] in {_CTYPES_SOURCE, _FUTURE_SOURCE, _TYPING_SOURCE}:
        verify_class_binding_evidence(case, report)
        verify_cache_worker_replay()
        if key.endswith("::test_executor_member_submit_preserves_registered_callback"):
            verify_rebound_executor(target, options, scan)
        if key.endswith("::test_function_local_fields_inside_a_native_class_remain_reported"):
            verify_ctypes_conversion_boundary(target, options, scan)
    if DISPATCH_PROOF in case.get("prerequisites", ()):
        verify_dispatch(case, target, options, report, scan)
    if key in TYPE_SDK_CASES:
        if report["selected_paths"] != ["app.py", "routes.py"]:
            raise ValueError("Type registry replay changed the original two selected sources")
        verify_type_evidence(report, TYPE_SDK_CASES[key])
        verify_cache_worker_replay()
    if key in TYPE_SDK_ABSTENTIONS:
        if (
            report["selected_paths"] != ["app.py", "routes.py"]
            or report["coverage"]["status"] != "incomplete"
            or not type_abstentions(report)
        ):
            raise ValueError("Unknown type registry effects require explicit native abstention")
        verify_cache_worker_replay()
    if key == _RUST_CASE and (
        report["selected_paths"] != ["app.py"]
        or not (target / "Cargo.toml").is_file()
        or not (target / "src/main.rs").is_file()
    ):
        raise ValueError("The mixed fixture must keep Rust controls on disk and scan only app.py")
    if key == _IGNORE_CASE:
        _verify_rule_scope(target, options, report, scan)
    if case["source"] == WILDCARD_SOURCE:
        capture = key.partition("::")[2].split("[", 1)[0] in {
            "test_known_provider_namespace_mutation_adds_no_credit",
            "test_replaced_static_factory_body_adds_no_wildcard_credit",
            "test_wildcard_binding_order_and_mutations",
        }
        report = wildcard_report(target, options, report, scan, _exact_coverage, capture=capture)
    if key.startswith(_PRAGMA_CASE) and not any(
        row["full_name"] == "app.Active.unused_method" and row["reason"] == "inline ignore comment"
        for row in report["suppressed"]
    ):
        raise ValueError("The pinned inline pragma did not suppress the abandoned method")
    if case["source"] == "test/test_public_api_documentation_precision.py":
        pages = sorted((target / "docs").glob("api.*"))
        if len(pages) != 1 or pages[0].suffix not in {".md", ".rst"} or not pages[0].read_bytes():
            raise ValueError("The pinned documentation fixture did not stage its original API page")
    if DOCUMENTATION_SOURCE_PROOF in case.get("prerequisites", ()):
        verify_public_api_documentation_sources(case, target, report)
    if case["source"] == "test/test_utf8_bom_sources.py" and (
        not (target / "app.py").read_bytes().startswith(codecs.BOM_UTF8)
        or options.get("trace_file") is not False
    ):
        raise ValueError("The pinned BOM fixture requires original leading bytes and disabled trace")
    if case["source"] == "test/test_python_branch_import_reads.py":
        imports = []
        for row in report["unused_imports"]:
            filename = row["file"]
            if filename not in report["selected_paths"]:
                raise ValueError(f"Pinned import location is outside the native source scope: {filename!r}")
            imports.append({**row, "file": str(target / filename)})
        report = {**report, "unused_imports": imports}
    if case["source"] == MODULE_LOADER_SOURCE:
        _verify_module_loader_ownership(key, report)
        if IMPORT_BINDING_CACHE_WORKER in case.get("prerequisites", ()):
            verify_cache_worker_replay()
    if key == PROJECT_VENV_REPORT_CASE:
        _verify_project_venv_report(target, report)
        verify_cache_worker_replay()
    return json.dumps(report)


def stub_fixture_paths(key):
    test = key.split("::", 1)[1]
    if test.startswith("test_runtime_files_keep_identical_placeholder_warnings["):
        return [f"runtime{test.rsplit('[', 1)[1][:-1]}"]
    if test.startswith("test_stub_annotation_and_ellipsis_bindings_are_not_unused["):
        return ["src/plotly-stubs/basedatatypes.pyi"]
    if test.startswith("test_stub_sibling_cannot_replace_runtime_candidates["):
        return ["api.py", "api.pyi"]
    return ["contracts.pyi"]


def verify_stub_fixture(target, options, report, paths):
    if options.get("conf") != 0 or options.get("grep_verify") is not False or options.get("workers") != 1:
        raise ValueError("Stub qualification requires the pinned confidence, grep and worker settings")
    if paths != ["api.py", "api.pyi"]:
        return report

    expected = {
        (name, kind, path, declaration)
        for name, kind in (("api._value", "variable"), ("api._function", "function"), ("api._Class", "class"))
        for path, declaration in (("api.py", None), ("api.pyi", "stub_declaration"))
    }
    rows = report["definitions"].values()
    identities = {(row["name"], row["type"], row["file"], row.get("declaration")) for row in rows}
    if not expected <= identities:
        raise ValueError(f"Native stub and runtime definition identities were lost: {expected - identities}")

    # The pinned sibling test compares absolute paths. Keep native paths and
    # identities in the coverage and cache checks above.
    projected = dict(report)
    for bucket in ("unused_variables", "unused_functions", "unused_classes"):
        projected[bucket] = [{**row, "file": str(target / row["file"])} for row in report[bucket]]
    return projected


def verify_type_parameter_fixture(key, target, options, report, scan):
    if options.get("conf") != 0 or options.get("grep_verify") is not False or scan is None:
        raise ValueError("Type parameter qualification requires the original scan options and native controls")
    names = {row["name"] for row in report["definitions"].values() if row["type"] == "type_parameter"}
    unused = {(Path(row["file"]).name, row["full_name"]) for row in report["unused_imports"]}
    if key == CLASS_BOUNDS:
        if report["selected_paths"] != ["contract.py", "manager.py", "manager_runtime.py"]:
            raise ValueError("Generic class bounds must scan the three original modules")
        if options.get("trace_file") is not False or names != {
            "contract.ParentClass.Inputs", "manager.Manager.ParentType", "manager_runtime.Manager.ParentType",
        } or unused != {("manager_runtime.py", "os")}:
            raise ValueError("Generic class bounds changed import reads or type parameter owners")
    elif key == BRANCH_BASE:
        if names != {"pkg.consumer.use.Values.active"} or unused != {("consumer.py", "pkg.left.convert")}:
            raise ValueError("The class base read escaped its type parameter scope")
        source_path = target / "pkg/consumer.py"
        source = source_path.read_bytes()
        original = b"    return Values\n"
        if source.count(original) != 1:
            raise ValueError("The pinned class base fixture lost its unique outer read control location")
        with TemporaryDirectory(prefix="skarmory-type-parameter-outer-") as directory:
            control = Path(directory).resolve()
            for file in report["selected_paths"]:
                path = control / file
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_bytes((target / file).read_bytes())
            (control / "pkg/consumer.py").write_bytes(source.replace(original, b"    return active, Values\n"))
            control_report = scan(control, options)
            _exact_coverage(control, control_report)
            if any(row["full_name"] == "pkg.left.convert" for row in control_report["unused_imports"]):
                raise ValueError("An independent runtime read did not retain the outer import")
    else:
        raise ValueError(f"Unexpected SDK type parameter case: {key}")


def generated_import_fixture_prerequisite(case, path, options, report):
    """Verify the generated import fixtures and the original scan settings."""
    source = case["source"]
    if source not in {
        "test/test_python_branch_import_reads.py",
        "test/test_type_checking_import_bindings.py",
    }:
        return set()
    target = Path(path).resolve()
    if not target.is_dir() or options.get("conf") != 0:
        raise ValueError("Import-binding fixtures require their original confidence-zero project scan")
    sources = sorted(file.relative_to(target).as_posix() for file in target.rglob("*.py") if file.is_file())
    if (
        report["coverage"]["status"] != "complete"
        or report["coverage"]["issues"]
        or report["analysis_errors"]
        or sorted(report["selected_paths"]) != sources
    ):
        raise ValueError("Import-binding fixtures require complete coverage of every generated Python source")

    if source == "test/test_python_branch_import_reads.py":
        expected = {
            "main.py",
            "pkg/__init__.py",
            "pkg/consumer.py",
            "pkg/left.py",
            "pkg/right.py",
        }
        if (
            set(sources) != expected
            or (target / "pkg/__init__.py").read_bytes() != b""
            or (target / "main.py").read_text(encoding="utf-8") != "from pkg.consumer import use\nuse()\n"
            or (target / "pkg/left.py").read_text(encoding="utf-8") != "def convert(value):\n    return value\n"
            or (target / "pkg/right.py").read_text(encoding="utf-8") != "def convert(value):\n    return value + 1\n"
            or options.get("grep_verify") is not False
            or report["analysis_summary"]["grep_verify"]["enabled"] is not False
        ):
            raise ValueError("Branch-import qualification changed the generated provider or scanner controls")
        consumer = ast.parse((target / "pkg/consumer.py").read_bytes())
        providers = {
            node.module
            for node in ast.walk(consumer)
            if isinstance(node, ast.ImportFrom) and node.level == 0
        }
        if not providers.intersection({"pkg.left", "pkg.right"}):
            raise ValueError("Branch-import qualification has no generated local provider import")
        return {BRANCH_IMPORT_FIXTURE}

    if source == "test/test_type_checking_import_bindings.py":
        if (
            "app.py" not in sources
            or options.get("grep_cache") is not False
            or options.get("grep_verify") not in {True, False}
            or report["analysis_summary"]["grep_verify"]["enabled"] is not options["grep_verify"]
        ):
            raise ValueError("Type-only import qualification changed the generated sources or scanner controls")
        app = ast.parse((target / "app.py").read_bytes())
        typing_aliases = {
            alias.asname or alias.name
            for node in ast.walk(app)
            if isinstance(node, ast.ImportFrom) and node.module == "typing"
            for alias in node.names
            if alias.name == "TYPE_CHECKING"
        }
        guarded_import = any(
            isinstance(node, ast.If)
            and isinstance(node.test, ast.Name)
            and node.test.id in typing_aliases
            and any(
                isinstance(child, ast.ImportFrom) and child.level == 0
                for statement in node.body
                for child in ast.walk(statement)
            )
            for node in ast.walk(app)
        )
        if not typing_aliases or not guarded_import:
            raise ValueError("Type-only import qualification has no generated TYPE_CHECKING import")
        return {TYPE_CHECKING_IMPORT_FIXTURE}

    raise ValueError(f"Unsupported import-binding fixture source {source!r}")
