"""Verify installed native evidence for the pinned nested registry cases."""

from pathlib import Path
from tempfile import TemporaryDirectory
from types import SimpleNamespace

SOURCE = "test/test_nested_registry_proof_precision.py"
SDK_PREFIX = f"{SOURCE}::test_unrelated_table_does_not_hide_raw_unused_handler["
PINNED_INPUTS = "Exact generated handler/registry projects, pinned lookup and branch outcomes, original step-budget instrumentation where applicable."
SDK_PROOF = "native-nested-registry-target-and-cache"
ENGINE_PROOF = "native-nested-registry-target"
EVIDENCE_KIND = "nested_dict_getattr_registry"
TYPE_SOURCE = "test/test_closed_type_registries.py"
TYPE_INPUTS = "Generate app.py/routes.py with exact pinned fixture controls. Shell and README text in the non-Python-context case are opaque metadata, never interpreted by other frontends."
TYPE_PROOF = "native-closed-registry-owner-and-target"
TYPE_SDK_CASES = {
    f"{TYPE_SOURCE}::test_closed_type_selection_reports_dead_body_not_selected_callback":
        ({"routes.Bus.send"}, {"app.run.format_selected"}),
    f"{TYPE_SOURCE}::test_receiver_alias_can_invoke_other_type_callback":
        ({"routes.Bus.send"}, {"app.run.format_selected", "app.run.format_later"}),
    f"{TYPE_SOURCE}::test_bool_mro_preserves_int_handler":
        ({"routes.Bus.send"}, {"app.numeric"}),
}
TYPE_SDK_ABSTENTIONS = {
    f"{TYPE_SOURCE}::test_custom_instance_key_abstains_without_running_hash_hooks",
    *(
        f"{TYPE_SOURCE}::test_unknown_input_escape_rebinding_or_nested_output_abstains[{program}]"
        for program in (
            'print(bus.send("text"))-bus.send = unknown_consumer',
            'print(bus.send("text"))-from plugin import consume\\nconsume(bus)',
            'print(bus.send("text"))-print([bus])',
            'print(bus.send(input()))-',
        )
    ),
}
TYPE_BENCHMARK_EVIDENCE = {
    "closure": ({"channels.channel.send"}, {"app.run.normalize_alpha"}),
    "hierarchy": ({"routes.Router.deliver"}, {"app.run.describe_alpha"}),
    "mismatch": ({"routes.HandlerSet.send"}, set()),
    "owner": ({"routes.Router.apply"}, {"app.run.format_alpha"}),
    "private": ({"routes.ConversionTable.convert"}, {"app._encode_alpha"}),
    "rebound": ({"routes.Inbox.handle"}, set()),
    "snapshot": ({"routes.RouteSet.dispatch"}, {"app.run.convert_alpha"}),
}


def registry_targets(report):
    return {
        (row["qualified_name"], row["file"], row["line"])
        for row in report["dead_code_evidence"]["symbols"]
        if {"kind": EVIDENCE_KIND, "certainty": "certain"} in row["evidence"]
    }


def analyzer_definitions(report):
    selected = registry_targets(report)
    return {
        key: SimpleNamespace(
            name=row["name"],
            heuristic_refs={
                f"dead_code_liveness:{EVIDENCE_KIND}": True,
            } if (row["name"], row["file"], row["line"]) in selected else {},
        )
        for key, row in report["definitions"].items()
    }


def verify_sdk_registry(case, target, options, report, scan):
    expected_grep, _, expected_confidence = case.partition("[")[2].removesuffix("]").partition("-")
    if (options.get("conf"), options.get("grep_verify")) != (
        int(expected_confidence), expected_grep == "True",
    ):
        raise ValueError("The native registry replay changed the pinned scan options")
    if report["selected_paths"] != ["dispatch.py", "handlers.py", "unloaded.py"]:
        raise ValueError("The native registry replay did not admit the original three sources")
    if registry_targets(report) != {("handlers.active", "handlers.py", 1)}:
        raise ValueError("Registry evidence must identify the actual handler and no other candidate")
    verify_cache_and_workers(target, options, report, scan)


