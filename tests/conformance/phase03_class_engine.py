"""Replay pinned private class-binding assertions against native observations."""

import ast
import hashlib
import json
import subprocess
import sys
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

PROTOCOL = "test/test_typing_protocol_binding_identity.py"
MUTATION = "test/test_property_mutation_traversal.py"
PROPERTY = "test/test_property_proof_work.py"
FUTURE = "test/test_future_callback_decorators.py"
SOURCES = {PROTOCOL, MUTATION, PROPERTY, FUTURE}
TEST = "phase02::analysis::tests::pinned_class_binding_facts"
PROOF = "native-class-binding-facts-and-cache"


def class_engine_case(key, case):
    return key.partition("::")[0] in SOURCES and case["variants"] == ["linux-x86_64-cp311-python-engine"]


def arguments(test, key):
    marks = [mark for mark in getattr(test, "pytestmark", ()) if mark.name == "parametrize"]
    if not marks:
        if "[" in key:
            raise ValueError("Unrecognized pinned class case parameter")
        return ()
    [mark] = marks
    parameters = mark.args[1]
    ids = mark.kwargs.get("ids")
    parameter_count = len(mark.args[0].split(","))
    observed = []
    for index, parameter in enumerate(parameters):
        values = (parameter,) if parameter_count == 1 else tuple(parameter)
        case_id = ids[index] if ids else "-".join(str(value).encode("unicode_escape").decode("ascii") for value in values)
        if key == f"{test.__name__}[{case_id}]":
            observed.append(values)
    [values] = observed
    return values


