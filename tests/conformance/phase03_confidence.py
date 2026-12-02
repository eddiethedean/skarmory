"""Run the original synthetic confidence threshold control with native scoring."""

import hashlib
import json
from pathlib import Path
import subprocess
import sys
from unittest.mock import patch

SOURCE = "test/test_analyzer.py"
METHOD = "test_confidence_threshold_filtering"
CASE = f"{SOURCE}::TestAnalyze::{METHOD}"
ASSERTIONS = [f"{SOURCE}:{line}" for line in (2893, 2894)]
PROOF = "native-finding-confidence-threshold"
TEST = "phase02::tests::pinned_confidence_threshold"


def replay_confidence_threshold(source, fixture, argv, env, trace):
    original = getattr(source["TestAnalyze"](), METHOD)
    inputs = fixture / "threshold.json"
    output = fixture / "listed.json"
    outcome = None
    hashes = {}

    class Analyzer:
        def _get_python_files(self, _path):
            raise ValueError("Pinned test must supply its synthetic source universe")

        def analyze(self, path, *, thr, grep_verify):
            nonlocal outcome
            if outcome is not None or path != "/fake/path" or grep_verify:
                raise ValueError("Pinned confidence options differ from the synthetic control")
            if self._get_python_files(path) != ([Path("/fake/file.py")], Path("/")):
                raise ValueError("Pinned confidence fixture did not supply its synthetic source")
            if any(row.references != 0 or row.type != "function" or row.is_exported for row in self.defs.values()):
                raise ValueError("Pinned threshold fixture must provide unreferenced functions")
            candidates = [
                {"name": row.name, "confidence": row.confidence}
                for row in self.defs.values()
            ]
            data = json.dumps({"threshold": thr, "candidates": candidates}).encode()
            inputs.write_bytes(data)
            hashes[inputs.name] = hashlib.sha256(data).hexdigest()
            outcome = subprocess.run(
                argv, env={**env, "SKARMORY_CONFIDENCE_INPUT": str(inputs),
                           "SKARMORY_CONFIDENCE_OUTPUT": str(output)},
                capture_output=True, text=True, timeout=60, check=False,
            )
            if outcome.returncode:
                raise ValueError("Native threshold filter failed")
            return output.read_text(encoding="utf-8")

    previous = sys.gettrace()
    failure = None
    try:
        with patch.dict(original.__globals__, {"Skylos": Analyzer}):
            sys.settrace(trace)
            original(source["mock_definition"].__wrapped__())
    except (AssertionError, OSError, ValueError) as error:
        failure = str(error) or "Native threshold filter differed from the original assertion"
    finally:
        sys.settrace(previous)
    if outcome is None:
        raise ValueError(f"Pinned threshold fixture did not call the native port: {failure}")
    return outcome, hashes, {"assertion_error": failure}