def verify_cache_and_workers(target, options, report, scan):
    source_count = len(report["selected_paths"])
    with TemporaryDirectory(prefix="skarmory-registry-cache-") as directory:
        for workers, expected_hits in ((1, 0), (4, source_count)):
            replay = scan(target, {**options, "workers": workers, "cache_dir": Path(directory)})
            cache = replay.pop("cache")
            if cache["hits"] != expected_hits or cache["misses"] != source_count - expected_hits or replay != report:
                raise ValueError("Native registry findings, evidence, or coverage changed across workers or cache states")


def verify_type_evidence(report, expected):
    def identities(kind):
        return {
            (row["qualified_name"], row["file"], row["line"])
            for row in report["dead_code_evidence"]["symbols"]
            if {"kind": kind, "certainty": "certain"} in row["evidence"]
        }

    owners = identities("closed_registry_owner")
    targets = identities("closed_registry_target")
    if ({item[0] for item in owners}, {item[0] for item in targets}) != expected:
        raise ValueError(f"Unexpected native type registry owners or targets: {owners}, {targets}")
    definitions = {(row["name"], row["file"], row["line"]) for row in report["definitions"].values()}
    if (owners | targets) - definitions:
        raise ValueError("Type registry evidence refers to a different source declaration")
    return {"owners": sorted(owners), "targets": sorted(targets)}


def type_abstentions(report):
    verify_type_evidence(report, (set(), set()))
    return [
        row for row in report["dead_code_abstentions"]
        if row["kind"] == "closed_type_registry_abstention" and row["path"] == "routes.py"
    ]


def _variants(function, assertion, values):
    cases = {}
    for value in values:
        arguments = (value,) if isinstance(value, str) else value
        variant = "-".join(argument.encode("unicode_escape").decode("ascii") for argument in arguments)
        cases[f"{SOURCE}::{function}[{variant}]"] = (function, arguments, [f"{SOURCE}:{assertion}"])
    return cases


