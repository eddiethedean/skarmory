"""Replay the frozen PEP 695/696 visitor assertions against native bindings."""

import ast
import hashlib
import json
import subprocess
import sys
from types import SimpleNamespace
from unittest.mock import patch


SOURCE = "test/test_pep695_type_params.py"
ENGINE_TEST = "phase02::analysis::type_parameter_tests::pinned_type_parameter_import_reads"
ENGINE_PROOF = "native-type-parameter-binding"
SDK_PROOF = "installed-sdk-type-parameter-binding"
DEFAULT_TEST = "test_type_parameter_default_is_an_annotation_reference"
CLASS_BOUNDS = f"{SOURCE}::test_issue_641_class_bounds_keep_imports_live"
BRANCH_BASE = (
    "test/test_python_branch_import_reads.py::"
    "test_type_parameter_in_class_base_is_not_an_outer_import_read"
)

ENGINE_CASES = {
    f"{SOURCE}::{name}": ([f"{SOURCE}:{line}" for line in lines], parameters)
    for name, lines, parameters in (
        ("test_generic_class_scope_shadows_imports_but_not_bound_names",
         (118, 119, 120), {"sample.Container.T"}),
        ("test_generic_definition_defaults_and_decorators_use_outer_scope",
         (159, 160), {"sample.Container.ClassT", "sample.transform.FunctionT"}),
        ("test_generic_function_bounds_and_annotations_use_their_own_type_params",
         (100, 101, 102, 103), {"sample.convert.T", "sample.convert_async.U"}),
        ("test_generic_type_alias_scope_shadows_imports",
         (134, 135, 136), {"sample.Alias.T"}),
        ("test_quoted_type_parameter_bound_is_an_annotation_reference",
         (174,), {"sample.Container.T"}),
        (DEFAULT_TEST, (208,), {"sample.Container.T"}),
    )
}


def replay_type_parameter_engine(key, source, fixture, argv, env, trace):
    name = key.partition("::")[2]
    original = source[name]
    version = sys.version_info[:2]
    if version == (3, 12):
        mode = "injected-default-312" if name == DEFAULT_TEST else "source-312"
    elif version == (3, 13) and name == DEFAULT_TEST:
        mode = "source-default-313"
    else:
        raise ValueError(f"Unexpected interpreter for {key}: {version}")
    fixture_path = fixture / "sample.py"
    result_path = fixture / "references.json"
    outcome = None
    report = None
    frozen_source = None
    default_value = None

    def native_reads(code, injected_default=None):
        nonlocal outcome, report
        if outcome is not None:
            raise ValueError("The pinned visitor called the native engine more than once")
        fixture_path.write_bytes(code.encode())
        native_env = {
            **env,
            "SKARMORY_TYPE_PARAMETER_INPUT": str(fixture_path),
            "SKARMORY_TYPE_PARAMETER_OUTPUT": str(result_path),
            "SKARMORY_TYPE_PARAMETER_MODE": mode,
        }
        if injected_default is not None:
            native_env["SKARMORY_TYPE_PARAMETER_DEFAULT"] = injected_default
        outcome = subprocess.run(
            argv, env=native_env, capture_output=True, text=True, timeout=60, check=False,
        )
        if outcome.returncode or not result_path.is_file():
            raise ValueError(f"Native type parameter replay failed: {outcome.stdout} {outcome.stderr}")
        report = json.loads(result_path.read_text(encoding="utf-8"))
        _, parameters = ENGINE_CASES[key]
        if report["mode"] != mode or set(report["type_parameters"]) != parameters:
            raise ValueError("Native replay changed the type parameter owner or syntax mode")
        kinds = {issue["kind"] for issue in report["issues"]}
        expected = {
            "test_generic_class_scope_shadows_imports_but_not_bound_names": {
                "unresolved_subclass_hook", "unresolved_subscript",
            },
        }.get(name, set())
        if kinds != expected or any(issue["path"] != "sample.py" for issue in report["issues"]):
            raise ValueError(f"Unexpected native coverage issues for {key}: {report['issues']}")
        if mode == "injected-default-312":
            if set(report["read_imports"]) - set(report["original_reads"]) != {f"defaults.{injected_default}"}:
                raise ValueError("The injected default failed its independent no-default control")
        elif report["original_reads"] is not None:
            raise ValueError("Source replay unexpectedly used an AST injection")
        return set(report["read_imports"])

    def capture_parse(code):
        nonlocal frozen_source
        if frozen_source is not None:
            raise ValueError("The 3.12 fixture parsed more than one source")
        frozen_source = code
        return ast.parse(code)

    class NativeVisitor:
        def __init__(self, module, path):
            if (module, path) != ("sample", "sample.py"):
                raise ValueError("The pinned visitor changed source identity")
            self.refs = set()

        def visit(self, tree):
            nonlocal default_value
            parameter, = tree.body[1].type_params
            default = getattr(parameter, "default_value", None)
            if not isinstance(default, ast.Name) or not isinstance(default.ctx, ast.Load):
                raise ValueError("CPython 3.12 did not inject the original default expression")
            if (default.lineno, default.col_offset) != (parameter.lineno, parameter.col_offset):
                raise ValueError("The injected default lost the type parameter location")
            default_value = default.id
            self.refs = {(item, "sample.py") for item in native_reads(frozen_source, default_value)}

    patches = {"_reference_names": native_reads}
    if mode == "injected-default-312":
        patches.update(
            ast=SimpleNamespace(parse=capture_parse, Name=ast.Name, Load=ast.Load, copy_location=ast.copy_location),
            Visitor=NativeVisitor,
        )
    failure = None
    previous_trace = sys.gettrace()
    try:
        with patch.dict(original.__globals__, patches):
            sys.settrace(trace)
            original()
    except (AssertionError, ValueError, OSError) as error:
        failure = repr(error)
    finally:
        sys.settrace(previous_trace)
    if outcome is None:
        raise ValueError(f"The pinned case did not run native extraction: {failure}")
    return outcome, {"sample.py": hashlib.sha256(fixture_path.read_bytes()).hexdigest()}, {
        "assertion_error": failure,
        "type_parameters": report,
        "injected_default": default_value,
    }
