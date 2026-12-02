import json
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory

from phase03_qualification_benchmarks import BenchmarkWrapper, CORPUS_OPTIONS, CORPUS_SCOPE, CORPUS_SYNTAX


def native_report(parse_line=None, source=None):
    issue = {"kind": "parse_error", "path": "app.py", "line": parse_line}
    return {
        "selected_paths": ["app.py"],
        "confidence_threshold": 0,
        "coverage": {
            "status": "incomplete" if parse_line else "complete",
            "selected_files": 1,
            "extracted_files": 0 if parse_line else 1,
            "issues": [issue] if parse_line else [],
        },
        "analysis_summary": {"total_files": 1, "grep_verify": {"enabled": True}},
        "analysis_errors": [
            {"kind": "syntax_error", "file": str(source.resolve()), "line": parse_line}
        ] if parse_line else [],
    }


class QualificationBenchmarkTests(unittest.TestCase):
    def test_unselected_file_cannot_earn_single_file_scope_credit(self):
        with TemporaryDirectory() as directory:
            source = Path(directory) / "app.py"
            source.touch()
            report = native_report()
            report["selected_paths"] = []
            wrapper = BenchmarkWrapper(CORPUS_SCOPE, lambda *_: json.dumps(report))
            with self.assertRaisesRegex(ValueError, "did not preserve scope"):
                wrapper.analyze(source, **CORPUS_OPTIONS)
            self.assertFalse(wrapper.proved)
            self.assertFalse(wrapper.prerequisites)

    def test_invalid_twin_requires_exact_native_parse_failure(self):
        with TemporaryDirectory() as directory:
            project = Path(directory) / "sample"
            project.mkdir()
            (project / "app.py").touch()
            source = project / "app.py"
            reports = iter((native_report(), native_report(2, source), native_report(6, source)))
            wrapper = BenchmarkWrapper(CORPUS_SYNTAX, lambda *_: json.dumps(next(reports)))

            wrapper.analyze(project, **CORPUS_OPTIONS)
            self.assertFalse(wrapper.proved)
            with self.assertRaisesRegex(ValueError, "did not report the pinned parse failure"):
                wrapper.analyze(project, **CORPUS_OPTIONS)
            self.assertFalse(wrapper.proved)

            invalid = json.loads(wrapper.analyze(project, **CORPUS_OPTIONS))
            self.assertEqual(invalid["coverage"]["status"], "incomplete")
            self.assertEqual(invalid["analysis_errors"][0]["line"], 6)
            self.assertTrue(wrapper.proved)
            self.assertIn("installed-sdk", wrapper.prerequisites)
