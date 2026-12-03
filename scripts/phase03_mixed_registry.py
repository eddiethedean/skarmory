"""Reviewed source controls for the two mixed registry benchmarks."""

import ast
import hashlib
import json
import subprocess
from pathlib import Path
from tempfile import TemporaryDirectory

SOURCE = "benchmarks/dead_code/adversarial_manifest.json"
FRAMEWORK = f"{SOURCE}::extreme-grounding-framework-dead-code"
PLUGIN = f"{SOURCE}::static-blind-plugin-dispatch-dead-code"
CASES = frozenset({FRAMEWORK, PLUGIN})
SCORER = "simple kind/file/symbol match, strict_labels=false, original max_seconds when specified"
PREREQUISITES = ["installed-sdk", "tracked fixture tree available", "confidence=0", "grep-verification", SCORER]
COMPLETE = "complete analysis before grading"
BUDGET = "max_seconds: 35.0"
ADMIN = "app.admin_query_route"
HEALTH = "app.health_route"
FACTORY = "app.App.route"
PLUGIN_TARGETS = {
    "pay": "plugins.payments:charge_card",
    "invoice": "plugins.payments:archived_invoice",
    "audit": "plugins.audit:ship_audit",
    "safe-tool": "plugins.tools:run_safe_builtin",
    "mutable-tool": "plugins.tools:run_mutable_registered",
    "fetch": "plugins.network:fetch_url",
    "status": "plugins.network:fetch_fixed_status",
}
PLUGIN_DORMANT = ("plugins.payments:debug_query", "plugins.audit:sample_shell", "plugins.network:lab_fetch")

FRAMEWORK_FROZEN = [
    COMPLETE, "unused:function:services/account.py:dormant_report",
    "unused:function:services/hooks.py:run_sample", "unused:function:services/network.py:lab_fetch",
    "unused:function:app.py:preview", "unused:parameter:services/db.py:query",
    "unused:parameter:services/db.py:params", "used:function:services/account.py:load_account",
    "used:function:services/account.py:archive_account", "used:function:services/hooks.py:run_dynamic_hook",
    "used:function:services/hooks.py:run_registered_hook", "used:function:services/hooks.py:run_mutable_runner",
    "used:function:services/network.py:fetch_partner", "used:function:services/network.py:fetch_internal_status",
    "used:function:web/routes.py:admin_query_route", "used:function:tools/admin.py:dangerous_admin", BUDGET,
]
PLUGIN_FROZEN = [
    COMPLETE, "unused:function:plugins/payments.py:debug_query", "unused:function:plugins/audit.py:sample_shell",
    "unused:function:plugins/network.py:lab_fetch", "unused:parameter:plugins/db.py:query",
    "unused:parameter:plugins/db.py:params", "unused:parameter:plugins/network.py:payload",
    "used:function:plugins/payments.py:charge_card", "used:function:plugins/payments.py:archived_invoice",
    "used:function:plugins/audit.py:ship_audit", "used:function:plugins/tools.py:run_mutable_registered",
    "used:function:plugins/tools.py:run_safe_builtin", "used:function:plugins/network.py:fetch_url",
    "used:function:plugins/network.py:fetch_fixed_status", BUDGET,
]
FRAMEWORK_CHECKS = [
    "framework-original-incomplete-and-unscored", "passthrough-route-remains-dormant",
    "explicit-route-call-retains-only-that-handler", "passthrough-runtime-agrees",
]
PLUGIN_CHECKS = [
    "plugin-original-incomplete-and-unscored", "every-registered-key-selects-its-source-handler",
    "single-key-retains-only-its-source-handler", "scoped-plugin-runtime-agrees",
]
ORIGINAL_TREES = {
    FRAMEWORK: "9451596d726386c064a9c852fa01ca60a9486ebdc46dff69dfde40dbf521cb51",
    PLUGIN: "61d370d8db365ac9fc50ad636aa68286db6b064a5177b0de7b55def5bf6ea5f5",
}
CONTROL_TREES = {
    "dormant": "09d1af40972de6eaaadfa9324ac2b5f26ca31456b028ba33fcc4597c70e4db86",
    "called": "1f44a3ed145f83c99aa9db5f533171ddf69a4f832291e299f132b12f9be66a90",
    "all_keys": "7993fcffa99c6cccea3400f0cc4c625161b13352fe32f6f126c552553cbc80a1",
    "one_key": "dd922de143348fdfbb20129f92ecf953064367e8107cb4e9ada0d8971adf4887",
}
FRAMEWORK_PATHS = (
    "api.py", "app.py", "cli.py", "services/__init__.py", "services/account.py", "services/db.py",
    "services/formatters.py", "services/hooks.py", "services/network.py", "tests/test_flow.py",
    "tools/__init__.py", "tools/admin.py", "web/__init__.py", "web/framework.py", "web/routes.py",
)
PLUGIN_PATHS = (
    "app.py", "dispatcher.py", "plugins/__init__.py", "plugins/audit.py", "plugins/db.py",
    "plugins/network.py", "plugins/payments.py", "plugins/tools.py", "registry.py", "tests/test_dispatcher.py",
)
PLUGIN_LOCATIONS = {
    "dispatcher.dispatch_event": ["dispatcher.py", 6],
    "plugins.audit.sample_shell": ["plugins/audit.py", 10],
    "plugins.audit.ship_audit": ["plugins/audit.py", 4],
    "plugins.network.lab_fetch": ["plugins/network.py", 13],
    "plugins.network.fetch_url": ["plugins/network.py", 4],
    "plugins.network.fetch_fixed_status": ["plugins/network.py", 9],
    "plugins.payments.archived_invoice": ["plugins/payments.py", 11],
    "plugins.payments.debug_query": ["plugins/payments.py", 16],
    "plugins.payments.charge_card": ["plugins/payments.py", 4],
    "plugins.tools.run_mutable_registered": ["plugins/tools.py", 12],
    "plugins.tools.run_safe_builtin": ["plugins/tools.py", 4],
}
ROUTE_LOCATIONS = {FACTORY: ["app.py", 2], f"{FACTORY}.decorator": ["app.py", 3],
                   ADMIN: ["app.py", 11], HEALTH: ["app.py", 14]}
