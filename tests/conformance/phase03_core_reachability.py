"""Replay pinned source reachability assertions against Rust analysis receipts."""

import ast
import hashlib
import json
from pathlib import Path
import subprocess
import sys
from types import SimpleNamespace
from unittest.mock import patch

SOURCE = "test/test_python_reachability.py"
ENGINE_PROOF = "native-core-source-reachability"
ENGINE_TEST = "phase02::tests::pinned_core_source_reachability"
MODULE_IDENTITY_TEST = "phase02::tests::pinned_core_module_identities"
SDK_PACKAGE_PREFIX = f"{SOURCE}::test_analyzer_preserves_real_package_names["
SDK_PACKAGE_ROOT = f"{SOURCE}::test_actual_analyzer_uses_nonstandard_package_root["
_MODULE_ESCAPE = "test_reflection_and_module_escape_are_uncertain_roots"
_FACADE_ESCAPE = "test_escaping_facade_module_protects_reexported_functions"
_MODULE_EXPRESSIONS = {"getattr(worker, requested)()", "vars(worker)", "external(worker)"}
_DYNAMIC_EXPORTS = "test_dynamic_export_list_stays_conservative"
_REBOUND_IMPORT = "test_rebound_import_alias_keeps_its_original_possible_target"
_REBOUND_FUNCTION = "test_rebinding_is_excluded_from_supported_negative_scope"
_CONDITIONAL_IMPORT = "test_unresolved_or_conditional_import_alias_remains_uncertain"
_SHADOWED_CALLEE = "test_shadowed_unknown_reference_does_not_create_new_negative"
_STAR_EXPORT = "test_star_reexport_keeps_public_names_like_named_imports"
_OPAQUE_LAZY_EXPORT = "test_dynamic_module_attribute_preserves_its_returned_function"
_COUNTED_RECURSION = "test_counted_recursive_references_are_edges_not_roots"
_ATTRIBUTE_CREDIT = "test_global_attribute_name_credit_does_not_override_source_identity"
_MODULE_IDENTITY_LINES = {
    "test_authoritative_names_resolve_nonstandard_source_layout": (680, 681, 682, 683, 684),
    "test_explicit_empty_root_module_identity_is_valid": (658, 659, 660),
}
_UNSUPPORTED_BINDING = "test_unsupported_binding_scopes_never_create_new_negative"
_BINDING_BOUNDARIES = {
    "if (leaf := provider):\\n        return leaf()": (1, "unresolved_call", 4),
    "match payload:\\n        case {'item': item, **leaf}:\\n            return leaf()": (0, "unsupported_construct", 3),
}
_IMPORT_EXPRESSIONS = {
    "from missing_package.worker import leaf as alias\\nalias()\\n",
    "if condition:\\n    from worker import leaf as alias\\nalias()\\n",
}
_REBOUND_SCOPES = {"module", "live-function", "dead-function"}
_EXPORT_EXPRESSIONS = {
    "__all__ = computed_names",
    "__all__ = []; __all__.extend(names)",
    "__all__: list[str] = names",
    "__all__ = []; __all__ += names",
}

