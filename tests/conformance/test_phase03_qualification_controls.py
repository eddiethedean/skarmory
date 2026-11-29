import tempfile
import unittest
from pathlib import Path
from unittest.mock import Mock

from phase03_qualification_controls import ControlReplay, EMPTY_SCOPE, PROFILE


def report(*, enabled, scope=None, issue=None):
    return {
        "profile": PROFILE,
        "selected_paths": ["unchanged.py"],
        "coverage": {
            "status": "incomplete" if issue else "complete", "selected_files": 1,
            "extracted_files": 1, "issues": [issue] if issue else [],
        },
        "analysis_errors": [issue] if issue else [],
        "analysis_summary": {"grep_verify": {"enabled": enabled, "rescued_count": 0}},
        "report_scope": scope,
        "unused_functions": [],
    }


class EmptyScopeControlTests(unittest.TestCase):
    def setUp(self):
        workspace = tempfile.TemporaryDirectory()
        self.addCleanup(workspace.cleanup)
        self.fixture = Path(workspace.name).resolve()
        (self.fixture / "unchanged.py").write_text("def _unchanged_dead():\n    return 1\n")
        self.options = {"changed_files": [], "grep_verify": True, "conf": 0}

    def test_empty_projected_findings_do_not_prove_verification_was_skipped(self):
        scan = Mock()
        replay = ControlReplay(EMPTY_SCOPE, self.fixture, scan)
        with self.assertRaisesRegex(ValueError, "verification state differs"):
            replay.observe(self.fixture, self.options, report(enabled=True, scope="changed_files"))
        self.assertFalse(replay.proved)
        scan.assert_not_called()

    def test_rejects_an_empty_scan_even_if_it_reports_skipped_verification(self):
        scan = Mock()
        replay = ControlReplay(EMPTY_SCOPE, self.fixture, scan)
        empty = report(enabled=False, scope="changed_files")
        empty["selected_paths"] = []
        with self.assertRaisesRegex(ValueError, "required complete coverage"):
            replay.observe(self.fixture, self.options, empty)
        self.assertFalse(replay.proved)
        scan.assert_not_called()

    def test_requires_grep_budget_in_both_reportable_counterparts(self):
        unchanged = report(enabled=False, scope="changed_files")
        budget = report(enabled=True, issue={"kind": "grep_verification_limit"})
        scan = Mock(side_effect=[unchanged, budget, unchanged])
        replay = ControlReplay(EMPTY_SCOPE, self.fixture, scan)
        with self.assertRaisesRegex(ValueError, "did not reach grep"):
            replay.observe(self.fixture, self.options, unchanged)
        self.assertFalse(replay.proved)

        scan = Mock(side_effect=[unchanged, budget, budget])
        replay = ControlReplay(EMPTY_SCOPE, self.fixture, scan)
        replay.observe(self.fixture, self.options, unchanged)
        self.assertTrue(replay.proved)
        self.assertEqual(scan.call_count, 3)