CALL = ["closed_registry_call", "certain"]
REGISTRY_READ = ["nested_dict_getattr_registry", "certain"]

# The reviewed control projections preserve the declarations and routing code.
# Effectful handler bodies are replaced with distinct, inert return values.
def route_controls(files):
    framework = files["web/framework.py"].decode()
    classes = {node.name: node for node in ast.parse(framework).body if isinstance(node, ast.ClassDef)}
    factory = ast.get_source_segment(framework, classes["App"])
    routes = files["web/routes.py"].decode().splitlines()
    handlers = [node for node in ast.parse("\n".join(routes)).body if isinstance(node, ast.FunctionDef)]
    definitions = []
    for ordinal, node in enumerate(handlers, 1):
        [decorator] = node.decorator_list
        definitions.extend(routes[decorator.lineno - 1:node.body[0].lineno - 1])
        definitions.append(f"    return {ordinal}")
    base = f"{factory}\n\napp = App()\n\n" + "\n".join(definitions) + "\n"
    return {"dormant": {"app.py": base.encode()}, "called": {"app.py": (base + "\nadmin_query_route()\n").encode()}}


def plugin_controls(files):
    registry = ast.parse(files["registry.py"])
    [assignment] = registry.body
    if ast.literal_eval(assignment.value) != PLUGIN_TARGETS:
        raise ValueError("the pinned plugin key-to-source table changed")
    base = {name: files[name] for name in ("dispatcher.py", "registry.py", "plugins/__init__.py")}
    markers = [*PLUGIN_TARGETS.values(), *PLUGIN_DORMANT]
    by_file = {}
    for value, target in enumerate(markers, 1):
        module, symbol = target.split(":")
        by_file.setdefault(module.replace(".", "/") + ".py", {})[symbol] = value
    for relative, replacements in by_file.items():
        source = files[relative].decode()
        rows = ["\n"] * len(source.splitlines())
        for node in ast.parse(source).body:
            if isinstance(node, ast.FunctionDef) and node.name in replacements:
                header = source.splitlines()[node.lineno - 1]
                if header != f"def {node.name}(payload):" or node.decorator_list:
                    raise ValueError("the bounded plugin control requires the original simple handler declarations")
                rows[node.lineno - 1] = header + "\n"
                rows[node.lineno] = f"    return {replacements[node.name]}\n"
        base[relative] = "".join(rows).encode()
    def runner(keys):
        lines = ["from dispatcher import dispatch_event"]
        lines.extend(f"print(dispatch_event({{'type': {key!r}, 'payload': {{}}}}))" for key in keys)
        return {**base, "runner.py": ("\n".join(lines) + "\n").encode()}
    return {"all_keys": runner(PLUGIN_TARGETS), "one_key": runner(("pay",))}