ENGINE_CASES = {
    f"{SOURCE}::test_unrelated_table_is_not_the_source_of_the_lookup": (
        "test_unrelated_table_is_not_the_source_of_the_lookup", (), [f"{SOURCE}:96"],
    ),
    f"{SOURCE}::test_bound_builtin_alias_keeps_its_capture_before_reassignment[from builtins import getattr as lookup-lookup]": (
        "test_bound_builtin_alias_keeps_its_capture_before_reassignment",
        ("from builtins import getattr as lookup", "lookup"), [f"{SOURCE}:141"],
    ),
    **_variants("test_valid_builtin_lookup_arity_keeps_registry_target", 337, (
        "getattr(handlers, name)", "getattr(handlers, name, None)", "hasattr(handlers, name)",
    )),
    **_variants("test_valid_constructor_preserves_executing_method_lookup", 282, (
        ("", "Carrier()"),
        ("def __init__(self): pass", "Carrier()"),
        ("def __init__(self): return None", "Carrier()"),
        ("def __init__(self):\n        if False:\n            return 1", "Carrier()"),
        ("def __init__(self, required): self.required = required", "Carrier(1)"),
        ("def __init__(self, required=1): self.required = required", "Carrier()"),
        ("def __init__(self, required): self.required = required", "Carrier(required=1)"),
    )),
    **_variants("test_actual_table_flow_and_called_factory_callbacks_are_retained", 109, (
        'def inspect():\n    name = TABLE["row"].get("create_method")\n'
        '    return getattr(handlers, name)()\ninspect()\n',
        'def inspect(config):\n    name = config.get("create_method")\n'
        '    return getattr(handlers, name)()\ninspect(TABLE["row"])\n',
        'def factory(config):\n    name = config.get("create_method")\n'
        '    def callback():\n        return getattr(handlers, name)()\n'
        '    return callback\ncallback = factory(TABLE["row"])\ncallback()\n',
        'def factory(config):\n    name = config.get("create_method")\n'
        '    def method(self):\n        return getattr(handlers, self._create_method_name)()\n'
        '    return type("Dynamic", (object,), {"_create_method_name": name, "run": method})\n'
        'Built = factory(TABLE["row"])\nBuilt().run()\n',
    )),
    **_variants("test_inactive_or_rebound_lookup_does_not_retain_handler", 80, (
        'def inspect():\n    name = TABLE["row"].get("create_method")\n'
        '    return getattr(handlers, name)\n',
        'def inspect():\n    name = TABLE["row"].get("create_method")\n'
        '    if False:\n        getattr(handlers, name)\ninspect()\n',
        'def inspect():\n    name = TABLE["row"].get("create_method")\n'
        '    name = "active"\n    return hasattr(handlers, name)\ninspect()\n',
        'def getattr(module, name): return None\n'
        'def inspect():\n    name = TABLE["row"].get("create_method")\n'
        '    return getattr(handlers, name)\ninspect()\n',
        'def inspect():\n    def dead():\n        name = TABLE["row"].get("create_method")\n'
        '        return getattr(handlers, name)\n    return None\ninspect()\n',
        'for config in []:\n    name = config.get("create_method")\n    getattr(handlers, name)\n',
    )),
    **_variants("test_loop_completion_does_not_execute_the_remaining_body", 346, ("break", "continue")),
    **_variants("test_loop_completion_keeps_the_following_outer_lookup", 374, ("break", "continue")),
    **{
        f"{SOURCE}::test_source_callee_completion_controls_following_lookup[{body}-{variant}]": (
            "test_source_callee_completion_controls_following_lookup", (body, {"handlers.obsolete"}), [f"{SOURCE}:461"],
        )
        for body, variant in (("return None", "expected1"), ("return 1", "expected2"))
    },
    f"{SOURCE}::test_imported_list_tuple_registry_and_nested_config_values": (
        "test_imported_list_tuple_registry_and_nested_config_values", (), [f"{SOURCE}:119"],
    ),
    f"{SOURCE}::test_relative_import_preserves_real_module_and_table_binding": (
        "test_relative_import_preserves_real_module_and_table_binding", (), [f"{SOURCE}:222"],
    ),
    **{
        f"{SOURCE}::test_package_attribute_needs_its_actual_submodule_import[{import_line}-{receiver}-{variant}]": (
            "test_package_attribute_needs_its_actual_submodule_import",
            (import_line, receiver, {"pkg.handlers.obsolete"}), [f"{SOURCE}:204"],
        )
        for import_line, receiver, variant in (
            ("import pkg.handlers", "pkg.handlers", "expected1"), ("from pkg import handlers", "handlers", "expected2"),
        )
    },
}

ENGINE_ABSTENTION_CASES = {
    **_variants("test_invalid_constructor_cannot_supply_an_executing_method", 256, (
        ("def __init__(self, required): pass", "Carrier()"),
        ("", "Carrier(1)"),
        ("", "Carrier(unexpected=1)"),
        ("def __init__(self, required): pass", "Carrier(1, required=2)"),
        ("def __init__(self, required): pass", "Carrier(required=1, unexpected=2)"),
        ("def __init__(self): return 1", "Carrier()"),
        ("def __init__(self): return unknown()", "Carrier()"),
        ("def __init__(self): raise ValueError()", "Carrier()"),
        ("def __init__(self):\n        if unknown:\n            return 1", "Carrier()"),
    )),
    **_variants("test_invalid_builtin_or_table_get_arity_cannot_retain_target", 301, (
        "getattr(handlers, name, None, 1)",
        "hasattr(handlers, name, 1)",
        "getattr(handlers, name, unexpected=True)",
        'getattr(handlers, TABLE["row"].get("create_method", None, 1))',
        'getattr(handlers, TABLE["row"].get("create_method", unexpected=True))',
    )),
    **_variants("test_invalid_table_iteration_keywords_cannot_execute_body", 313, ("items", "keys", "values")),
    f"{SOURCE}::test_invalid_table_update_does_not_apply_a_partial_mutation": (
        "test_invalid_table_update_does_not_apply_a_partial_mutation", (), [f"{SOURCE}:320"],
    ),
    f"{SOURCE}::test_source_callee_completion_controls_following_lookup[raise ValueError()-expected0]": (
        "test_source_callee_completion_controls_following_lookup", ("raise ValueError()", set()), [f"{SOURCE}:461"],
    ),
    f"{SOURCE}::test_package_attribute_needs_its_actual_submodule_import[import pkg-pkg.handlers-expected0]": (
        "test_package_attribute_needs_its_actual_submodule_import", ("import pkg", "pkg.handlers", set()), [f"{SOURCE}:204"],
    ),
    **_variants("test_inactive_or_rebound_lookup_does_not_retain_handler", 80, (
        'def inspect(config):\n    name = config.get("create_method")\n'
        '    return getattr(handlers, name)\ninspect(TABLE["row"], unexpected=True)\n',
        'def inspect(handlers):\n    name = TABLE["row"].get("create_method")\n'
        '    return hasattr(handlers, name)\ninspect(object())\n',
        'handlers = object()\ndef inspect():\n    name = TABLE["row"].get("create_method")\n'
        '    return hasattr(handlers, name)\ninspect()\n',
        'from external import mutate\nconfig = TABLE["row"]\nmutate(TABLE)\n'
        'def inspect():\n    name = config.get("create_method")\n    return getattr(handlers, name)\ninspect()\n',
    )),
    **_variants("test_current_receiver_and_builtin_attributes_are_not_stale_proofs", 167, (
        "handlers.obsolete = None", "setattr(handlers, 'obsolete', None)",
        "import builtins\nbuiltins.getattr = lambda *args: None",
        "import builtins\nsetattr(builtins, 'getattr', lambda *args: None)",
    )),
}
ENGINE_CASES.update(ENGINE_ABSTENTION_CASES)
ENGINE_TEST = "phase02::analysis::read_only_registry::pinned_nested_registry_targets"


