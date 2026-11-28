import copy
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
from check_dead_code_gate import verify_preview_result
from phase03_replacement import (
    FASTAPI_ASSERTIONS,
    FASTAPI_CASE,
    FASTAPI_FIXTURE,
    FASTAPI_TEST,
    IMPORT_CASE,
    contract,
    original_prerequisites,
    replacement_evidence,
)


class ReviewedReplacementTests(unittest.TestCase):
    def test_budget_replacement_requires_original_and_candidate_proofs(self):
        _, _, frozen, _ = contract(FASTAPI_CASE)
        prerequisites = original_prerequisites(FASTAPI_CASE)
        case = {
            "id": FASTAPI_CASE,
            "assertions": frozen,
            "prerequisites": prerequisites,
            "reviewed_replacement": {"assertions": FASTAPI_ASSERTIONS},
        }
        capped = {
            "complete": False,
            "incomplete_reason": "call_event_budget",
            "call_events": 200,
            "issues": [{
                "kind": "analysis_limit",
                "path": "app.py",
                "message": "FastAPI initializer call-event budget exceeded",
            }],
            "roots": [],
            "callback_parameters": 0,
            "injected_parameters": 0,
            "fastapi_registrations": [],
            "flask_registrations": [["app.foreign_route", "certain"]],
        }
        sufficient = {
            "complete": True,
            "incomplete_reason": None,
            "call_events": 2047,
            "issues": [],
            "roots": [["app.py", 7]],
            "fastapi_registrations": [["app.real_route", "certain"]],
            "flask_registrations": [["app.foreign_route", "certain"]],
        }
        result = {
            "status": "passed",
            "reference_status": "passed",
            "reference_assertions": frozen,
            "assertions": FASTAPI_ASSERTIONS,
            "original_candidate_status": "blocked",
            "original_candidate_assertions": [],
            "prerequisites": dict.fromkeys(prerequisites, "passed"),
            "replacement_evidence": {"capped": capped, "sufficient": sufficient},
            "native_test": {
                "argv": ["engine-tests", "--ignored", "--exact", FASTAPI_TEST],
                "fixture_sha256": {"app.py": FASTAPI_FIXTURE},
                "returncode": 0,
                "stdout": f"test {FASTAPI_TEST} ... ok\n",
                "exception_control": capped,
                "sufficient_control": {
                    "returncode": 0,
                    "stdout": f"test {FASTAPI_TEST} ... ok\n",
                    "observation": sufficient,
                },
            },
        }
        self.assertEqual(verify_preview_result(result, case), [])
        for change in (
            {"reference_assertions": frozen[:-1]},
            {"reference_status": "skipped"},
            {"prerequisites": {}},
            {"original_candidate_status": "passed"},
            {"replacement_evidence": {}},
        ):
            with self.subTest(change=change):
                self.assertTrue(verify_preview_result({**result, **change}, case))
        for name, key, value in (
            ("capped", "roots", [["app.py", 7]]),
            ("capped", "injected_parameters", 1),
            ("capped", "fastapi_registrations", [["app.orphan_route", "possible"]]),
            ("capped", "flask_registrations", []),
            ("sufficient", "roots", [["app.py", 7], ["app.py", 9]]),
        ):
            with self.subTest(name=name, key=key):
                tampered = copy.deepcopy(result)
                tampered["replacement_evidence"][name][key] = value
                self.assertTrue(verify_preview_result(tampered, case))

    def test_replacement_cannot_qualify_unmapped_or_malformed_evidence(self):
        result = {"replacement_evidence": [True]}
        self.assertEqual(replacement_evidence(IMPORT_CASE, result), [])
        self.assertEqual(replacement_evidence("unapproved", {"replacement_evidence": {}}), [])