def tree_digest(files):
    digest = hashlib.sha256()
    for name, content in sorted(files.items()):
        digest.update(name.encode())
        digest.update(b"\0")
        digest.update(hashlib.sha256(content).digest())
    return digest.hexdigest()


CONTROLS = {
    FRAMEWORK: route_controls,
    PLUGIN: plugin_controls,
}


def contract(case_id):
    frozen, checked = (FRAMEWORK_FROZEN, FRAMEWORK_CHECKS) if case_id == FRAMEWORK else (PLUGIN_FROZEN, PLUGIN_CHECKS)
    return "sdk", SOURCE, frozen, checked


def stage(root, files):
    for name, data in files.items():
        target = root / name
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_bytes(data)


def runtime_control(case_id, project, python):
    if case_id == FRAMEWORK:
        code = """
import app
target = app.admin_query_route
print(json.dumps([app.app.route('/admin/query')(target) is target, vars(app.app) == {}, target()]))
"""
    else:
        code = "import runner"
    process = subprocess.run(
        [str(python), "-I", "-B", "-c", "import json, sys\nsys.path.insert(0, sys.argv[1])\n" + code, str(project)],
        cwd=project, check=True, text=True, capture_output=True, timeout=20,
    )
    if process.stderr:
        raise ValueError("the inert registry runtime control wrote unexpected diagnostics")
    return [json.loads(line) for line in process.stdout.splitlines()]


def observe_controls(case_id, sources, options, scan, python, summarize):
    if tree_digest(sources) != ORIGINAL_TREES[case_id]:
        raise ValueError("the mixed registry replacement requires the frozen original fixture bytes")
    results = {}
    for name, files in CONTROLS[case_id](sources).items():
        digest = tree_digest(files)
        if digest != CONTROL_TREES[name]:
            raise ValueError("the generated inert replay changed from its reviewed source snapshot")
        with TemporaryDirectory(prefix="skarmory-mixed-registry-") as outer:
            root = Path(outer) / "sources"
            stage(root, files)
            report = scan(root, options)
            cache = []
            for workers, hits in ((1, 0), (4, len(files))):
                concurrent = scan(root, {**options, "workers": workers, "cache_dir": Path(outer) / "cache"})
                stats = concurrent.pop("cache")
                if concurrent != report or (stats["hits"], stats["misses"]) != (hits, len(files) - hits):
                    raise ValueError("registry control changed with the native fact cache or worker count")
                cache.append([workers, stats["hits"], stats["misses"]])
            results[name] = {
                "tree_sha256": digest, "native": summarize(report),
                "locations": {row["name"]: [row["file"], row["line"]]
                              for row in report["definitions"].values() if row["type"] == "function"},
                "runtime": runtime_control(case_id, root, python),
                "cache": cache,
            }
    return results


def unscored_original(case_id, outcome):
    if len(outcome["failures"]) != 1:
        return False
    [failure] = outcome["failures"]
    name = case_id.partition("::")[2]
    return (
        outcome["id"] == failure["case_id"] == name
        and outcome["symbol_identity"] == "simple"
        and outcome["analysis_status"] == "incomplete" and outcome["scored"] is False
        and 0 <= outcome["elapsed_seconds"] <= 35
        and all(outcome[name] == 0 for name in ("true_positives", "true_negatives", "false_positives", "false_negatives"))
        and failure["failure_type"] == "analysis" and failure["mode"] == "completeness"
        and failure["expected"] == "complete analysis before semantic scoring"
    )