_ENGINE_LINES = {
    "test_recursive_group_and_dead_call_chain": (72, 73),
    "test_cross_module_aliases_have_caller_ownership": (93,),
    "test_definition_time_and_callback_roots_are_positive": (111, 112),
    "test_dead_reflection_is_not_itself_a_live_root": (218,),
    "test_incomplete_parse_never_proves_unreachable": (267, 268, 269),
    "test_static_export_list_does_not_protect_unrelated_private_group": (431,),
    "test_star_import_in_a_plain_module_keeps_only_what_it_uses": (474, 475),
    _MODULE_ESCAPE: (193, 194),
    _FACADE_ESCAPE: (405, 406),
    _DYNAMIC_EXPORTS: (420, 421),
    _REBOUND_IMPORT: (379, 380),
    _REBOUND_FUNCTION: (236,),
    _CONDITIONAL_IMPORT: (392, 393),
    _SHADOWED_CALLEE: (228, 229),
    _STAR_EXPORT: (459, 462, 463),
    _OPAQUE_LAZY_EXPORT: (533, 534),
    _COUNTED_RECURSION: (174,),
    _ATTRIBUTE_CREDIT: (576, 579),
    _UNSUPPORTED_BINDING: (554, 555),
    **_MODULE_IDENTITY_LINES,
}
_CALLS = {
    "from worker import beta as alias-alias()": ("from worker import beta as alias", "alias()"),
    "import worker as alias-alias.beta()": ("import worker as alias", "alias.beta()"),
}
_DEFINITION_ROOTS = {
    "def receiver(value=leaf()): return value",
    "def receiver(value: leaf()): return value",
    "def receiver() -> leaf(): return None",
    "class Container:\\n    value = leaf()",
    "@leaf()\\ndef receiver(): return None",
}


def engine_assertions(key):
    if not key.startswith(f"{SOURCE}::"):
        return None
    test = key.split("::", 1)[1].split("[", 1)[0]
    if test == "test_definition_time_and_callback_roots_are_positive":
        if key.split("[", 1)[1][:-1] not in _DEFINITION_ROOTS:
            return None
    if test == _UNSUPPORTED_BINDING and key.split("[", 1)[1][:-1] not in _BINDING_BOUNDARIES:
        return None
    lines = _ENGINE_LINES.get(test)
    return [f"{SOURCE}:{line}" for line in lines] if lines else None


def engine_test(key):
    name = key.split("::", 1)[1].split("[", 1)[0]
    return MODULE_IDENTITY_TEST if name in _MODULE_IDENTITY_LINES else ENGINE_TEST


def _test_arguments(key):
    node = key.split("::", 1)[1]
    if "[" not in node:
        return node, ()
    name, parameters = node[:-1].split("[", 1)
    if name == "test_definition_time_and_callback_roots_are_positive":
        return name, (parameters.replace("\\n", "\n"),)
    if name == _MODULE_ESCAPE and parameters in _MODULE_EXPRESSIONS:
        return name, (parameters,)
    if name == _DYNAMIC_EXPORTS and parameters in _EXPORT_EXPRESSIONS:
        return name, (parameters,)
    if name == _REBOUND_IMPORT and parameters in _REBOUND_SCOPES:
        return name, (parameters,)
    if name == _CONDITIONAL_IMPORT and parameters in _IMPORT_EXPRESSIONS:
        return name, (parameters.replace("\\n", "\n"),)
    if name == _UNSUPPORTED_BINDING and parameters in _BINDING_BOUNDARIES:
        return name, (parameters.replace("\\n", "\n"),)
    prefix, _, live = parameters.rpartition("-")
    if live not in {"True", "False"}:
        raise ValueError(f"Unexpected pinned reachability parameter in {key}")
    return name, (live == "True", *(_CALLS[prefix] if prefix else ()))


