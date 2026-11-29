import unittest

from run_phase03_audit import evidence_errors, reviewed_cases


class FrozenAuditTests(unittest.TestCase):
    def test_only_recorded_python_fallback_pytest_observations_are_selected(self):
        source = "test/test_example.py"
        observations = {
            "test_reference": "darwin-arm64-cp311:passed",
            "test_mixed_projection": "darwin-arm64-cp311:original-mixed-passed",
            "test_mixed_failure": "darwin-arm64-cp311:original-mixed-failed (foreign)",
            "test_missing_syntax": "darwin-arm64-cp311:skipped (Python 3.12 required)",
            "test_native": "darwin-arm64-cp311-skylos-fast:passed",
            "test_newer": "darwin-arm64-cp312:passed",
            "test_known_failure": "darwin-arm64-cp311:xfailed (frozen behavior)",
        }
        cases = [
            {
                "id": f"{source}::{name}",
                "source": source,
                "milestone": "0.3",
                "audit_reference": [result],
            }
            for name, result in observations.items()
        ]
        cases.append({
            "id": f"{source}::test_deferred",
            "source": source,
            "milestone": "0.7",
            "audit_reference": ["darwin-arm64-cp311:passed"],
        })
        selected = reviewed_cases({"cases": cases})
        self.assertEqual(
            {key: (status, reason) for key, (_, status, reason) in selected.items()},
            {
                f"{source}::test_reference": ("passed", None),
                f"{source}::test_mixed_projection": ("passed", None),
                f"{source}::test_known_failure": ("xfailed", "frozen behavior"),
            },
        )

    def test_passing_pytest_result_requires_each_assertion_to_have_completed(self):
        key = "test/test_example.py::test_path"
        labels = ["test/test_example.py:18", "test/test_example.py:22"]
        case = {"assertions": labels}
        result = {
            "status": "passed",
            "xfail_reason": None,
            "failed_assertion": None,
            "completed_assertions": labels[:1],
        }
        self.assertIn("completed", evidence_errors(key, case, "passed", None, result)[0])
        result["completed_assertions"] = labels
        self.assertEqual(evidence_errors(key, case, "passed", None, result), [])

    def test_expected_failure_requires_original_marker_and_failure_line(self):
        key = "test/test_example.py::test_path"
        prefix, failure = "test/test_example.py:18", "test/test_example.py:22"
        case = {"assertions": [prefix, failure], "reference_xfail": failure}
        result = {
            "status": "xfailed",
            "xfail_reason": "known failure",
            "failed_assertion": failure,
            "completed_assertions": [prefix],
        }
        self.assertEqual(evidence_errors(key, case, "xfailed", "known failure", result), [])
        for field, value in (
            ("status", "skipped"),
            ("xfail_reason", "wrong marker"),
            ("failed_assertion", "test/test_example.py:21"),
            ("completed_assertions", []),
        ):
            with self.subTest(field=field):
                changed = {**result, field: value}
                self.assertTrue(evidence_errors(key, case, "xfailed", "known failure", changed))


if __name__ == "__main__":
    unittest.main()