def original_coverage(case_id, original):
    paths = FRAMEWORK_PATHS if case_id == FRAMEWORK else PLUGIN_PATHS
    expected = (
        {("unresolved_decorator", "web/routes.py", 5, 2), ("unresolved_call", "services/hooks.py", 6, 12)}
        if case_id == FRAMEWORK else
        {("unresolved_subscript", "dispatcher.py", 7, 20), ("unresolved_unpack", "dispatcher.py", 8, 5),
         ("unresolved_call", "dispatcher.py", 9, 23), ("unresolved_call", "dispatcher.py", 10, 12)}
    )
    issues = original["coverage_issues"]
    return (
        original["selected_paths"] == list(paths)
        and original["selected_files"] == original["extracted_files"] == len(paths)
        and original["coverage_status"] == "incomplete" and original["grep_enabled"] is True
        and expected <= set(map(tuple, issues))
        and sorted(original["public_errors"]) == sorted(issues)
        and not original["unused_functions"] and not original["unused_classes"]
    )


def bounded_report(control, name, paths, locations):
    report = control["native"]
    return (
        control["tree_sha256"] == CONTROL_TREES[name]
        and control["locations"] == locations
        and report["selected_paths"] == sorted(paths)
        and report["selected_files"] == report["extracted_files"] == len(paths)
        and control["cache"] == [[1, 0, len(paths)], [4, len(paths), 0]]
        and report["grep_enabled"] is True and report["coverage_status"] == "complete"
        and not report["coverage_issues"] and not report["public_errors"] and not report["abstentions"]
    )


def assertions(case_id, observed, outcome):
    if (observed["original_tree_sha256"] != ORIGINAL_TREES[case_id]
            or not original_coverage(case_id, observed["original"])
            or not unscored_original(case_id, outcome)):
        return []
    issue_count = len(observed["original"]["coverage_issues"])
    if outcome["failures"][0]["found"] != [
        "scanner reports incomplete analysis", f"analysis_error_count is {issue_count}",
    ]:
        return []
    controls = observed["controls"]
    if case_id == FRAMEWORK:
        dormant, called = (controls[name] for name in ("dormant", "called"))
        checks = [True]
        for name, result, unused, evidence in (
            ("dormant", dormant, [ADMIN, HEALTH], [["no_static_references", "certain"]]),
            ("called", called, [HEALTH], [CALL]),
        ):
            native = result["native"]
            checks.append(
                bounded_report(result, name, ["app.py"], ROUTE_LOCATIONS)
                and native["unused_functions"] == unused
                and native["evidence"][FACTORY] == native["evidence"][f"{FACTORY}.decorator"] == [CALL]
                and native["evidence"][ADMIN] == evidence
            )
        checks.append(json.dumps(dormant["runtime"]) == json.dumps(called["runtime"]) == "[[true, true, 1]]")
        return [name for name, passed in zip(FRAMEWORK_CHECKS, checks, strict=True) if passed]

    paths = {location[0] for location in PLUGIN_LOCATIONS.values()} | {"plugins/__init__.py", "registry.py", "runner.py"}
    registered = {target.replace(":", ".") for target in PLUGIN_TARGETS.values()}
    dormant = {target.replace(":", ".") for target in PLUGIN_DORMANT}
    checks = [True]
    for name, live in (("all_keys", registered), ("one_key", {PLUGIN_TARGETS["pay"].replace(":", ".")})):
        report = controls[name]["native"]
        evidence = report["evidence"]
        unused = dormant | (registered - live)
        checks.append(
            bounded_report(controls[name], name, paths, PLUGIN_LOCATIONS)
            and report["unused_functions"] == sorted(unused)
            and {target for target, edges in evidence.items() if REGISTRY_READ in edges} == live
            and all(evidence[target] == [CALL, REGISTRY_READ] for target in live)
            and evidence["dispatcher.dispatch_event"] == [CALL]
        )
    checks.append(json.dumps(controls["all_keys"]["runtime"]) == json.dumps(list(range(1, len(PLUGIN_TARGETS) + 1)))
                  and json.dumps(controls["one_key"]["runtime"]) == "[1]")
    return [name for name, passed in zip(PLUGIN_CHECKS, checks, strict=True) if passed]