def native_reachability(report, root):
    root = Path(root).resolve()
    selected = report["selected_paths"]
    coverage = report["coverage"]
    if len(set(selected)) != len(selected) or coverage["selected_files"] != len(selected):
        raise ValueError("Native coverage and selected paths disagree")
    complete = coverage["status"] == "complete"
    if complete != (not coverage["issues"] and coverage["extracted_files"] == len(selected)):
        raise ValueError("Native reachability did not account for all selected sources")
    modules = {}
    functions = set()
    definitions = list(report["definitions"].values())
    for relative in selected:
        path = root / relative
        try:
            tree = ast.parse(path.read_bytes(), filename=str(path))
        except SyntaxError:
            if not any(
                issue["path"] == relative and issue["kind"] == "parse_error"
                and (issue.get("line") or 0) > 0 and (issue.get("column") or 0) > 0
                for issue in coverage["issues"]
            ):
                raise ValueError(f"Native coverage omitted the parse failure for {relative}")
            continue
        top_level = {
            (node.name, node.lineno) for node in tree.body
            if isinstance(node, (ast.FunctionDef, ast.AsyncFunctionDef))
        }
        rows = [
            row for row in definitions
            if row["file"] == relative and row["type"] == "function"
            and (row["name"].rsplit(".", 1)[-1], row["line"]) in top_level
        ]
        modules[path] = SimpleNamespace(names={row["name"].rsplit(".", 1)[0] for row in rows})
        functions.update((row["file"], row["line"], row["name"]) for row in rows)

    dead = set()
    live = set()
    dynamic_lookup = set()
    if complete:
        # The whole-symbol ledger contains explicit negative proofs. Some
        # callable findings carry the weaker bounded-scope decision only in
        # the reported finding. Preserve that decision without inferring
        # anything from a missing row or from incomplete coverage.
        for row in report["unused_functions"]:
            identity = row["file"], row["line"], row["full_name"]
            if (
                identity in functions and row["dead_code_disposition"] == "reported"
                and row.get("dead_code_classification") == "likely_dead"
                and any(item["role"] == "supports_dead" for item in row["dead_code_evidence"])
            ):
                dead.add(identity[2])
    for row in report["dead_code_evidence"]["symbols"]:
        identity = (row["file"], row["line"], row["qualified_name"])
        if identity not in functions:
            continue
        for item in row["evidence"]:
            if (item["kind"], item["certainty"], item.get("details", {}).get("retention_reason")) == (
                "uncertainty", "possible", "unresolved_receiver",
            ):
                dynamic_lookup.add(identity[2])
            if item["certainty"] != "certain":
                continue
            if complete and item["kind"] in {
                "no_static_references", "no_reachable_callers", "unrooted_package_call",
            }:
                dead.add(identity[2])
            if item["kind"] in {"direct_call", "decorator"}:
                live.add(identity[2])
    if dead & live:
        raise ValueError("Native reachability classified the same function as both live and dead")
    return SimpleNamespace(
        complete=complete,
        index=SimpleNamespace(modules=modules),
        unreachable_keys=dead,
        proven_reachable_keys=live,
        dynamic_lookup_keys=dynamic_lookup,
        incomplete_reasons=coverage["issues"],
    )


def _module_identity_report(report, inputs, definitions, root):
    if report["modules"] != inputs or report["issues"]:
        raise ValueError(f"Native graph did not resolve the supplied identities: {report['issues']}")

    # The pinned definition keys retain their original path-based spelling.
    # Match native claims by declaration and verify its canonical name separately.
    original = {
        (Path(definition.filename).relative_to(root).as_posix(), definition.line,
         definition.simple_name): key
        for key, definition in definitions.items()
    }
    native = {}
    for row in report["definitions"].values():
        if row["type"] == "function":
            relative, name, line = row["file"], row["name"], row["line"]
            simple = name.rsplit(".", 1)[-1]
            module = inputs[relative]
            if name != (f"{module}.{simple}" if module else simple):
                raise ValueError(f"Unexpected native function identity for {relative}:{line}: {name}")
            native[relative, line, name] = original[relative, line, simple]
    if set(native.values()) != set(definitions):
        raise ValueError("Native module graph changed the original declaration set")

    def claims(rows, kinds):
        return {
            native[row["file"], row["line"], row["full_name"]]
            for row in rows
            if row["certainty"] == "certain" and row["kind"] in kinds
            and (row["file"], row["line"], row["full_name"]) in native
        }

    unreachable = claims(report["unreachable"], {
        "no_static_references", "no_reachable_callers", "unrooted_package_call",
    })
    reachable = claims(report["evidence"], {"direct_call"})
    if unreachable & reachable:
        raise ValueError("Native module graph returned conflicting reachability evidence")
    return SimpleNamespace(
        complete=True,
        index=SimpleNamespace(modules={
            root / path: SimpleNamespace(names={module}) for path, module in report["modules"].items()
        }),
        unreachable_keys=unreachable,
        proven_reachable_keys=reachable,
    )


