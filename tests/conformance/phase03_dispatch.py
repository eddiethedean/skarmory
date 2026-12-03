"""Project scoped native dispatch and callback evidence into the pinned tests."""

from types import SimpleNamespace
from pathlib import Path
from tempfile import TemporaryDirectory

from phase03_registry import verify_cache_and_workers

CALLBACK_SOURCE = "test/test_duck_typed_callback_liveness.py"
REFLECTION_SOURCE = "test/test_getattr_reachability.py"
FINITE_SOURCE = "test/test_finite_dispatch.py"
DYNAMIC_SOURCE = "test/test_dead_code_dynamic_dispatch.py"
PATTERNS_SOURCE = "test/test_dynamic_patterns.py"
REGISTRATION_SOURCE = "test/test_dead_code_registration_precision.py"
RECEIVER_SOURCE = "test/test_dead_code_unnamed_members.py"
BLIND_REPO_SOURCE = "test/test_blind_repo_dead_code_precision.py"
DISPATCH_PROOF = "native-bounded-dispatch-and-cache"
FINITE_FIXTURES = "Generated source or original tracked benchmarks/dead_code/fixtures/finite_globals_dispatch and finite_method_registry, including original mutations, switches, and completeness check."
PROTOCOL_EDGE = ("external_protocol", "possible")
FINITE_CALL = "finite_dispatch_call"
REGISTRY_DECLARATION = "callback_registry_declaration"
UNRESOLVED_RECEIVER = f"{PATTERNS_SOURCE}::TestWeightedHeuristicRefs::test_heuristic_refs_in_json_output"
UNRELATED_LOOKUP = (
    "test/test_pr1237_liveness_proof_boundaries.py::test_unnamed_methods_remain_dead_beside_an_unrelated_lookup"
)

