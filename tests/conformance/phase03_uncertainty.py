"""Replay pinned synthetic uncertainty decisions using the native report ledger."""

import hashlib
import json
from pathlib import Path
import subprocess
import sys
from types import SimpleNamespace
from unittest.mock import patch

SOURCE = "test/test_dead_code_uncertainty_output.py"
TEST = "phase02::tests::pinned_uncertainty_ledger"
PROOF = "native-uncertainty-ledger"
_RETENTION = "test_retention_reference_is_uncertainty_not_static_use"
_PROVEN = "test_proven_use_remains_alive_with_uncertain_receiver"
CASES = {
    f"{SOURCE}::{name}": [f"{SOURCE}:{line}" for line in lines]
    for name, lines in (
        (f"{_RETENTION}[unresolved_callback]", range(27, 34)),
        (f"{_RETENTION}[unresolved_receiver]", range(27, 34)),
        (_PROVEN, range(46, 52)),
    )
}


def replay_uncertainty(key, source, fixture, argv, env, trace):
    node = key.split("::", 1)[1]
    name, _, marker = node.removesuffix("]").partition("[")
    original = source[name]
    input_path = fixture / "definitions.json"
    output_path = fixture / "ledger.json"
    outcome = None
    hashes = {}

    def build(definitions):
        nonlocal outcome
        [definition] = definitions.values()
        relative = Path(definition.filename).relative_to(fixture)
        if outcome is not None or definition.references != 1 or definition.type != "function":
            raise ValueError("Pinned synthetic definition no longer supplies one function reference")
        raw = json.dumps({
            "name": definition.name,
            "file": relative.as_posix(),
            "line": definition.line,
            "heuristic_refs": definition.heuristic_refs,
        }, sort_keys=True).encode()
        hashes[input_path.name] = hashlib.sha256(raw).hexdigest()
        input_path.write_bytes(raw)
        outcome = subprocess.run(
            argv,
            env={**env, "SKARMORY_UNCERTAINTY_INPUT": str(input_path),
                 "SKARMORY_UNCERTAINTY_OUTPUT": str(output_path)},
            capture_output=True, text=True, timeout=60, check=False,
        )
        if outcome.returncode:
            raise ValueError("Native uncertainty ledger failed")
        result = json.loads(output_path.read_text(encoding="utf-8"))

        def ledger(root):
            if root != fixture:
                raise ValueError("Pinned ledger serialization changed its root")
            return result["ledger"]

        return SimpleNamespace(to_dict=ledger, summary=lambda: result["summary"])

    previous = sys.gettrace()
    failure = None
    try:
        with patch.dict(original.__globals__, {"build_dead_code_evidence": build}):
            sys.settrace(trace)
            original(fixture, marker) if marker else original(fixture)
    except (AssertionError, OSError, ValueError) as error:
        failure = str(error) or "Native uncertainty differed from the pinned assertion"
    finally:
        sys.settrace(previous)
    if outcome is None:
        raise ValueError(f"Pinned uncertainty case did not call the native ledger: {failure}")
    return outcome, hashes, {"assertion_error": failure}