def replay_core_engine(key, source, fixture, argv, env, trace):
    test, parameters = _test_arguments(key)
    original = source[test]
    output = fixture / "receipt.json"
    outcome = None
    hashes = {}
    observations = {}

    def retained_callable(report, kind, reason=None):
        retained = [
            (row["qualified_name"], row["file"], row["line"])
            for row in report["dead_code_evidence"]["symbols"]
            if row.get("classification") == "uncertain" and any(
                event["kind"] == kind and event["certainty"] == "possible"
                and (reason is None or event.get("details", {}).get("retention_reason") == reason)
                for event in row["evidence"]
            )
        ]
        if retained != [("worker.leaf", "worker.py", 1)]:
            raise ValueError(f"Native uncertainty did not retain the original callable: {retained}")
        observations.update(retained=retained, coverage=report["coverage"])

    def scan(definitions, files, root, *, module_names=None):
        nonlocal outcome
        if outcome is not None or root != fixture:
            raise ValueError("Unexpected core reachability fixture replay")
        paths = {path.relative_to(root).as_posix(): path for path in files}
        if not paths or set(paths) != {
            path.relative_to(root).as_posix() for path in root.rglob("*.py")
        }:
            raise ValueError("Pinned reachability fixture changed its source universe")
        hashes.update({relative: hashlib.sha256(path.read_bytes()).hexdigest() for relative, path in paths.items()})
        native_env = {**env, "SKARMORY_CORE_FIXTURE": str(root), "SKARMORY_CORE_REPORT": str(output)}
        if test in _MODULE_IDENTITY_LINES:
            if module_names is None or set(module_names) != set(files):
                raise ValueError("Pinned canonical identities did not cover the original fixture")
            identities = {label: module_names[path] for label, path in paths.items()}
            native_env["SKARMORY_CORE_MODULES"] = json.dumps(identities, sort_keys=True)
        if test in {_COUNTED_RECURSION, _ATTRIBUTE_CREDIT}:
            metadata = {
                key: [definition.references, sorted(definition.called_by),
                      getattr(definition, "_attr_name_ref_count", 0)]
                for key, definition in definitions.items()
            }
            if test == _COUNTED_RECURSION:
                expected = {
                    "worker.first": [1, ["worker.second"], 0],
                    "worker.second": [1, ["worker.first"], 0],
                }
            else:
                expected = {f"{side}.tasks.decode_packet": [1, [], 1] for side in ("north", "south")}
            if metadata != expected:
                raise ValueError("Original synthetic reference metadata changed")
        outcome = subprocess.run(
            argv, env=native_env, capture_output=True, text=True, timeout=60, check=False,
        )
        if outcome.returncode:
            raise ValueError("Native core reachability probe failed")
        report = json.loads(output.read_text(encoding="utf-8"))
        if test in _MODULE_IDENTITY_LINES:
            port = _module_identity_report(report, identities, definitions, root)
            observations.update(
                modules=report["modules"], unreachable=sorted(port.unreachable_keys),
                proven_reachable=sorted(port.proven_reachable_keys),
            )
            return port
        if sorted(report["selected_paths"]) != sorted(paths):
            raise ValueError("Native core probe did not select the original fixture paths")
        port = native_reachability(report, root)
        if test in {_MODULE_ESCAPE, _FACADE_ESCAPE}:
            if port.complete or report["coverage"]["extracted_files"] != len(paths) or not any(
                issue["path"] == "app.py" and issue["line"] == 2 and issue["kind"] == "unresolved_call"
                for issue in port.incomplete_reasons
            ):
                raise ValueError("The opaque module escape lost its native call-site diagnostic")
            retained_callable(report, "uncertainty", "unresolved_receiver")
        elif test == _DYNAMIC_EXPORTS:
            if port.complete or report["coverage"]["extracted_files"] != len(paths) or not any(
                issue["path"] == "worker.py" and issue["line"] == 2 and issue["kind"] == "opaque_exports"
                for issue in port.incomplete_reasons
            ):
                raise ValueError("The dynamic export lost its native coverage diagnostic")
            retained_callable(report, "opaque_export_candidate")
        elif test == _REBOUND_IMPORT and parameters == ("dead-function",):
            if not port.complete or "worker.leaf" not in port.unreachable_keys:
                raise ValueError("Rebinding in a dormant owner did not preserve native unreachability")
            observations.update(coverage=report["coverage"])
        elif test in {_REBOUND_IMPORT, _REBOUND_FUNCTION}:
            path = "worker.py" if test == _REBOUND_FUNCTION else "app.py"
            line = 3 if parameters == ("live-function",) else 2
            if port.complete or report["coverage"]["extracted_files"] != len(paths) or not any(
                issue["path"] == path and issue["line"] == line and issue["kind"] == "unresolved_call"
                for issue in port.incomplete_reasons
            ):
                raise ValueError("The rebinding operation lost its native call-site diagnostic")
            retained_callable(report, "uncertainty", "unresolved_callback")
        elif test == _STAR_EXPORT:
            exported = {
                row["qualified_name"] for row in report["dead_code_evidence"]["symbols"]
                if any(event["kind"] == "public_export" for event in row["evidence"])
            }
            if not port.complete or exported != {"package.helpers.public", "package.listed.exported"}:
                raise ValueError(f"Native wildcard export evidence differs: {sorted(exported)}")
            observations.update(exported=sorted(exported), coverage=report["coverage"])
        elif test == _OPAQUE_LAZY_EXPORT:
            if port.complete or report["coverage"]["extracted_files"] != len(paths) or not any(
                issue["path"] == "app.py" and issue["line"] == 1 and issue["kind"] == "unresolved_lazy_export"
                for issue in port.incomplete_reasons
            ):
                raise ValueError("The lazy export lost its source-located diagnostic")
            retained_callable(report, "uncertainty", "unresolved_callback")
        elif test == _UNSUPPORTED_BINDING:
            extracted, kind, line = _BINDING_BOUNDARIES[parameters[0].replace("\n", "\\n")]
            if port.complete or report["coverage"]["extracted_files"] != extracted or not any(
                issue["path"] == "worker.py" and issue["line"] == line and issue["kind"] == kind
                for issue in port.incomplete_reasons
            ):
                raise ValueError("Native binder lost the coverage boundary for the original construct")
            observations.update(coverage=report["coverage"])
        elif test in {_SHADOWED_CALLEE, _CONDITIONAL_IMPORT} or (
            test == _ATTRIBUTE_CREDIT and parameters == (False,)
        ):
            if test == _SHADOWED_CALLEE:
                path, line = "worker.py", 2
            elif test == _CONDITIONAL_IMPORT:
                path, line = "app.py", 3 if parameters[0].startswith("if ") else 2
            else:
                path, line = "app.py", 1
            if port.complete or report["coverage"]["extracted_files"] != len(paths) or not any(
                issue["path"] == path and issue["line"] == line and issue["kind"] == "unresolved_call"
                for issue in port.incomplete_reasons
            ):
                raise ValueError("Unresolved call did not preserve its original coverage location")
            observations.update(coverage=report["coverage"])
        if port.complete and not set(definitions) <= {
            row["name"] for row in report["definitions"].values()
        }:
            raise ValueError("Native core reachability lost an original definition identity")
        return port

    previous = sys.gettrace()
    failure = None
    entrypoint = "analyze_python_reachability" if test in _MODULE_IDENTITY_LINES else "_analyze"
    try:
        with patch.dict(original.__globals__, {entrypoint: scan}):
            sys.settrace(trace)
            original(fixture, *parameters)
    except (AssertionError, OSError, ValueError) as error:
        failure = str(error) or "Native core reachability differed from the pinned assertion"
    finally:
        sys.settrace(previous)
    if outcome is None:
        raise ValueError(f"Original reachability test did not call the native port: {failure}")
    return outcome, hashes, {**observations, "assertion_error": failure}
