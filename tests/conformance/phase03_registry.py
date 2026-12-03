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


def registry_targets(report, certainty="certain"):
    return {
        (row["qualified_name"], row["file"], row["line"])
        for row in report["dead_code_evidence"]["symbols"]
        if {"kind": EVIDENCE_KIND, "certainty": certainty} in row["evidence"]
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


def verify_cache_and_workers(target, options, report, scan, *, cached_files=None):
    source_count = len(report["selected_paths"])
    if cached_files is None:
        cached_files = source_count
    with TemporaryDirectory(prefix="skarmory-registry-cache-") as directory:
        for workers, expected_hits in ((1, 0), (4, cached_files)):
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

EXECUTION_CASES = {
    "test_budget_exhaustion_discards_all_partial_retention": (394, 395, 396),
    "test_nested_uncalled_scopes_are_visited_once": (413, 414),
}
ENGINE_CASES.update({
    f"{SOURCE}::{function}": (function, (), [f"{SOURCE}:{line}" for line in lines])
    for function, lines in EXECUTION_CASES.items()
})
ENGINE_CASES.update({
    f"{SOURCE}::test_bound_builtin_alias_keeps_its_capture_before_reassignment[from builtins import *-getattr]": (
        "test_bound_builtin_alias_keeps_its_capture_before_reassignment",
        ("from builtins import *", "getattr"), [f"{SOURCE}:141"],
    ),
    **{
        f"{SOURCE}::{function}": (function, (), [f"{SOURCE}:{line}"])
        for function, line in {
            "test_builtin_alias_captured_before_provider_replacement_remains_real": 181,
            "test_nested_guaranteed_raise_stops_callers_without_stopping_other_modules": 471,
            "test_failed_source_import_cannot_complete_a_later_importer": 495,
            "test_both_raising_unknown_branches_stop_the_source_caller": 480,
            "test_unknown_early_normal_return_is_not_a_guaranteed_raise": 487,
        }.items()
    },
    **_variants("test_all_terminal_unknown_branches_do_not_execute_following_lookup", 365, (
        ("raise ValueError()", "raise ValueError()"), ("return None", "raise ValueError()"),
        ("return None", "return None"),
    )),
    **_variants("test_inactive_or_rebound_lookup_does_not_retain_handler", 80, (
        'def inspect():\n    name = TABLE["row"].get("create_method")\n'
        '    yield getattr(handlers, name)\ninspect()\n',
    )),
})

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
_UNCERTAIN_FLOW = {
    "test_both_raising_unknown_branches_stop_the_source_caller",
    "test_unknown_early_normal_return_is_not_a_guaranteed_raise",
}


def replay_engine(key, source, fixture, argv, env, trace):
    import ast
    import hashlib
    import inspect
    import json
    import subprocess
    import sys
    from unittest.mock import patch

    import pytest
    from skylos.deadcode import nested_registry_proofs as proof

    function, arguments, _ = ENGINE_CASES[key]
    original = source[function]
    outcome = None
    hashes = {}
    observed = None
    coverage = None
    abstentions = []
    execution = None

    def run_native(steps=None):
        native_env = {**env, "SKARMORY_PHASE03_REGISTRY_FIXTURE": str(fixture)}
        if steps is not None:
            native_env["SKARMORY_PHASE03_REGISTRY_STEPS"] = str(steps)
        process = subprocess.run(argv, env=native_env, capture_output=True, text=True, timeout=60, check=False)
        path = fixture / "native-registry.json"
        if process.returncode:
            return process, None
        report = json.loads(path.read_text(encoding="utf-8"))
        path.unlink()
        return process, report

    def native_targets(definitions, parsed):
        nonlocal outcome, hashes, observed, coverage, abstentions, execution
        files = sorted(Path(item.path).resolve().relative_to(fixture).as_posix() for item in parsed)
        expected = {
            "test_unrelated_table_is_not_the_source_of_the_lookup": ["dispatch.py", "handlers.py", "unloaded.py"],
            "test_source_callee_completion_controls_following_lookup": ["app.py", "handlers.py"],
            "test_imported_list_tuple_registry_and_nested_config_values": ["dispatch.py", "handlers.py", "registry.py"],
            "test_package_attribute_needs_its_actual_submodule_import": ["dispatch.py", "pkg/__init__.py", "pkg/handlers.py"],
            "test_relative_import_preserves_real_module_and_table_binding": ["pkg/__init__.py", "pkg/dispatch.py", "pkg/handlers.py", "pkg/registry.py"],
            "test_all_terminal_unknown_branches_do_not_execute_following_lookup": ["dispatch.py", "handlers.py", "other.py"],
            "test_nested_guaranteed_raise_stops_callers_without_stopping_other_modules": ["app.py", "handlers.py", "other.py"],
            "test_failed_source_import_cannot_complete_a_later_importer": ["app.py", "failing.py", "handlers.py"],
            "test_both_raising_unknown_branches_stop_the_source_caller": ["app.py", "handlers.py"],
            "test_unknown_early_normal_return_is_not_a_guaranteed_raise": ["app.py", "handlers.py"],
        }.get(function, ["dispatch.py", "handlers.py"])
        if outcome is not None or files != expected:
            raise ValueError("The original nested registry fixture changed its source set")
        hashes = {name: hashlib.sha256((fixture / name).read_bytes()).hexdigest() for name in files}
        steps = proof._MAX_STEPS if function == "test_budget_exhaustion_discards_all_partial_retention" else None
        outcome, report = run_native(steps)
        if outcome.returncode:
            raise ValueError("The native nested registry test process failed")
        coverage = report["coverage"]
        execution = report["registry_execution"]
        if report["selected_paths"] != files:
            raise ValueError("Native nested registry replay changed the selected source set")
        observed = sorted(registry_targets(report))
        if steps is not None:
            if coverage["status"] != "incomplete" or observed or registry_targets(report, "possible"):
                raise ValueError("An exhausted registry proof must discard its partial targets")
            control, result = run_native()
            if control.returncode or registry_targets(result) != {("handlers.obsolete", "handlers.py", 2)}:
                raise ValueError("The uncapped control must establish the original registry target")
        elif function in _UNCERTAIN_FLOW:
            if coverage["status"] != "incomplete" or observed or not any(
                row["kind"] == "unresolved_registry_input" for row in coverage["issues"]
            ):
                raise ValueError("An unbound registry input must remain explicitly incomplete")
            observed = sorted(registry_targets(report, "possible"))
        elif key in ENGINE_ABSTENTION_CASES:
            abstentions = [
                row
                for row in report["dead_code_abstentions"]
                if row["kind"] == "nested_registry_abstention"
            ]
            terminal = execution["complete"] and function in {
                "test_invalid_constructor_cannot_supply_an_executing_method",
                "test_source_callee_completion_controls_following_lookup",
            }
            if not (terminal or abstentions) or observed:
                raise ValueError("An unresolved registry lookup requires explicit native abstention")
        elif coverage["status"] != "complete" or coverage["issues"]:
            raise ValueError(f"Native registry proof did not cover the original sources: {coverage}")
        for name, file, line in observed:
            definition = definitions.get(name)
            if definition is None or Path(definition.filename).resolve() != fixture / file or definition.line != line:
                raise ValueError("Native nested registry evidence identifies a different definition")
        return [definitions[name] for name, _, _ in observed]

    def collect_native(definitions, parsed):
        targets = native_targets(definitions, parsed)
        return SimpleNamespace(
            complete=execution["complete"], incomplete_reason=execution["incomplete_reason"],
            targets=targets, steps=execution["steps"],
        )

    previous = sys.gettrace()
    failure = None
    try:
        with patch.object(proof, "collect_nested_registry_targets", collect_native), patch.dict(
            original.__globals__, {"find_nested_dict_getattr_targets": native_targets},
        ), pytest.MonkeyPatch.context() as monkeypatch:
            sys.settrace(trace)
            if function == "test_budget_exhaustion_discards_all_partial_retention":
                original(fixture, monkeypatch)
            else:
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
        "coverage": coverage, "registry_abstentions": abstentions, "registry_execution": execution,
    }


