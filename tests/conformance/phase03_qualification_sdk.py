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

from phase03_dispatch import CALLBACK_SOURCE, DISPATCH_PROOF, UNRESOLVED_RECEIVER, callback_definitions, verify_dispatch
from phase03_registry import (
    SDK_PREFIX as REGISTRY_SDK_PREFIX, TYPE_SDK_ABSTENTIONS, TYPE_SDK_CASES, analyzer_definitions,
    type_abstentions, verify_cache_and_workers, verify_sdk_registry, verify_type_evidence,
)
from phase03_wildcards import SOURCE as WILDCARD_SOURCE, patch_wildcard_capture, wildcard_report

SDK_SOURCE_ADMISSION = "installed-sdk-qualification-source-admission"
_RUST_SOURCE = "test/test_dead_code_confidence.py"
_RUST_TEST = "test_rust_dead_code_is_experimental_and_hidden_by_default"
_RUST_CASE = f"{_RUST_SOURCE}::{_RUST_TEST}"
_RUST_ASSERTION = 204
_RUST_OMITTED = (205, 207, 208, 214, 215, 216)
_PRAGMA_CASE = "test/test_dispatched_hook_precision.py::test_ignored_unused_method_does_not_protect_its_helper["
_HOOK_CASES = (
    "test/test_dispatched_hook_precision.py::test_dead_magic_method_does_not_protect_its_helper[",
    "test/test_dispatched_hook_precision.py::test_called_constructor_keeps_its_helper[",
)
_PROPERTY_SOURCE = "test/test_python_property_factory_kinds.py"
_CTYPES_SOURCE = "test/test_nested_ctypes_layout.py"
_FUTURE_SOURCE = "test/test_future_callback_decorators.py"
_TYPING_SOURCE = "test/test_typing_protocol_binding_identity.py"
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
        return analyze(path, **options)

    class CandidateAnalyzer:
        def analyze(self, *args, **kwargs):
            path, options = _candidate_inputs(method_signature, self, *args, **kwargs)
            report = analyze(path, **options)
            if item.nodeid.startswith(_PRAGMA_CASE):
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
    for name, value in list(vars(item.module).items()):
        if value is original:
            patch.setattr(item.module, name, analyze_function)
        elif value is original_class:
            patch.setattr(item.module, name, CandidateAnalyzer)
    patch.setattr(reference, "analyze", analyze_function)
    patch.setattr(reference, "Skylos", CandidateAnalyzer)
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


def _exact_coverage(target, report, *, require_complete=True):
    if target.is_dir():
        sources = sorted(path.relative_to(target).as_posix() for path in target.rglob("*.py") if path.is_file())
    elif target.is_file() and target.suffix == ".py":
        sources = [target.name]
    else:
        raise ValueError(f"Pinned SDK fixture is not a Python source target: {target}")
    coverage = report["coverage"]
    if (
        not sources or sorted(report["selected_paths"]) != sources
        or coverage["selected_files"] != len(sources)
        or coverage["extracted_files"] != len(sources)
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


def qualification_report(case, path, options, report, scan=None, *, allow_incomplete=False):
    """Prove admission of the exact pinned inputs and project only the required report fields."""
    target = Path(path).resolve()
    key = case["id"]
    _exact_coverage(
        target, report,
        require_complete=not allow_incomplete and key not in TYPE_SDK_ABSTENTIONS
        and key != UNRESOLVED_RECEIVER,
    )
    if "grep_verify" in options and (
        report["analysis_summary"]["grep_verify"]["enabled"] is not options["grep_verify"]
    ):
        raise ValueError("Native scan did not preserve the pinned grep setting")

    if key.startswith(REGISTRY_SDK_PREFIX):
        verify_sdk_registry(key, target, options, report, scan)
    if key.startswith(_HOOK_CASES) or case["source"] == _PROPERTY_SOURCE:
        if key.startswith(_HOOK_CASES):
            verify_constructor_evidence(key, report)
        else:
            verify_class_binding_evidence(case, report)
        verify_cache_and_workers(target, options, report, scan)
    if case["source"] in {_CTYPES_SOURCE, _FUTURE_SOURCE, _TYPING_SOURCE}:
        verify_class_binding_evidence(case, report)
        verify_cache_and_workers(target, options, report, scan)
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
        verify_cache_and_workers(target, options, report, scan)
    if key in TYPE_SDK_ABSTENTIONS:
        if (
            report["selected_paths"] != ["app.py", "routes.py"]
            or report["coverage"]["status"] != "incomplete"
            or not type_abstentions(report)
        ):
            raise ValueError("Unknown type registry effects require explicit native abstention")
        verify_cache_and_workers(target, options, report, scan)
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
    return json.dumps(report)
