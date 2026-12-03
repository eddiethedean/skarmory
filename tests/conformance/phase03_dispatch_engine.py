"""Replay the pinned finite-dispatch admission controls against the Rust proof."""

import hashlib
import json
from pathlib import Path
import subprocess
import sys
from unittest.mock import patch

from phase03_dispatch import FINITE_SOURCE, PATTERNS_SOURCE, REGISTRATION_SOURCE, REGISTRY_DECLARATION, finite_calls
from phase03_registry import ENGINE_TEST

ENGINE_PROOF = "native-finite-dispatch-admission-and-cache"
DYNAMIC_SOURCE = "test/test_dead_code_dynamic_dispatch.py"
UNSUPPORTED = "test_unsupported_reflection_skips_project_dispatch_work"
CUSTOM = "test_custom_inherited_attribute_access_is_not_a_finite_native_proof"
EMPTY = "test_empty_dispatch_edges_skip_active_graph_walk"
CONSTRUCTOR_PATCH = "test_constructor_setattr_does_not_supply_registration_evidence"
UNKNOWN_PATCH = "test_unknown_patch_receiver_has_no_registration_evidence"
PATTERN_CONTROLS = {
    "TestGlobalsFStringPattern::test_globals_fstring_registers_pattern": (108, "handle_create", "handle_delete"),
    "TestGlobalsFStringPattern::test_globals_fstring_marks_matching_defs": (130, "handle_create", "handle_update"),
    "TestGetAttrFStringPattern::test_inline_fstring_registers_pattern": (34, "export_csv", "export_json"),
    "TestGetAttrFStringPattern::test_inline_fstring_marks_matching_defs": (60, "export_csv", "export_json"),
    "TestGetAttrFStringPattern::test_non_matching_defs_not_marked": (86, "export_csv"),
}
STRING_CONTROLS = {
    "TestFormatInGetattr::test_format_pattern": (522, "handle_open", 'dispatch("open")'),
    "TestRightSideConcat::test_right_side_concat_pattern": (505, "handler_impl", "load_handler()"),
}
CONTEXT = "TestContextTracking::test_attr_context_tracked"
COMPUTED = "test_fully_computed_getattr_name_registers_no_wildcard_pattern"
LITERAL_PATTERNS = "test_specific_name_patterns"
TRACKER_MERGE = "test_tracker_merge_and_class_scoped_patterns"
MODULE_REFINEMENT = "TestModuleReachabilityRefinement::test_refine_removes_deep_modules"
BASE_CLASSES = "TestInitSubclassRegistry::test_base_classes_populated"
INSPECTION_CONTROLS = {
    "TestInspectGetmembers::test_inspect_getmembers_class_name": ((567, 568), "Handler", ("process",), None),
    "TestInspectGetmembers::test_inspect_getmembers_self_marks_class_members": (
        (547,), "Plugin", ("action_one", "action_two", "get_actions"), "Plugin().get_actions()",
    ),
}
DIRECTORY_CONTROLS = {
    "TestDirDetection::test_dir_class_name": ((612,), "Config", ("debug", "verbose"), None),
    "TestDirDetection::test_dir_self_marks_class_members": (
        (593,), "Validator", ("check_email", "check_name"), "Validator().run_checks()",
    ),
}
NAMESPACE_CONTROLS = {
    "TestLocalsHandling::test_locals_subscript_adds_ref": 450,
    "TestVarsAndDictHandling::test_dict_subscript_adds_ref": 487,
    "TestVarsAndDictHandling::test_vars_subscript_adds_ref": 471,
}
REASON_FIELDS = {
    "TestDefinitionReasonFields::test_definition_has_new_fields": tuple(range(390, 396)),
    "TestDefinitionReasonFields::test_to_dict_includes_new_fields_when_populated": (402, 403, 404),
    "TestDefinitionReasonFields::test_to_dict_excludes_empty_fields": (409, 410, 411),
}


def _variants(function, values, lines, source=FINITE_SOURCE):
    return {
        f"{source}::{function}[{value.encode('unicode_escape').decode('ascii')}]": (
            function, value, [f"{source}:{line}" for line in lines],
        )
        for value in values
    }