def replay_engine(key, source, fixture, argv, env, trace):
    import ast
    import hashlib
    import inspect
    import json
    import subprocess
    import sys
    from unittest.mock import patch

    function, arguments, _ = ENGINE_CASES[key]
    original = source[function]
    outcome = None
    hashes = {}
    observed = None
    coverage = None
    abstentions = []

    def native_targets(definitions, parsed):
        nonlocal outcome, hashes, observed, coverage, abstentions
        files = sorted(Path(item.path).resolve().relative_to(fixture).as_posix() for item in parsed)
        expected = {
            "test_unrelated_table_is_not_the_source_of_the_lookup": ["dispatch.py", "handlers.py", "unloaded.py"],
            "test_source_callee_completion_controls_following_lookup": ["app.py", "handlers.py"],
            "test_imported_list_tuple_registry_and_nested_config_values": ["dispatch.py", "handlers.py", "registry.py"],
            "test_package_attribute_needs_its_actual_submodule_import": ["dispatch.py", "pkg/__init__.py", "pkg/handlers.py"],
            "test_relative_import_preserves_real_module_and_table_binding": ["pkg/__init__.py", "pkg/dispatch.py", "pkg/handlers.py", "pkg/registry.py"],
        }.get(function, ["dispatch.py", "handlers.py"])
        if outcome is not None or files != expected:
            raise ValueError("The original nested registry fixture changed its source set")
        hashes = {name: hashlib.sha256((fixture / name).read_bytes()).hexdigest() for name in files}
        outcome = subprocess.run(
            argv, env={**env, "SKARMORY_PHASE03_REGISTRY_FIXTURE": str(fixture)},
            capture_output=True, text=True, timeout=60, check=False,
        )
        if outcome.returncode:
            raise ValueError("The native nested registry test process failed")
        report = json.loads((fixture / "native-registry.json").read_text(encoding="utf-8"))
        coverage = report["coverage"]
        if report["selected_paths"] != files:
            raise ValueError("Native nested registry replay changed the selected source set")
        observed = sorted(registry_targets(report))
        if key in ENGINE_ABSTENTION_CASES:
            abstentions = [
                row
                for row in report["dead_code_abstentions"]
                if row["kind"] == "nested_registry_abstention"
            ]
            if not abstentions or observed:
                raise ValueError("An unresolved registry lookup requires explicit native abstention")
        elif coverage["status"] != "complete" or coverage["issues"]:
            raise ValueError(f"Native registry proof did not cover the original sources: {coverage}")
        for name, file, line in observed:
            definition = definitions.get(name)
            if definition is None or Path(definition.filename).resolve() != fixture / file or definition.line != line:
                raise ValueError("Native nested registry evidence identifies a different definition")
        return [definitions[name] for name, _, _ in observed]

    previous = sys.gettrace()
    failure = None
    try:
        with patch.dict(original.__globals__, {"find_nested_dict_getattr_targets": native_targets}):
            sys.settrace(trace)
            original(fixture, *arguments)
    except (AssertionError, OSError, ValueError) as error:
        failure = str(error)
    finally:
        sys.settrace(previous)
    if outcome is None:
        raise ValueError(f"The pinned nested-registry fixture did not run its native port: {failure}")
    if function == "test_package_attribute_needs_its_actual_submodule_import" and failure is None:
        # Without pytest's assert rewriting, CPython traces the closing comparison line.
        lines, start = inspect.getsourcelines(original)
        definition = ast.parse("".join(lines)).body[0]
        [assertion] = definition.body
        if isinstance(assertion, ast.Assert):
            label = f"{SOURCE}:{start + assertion.lineno - 1}"
            comparison = f"{SOURCE}:{start + assertion.test.end_lineno - 1}"
            if label in ENGINE_CASES[key][2] and comparison in trace.completed:
                trace.completed.add(label)
    return outcome, hashes, {
        "assertion_error": failure, "registry_targets": observed,
        "coverage": coverage, "registry_abstentions": abstentions,
    }


