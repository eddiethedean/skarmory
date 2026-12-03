import copy
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
from check_dead_code_gate import verify_preview_result
import phase03_mixed_registry as mixed_registry
import phase03_property_provider_review as property_provider
from phase03_replacement import (
    FASTAPI_ASSERTIONS,
    FASTAPI_CASE,
    FASTAPI_FIXTURE,
    FASTAPI_TEST,
    IMPORT_CASE,
    IMPORT_FIXTURE,
    contract,
    original_prerequisites,
    replacement_evidence,
)


class ReviewedReplacementTests(unittest.TestCase):
    def test_import_subclass_replacement_requires_the_actual_incomplete_scope(self):
        _, _, frozen, assertions = contract(IMPORT_CASE)
        prerequisites = original_prerequisites(IMPORT_CASE)
        case = {
            "id": IMPORT_CASE,
            "assertions": frozen,
            "prerequisites": prerequisites,
            "reviewed_replacement": {"assertions": assertions},
        }
        issues = [
            ["unresolved_call", "app.py", 4, 5],
            ["unresolved_call", "app.py", 5, 12],
        ]
        original = {
            "selected_paths": ["app.py", "base.py", "extensions.py"],
            "selected_files": 3,
            "extracted_files": 3,
            "coverage_status": "incomplete",
            "coverage_issues": issues,
            "public_errors": issues,
            "grep_enabled": False,
            "abstentions": [[
                "unresolved_subclass_candidate", "extensions.py", 2, "extensions.Extension",
            ]],
            "evidence": {
                "app.discover": [["direct_call", "certain"]],
                "base.Plugin": [["base_class", "certain"], ["class_reference", "certain"]],
            },
            "unused_classes": [],
            "unused_functions": [],
        }
        loaded = {
            **original,
            "coverage_status": "complete",
            "coverage_issues": [],
            "public_errors": [],
            "abstentions": [],
            "evidence": {
                "base.Plugin": [["base_class", "certain"], ["class_reference", "certain"]],
                "extensions.Extension": [["subclass_discovery", "possible"]],
            },
        }
        unloaded = {
            **original,
            "coverage_status": "complete",
            "coverage_issues": [],
            "public_errors": [],
            "abstentions": [],
            "unused_classes": ["extensions.Extension"],
            "evidence": {
                "base.Plugin": [["base_class", "certain"], ["class_reference", "certain"]],
            },
        }
        result = {
            "reference_status": "passed",
            "reference_assertions": frozen,
            "status": "passed",
            "assertions": assertions,
            "prerequisites": dict.fromkeys(prerequisites, "passed"),
            "original_candidate_status": "failed",
            "original_candidate_assertions": [],
            "candidate_failed_assertion": frozen[0],
            "replacement_evidence": {
                "fixture_sha256": IMPORT_FIXTURE,
                "original": original,
                "loaded": loaded,
                "unloaded": unloaded,
                "runtime": ["extensions.Extension"],
            },
        }

        self.assertEqual(verify_preview_result(result, case), [])
        changed = copy.deepcopy(result)
        changed["replacement_evidence"]["original"]["coverage_issues"].append(
            ["unresolved_call", "app.py", 6, 10],
        )
        self.assertTrue(verify_preview_result(changed, case))

    def test_property_provider_requires_frozen_failure_and_runtime_controls(self):
        case_id = property_provider.CASE
        _, _, frozen, replacement = contract(case_id)
        prerequisites = original_prerequisites(case_id)
        case = {
            "id": case_id, "assertions": frozen, "prerequisites": prerequisites,
            "reviewed_replacement": {"assertions": replacement},
        }
        result = {
            "reference_status": "passed", "reference_assertions": frozen,
            "status": "passed", "assertions": replacement,
            "prerequisites": dict.fromkeys(prerequisites, "passed"),
            "original_candidate_status": "failed", "original_candidate_assertions": frozen[:1],
            "candidate_failed_assertion": frozen[1],
            "replacement_evidence": {
                "fixture_sha256": property_provider.FIXTURE,
                "runtime_original": ["ModuleNotFoundError", "foreign"],
                "runtime_control": ["int", 7],
                "cache_equivalence": [[True, True], [True, True]],
                "original": {
                    "paths": ["app.py"], "definitions": [["app.py", 3, 5, None]],
                    "coverage": {
                        "status": "incomplete", "selected_files": 1, "extracted_files": 1,
                        "issues": [{"kind": "unresolved_call", "path": "app.py", "line": 3}],
                    },
                },
                "control": {
                    "paths": ["app.py", "foreign.py"], "definitions": [["app.py", 3, 5, None]],
                    "unused": [property_provider.FIELD],
                    "coverage": {
                        "status": "complete", "selected_files": 2, "extracted_files": 2, "issues": [],
                    },
                },
            },
        }
        self.assertEqual(verify_preview_result(result, case), [])
        self.assertTrue(verify_preview_result({**result, "candidate_failed_assertion": frozen[2]}, case))
        for field, value in (
            ("runtime_original", ["ModuleNotFoundError", "other"]),
            ("runtime_control", ["property", None]),
            ("cache_equivalence", [[True, True], [True, False]]),
        ):
            with self.subTest(field=field):
                tampered = copy.deepcopy(result)
                tampered["replacement_evidence"][field] = value
                self.assertTrue(verify_preview_result(tampered, case))

    def test_mixed_framework_replacement_preserves_unscored_original_and_paired_results(self):
        registry = mixed_registry
        case_id = registry.FRAMEWORK
        _, _, frozen, replacement = contract(case_id)
        case = {
            "id": case_id, "assertions": frozen, "prerequisites": original_prerequisites(case_id),
            "reviewed_replacement": {"assertions": replacement},
        }
        issues = [["unresolved_decorator", "web/routes.py", 5, 2], ["unresolved_call", "services/hooks.py", 6, 12]]
        original = {
            "selected_paths": list(registry.FRAMEWORK_PATHS), "selected_files": 15, "extracted_files": 15,
            "coverage_status": "incomplete", "coverage_issues": issues, "public_errors": issues,
            "grep_enabled": True, "unused_functions": [], "unused_classes": [],
        }

        def bounded(name, used):
            return {
                "tree_sha256": registry.CONTROL_TREES[name], "locations": registry.ROUTE_LOCATIONS,
                "runtime": [[True, True, 1]], "cache": [[1, 0, 1], [4, 1, 0]],
                "native": {
                    "selected_paths": ["app.py"], "selected_files": 1, "extracted_files": 1,
                    "coverage_status": "complete", "grep_enabled": True, "coverage_issues": [],
                    "public_errors": [], "abstentions": [],
                    "unused_functions": [registry.HEALTH] if used else [registry.ADMIN, registry.HEALTH],
                    "evidence": {
                        registry.FACTORY: [registry.CALL], f"{registry.FACTORY}.decorator": [registry.CALL],
                        registry.ADMIN: [registry.CALL] if used else [["no_static_references", "certain"]],
                    },
                },
            }

        result = {
            "reference_status": "passed", "reference_assertions": frozen,
            "status": "passed", "assertions": replacement,
            "prerequisites": dict.fromkeys(case["prerequisites"], "passed"),
            "original_candidate_status": "blocked", "original_candidate_assertions": [],
            "benchmark": {"candidate": {
                "id": case_id.partition("::")[2], "symbol_identity": "simple", "elapsed_seconds": 2,
                "analysis_status": "incomplete", "scored": False,
                "true_positives": 0, "true_negatives": 0, "false_positives": 0, "false_negatives": 0,
                "failures": [{
                    "case_id": case_id.partition("::")[2], "failure_type": "analysis", "mode": "completeness",
                    "expected": "complete analysis before semantic scoring",
                    "found": ["scanner reports incomplete analysis", "analysis_error_count is 2"],
                }],
            }},
            "replacement_evidence": {
                "original_tree_sha256": registry.ORIGINAL_TREES[case_id], "original": original,
                "controls": {"dormant": bounded("dormant", False), "called": bounded("called", True)},
            },
        }
        self.assertEqual(verify_preview_result(result, case), [])
        for field, value in (
            ("tree_sha256", "different projection"), ("cache", [[1, 0, 1], [4, 0, 1]]),
            ("runtime", [[False, True, 1]]), ("runtime", [[1, True, 1]]),
        ):
            with self.subTest(field=field):
                invalid = copy.deepcopy(result)
                invalid["replacement_evidence"]["controls"]["dormant"][field] = value
                self.assertTrue(verify_preview_result(invalid, case))
        unavailable = copy.deepcopy(result)
        unavailable["benchmark"]["candidate"]["scored"] = True
        self.assertTrue(verify_preview_result(unavailable, case))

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