ENGINE_CASES = {
    f"{FINITE_SOURCE}::{EMPTY}": (EMPTY, None, [f"{FINITE_SOURCE}:381"]),
    **_variants(UNSUPPORTED, (
        "def inspect(value):\n    return getattr(value, 'description')\n",
        "def inspect():\n    return globals().get('version')\n",
        "def inspect():\n    return globals()\n",
        "class Item:\n    TABLE = {'a': 'handle'}\n    def inspect(self):\n        return getattr(object(), 'handle')\n",
        "class Item:\n    def inspect(self):\n        return getattr(self, 'handle')\n",
        "class Item:\n    TABLE = {'a': 'handle'}\n    def inspect(self):\n        return getattr(self, 'handle', None)\n",
        "import yaml\ndef read(text, Loader):\n    return yaml.load(text, Loader=Loader)\n",
    ), (371, 372)),
    **_variants(CUSTOM, (
        "def __getattribute__(self, name):\n        return lambda value: value",
        "__getattribute__ = lambda self, name: lambda value: value",
    ), (321,)),
    f"{REGISTRATION_SOURCE}::{CONSTRUCTOR_PATCH}": (
        CONSTRUCTOR_PATCH, None, [f"{REGISTRATION_SOURCE}:155"],
    ),
    **_variants(UNKNOWN_PATCH, (
        "json = object()\njson.anything = Active()",
        "def install(json):\n    json.anything = Active()\ninstall(object())",
        "def run():\n    json.anything = Active()",
        "if False:\n    json.anything = Active()",
        "def install():\n    if False:\n        json.anything = Active()\ninstall()",
    ), (210,), REGISTRATION_SOURCE),
    **{
        f"{PATTERNS_SOURCE}::{function}": (function, tuple(targets), [f"{PATTERNS_SOURCE}:{line}"])
        for function, (line, *targets) in PATTERN_CONTROLS.items()
    },
    **{
        f"{PATTERNS_SOURCE}::{function}": (function, (target, caller), [f"{PATTERNS_SOURCE}:{line}"])
        for function, (line, target, caller) in STRING_CONTROLS.items()
    },
    f"{PATTERNS_SOURCE}::{CONTEXT}": (
        CONTEXT, None, [f"{PATTERNS_SOURCE}:{line}" for line in (428, 430, 431)],
    ),
    f"{DYNAMIC_SOURCE}::{COMPUTED}": (
        COMPUTED, None, [f"{DYNAMIC_SOURCE}:{line}" for line in (462, 463)],
    ),
    f"{DYNAMIC_SOURCE}::{LITERAL_PATTERNS}": (
        LITERAL_PATTERNS, None, [f"{DYNAMIC_SOURCE}:{line}" for line in range(546, 553)],
    ),
    f"{DYNAMIC_SOURCE}::{TRACKER_MERGE}": (
        TRACKER_MERGE, None, [f"{DYNAMIC_SOURCE}:{line}" for line in (530, 531, 534, 535, 541, 542)],
    ),
    f"{PATTERNS_SOURCE}::{MODULE_REFINEMENT}": (
        MODULE_REFINEMENT, None, [f"{PATTERNS_SOURCE}:{line}" for line in (693, 694, 695)],
    ),
    f"{PATTERNS_SOURCE}::{BASE_CLASSES}": (
        BASE_CLASSES, None, [f"{PATTERNS_SOURCE}:{line}" for line in (154, 155)],
    ),
    **{
        f"{PATTERNS_SOURCE}::{function}": (function, (owner, targets, entry), [f"{PATTERNS_SOURCE}:{line}" for line in lines])
        for function, (lines, owner, targets, entry) in {**INSPECTION_CONTROLS, **DIRECTORY_CONTROLS}.items()
    },
    **{
        f"{PATTERNS_SOURCE}::{function}": (function, None, [f"{PATTERNS_SOURCE}:{line}"])
        for function, line in NAMESPACE_CONTROLS.items()
    },
    **{
        f"{PATTERNS_SOURCE}::{function}": (function, None, [f"{PATTERNS_SOURCE}:{line}" for line in lines])
        for function, lines in REASON_FIELDS.items()
    },
}