REVIEW_SOURCE = "test/test_closed_type_registry_independent_review.py"
REVIEW_INPUTS = "Sources and original helper negative_names at test/test_closed_type_registry_independent_review.py:29–93. Target source is parsed, not executed."
LIMIT_SOURCE = "test/test_closed_type_registry_proof_limits.py"
LIMIT_INPUTS = "Generate the exact bounded fixture with negative_names, then exercise the real bounded proof."
TYPE_ENGINE_CASES = {
    f"{REVIEW_SOURCE}::{function}": (REVIEW_SOURCE, function, (), [f"{REVIEW_SOURCE}:{line}" for line in lines], REVIEW_INPUTS)
    for function, lines in {
        "test_bool_dispatch_reaches_integer_base_handler_and_retains_dead_control": (98, 99),
        "test_class_base_identity_survives_later_name_rebinding": (273, 274),
        "test_custom_hash_lookup_can_invoke_handler_and_requires_abstention": (112,),
        "test_output_container_can_execute_custom_repr_and_requires_abstention": (125,),
        "test_class_decorator_calls_are_not_silently_ignored": (139,),
        "test_class_keyword_body_is_not_silently_ignored": (149,),
        "test_implicit_subclass_hook_calls_are_not_silently_ignored": (162,),
        "test_discarded_user_operator_effect_is_not_silently_ignored": (175,),
        "test_discarded_comprehension_calls_are_not_silently_ignored": (184,),
        "test_effectful_function_annotation_is_not_silently_ignored": (194,),
        "test_implicit_destructor_calls_are_not_silently_ignored": (206,),
        "test_runtime_base_mutation_cannot_reuse_source_declared_mro": (227,),
        "test_literal_identity_does_not_assume_ast_and_compiler_share_constants": (284,),
    }.items()
}
TYPE_ENGINE_CASES.update({
    f"{LIMIT_SOURCE}::{function}": (LIMIT_SOURCE, function, (), [f"{LIMIT_SOURCE}:{line}"], LIMIT_INPUTS)
    for function, line in {
        "test_large_literal_scalar_abstains_before_native_string_method": 25,
        "test_repeated_integer_squaring_abstains_before_unbounded_growth": 18,
        "test_repeated_repr_is_bounded_even_when_each_call_is_pure": 36,
        "test_shared_tuple_key_graph_cannot_expand_outside_proof_budget": 72,
        "test_table_assignments_cannot_accumulate_past_literal_item_bound": 60,
        "test_table_updates_cannot_accumulate_past_literal_item_bound": 47,
    }.items()
})
TYPE_ENGINE_CASES[f"{TYPE_SOURCE}::test_unknown_registration_callable_before_decoration_has_no_negative_proof"] = (
    TYPE_SOURCE, "test_unknown_registration_callable_before_decoration_has_no_negative_proof", (),
    [f"{TYPE_SOURCE}:200"], TYPE_INPUTS,
)
for body in (
    "def print(value):\n    number_handler(1)\nprint(router.deliver('text'))",
    "__builtins__ = {}\nprint(router.deliver('text'))",
):
    escaped = body.encode("unicode_escape").decode("ascii")
    key = f"{TYPE_SOURCE}::test_modeled_builtin_shadowing_produces_no_negative_override[{escaped}]"
    TYPE_ENGINE_CASES[key] = (
        TYPE_SOURCE, "test_modeled_builtin_shadowing_produces_no_negative_override", (body,),
        [f"{TYPE_SOURCE}:230"], TYPE_INPUTS,
    )