REFLECTION_CALLS = {
    "test_attribute_pattern_is_bounded_to_receiver_and_spelling": {("dispatch.Dispatcher.do_refund_now", "dispatch.Dispatcher.dispatch")},
    "test_literal_glob_characters_are_not_dispatch_wildcards": {("dispatch.fallback", "dispatch.Dispatcher.dispatch")},
    "test_private_attribute_lookup_uses_actual_mangled_spelling": {("dispatch.Dispatcher.__perform", "dispatch.Dispatcher.dispatch")},
    "test_returned_attribute_and_default_callback_stay_possible": {("dispatch.Dispatcher.perform", None)},
    "test_self_dispatch_does_not_mask_unrelated_module": {("dispatch.Dispatcher.do_refund", "dispatch.Dispatcher.dispatch")},
    "test_sys_modules_dispatch_stays_in_its_known_module": {("dispatch.handle_refund", "dispatch.dispatch")},
    "test_unresolved_or_custom_reflection_preserves_possible_callbacks": {("dispatch.callback", None)},
}
NAMED_REGISTRATIONS = {
    "TestLocalRegistrationDecorators::test_direct_registration_decorator_marks_function_used": (
        {"mod.command", "mod.serve"}, "mod.serve",
    ),
    "TestLocalRegistrationDecorators::test_decorator_factory_registration_marks_function_used": (
        {"mod.resolves", "mod.resolves.inner", "mod.resolve_string"}, "mod.resolve_string",
    ),
}
ENUM_MEMBERS = {
    "test_basic_enum_members_not_flagged": {"mod.Color.RED", "mod.Color.GREEN", "mod.Color.BLUE"},
    "test_int_enum_members_not_flagged": {"mod.Status.PENDING", "mod.Status.ACTIVE"},
    "test_indirect_enum_inheritance": {"mod.Priority.LOW", "mod.Priority.HIGH"},
    "test_flag_enum_members_not_flagged": {"mod.Permission.READ", "mod.Permission.WRITE", "mod.Permission.EXECUTE"},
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
            if entry["kind"] not in {"no_static_references", "no_call_path_from_root", "no_reachable_callers"}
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


def dispatch_receipt(report, *, abstention=False):
    if abstention:
        return {"coverage": report["coverage"], "diagnostics": report["analysis_errors"],
                "calls": sorted(finite_calls(report))}
    return [
        {name: row[name] for name in ("name", "file", "line", "dispatch_callers")}
        for row in report["definitions"].values() if row.get("dispatch_callers")
    ]


def verify_dispatch(case, target, options, report, scan):
    source = case["source"]
    function, _, variant = case["id"].partition("::")[2].partition("[")
    if case["id"] == UNRESOLVED_RECEIVER:
        issues = report["coverage"]["issues"]
        if (report["coverage"]["status"] != "incomplete" or report["selected_paths"] != ["mod.py"]
            or report["unused_functions"] or finite_calls(report)
            or [(row["kind"], row["path"], row["line"]) for row in issues] != [("unresolved_call", "mod.py", 6)]):
            raise ValueError("An unbound receiver must preserve its call-site diagnostic and supply no liveness proof")
        with TemporaryDirectory(prefix="skarmory-receiver-control-") as directory:
            control = Path(directory)
            source_text = (target / "mod.py").read_text(encoding="utf-8")
            (control / "mod.py").write_text(source_text.replace("obj.run()", "Service().run()"), encoding="utf-8")
            resolved = scan(control, options)
        if resolved["coverage"]["status"] != "complete" or not any(
            row["qualified_name"] == "mod.Service.run" and {"kind": "direct_call", "certainty": "certain"} in row["evidence"]
            for row in resolved["dead_code_evidence"]["symbols"]
        ):
            raise ValueError("The resolved control must establish the exact source method")
    elif source == CALLBACK_SOURCE:
        definitions = callback_definitions(report)
        if function == "test_external_callback_reaches_literal_plugin_registry":
            expected = {("plugins.decode_playlist", "playlist.Client.download")} if variant == "True]" else set()
            if finite_calls(report) != expected:
                raise ValueError("Literal plugin registry requires the exact active client-to-handler edge")
            wrapper = {"playlist.load_wrapper"} if variant == "True]" else set()
            if definitions["playlist.Client.download"].called_by != wrapper:
                raise ValueError("Literal plugin registry requires the active external callback caller")
        elif function == "test_local_library_body_already_keeps_callback_alive":
            callback = "playlist.Boto3Client.download"
            if finite_calls(report) != {(callback, "external_m3u8.load")} or definitions[callback].called_by:
                raise ValueError("The source library must reach its client through its own call body")
        elif function == "test_callback_constructor_keeps_its_dependencies":
            nested, live, _ = variant.removesuffix("]").split("-")
            outer_callers = {"playlist.load_wrapper"} if live == "True" else set()
            inner_callers = {"playlist.Decoder.__init__"} if live == nested == "True" else set()
            if (definitions["playlist.Client.download"].called_by != outer_callers
                or definitions["playlist.SecondClient.download"].called_by != inner_callers):
                raise ValueError("The playlist constructor must preserve only its active callback edges")
        elif function == "test_callback_cycle_needs_a_live_caller":
            live, mutual, _ = variant.removesuffix("]").split("-")
            first = "playlist.FirstClient.download"
            second = "playlist.SecondClient.download" if mutual == "True" else first
            edges = {
                (caller, target)
                for target in {first, second} for caller in definitions[target].called_by
            }
            if "top_level_execution" in definitions[first].heuristic_refs:
                edges.add((None, first))
            expected = {(None, first), (first, second), (second, first)} if live == "True" else set()
            if edges != expected:
                raise ValueError("Playlist cycle requires the exact active root and callback edges")
    elif source == REGISTRATION_SOURCE:
        publication = function == "test_external_patch_requires_reachable_owner_and_module_binding"
        callback, kind, certainty = ("app.Active.extra", "registry_publication", "possible") if publication else (
            "app.decorated", REGISTRY_DECLARATION, "certain",
        )
        retained = function == "test_imported_receiver_keeps_inherited_registration_forwarding" or variant.endswith("-False]")
        declarations = {
            (row["qualified_name"], row["file"], row["line"])
            for row in report["dead_code_evidence"]["symbols"]
            if {"kind": kind, "certainty": certainty} in row["evidence"]
        }
        expected = {
            (row["name"], row["file"], row["line"])
            for row in report["definitions"].values()
            if row["name"] == callback and row["file"] == "app.py"
        }
        if len(expected) != 1 or declarations != (expected if retained else set()):
            raise ValueError("Registration evidence must identify the actual decorated declaration")
        if any(row.get("dispatch_callers") for row in report["definitions"].values() if row["name"] == callback):
            raise ValueError("Registration must leave the decorated callback dormant")
    elif source == PATTERNS_SOURCE and function.startswith("TestEnumMemberDetection::"):
        members = {
            (row["qualified_name"], row["file"], row["line"])
            for row in report["dead_code_evidence"]["symbols"]
            if {"kind": "enum_member_declaration", "certainty": "certain"} in row["evidence"]
        }
        definitions = {
            (row["name"], row["file"], row["line"])
            for row in report["definitions"].values() if row["type"] == "variable" and row["file"] == "mod.py"
        }
        if not members <= definitions or {name for name, _, _ in members} != ENUM_MEMBERS[function.rsplit("::", 1)[1]]:
            raise ValueError("Enumeration evidence must identify the class-owned member declarations")
    elif source == PATTERNS_SOURCE and function in NAMED_REGISTRATIONS:
        names, callback = NAMED_REGISTRATIONS[function]
        evidence = {
            row["qualified_name"]: {(item["kind"], item["certainty"]) for item in row["evidence"]}
            for row in report["dead_code_evidence"]["symbols"] if row["file"] == "mod.py"
        }
        declared = {name for name, entries in evidence.items() if (REGISTRY_DECLARATION, "certain") in entries}
        if declared != names or evidence[callback] != {(REGISTRY_DECLARATION, "certain")}:
            raise ValueError("Named registry must record its registrar and callback without executing the callback")
    elif source == PATTERNS_SOURCE and function == "TestInitSubclassRegistry::test_subclasses_not_flagged_unused":
        declared = {
            row["qualified_name"] for row in report["dead_code_evidence"]["symbols"]
            if {"kind": "subclass_registry_declaration", "certainty": "certain"} in row["evidence"]
        }
        if declared != {"registry.EmailHandler", "registry.SlackHandler"}:
            raise ValueError("The class hook must retain exactly the registered subclasses")
    elif source == PATTERNS_SOURCE and function == "TestLocalRegistrationDecorators::test_plain_wrapper_decorator_does_not_mask_unused_function":
        factory_names = {"mod.wraps", "mod.wraps.inner"}
        evidence = {
            row["qualified_name"]: {item["kind"] for item in row["evidence"]}
            for row in report["dead_code_evidence"]["symbols"] if row["file"] == "mod.py"
        }
        if (not all("closed_registry_call" in evidence.get(name, ()) for name in factory_names)
            or REGISTRY_DECLARATION in evidence.get("mod.still_dead", ())
            or finite_calls(report)):
            raise ValueError("The wrapping decorator must run without executing or registering the wrapped callback")
    elif source == PATTERNS_SOURCE and function == "TestUnderscoreVarargSuppression::test_underscore_args_not_flagged":
        parameters = {
            row["name"] for row in report["definitions"].values()
            if row["file"] == "mod.py" and row["type"] == "parameter"
        }
        if parameters != {"mod.fail_render._args", "mod.fail_render._kwargs"} or not any(
            row["qualified_name"] == "mod.fail_render"
            and {"kind": "direct_call", "certainty": "certain"} in row["evidence"]
            for row in report["dead_code_evidence"]["symbols"]
        ):
            raise ValueError("The varargs control requires a reachable source function and both parameter declarations")
    elif source == DYNAMIC_SOURCE and function == "test_module_reflection_through_parameter_keeps_filtered_subclasses":
        selected = {
            row["qualified_name"] for row in report["dead_code_evidence"]["symbols"]
            if {"kind": "subclass_discovery", "certainty": "certain"} in row["evidence"]
        }
        if selected != {"pkg.files_default.Readme", "pkg.files_default.PyProject"}:
            raise ValueError("The consumed generator must select exactly the provider subclasses")
    elif source == DYNAMIC_SOURCE and function == "test_dir_loop_with_startswith_scopes_reflection_to_prefix":
        selected = {
            row["qualified_name"] for row in report["dead_code_evidence"]["symbols"]
            if {"kind": "finite_directory_member", "certainty": "certain"} in row["evidence"]
        }
        if selected != {"pkg.server.Server.cmd_ping"} or finite_calls(report):
            raise ValueError("The consumed directory generator must expose exactly the prefixed name without calling it")
    elif source == DYNAMIC_SOURCE and function == "test_dir_prefix_from_class_attribute_marks_prefixed_members":
        certain = {(row["qualified_name"], edge["kind"]) for row in report["dead_code_evidence"]["symbols"]
                   for edge in row["evidence"] if edge["certainty"] == "certain"}
        targets = {name for name, kind in certain if kind == "finite_reflective_member"}
        if (targets != {"pkg.funcs.TemplateFunctions.tmpl_lower", "pkg.funcs.TemplateFunctions.tmpl_first"}
            or ("pkg.funcs.cached_classproperty.__get__", "closed_registry_call") not in certain
            or finite_calls(report)):
            raise ValueError("The source descriptor must enumerate only methods matching its actual class prefix")
    elif source == RECEIVER_SOURCE:
        targets = {
            "test_unnamed_methods_of_an_escaped_instance_are_reported": {"app.Holder.use", "app.Cache.get"},
            "test_unnamed_method_of_an_instance_captured_by_a_closure_is_reported": {
                "app.make_handler.handler", "app.Browser.open",
            },
        }[function]
        evidence = {
            row["qualified_name"] for row in report["dead_code_evidence"]["symbols"]
            if any(entry["kind"] in {"closed_registry_call", FINITE_CALL} and entry["certainty"] == "certain"
                   for entry in row["evidence"])
        }
        if not targets <= evidence:
            raise ValueError("The live retained receiver must reach its own exact source method")
        if function == "test_unnamed_method_of_an_instance_captured_by_a_closure_is_reported" and finite_calls(report) != {
            ("app.make_handler.handler", None),
        }:
            raise ValueError("The consumed list entry must point to the actual closure")
    elif case["id"] == UNRELATED_LOOKUP:
        evidence = {
            (row["qualified_name"], row["file"], row["line"], event["kind"], event["certainty"])
            for row in report["dead_code_evidence"]["symbols"] for event in row["evidence"]
        }
        expected = {
            ("app.Holder.use", "app.py", 6, "closed_registry_call", "certain"),
            ("app.Cache.get", "app.py", 2, "closed_registry_call", "certain"),
        }
        if (report["coverage"]["status"] != "complete" or report["selected_paths"] != ["app.py"]
            or not expected <= evidence or any(row[3] == "finite_reflective_member" for row in evidence)
            or finite_calls(report)):
            raise ValueError("Discarded builtin lookup must leave the exact source method calls intact")
        lookup = "getattr(object(), input(), None)"
        source_text = (target / "app.py").read_text(encoding="utf-8")
        if not source_text.endswith(f"{lookup}\n"):
            raise ValueError("The pinned unrelated lookup changed")
        with TemporaryDirectory(prefix="skarmory-lookup-control-") as directory:
            control = Path(directory)
            source_path = control / "app.py"
            source_path.write_text(source_text.replace(lookup, "getattr(Cache(), input(), None)"),
                                   encoding="utf-8")
            source_lookup = scan(control, options)
            source_path.write_text(
                source_text.replace(lookup, f"value = {lookup}\nif value is None:\n    Holder().use()"),
                encoding="utf-8",
            )
            consumed_lookup = scan(control, options)
        if not all(
            replay["coverage"]["status"] == "incomplete" and any(
                issue["kind"] == "unresolved_call" and issue["path"] == "app.py" and issue["line"] == 8
                for issue in replay["coverage"]["issues"]
            ) for replay in (source_lookup, consumed_lookup)
        ) or not any(
            row["qualified_name"] == "app.Cache.idle"
            and {"kind": "finite_reflective_member", "certainty": "possible"} in row["evidence"]
            for row in source_lookup["dead_code_evidence"]["symbols"]
        ):
            raise ValueError("A source receiver or consumed builtin result must retain lookup uncertainty")
    elif source == BLIND_REPO_SOURCE:
        certain = {
            (row["qualified_name"], event["kind"])
            for row in report["dead_code_evidence"]["symbols"]
            for event in row["evidence"] if event["certainty"] == "certain"
        }
        calls = finite_calls(report)
        if function == "test_base_class_hook_tuple_keeps_subclass_hook_only":
            hook = "pkg.hooks.Impl._on_start"
            if calls != {(hook, "pkg.hooks.Base.fire")} or (hook, FINITE_CALL) not in certain:
                raise ValueError("The inherited hook tuple must dispatch to the actual subclass receiver")
        elif function == "test_method_name_strings_without_runtime_lookup_stay_text":
            source_calls = {"pkg.dispatch.run", "pkg.chan.Chan.actions", "pkg.base.Action.__init__"}
            if calls or not all((name, "closed_registry_call") in certain for name in source_calls):
                raise ValueError("The text projection must read its own source values without dispatching")
        elif function == "test_method_names_built_in_a_method_and_dispatched_by_getattr_are_used":
            methods = {"pkg.chan.Chan._cli_read", "pkg.chan.Chan._api_read"}
            if calls != {(name, "pkg.dispatch.run") for name in methods} or not all(
                (name, FINITE_CALL) in certain for name in methods
            ):
                raise ValueError("The reflective control must dispatch to both exact receiver methods")
        elif function == "test_decorator_factory_that_does_not_store_its_argument_registers_nothing":
            factory = "pkg.table.Table.accepts"
            callback = "pkg.app._upper"
            active_callback = {"closed_registry_call", REGISTRY_DECLARATION, "registry_publication", FINITE_CALL}
            if (calls or not {(factory, "closed_registry_call"),
                              (f"{factory}.remember", "closed_registry_call")} <= certain
                or any(
                    row["qualified_name"] == callback and event["kind"] in active_callback
                    for row in report["dead_code_evidence"]["symbols"] for event in row["evidence"]
                )
            ):
                raise ValueError("The decorator must execute its factory without publishing or calling the callback")
        else:
            raise ValueError("Unknown receiver or decorator control")
    else:
        calls = finite_calls(report)
        if source == REFLECTION_SOURCE:
            expected = REFLECTION_CALLS[function]
            if function == "test_sys_modules_dispatch_stays_in_its_known_module":
                certainty = "possible" if variant == '"dispatch"]' else "certain"
                if not any(
                    row["qualified_name"] == "dispatch.handle_refund"
                    and {"kind": FINITE_CALL, "certainty": certainty} in row["evidence"]
                    for row in report["dead_code_evidence"]["symbols"]
                ):
                    raise ValueError("The dispatch edge must preserve the source module's import-name certainty")
        elif source == DYNAMIC_SOURCE and function == "test_self_prefix_dispatch_reaches_subclass_members_in_other_modules":
            expected = {("pkg.widgets.Button.on_click", "pkg.base.Widget.emit")}
        elif source == DYNAMIC_SOURCE and function == "test_fstring_setter_dispatch_marks_setters":
            expected = {("pkg.state.State.set_mode", "pkg.state.State.__setattr__")}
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