def replay_dispatch_engine(key, source, fixture, argv, env, trace):
    import pytest
    from skylos.deadcode import finite_dispatch

    function, value, _ = ENGINE_CASES[key]
    stages = {}
    hashes = {}

    def probe(label, project):
        paths = {p.relative_to(project).as_posix(): p.read_bytes() for p in sorted(project.rglob("*.py"))}
        hashes.update({f"{label}/{name}": hashlib.sha256(data).hexdigest() for name, data in paths.items()})
        outcome = subprocess.run(
            argv, env={**env, "SKARMORY_PHASE03_REGISTRY_FIXTURE": str(project)},
            capture_output=True, text=True, timeout=60, check=False,
        )
        stages[label] = (outcome, None)
        if outcome.returncode:
            raise ValueError("The native finite-dispatch test failed")
        report_path = project / "native-registry.json"
        report = json.loads(report_path.read_text(encoding="utf-8"))
        report_path.unlink()
        if report["selected_paths"] != sorted(paths):
            raise ValueError("The native finite-dispatch proof changed the selected sources")
        evidence = {
            "calls": sorted(finite_calls(report), key=lambda pair: (pair[0], pair[1] or "")), "coverage": report["coverage"],
            "execution": report["registry_execution"],
            "registrations": sorted((row["qualified_name"], edge["kind"], edge["certainty"])
                                    for row in report["dead_code_evidence"]["symbols"] for edge in row["evidence"]
                                    if edge["kind"] in {REGISTRY_DECLARATION, "registry_publication"}),
            "lookups": sorted((row["qualified_name"], edge["kind"])
                              for row in report["dead_code_evidence"]["symbols"] for edge in row["evidence"]
                              if edge["kind"] in {"global_namespace_reference", "finite_reflective_member", "inspected_member", "finite_directory_member"}),
            "direct": sorted(row["qualified_name"] for row in report["dead_code_evidence"]["symbols"]
                             if any(edge["kind"] in {"direct_call", "closed_registry_call"} for edge in row["evidence"])),
            "class_evidence": sorted((row["qualified_name"], edge["kind"])
                                     for row in report["dead_code_evidence"]["symbols"] for edge in row["evidence"]
                                     if edge["kind"] in {"base_class", "subclass_hook"}),
            "classes": sorted(row["name"] for row in report["definitions"].values() if row["type"] == "class"),
            "unused_functions": sorted(row["full_name"] for row in report["unused_functions"]),
        }
        if function in REASON_FIELDS:
            evidence["definitions"] = sorted(report["definitions"].values(), key=lambda row: row["name"])
            evidence["finding_reasons"] = {row["full_name"]: row["dead_code_evidence"]
                                           for row in report["unused_functions"]}
        stages[label] = (outcome, evidence)
        return evidence

    def skipped(label, project):
        evidence = probe(label, project)
        if evidence["calls"] or evidence["execution"]["steps"] != 0:
            raise ValueError("The native engine ran a finite dispatch proof without an active candidate")
        return []

    def inspect_frozen(definitions, parsed):
        inputs = [Path(item.path).resolve() for item in parsed]
        if function == UNSUPPORTED:
            if definitions or inputs != [fixture / "app.py", fixture / "unrelated.py"]:
                raise ValueError("The upstream dispatch admission fixture changed its original sources")
            if inputs[0].read_text(encoding="utf-8") != value:
                raise ValueError("The upstream dispatch admission case changed its original source")
            return skipped("original", fixture)
        original = source["FIXTURES"] / "finite_method_registry"
        plain = (original / "app.py").read_bytes()
        custom = plain.replace(b"class OutputBase:\n", b"class OutputBase:\n    " + value.encode() + b"\n\n", 1)
        if inputs != [fixture / "app.py"] or inputs[0].read_bytes() != custom:
            raise ValueError("The inherited dispatch case changed its original source")
        if probe("original", fixture)["calls"]:
            raise ValueError("An incomplete project produced a finite dispatch call")
        for label, app in (("custom", custom), ("ordinary", plain)):
            project = fixture / label
            project.mkdir()
            (project / "app.py").write_bytes(app)
            (project / "peers.py").write_bytes((original / "peers.py").read_bytes())
            evidence = probe(label, project)
            if label == "custom" and (evidence["calls"] or evidence["execution"]["complete"]):
                raise ValueError("The native engine used finite class dispatch through a custom attribute hook")
            if label == "ordinary" and (
                evidence["coverage"]["status"] != "complete"
                or not evidence["execution"]["complete"]
                or not 0 < evidence["execution"]["steps"] <= evidence["execution"]["limit"]
                or set(evidence["calls"]) != {
                    ("app.Formatter.render_a", "app.Formatter.render"),
                    ("app.Formatter.render_b", "app.Formatter.render"),
                }
            ):
                raise ValueError("The ordinary inherited registry did not prove both bounded receiver calls")
        return []

    def empty(definitions, parsed):
        if definitions or parsed:
            raise ValueError("Expected the frozen empty dispatch input")
        return skipped("original", fixture)

    def inspect_registration(definitions, parsed):
        import ast

        if len(parsed) != 1 or Path(parsed[0].path).resolve() != fixture / "app.py":
            raise ValueError("The registration test selected an unexpected original source")
        if function == CONSTRUCTOR_PATCH:
            end = "\nregistry = Registry()\n@registry.on_ready\ndef decorated():\n    return 1\n"
            ordinary = source["_REGISTRY"] + end
            original = ordinary.replace("self.callbacks = []", "self.callbacks = []\n        setattr(self, 'on_ready', lambda fn: fn)")
            positive = ("app.decorated", REGISTRY_DECLARATION, "certain")
        else:
            ordinary = source["_PATCHED"] + "\njson.anything = Active()\n"
            original = source["_PATCHED"] + "\n" + value + "\n"
            positive = ("app.Active.extra", "registry_publication", "possible")
        if ast.dump(parsed[0].tree) != ast.dump(ast.parse(original)):
            raise ValueError("The registration test changed its original syntax")
        (fixture / "app.py").write_text(original, encoding="utf-8")
        negative = probe("original", fixture)
        if negative["registrations"]:
            raise ValueError("An inactive or replaced receiver supplied registration evidence")
        control = fixture / "ordinary"
        control.mkdir()
        (control / "app.py").write_text(ordinary, encoding="utf-8")
        active = probe("ordinary", control)
        if active["coverage"]["status"] != "complete" or positive not in active["registrations"]:
            raise ValueError("The positive registration control did not retain its exact declaration")
        return []

    def frozen_code(original):
        import ast
        import inspect
        import textwrap

        body = inspect.getsource(original)
        if function == COMPUTED:
            definition, = ast.parse(body).body
        else:
            owner_block, = ast.parse("if True:\n" + body).body
            definition, = owner_block.body
        assignment, = [statement.value for statement in definition.body
                       if isinstance(statement, ast.Assign)
                       and any(isinstance(target, ast.Name) and target.id == "code" for target in statement.targets)]
        if function == COMPUTED:
            return textwrap.dedent(ast.literal_eval(assignment.args[0]))
        return ast.literal_eval(assignment)

    def inspect_pattern_control():
        owner, method = function.split("::", 1)
        original = getattr(source[owner](), method)
        code = frozen_code(original)
        (fixture / "mymod.py").write_text(code, encoding="utf-8")
        observed = probe("original", fixture)
        targets = {f"mymod.{target}" for target in value}
        if owner == "TestGlobalsFStringPattern":
            if set(observed["lookups"]) != {(target, "global_namespace_reference") for target in targets} or observed["calls"]:
                raise ValueError("The finite globals comprehension must read its own declarations without calling them")
            twin = code + '\nHANDLER_MAP["create"](None)\n'
            calls = {("mymod.handle_create", None)}
            reads = {(target, "global_namespace_reference") for target in targets}
        else:
            if observed["calls"] or observed["lookups"]:
                raise ValueError("A dormant reflective expression supplied native liveness evidence")
            if method == "test_inline_fstring_registers_pattern":
                twin = code.replace("return handler(data)", "return handler") + '\nrun_export(None, "csv")\n'
                calls = set()
                reads = {("mymod.export_csv", "finite_reflective_member")}
            else:
                twin = code + "\n" + "\n".join(f'run_export(None, "{name.removeprefix("export_")}")' for name in value) + "\n"
                calls = {(target, "mymod.run_export") for target in targets}
                reads = {(target, "finite_reflective_member") for target in targets}
        control = fixture / "ordinary"
        control.mkdir()
        (control / "mymod.py").write_text(twin, encoding="utf-8")
        (control / "peer.py").write_text("\n".join(f"def {target}(data): pass" for target in value) + "\n", encoding="utf-8")
        active = probe("ordinary", control)
        if (active["coverage"]["status"] != "complete" or set(active["calls"]) != calls
            or set(active["lookups"]) != reads):
            raise ValueError("The active reflective control failed to preserve its exact local targets")
        sys.settrace(trace)
        original()

    def inspect_computed_names():
        if function == COMPUTED:
            original = source[function]
        else:
            owner, method = function.split("::", 1)
            original = getattr(source[owner](), method)
        code = frozen_code(original)
        (fixture / "mymod.py").write_text(code, encoding="utf-8")
        observed = probe("original", fixture)
        if observed["calls"] or observed["lookups"]:
            raise ValueError("The original source resolved an unbound or dormant reflective receiver")
        control = fixture / "ordinary"
        control.mkdir()
        if function == CONTEXT:
            twin = code.replace("obj.run()", "Foo().run()")
            if (observed["coverage"]["status"] != "incomplete"
                or [(item["kind"], item["path"], item["line"]) for item in observed["coverage"]["issues"]]
                != [("unresolved_call", "mymod.py", 6)]
                or "mymod.Foo.run" in observed["direct"]):
                raise ValueError("The unresolved member call lost its original call-site diagnostic")
            expected = set()
        elif function == COMPUTED:
            methods = ("open", "_open", "private_open", "view_open")
            twin = code + "\n" + "".join(f"    def {name}(self): pass\n" for name in (*methods, "view_stale"))
            twin += '\nRouter().route("open", "private")\n'
            expected = {(f"mymod.Router.{name}", "mymod.Router.route") for name in methods}
        else:
            target, caller = value
            twin = ("import sys\nmodule = sys.modules[__name__]\n"
                    f"def {target}(): pass\n"
                    "def handle_stale(): pass\ndef other_impl(): pass\n" + code + "\n" + caller + "\n")
            expected = {(f"mymod.{target}", "finite_reflective_member")}
        (control / "mymod.py").write_text(twin, encoding="utf-8")
        (control / "peer.py").write_text("class Peer:\n    def run(self): pass\n"
                                            "    def view_open(self): pass\ndef handle_open(): pass\n"
                                            "def handler_impl(): pass\n", encoding="utf-8")
        active = probe("ordinary", control)
        if active["coverage"]["status"] != "complete":
            raise ValueError("The resolved receiver control did not complete")
        if function == CONTEXT:
            if not {"mymod.Foo.run"} <= set(active["direct"]) or "peer.Peer.run" in active["direct"]:
                raise ValueError("A resolved call must retain its own method and no same-name peer")
        elif function == COMPUTED:
            if set(active["calls"]) != expected:
                raise ValueError("Each computed method name must call exactly its bound target")
        elif set(active["lookups"]) != expected or active["calls"]:
            raise ValueError("The computed attribute must read exactly its own target")
        sys.settrace(trace)
        original()

    def inspect_base_classes():
        owner, method = function.split("::", 1)
        original = getattr(source[owner](), method)
        code = frozen_code(original)
        (fixture / "mymod.py").write_text(code, encoding="utf-8")
        observed = probe("original", fixture)
        expected = {("mymod.Base", "base_class"), ("mymod.Base.__init_subclass__", "subclass_hook")}
        if (observed["coverage"]["status"] != "complete"
            or set(observed["class_evidence"]) != expected
            or observed["classes"] != ["mymod.Base", "mymod.Child"]):
            raise ValueError("The original child must resolve its base and execute the inherited hook")
        control = fixture / "unrelated"
        control.mkdir()
        (control / "mymod.py").write_text(code.replace("class Child(Base):", "class Child:"), encoding="utf-8")
        without_base = probe("unrelated", control)
        if without_base["coverage"]["status"] != "complete" or without_base["class_evidence"]:
            raise ValueError("An unrelated class must leave the hook dormant")
        sys.settrace(trace)
        original()

    def inspect_members():
        owner, method = function.split("::", 1)
        original = getattr(source[owner](), method)
        code = frozen_code(original)
        klass, members, entry = value
        (fixture / "mymod.py").write_text(code, encoding="utf-8")
        observed = probe("original", fixture)
        if function in DIRECTORY_CONTROLS:
            kind = "finite_reflective_member" if entry else "finite_directory_member"
        else:
            kind = "inspected_member"
        expected = {(f"mymod.{klass}.{name}", kind) for name in members}
        if observed["coverage"]["status"] != "complete" or set(observed["lookups"]) != (expected if entry is None else set()):
            raise ValueError("Inspection must read only the members of the active source receiver")
        control = fixture / "ordinary"
        control.mkdir()
        (control / "mymod.py").write_text(code + ("\n" + entry + "\n" if entry else ""), encoding="utf-8")
        (control / "peer.py").write_text("class Peer:\n" + "".join(f"    def {name}(self): pass\n" for name in members),
                                        encoding="utf-8")
        active = probe("ordinary", control)
        calls = ({(f"mymod.{klass}.{name}", f"mymod.{klass}.run_checks") for name in members}
                 if function in DIRECTORY_CONTROLS and entry else set())
        if active["coverage"]["status"] != "complete" or set(active["lookups"]) != expected or set(active["calls"]) != calls:
            raise ValueError("Receiver inspection must preserve the original distinction between reads and calls")
        sys.settrace(trace)
        original()

    def inspect_literal_patterns():
        import ast
        import inspect

        original = source[function]
        definition, = ast.parse(inspect.getsource(original)).body
        keys = []
        for statement in definition.body:
            call = statement.test.operand if isinstance(statement.test, ast.UnaryOp) else statement.test
            if call.func.id != "is_specific_name_pattern" or len(call.args) != 1 or call.keywords:
                raise ValueError("The frozen specificity case changed its original patterns")
            keys.append(ast.literal_eval(call.args[0]))
        code = ("class Receiver:\n"
                "    def handle_request(self): pass\n"
                "    def filtered_queries(self): pass\n"
                "    def do_send_action(self): pass\n"
                "    def xray(self): pass\n"
                "receiver = Receiver()\n"
                "def fallback(): pass\n")
        exact = "".join(f"def target_{index}(): pass\nsetattr(receiver, {key!r}, target_{index})\n"
                        for index, key in enumerate(keys))
        calls = "".join(f"getattr(receiver, {key!r}, fallback)()\n" for key in keys)
        expected = {(f"mymod.target_{index}", None) for index in range(len(keys))}
        (fixture / "mymod.py").write_text(code + exact + calls, encoding="utf-8")
        bound = probe("original", fixture)
        if bound["coverage"]["status"] != "complete" or set(bound["calls"]) != expected:
            raise ValueError("Pattern characters in exact Python attribute names must call their own targets")
        control = fixture / "unbound"
        control.mkdir()
        (control / "mymod.py").write_text(code + calls, encoding="utf-8")
        unbound = probe("unbound", control)
        if unbound["coverage"]["status"] != "complete" or set(unbound["calls"]) != {("mymod.fallback", None)}:
            raise ValueError("An unbound spelling containing a pattern character must leave similar names dormant")
        sys.settrace(trace)
        original()

    def inspect_tracker_merge():
        package = fixture / "pkg"
        package.mkdir()
        inputs = {
            "pkg/__init__.py": "",
            "pkg/base.py": (
                "class Widget:\n"
                "    def dispatch(self, event):\n"
                "        return getattr(self, f'on_{event}')()\n"
            ),
            "pkg/ui.py": (
                "from pkg.base import Widget\n"
                "class Button(Widget):\n    def on_click(self): pass\n"
                "class Label:\n    def on_click(self): pass\n"
            ),
            "pkg/state.py": (
                "def set_mode(): pass\ndef set_stale(): pass\n"
                "def run(): return globals()['set_mode']()\n"
            ),
            "pkg/files.py": "def open_selected(): pass\ndef open_stale(): pass\n",
            "app.py": (
                "from pkg import files, state\nfrom pkg.ui import Button\n"
                "Button().dispatch('click')\nButton().dispatch('click')\n"
                "state.run()\ngetattr(files, 'open_selected')()\n"
            ),
        }
        for name, code in inputs.items():
            (fixture / name).write_text(code, encoding="utf-8")
        observed = probe("original", fixture)
        targets = {
            ("pkg.ui.Button.on_click", "pkg.base.Widget.dispatch"),
            ("pkg.state.set_mode", "pkg.state.run"),
            ("pkg.files.open_selected", None),
        }
        if observed["coverage"]["status"] != "complete" or set(observed["calls"]) != targets:
            raise ValueError("Worker results must contain each distinct bounded edge and exclude same-name peers")
        sys.settrace(trace)
        source[function]()

    def inspect_namespaces():
        owner, method = function.split("::", 1)
        original = getattr(source[owner](), method)
        code = frozen_code(original)
        (fixture / "mymod.py").write_text(code, encoding="utf-8")
        dormant = probe("original", fixture)
        if dormant["coverage"]["status"] != "complete" or dormant["calls"] or dormant["direct"]:
            raise ValueError("The dormant namespace lookup must supply no call evidence")
        if owner == "TestLocalsHandling":
            tail = '\ndispatch()\nprint("selected")\n'
            positive = code.replace('    f = locals()["my_func"]', '    requested = my_func\n    f = locals()["requested"]')
            negative, key = code, "my_func"
            direct = None
            calls = {("mymod.my_func", "mymod.dispatch")}
        else:
            direct, calls = "mymod.selected", set()
            if method == "test_vars_subscript_adds_ref":
                tail = '\ndef selected(): print("selected")\nif Foo().get_field(None) == "test": selected()\n'
                positive, negative, key = code, code.replace("self.name =", "self.other ="), "name"
            else:
                tail = '\ndef selected(): print("selected")\nif Bar().get_x() == 10: selected()\n'
                positive = code.replace("    def get_x", "    def __init__(self):\n        self.x = 10\n\n    def get_x")
                negative, key = code, "x"
        for label, content in (("bound", positive), ("missing", negative)):
            control = fixture / label
            control.mkdir()
            project = control / "mymod.py"
            project.write_text(content + tail, encoding="utf-8")
            observed = probe(label, control)
            runtime = subprocess.run([sys.executable, "-I", "-B", str(project)],
                                     capture_output=True, text=True, timeout=20, check=False)
            observed["runtime"] = {"exit_status": runtime.returncode, "stdout": runtime.stdout,
                                   "error": runtime.stderr.splitlines()[-1] if runtime.stderr else ""}
            expected_runtime = ({"exit_status": 0, "stdout": "selected\n", "error": ""} if label == "bound"
                                else {"exit_status": 1, "stdout": "", "error": f"KeyError: {key!r}"})
            if (observed["coverage"]["status"] != "complete" or observed["runtime"] != expected_runtime
                or set(observed["calls"]) != (calls if label == "bound" else set())
                or direct and (direct in observed["direct"]) != (label == "bound")):
                raise ValueError("Namespace lookup must distinguish a stored value from a missing local or instance field")
        sys.settrace(trace)
        original()

    def inspect_module_refinement():
        owner, method = function.split("::", 1)
        original = getattr(source[owner](), method)
        inputs = {
            "pkg/__init__.py": "",
            "pkg/sub1.py": "from .sub2 import deep1\ndef run(): return deep1.live()\n",
            "pkg/sub2/__init__.py": "def touch(): pass\n",
            "pkg/sub2/deep1.py": "def live(): pass\n",
            "pkg/sub2/deep2.py": "def live(): return None\n",
        }
        prefix = "from pkg import sub1, sub2\nsub2.touch()\n"
        for label in ("original", "inactive"):
            project = fixture if label == "original" else fixture / label
            for name, code in inputs.items():
                path = project / name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text(code, encoding="utf-8")
            (project / "app.py").write_text(prefix + ("sub1.run()\n" if label == "original" else ""), encoding="utf-8")
            observed = probe(label, project)
            expected = {"pkg.sub2.touch"}
            if label == "original":
                expected.update({"pkg.sub1.run", "pkg.sub2.deep1.live"})
            if (observed["coverage"]["status"] != "complete" or set(observed["direct"]) != expected
                or "pkg.sub2.deep2.live" not in observed["unused_functions"]):
                raise ValueError("A package import must preserve the explicit deep call and exclude the unrelated sibling")
        sys.settrace(trace)
        original()

    def inspect_definition_reasons():
        owner, method = function.split("::", 1)
        original = getattr(source[owner](), method)
        filename = "mymod.py"
        empty = "class Handler:\n    def process(self): pass\nHandler()\n"
        (fixture / filename).write_text(empty, encoding="utf-8")
        dormant = probe("original", fixture)
        member = "mymod.Handler.process"
        location = {"file": filename, "line": 2, "column": 9, "name": member, "type": "function"}
        if (dormant["coverage"]["status"] != "complete"
            or location not in dormant["definitions"]
            or dormant["calls"] or dormant["lookups"]
            or member not in dormant["unused_functions"]
            or not any(row["kind"] == "no_call_path_from_root" and row["role"] == "supports_dead"
                       for row in dormant["finding_reasons"].get(member, ()))):
            raise ValueError("Native definitions must preserve their identity and report unused reasons separately")
        control = fixture / "populated"
        control.mkdir()
        source_text = empty + "import inspect\ninspect.getmembers(Handler)\ngetattr(Handler(), 'process')()\n"
        (control / filename).write_text(source_text, encoding="utf-8")
        active = probe("populated", control)
        caller = {"file": filename, "line": 1, "name": None, "kind": "finite_dispatch_call"}
        if (active["coverage"]["status"] != "complete"
            or {**location, "dispatch_callers": [caller]} not in active["definitions"]
            or set(active["calls"]) != {(member, None)}
            or set(active["lookups"]) != {(member, "finite_reflective_member"), (member, "inspected_member")}
            or member in active["unused_functions"]):
            raise ValueError("Populated native evidence must carry the supported dynamic read and its actual caller")
        sys.settrace(trace)
        original()

    previous = sys.gettrace()
    failure = None
    try:
        with pytest.MonkeyPatch.context() as monkeypatch:
            if function in PATTERN_CONTROLS:
                inspect_pattern_control()
            elif function in {*STRING_CONTROLS, COMPUTED, CONTEXT}:
                inspect_computed_names()
            elif function == BASE_CLASSES:
                inspect_base_classes()
            elif function in {*INSPECTION_CONTROLS, *DIRECTORY_CONTROLS}:
                inspect_members()
            elif function == LITERAL_PATTERNS:
                inspect_literal_patterns()
            elif function == TRACKER_MERGE:
                inspect_tracker_merge()
            elif function in NAMESPACE_CONTROLS:
                inspect_namespaces()
            elif function == MODULE_REFINEMENT:
                inspect_module_refinement()
            elif function in REASON_FIELDS:
                inspect_definition_reasons()
            elif function in {CONSTRUCTOR_PATCH, UNKNOWN_PATCH}:
                original = source[function]
                lookup = "find_method_registered_targets" if function == CONSTRUCTOR_PATCH else "find_patched_instance_methods"
                with patch.dict(original.__globals__, {lookup: inspect_registration}):
                    sys.settrace(trace)
                    if function == CONSTRUCTOR_PATCH:
                        original(fixture)
                    else:
                        original(fixture, value)
            else:
                lookup = "record_finite_dispatch_references" if function == EMPTY else "finite_dispatch_edges"
                with patch.object(finite_dispatch, lookup, empty if function == EMPTY else inspect_frozen):
                    sys.settrace(trace)
                    if function == EMPTY:
                        source[function](monkeypatch)
                    elif function == UNSUPPORTED:
                        source[function](fixture, monkeypatch, value)
                    else:
                        source[function](fixture, value)
    except (AssertionError, OSError, ValueError) as error:
        failure = str(error)
    finally:
        sys.settrace(previous)
    if not stages:
        raise ValueError(f"The pinned finite-dispatch control never called the native proof: {failure}")
    if failure is None and function in {CONSTRUCTOR_PATCH, UNKNOWN_PATCH}:
        # CPython traces the first operand of these parenthesized assertions,
        # rather than the physical line holding the assert keyword.
        operand = 156 if function == CONSTRUCTOR_PATCH else 211
        if f"{REGISTRATION_SOURCE}:{operand}" in trace.completed:
            trace.completed.add(f"{REGISTRATION_SOURCE}:{operand - 1}")
    outcome, _ = stages["original"]
    return outcome, hashes, {
        "assertion_error": failure,
        "dispatch": {label: report for label, (_, report) in stages.items()},
    }
