"""Project scoped native dispatch and callback evidence into the pinned tests."""

from types import SimpleNamespace

from phase03_registry import verify_cache_and_workers

CALLBACK_SOURCE = "test/test_duck_typed_callback_liveness.py"
REFLECTION_SOURCE = "test/test_getattr_reachability.py"
FINITE_SOURCE = "test/test_finite_dispatch.py"
DYNAMIC_SOURCE = "test/test_dead_code_dynamic_dispatch.py"
DISPATCH_PROOF = "native-bounded-dispatch-and-cache"
FINITE_FIXTURES = "Generated source or original tracked benchmarks/dead_code/fixtures/finite_globals_dispatch and finite_method_registry, including original mutations, switches, and completeness check."
PROTOCOL_EDGE = ("external_protocol", "possible")
FINITE_CALL = "finite_dispatch_call"

REFLECTION_CALLS = {
    "test_attribute_pattern_is_bounded_to_receiver_and_spelling": {("dispatch.Dispatcher.do_refund_now", "dispatch.Dispatcher.dispatch")},
    "test_literal_glob_characters_are_not_dispatch_wildcards": {("dispatch.fallback", "dispatch.Dispatcher.dispatch")},
    "test_private_attribute_lookup_uses_actual_mangled_spelling": {("dispatch.Dispatcher.__perform", "dispatch.Dispatcher.dispatch")},
    "test_returned_attribute_and_default_callback_stay_possible": {("dispatch.Dispatcher.perform", None)},
    "test_self_dispatch_does_not_mask_unrelated_module": {("dispatch.Dispatcher.do_refund", "dispatch.Dispatcher.dispatch")},
    "test_sys_modules_dispatch_stays_in_its_known_module": {("dispatch.handle_refund", "dispatch.dispatch")},
    "test_unresolved_or_custom_reflection_preserves_possible_callbacks": {("dispatch.callback", None)},
}


def callback_definitions(report):
    locations = {
        (row["file"], row["line"], row["name"]): row
        for row in report["definitions"].values()
        if row["type"] in {"class", "function"}
    }
    evidence = {
        (row["file"], row["line"], row["qualified_name"]): {
            (entry["kind"], entry["certainty"]) for entry in row["evidence"]
            if entry["kind"] not in {"no_static_references", "no_call_path_from_root"}
        }
        for row in report["dead_code_evidence"]["symbols"]
    }
    definitions = {}
    for location, row in locations.items():
        if row["name"] in definitions:
            raise ValueError("The callback fixture has ambiguous qualified names")
        active = evidence.get(location, set())
        definitions[row["name"]] = SimpleNamespace(
            references=len(active), called_by=set(), calls=set(),
            heuristic_refs={"reachable_from_root"} if active else set(),
        )
    for location, row in locations.items():
        callback = definitions[row["name"]]
        callers = [caller for caller in row.get("dispatch_callers", ()) if caller["kind"] == "external_protocol"]
        if bool(callers) != (PROTOCOL_EDGE in evidence.get(location, set())):
            raise ValueError("Native callback edge is missing its live caller")
        for caller in callers:
            owner = caller["name"]
            callback.heuristic_refs.add("dead_code_liveness:external_protocol")
            if owner is None:
                if caller["file"] not in report["selected_paths"] or caller["line"] != 1:
                    raise ValueError("Callback edge has an invalid module root")
                callback.heuristic_refs.add("top_level_execution")
            elif (caller["file"], caller["line"], owner) in locations:
                callback.called_by.add(owner)
                definitions[owner].calls.add(row["name"])
            else:
                raise ValueError("Callback edge has an invalid source caller")
    return definitions


def finite_calls(report):
    definitions = {(row["name"], row["file"], row["line"]) for row in report["definitions"].values()}
    evidence = {
        (row["qualified_name"], row["file"], row["line"])
        for row in report["dead_code_evidence"]["symbols"]
        if any(entry["kind"] == FINITE_CALL for entry in row["evidence"])
    }
    calls = set()
    for row in report["definitions"].values():
        for caller in row.get("dispatch_callers", ()):
            if caller["kind"] != FINITE_CALL:
                continue
            target = (row["name"], row["file"], row["line"])
            owner = (caller["name"], caller["file"], caller["line"])
            if target not in evidence or (
                owner not in definitions if owner[0] is not None
                else owner[1] not in report["selected_paths"] or owner[2] != 1
            ):
                raise ValueError("Finite dispatch edge lacks a native caller or target")
            calls.add((target[0], owner[0]))
    if {name for name, _ in calls} != {name for name, _, _ in evidence}:
        raise ValueError("Finite dispatch evidence lacks its caller")
    return calls


def dispatch_receipt(report):
    return [
        {name: row[name] for name in ("name", "file", "line", "dispatch_callers")}
        for row in report["definitions"].values() if row.get("dispatch_callers")
    ]


def verify_dispatch(case, target, options, report, scan):
    source = case["source"]
    function, _, variant = case["id"].partition("::")[2].partition("[")
    if source == CALLBACK_SOURCE:
        callback_definitions(report)
    else:
        calls = finite_calls(report)
        if source == REFLECTION_SOURCE:
            expected = REFLECTION_CALLS[function]
        elif source == DYNAMIC_SOURCE and function == "test_self_prefix_dispatch_reaches_subclass_members_in_other_modules":
            expected = {("pkg.widgets.Button.on_click", "pkg.base.Widget.emit")}
        elif source == FINITE_SOURCE and function.startswith("test_globals_"):
            if function == "test_globals_finite_argument_is_followed_across_source_imports":
                expected = {("dispatch.scale_a", "dispatch.transform")}
            elif function == "test_globals_provider_replaced_from_another_module_stays_dead" or variant == "<lambda>3]":
                expected = {("app.scale_b", "app.transform")}
            elif function == "test_globals_dispatch_does_not_invent_calls_for_lookalikes":
                expected = set()
            else:
                expected = {("app.scale_a", "app.transform")}
        elif source == FINITE_SOURCE:
            select = {
                "test_class_name_parameter_is_not_the_module_registry_owner": {"app.Formatter.obsolete"},
                "test_inherited_registry_is_bounded_to_exact_methods_and_owner": {"app.Formatter.render_a", "app.Formatter.render_b"},
                "test_registry_does_not_keep_same_named_method_on_same_file_receiver": {"app.Formatter.render_a", "app.Formatter.render_b"},
                "test_literal_registry_key_does_not_keep_unselected_entry": {"app.Formatter.render_a"},
                "test_subclass_lookup_cannot_claim_overridden_base_method": {"app.Child.render_a" if variant == "method]" else "app.Formatter.obsolete"},
            }
            if function == "test_registry_rebinding_wrong_receiver_and_escaping_table_do_not_rescue":
                select[function] = {"peers.Peer.render_a"} if variant in {"<lambda>1]", "<lambda>2]"} else set()
            expected = {(name, "app.Formatter.render") for name in select.get(function, ())}
        else:
            raise ValueError("Unknown source for the finite dispatch replay")
        if calls != expected:
            raise ValueError(f"Unexpected native dispatch callers and targets: {calls!r} != {expected!r}")
    verify_cache_and_workers(target, options, report, scan)
