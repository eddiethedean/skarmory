"""Replay the pinned finite-dispatch admission controls against the Rust proof."""

import hashlib
import json
from pathlib import Path
import subprocess
import sys
from unittest.mock import patch

from phase03_dispatch import FINITE_SOURCE, finite_calls
from phase03_registry import ENGINE_TEST

ENGINE_PROOF = "native-finite-dispatch-admission-and-cache"
UNSUPPORTED = "test_unsupported_reflection_skips_project_dispatch_work"
CUSTOM = "test_custom_inherited_attribute_access_is_not_a_finite_native_proof"
EMPTY = "test_empty_dispatch_edges_skip_active_graph_walk"


def _variants(function, values, lines):
    return {
        f"{FINITE_SOURCE}::{function}[{value.encode('unicode_escape').decode('ascii')}]": (
            function, value, [f"{FINITE_SOURCE}:{line}" for line in lines],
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
}


def replay_dispatch_engine(key, source, fixture, argv, env, trace):
    import pytest
    from skylos.deadcode import finite_dispatch

    function, value, _ = ENGINE_CASES[key]
    stages = {}
    hashes = {}

    def probe(label, project):
        paths = {p.name: p.read_bytes() for p in sorted(project.glob("*.py"))}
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
        }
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

    previous = sys.gettrace()
    failure = None
    try:
        with pytest.MonkeyPatch.context() as monkeypatch:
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
    outcome, _ = stages["original"]
    return outcome, hashes, {
        "assertion_error": failure,
        "dispatch": {label: report for label, (_, report) in stages.items()},
    }