def replay_class_engine(key, source, fixture, argv, env, trace):
    source_name, function_id = key.split("::", 1)
    test = source[function_id.split("[", 1)[0]]
    params = arguments(test, function_id)
    project = fixture / "project"
    project.mkdir()
    observations = []
    snapshots = {}
    result = None

    def scan(files):
        nonlocal result
        for file in project.iterdir():
            file.unlink()
        for name, body in files.items():
            (project / name).write_text(body)
        output = fixture / "native.json"
        result = subprocess.run(argv, env={**env, "SKARMORY_CLASS_BINDING_FIXTURE": str(project),
                                           "SKARMORY_CLASS_BINDING_REPORT": str(output)},
                                capture_output=True, text=True, timeout=60, check=False)
        if result.returncode or not output.is_file():
            raise ValueError(f"Native class binding scan failed: {result.stdout} {result.stderr}")
        report = json.loads(output.read_text())
        if report["selected_paths"] != sorted(files) or report["coverage"]["extracted_files"] != len(files):
            raise ValueError("Native class binding scan changed the requested input scope")
        observations.append({"definitions": report["definitions"], "work": report["property_proof"]})
        snapshots.update({f"{len(observations)}/{name}": hashlib.sha256(body.encode()).hexdigest()
                          for name, body in files.items()})
        return report

    def visitor(root, body, extra=None):
        if root != project:
            raise ValueError("Protocol fixture changed its project root")
        report = scan({"app.py": body, **(extra or {})})
        declared = {(row["file"], row["line"], row["name"]) for row in report["definitions"].values()
                    if row.get("declaration") == "typing_protocol"}
        return SimpleNamespace(protocol_class_decls=declared)

    parsed_sources = {}

    def run_mutation():
        original_module = test.__globals__["_module"]

        def module(body, name="app"):
            module = original_module(body, name)
            parsed_sources[id(module)] = body, len(module.tree.body)
            return module

        def mutations(modules):
            files = {}
            for module in modules:
                body, original_count = parsed_sources[id(module)]
                if len(module.tree.body) != original_count:
                    if len(module.tree.body) != original_count + 1 or not params or ast.dump(module.tree.body[-1]) != ast.dump(ast.parse(params[0]).body[0]):
                        raise ValueError("Pinned source mutation changed")
                    body += params[0] + "\n"
                files[module.path.name] = body
            return set(scan(files)["property_proof"]["mutations"])

        with patch.dict(test.__globals__, {"_module": module, "_mutations": mutations}):
            test(*params)

    def run_property():
        import pytest

        descriptors = test.__globals__["descriptors"]

        def classify(definitions, parsed, _names):
            files = {entry.path.name: entry.path.read_text() for entry in parsed}
            report = scan(files)
            if report["property_proof"]["admitted"] is not bool(definitions):
                raise AssertionError("Native property-ownership work admission differs from the pinned case")
            result = []
            for row in report["definitions"].values():
                if row.get("declaration") == "property_descriptor":
                    definition = definitions[row["name"]]
                    if definition.line != row["line"] or Path(definition.filename).name != row["file"]:
                        raise AssertionError("Native descriptor definition has a different source identity")
                    if any(item["qualified_name"] == row["name"] for item in report["dead_code_evidence"]["symbols"]):
                        raise AssertionError("Native property declaration invented a live edge")
                    definition.is_descriptor = True
                    definition.confidence = 0
                    definition.skip_reason = "source-proven property descriptor declaration"
                    result.append(definition)
            return result

        with patch.object(descriptors, "classify_property_descriptors", classify), pytest.MonkeyPatch.context() as monkeypatch:
            if params:
                test(project, *params)
            else:
                test(project, monkeypatch)

    def future_targets(definitions, parsed):
        [file] = parsed
        discovered = scan({file.path.name: file.path.read_text()})
        locations = {
            (row["file"], row["line"], row["name"].rsplit(".", 1)[-1])
            for row in discovered["definitions"].values()
            if row.get("declaration") == "future_callback_attachment"
        }
        return {key for key, definition in definitions.items()
                if (definition.filename.name, definition.line, definition.simple_name) in locations}

    def run_future():
        # The upstream helper parses source directly from the fixture body.
        # Save those same bytes for the independent Rust replay.
        import textwrap

        helper = test.__globals__["_future_targets"]

        def stage(root, source):
            (root / "app.py").write_text(textwrap.dedent(source))
            return helper(root, source)

        with patch.dict(test.__globals__, {
            "_future_targets": stage, "find_future_callback_targets": future_targets,
        }):
            test(project, *params)
        control = (
            "from concurrent.futures import Future\n"
            "future = Future()\n"
            "@future.add_done_callback\n"
            "def callback(done):\n"
            "    return done.result()\n"
        )
        pending = scan({"app.py": control})
        if pending["coverage"]["status"] != "complete" or not any(
            row["qualified_name"] == "app.callback" and row["line"] == 4
            and row["evidence"] == [{"kind": "future_callback_attachment", "certainty": "certain"}]
            for row in pending["dead_code_evidence"]["symbols"]
        ):
            raise AssertionError("An uncompleted Future supplied callback execution evidence")
        positive = scan({"app.py": control + "future.set_result('done')\n"})
        if positive["coverage"]["status"] != "complete" or not any(
            row["name"] == "app.callback" and row["line"] == 4
            and row.get("declaration") == "future_callback_attachment"
            for row in positive["definitions"].values()
        ) or not any(
            row["qualified_name"] == "app.callback"
            and {"kind": "future_callback_dispatch", "certainty": "certain"} in row["evidence"]
            for row in positive["dead_code_evidence"]["symbols"]
        ):
            raise AssertionError("Native Future positive control did not attach and dispatch the callback")

    error = None
    previous_trace = sys.gettrace()
    sys.settrace(trace)
    try:
        try:
            if source_name == PROTOCOL:
                with patch.dict(test.__globals__, {"_visitor": visitor}):
                    test(project, *params)
            elif source_name == MUTATION:
                run_mutation()
            elif source_name == PROPERTY:
                run_property()
            elif source_name == FUTURE:
                run_future()
        except (AssertionError, ValueError) as exc:
            error = str(exc) or "Native class-binding evidence differed from the pinned assertion"
    finally:
        sys.settrace(previous_trace)
    if result is None:
        raise ValueError("Pinned test did not run the native class-binding probe")
    return result, snapshots, {"assertion_error": error, "class_binding_observations": observations}
