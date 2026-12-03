import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from phase03_qualification_sdk import (
    _IGNORE_CASE,
    _RUST_CASE,
    _RUST_OMITTED,
    _RUST_SOURCE,
    _RUST_TEST,
    _python_part_of_rust_test,
    qualification_report,
    validate_sdk_scope,
)


def complete_report(paths):
    return {
        "selected_paths": paths,
        "coverage": {
            "status": "complete", "selected_files": len(paths),
            "extracted_files": len(paths), "issues": [],
        },
        "analysis_errors": [],
        "analysis_summary": {"grep_verify": {"enabled": False}},
    }


class QualificationSdkTests(unittest.TestCase):
    def test_requires_complete_coverage_of_all_original_sources(self):
        case = {"id": "test/example.py::test_fixture", "source": "test/example.py"}
        with TemporaryDirectory() as directory:
            root = Path(directory)
            for name in ("caller.py", "provider.py"):
                (root / name).touch()

            full = complete_report(["caller.py", "provider.py"])
            self.assertEqual(json.loads(qualification_report(case, root, {"grep_verify": False}, full)), full)
            with self.assertRaisesRegex(ValueError, "complete native coverage"):
                qualification_report(case, root, {"grep_verify": False}, complete_report(["caller.py"]))
            with self.assertRaisesRegex(ValueError, "complete native coverage"):
                qualification_report(case, root, {"grep_verify": False}, complete_report(["caller.py", "caller.py"]))
            with self.assertRaisesRegex(ValueError, "pinned grep setting"):
                qualification_report(case, root, {"grep_verify": True}, full)

    def test_projects_only_in_scope_import_locations_for_original_absolute_check(self):
        source = "test/test_python_branch_import_reads.py"
        case = {"id": f"{source}::test_fixture", "source": source}
        with TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            (root / "pkg").mkdir()
            (root / "pkg/consumer.py").touch()
            report = {
                **complete_report(["pkg/consumer.py"]),
                "unused_imports": [{"file": "pkg/consumer.py", "full_name": "pkg.consumer", "line": 7}],
                "unused_functions": [{"file": "pkg/consumer.py", "line": 9}],
            }
            adapted = json.loads(qualification_report(case, root, {"grep_verify": False}, report))
            self.assertEqual(adapted, {
                **report,
                "unused_imports": [
                    {**report["unused_imports"][0], "file": str(root / "pkg/consumer.py")}
                ],
            })
            self.assertEqual(report["unused_imports"][0]["file"], "pkg/consumer.py")
            with self.assertRaisesRegex(ValueError, "outside the native source scope"):
                qualification_report(case, root, {}, {**report, "unused_imports": [{"file": "../other.py"}]})

    def test_named_rule_ignore_requires_a_positive_scan_at_the_original_location(self):
        case = {"id": _IGNORE_CASE, "source": "test/test_analyzer.py"}
        options = {"conf": 0, "enable_quality": True, "grep_verify": False}
        with TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            source = b"\n" * 13 + b"print(1)\r\n"
            (root / "mod.py").write_bytes(source)
            config = root / "pyproject.toml"
            config.write_text('[tool.skylos]\nignore = ["SKY-UC001"]\n', encoding="utf-8")
            ignored = {
                **complete_report(["mod.py"]),
                "config_sources": [str(config)],
                "quality": [],
                "unused_functions": [{"full_name": "mod.unused_function"}],
                "unused_classes": [{"full_name": "mod.UnusedClass"}],
                "unused_imports": [{"full_name": "json"}],
            }
            positive = {"rule_id": "SKY-UC001", "line": 14}

            def scan_with(quality=(positive,), **updates):
                def scan(path, settings):
                    self.assertNotEqual(path, root)
                    self.assertEqual(settings, options)
                    self.assertEqual((path / "mod.py").read_bytes(), source)
                    config = path / "pyproject.toml"
                    self.assertEqual(config.read_text(encoding="utf-8"), "[tool.skylos]\nignore = []\n")
                    return {
                        **ignored, "config_sources": [str(config)],
                        "quality": [{"file": str(path / "mod.py"), **row} for row in quality], **updates,
                    }

                return scan

            self.assertEqual(
                json.loads(qualification_report(case, root, options, ignored, scan_with())), ignored,
            )
            for quality in ([], [{**positive, "line": 13}], [{**positive, "file": "different.py"}]):
                with self.subTest(quality=quality):
                    with self.assertRaisesRegex(ValueError, "did not report SKY-UC001 at the pinned location"):
                        qualification_report(case, root, options, ignored, scan_with(quality=quality))
            with self.assertRaisesRegex(ValueError, "did not honor the pinned SKY-UC001 ignore"):
                qualification_report(case, root, options, {**ignored, "quality": [positive]}, scan_with())
            for bucket in ("unused_functions", "unused_classes", "unused_imports"):
                with self.subTest(bucket=bucket):
                    with self.assertRaisesRegex(ValueError, "changed unrelated dead-code findings"):
                        qualification_report(case, root, options, ignored, scan_with(**{bucket: []}))

    def test_mixed_rust_projection_preserves_the_python_assertion(self):
        case = {
            "id": _RUST_CASE, "source": _RUST_SOURCE,
            "assertions": [f"{_RUST_SOURCE}:204"],
            "omitted_assertions": [f"{_RUST_SOURCE}:{line}" for line in _RUST_OMITTED],
            "audit_deferred_milestone": "0.8",
        }
        validate_sdk_scope(case)
        with self.assertRaisesRegex(ValueError, "original Python-only scope"):
            validate_sdk_scope({**case, "omitted_assertions": []})
        with TemporaryDirectory() as directory:
            path = Path(directory) / "test_dead_code_confidence.py"
            lines = [""] * 216
            lines[193] = f"def {_RUST_TEST}(names):"
            lines[203] = '    assert "py_dead" in names'
            for line in _RUST_OMITTED:
                lines[line - 1] = '    assert "deferred" in names'
            path.write_text("\n".join(lines) + "\n", encoding="utf-8")
            namespace = {}
            exec(compile(path.read_bytes(), str(path), "exec"), namespace)
            original = namespace[_RUST_TEST]
            with self.assertRaises(AssertionError):
                original({"py_dead"})

            candidate = _python_part_of_rust_test(original)
            candidate({"py_dead"})
            self.assertEqual(candidate.__code__.co_filename, str(path))
            self.assertEqual(candidate.__code__.co_firstlineno, 194)
            with self.assertRaises(AssertionError):
                candidate(set())