for filename, content in (
    ("README.md", "External callers may import and invoke registered callbacks.\n"),
    ("run.sh", 'python -c "from app import run; run()"\n'),
):
    escaped = content.encode("unicode_escape").decode("ascii")
    key = f"{TYPE_SOURCE}::test_nonpython_entrypoint_context_abstains[{filename}-{escaped}]"
    TYPE_ENGINE_CASES[key] = (
        TYPE_SOURCE, "test_nonpython_entrypoint_context_abstains", (filename, content),
        [f"{TYPE_SOURCE}:216"], TYPE_INPUTS,
    )


def replay_type_engine(key, source, fixture, argv, env, trace):
    import hashlib
    import json
    import subprocess
    import sys
    from unittest.mock import patch

    import skylos.deadcode.closed_type_registries as closed
    from test import test_closed_type_registry_independent_review as helper

    source_file, function, arguments, _, _ = TYPE_ENGINE_CASES[key]
    original = source[function]
    outcome = None
    hashes = {}
    observed = None

    def native_unused(definitions, paths, root):
        nonlocal outcome, hashes, observed
        expected = ["app.py", "routes.py"]
        if outcome is not None or Path(root).resolve() != fixture or sorted(
            Path(path).resolve().relative_to(fixture).as_posix() for path in paths
        ) != expected:
            raise ValueError("Type registry controls must run once with their exact original sources")
        hashes = {
            path.name: hashlib.sha256(path.read_bytes()).hexdigest()
            for path in sorted(fixture.iterdir()) if path.is_file()
        }
        outcome = subprocess.run(
            argv, env={**env, "SKARMORY_PHASE03_REGISTRY_FIXTURE": str(fixture)},
            capture_output=True, text=True, timeout=60, check=False,
        )
        if outcome.returncode:
            raise ValueError("The native type registry test process failed")
        report = json.loads((fixture / "native-registry.json").read_text(encoding="utf-8"))
        if report["selected_paths"] != expected:
            raise ValueError("Native type registry scan changed the selected scope")
        owners = [
            row["qualified_name"] for row in report["dead_code_evidence"]["symbols"]
            if any(event["kind"] == "closed_registry_owner" for event in row["evidence"])
        ]
        if owners:
            if report["coverage"]["status"] != "complete":
                raise ValueError("An incomplete type registry proof cannot supply negative findings")
            unused = {
                (row["file"], row["line"]) for row in report["unused_functions"]
            }
            observed = {"owners": owners, "unused": sorted(unused)}
            return {
                identity for identity, definition in definitions.items()
                if (Path(definition.filename).resolve().relative_to(fixture).as_posix(), definition.line) in unused
            }
        abstentions = type_abstentions(report)
        if not abstentions:
            raise ValueError("Absent negative registry proof requires an explicit native abstention")
        observed = {"abstentions": abstentions, "coverage": report["coverage"]}
        return set()

    previous = sys.gettrace()
    failure = None
    try:
        with patch.object(closed, "closed_type_registry_unused", native_unused), patch.object(
            helper, "closed_type_registry_unused", native_unused,
        ), patch.dict(original.__globals__, {"closed_type_registry_unused": native_unused}):
            sys.settrace(trace)
            original(fixture, *arguments)
    except (AssertionError, OSError, ValueError) as error:
        failure = str(error)
    finally:
        sys.settrace(previous)
    if outcome is None:
        raise ValueError(f"The original {source_file} fixture did not run the native type registry port: {failure}")
    return outcome, hashes, {"assertion_error": failure, "registry_proof": observed}