REVIEW_SOURCE = "test/test_closed_type_registry_independent_review.py"
REVIEW_INPUTS = "Sources and original helper negative_names at test/test_closed_type_registry_independent_review.py:29–93. Target source is parsed, not executed."
TRACE_CASE = f"{REVIEW_SOURCE}::test_later_trace_evidence_revokes_cached_negative_registry_proof"
TRACE_INPUTS = REVIEW_INPUTS + " Run real initial analysis, inject one source-owned trace-hit event at the evidence boundary and refresh the active graph."
TRACE_PROOF = "native-registry-refresh-with-verified-trace"
_TRACE_SOURCES = {
    "app.py": (
        "b4b2d1ace1560cf7bcd510d11fe1ab367d19234d4579300c887ea9872b668501",
        "3b015823da6f55f4c6440d3cc6066c24f794f31ad8cb637802af4f227e44e42f",
    ),
    "routes.py": (
        "77657c26878205dba8b5957fb5146c4386ca21f6ef406d85d55d61a877bf76c0",
        "fdbeace1ad73c58e267057f400410e49878fac095e243e63f2401a85907ec58e",
    ),
}
_TRACE_REVISION = "9d0aff59b41e3b46ae91ade3ea173a5cc8405236d24fb56c7a9632acbd4c2ff8"
_TRACED_HANDLER = "app.run.number_handler"


class TraceRegistryReplay:
    def __init__(self, fixture, work, scan):
        self.fixture = fixture.resolve()
        self.cache = work / "cache"
        self.artifact = work / "trace.json"
        self.scan = scan
        self.options = {"conf": 60, "grep_verify": False, "trace_file": False}
        self.defs = {}
        self.unreachable_keys = set()
        self.observed = None

    def install(self, patch, item):
        from skylos import analyzer
        from test import test_closed_type_registry_independent_review as helper

        # The pinned helper stages its source tree before the tested SDK call.
        patch.setattr(helper, "closed_type_registry_unused", lambda *_: set())
        patch.setattr(item.module, "negative_names", helper.negative_names)
        patch.setattr(analyzer, "Skylos", lambda: self)

    @property
    def _python_reachability_report(self):
        return self

    def _scan_pair(self, options, hits):
        reference = self.scan(self.fixture, options)
        candidate = self.scan(self.fixture, {**options, "cache_dir": self.cache, "workers": 4})
        cache = candidate.pop("cache")
        if candidate != reference or cache["hits"] != hits or cache["misses"] != 2 - hits:
            raise ValueError("Registry refresh did not use the same native graph with and without a fact cache")
        if candidate["coverage"]["status"] != "complete" or candidate["selected_paths"] != list(_TRACE_SOURCES):
            raise ValueError("Registry refresh did not analyze both original fixture files")
        return candidate

    def analyze(self, path, thr, grep_verify):
        import hashlib
        import json

        if Path(path).resolve() != self.fixture or (thr, grep_verify) != (60, False) or self.defs:
            raise ValueError("The original registry refresh scan inputs changed")
        for filename, (expected, _) in _TRACE_SOURCES.items():
            if hashlib.sha256((self.fixture / filename).read_bytes()).hexdigest() != expected:
                raise ValueError("The pinned fixture changed before injecting its source-bound trace")
        report = self._scan_pair(self.options, 0)
        verify_type_evidence(report, ({"routes.Router.deliver"}, {"app.run.text_handler"}))
        self.defs = {
            key: SimpleNamespace(simple_name=row["name"].rsplit(".", 1)[-1], name=row["name"],
                                 heuristic_refs={}, references=0)
            for key, row in report["definitions"].items()
        }
        self._update_unreachable(report)
        return json.dumps(report)

    def _update_unreachable(self, report):
        unused = {row["full_name"] for row in report["unused_functions"]}
        self.unreachable_keys = {key for key, row in self.defs.items() if row.name in unused}

    def refresh(self, definitions):
        import json

        injected = [(row.name, row.heuristic_refs) for row in definitions.values() if row.heuristic_refs]
        if definitions is not self.defs or injected != [(_TRACED_HANDLER, {"trace_hit": 1.0})]:
            raise ValueError("The refresh requires one original trace event for the inactive callback")
        self.artifact.write_text(json.dumps({
            "version": 2, "revision": _TRACE_REVISION,
            "fingerprints": {name: digest for name, (_, digest) in _TRACE_SOURCES.items()},
            "calls": [{"file": "app.py", "function": "number_handler", "line": 7}],
        }), encoding="utf-8")
        report = self._scan_pair({**self.options, "trace_file": self.artifact}, 2)
        evidence = report["runtime_evidence"]
        if len(evidence) != 1 or any(
            evidence[0][field] != value for field, value in {
                "file": "app.py", "line": 7, "full_name": _TRACED_HANDLER,
                "kind": "runtime_trace", "provenance": "verified",
            }.items()
        ) or report.get("runtime_evidence_issues"):
            raise ValueError("The native refresh did not match the trace to the exact callback declaration")
        registry = verify_type_evidence(report, ({"routes.Router.deliver"}, {"app.run.text_handler"}))
        self._update_unreachable(report)
        next(row for row in definitions.values() if row.name == _TRACED_HANDLER).references = len(evidence)
        self.observed = {"runtime_evidence": evidence, "registry": registry, "warm_cache_hits": 2}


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
    "type = lambda value: bytes\nprint(router.deliver('text'))",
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
