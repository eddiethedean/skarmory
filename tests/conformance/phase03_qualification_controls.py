"""Native controls for pinned qualification cases with extra proof obligations."""

import hashlib
import json
import os
import subprocess
import sys
from importlib.machinery import ExtensionFileLoader
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch
from zipfile import ZipFile

from phase03_cli import pinned_json_project, run_json_cli
from phase03_registry import verify_cache_and_workers


GREP_ORDER = "test/test_grep_verify.py::TestAnalyzerGrepVerifyOrdering"
GREP_INTEGRATION = "test/test_grep_verify.py::TestAnalyzerIntegration"
SCOPED_RESCUE = f"{GREP_ORDER}::test_changed_definition_can_be_rescued_from_unchanged_repository_file"
EMPTY_SCOPE = f"{GREP_ORDER}::test_empty_changed_file_scope_skips_dead_code_verification"
FULL_SCOPE = f"{GREP_ORDER}::test_full_scan_keeps_all_dead_code_candidates"
SAME_NAME_WRAPPERS = f"{GREP_INTEGRATION}::test_grep_verify_keeps_same_name_wrapper_dead"
UNRELATED_PARAMETERS = f"{GREP_INTEGRATION}::test_grep_verify_matches_static_analysis_for_unrelated_parameters"
MAPPED_PARAMETERS = ("test/test_dead_code_unnamed_members.py::"
                     "test_parameters_of_a_method_called_on_an_unknown_receiver_stay_unreported")
RUNTIME_EVIDENCE = "test/test_dead_code_evidence.py::test_trace_and_coverage_evidence_are_reported_from_analyzer"
ACCELERATOR_CASE = "test/test_fast_parity.py::TestEndToEndParity::test_dead_private_helper_method_parity"
ACCELERATOR_VARIANT = "linux-x86_64-cp311-python-and-skylos-fast-sdk"
PACKAGE_CLI_CASES = {
    f"test/test_python_reachability.py::test_cli_keeps_real_package_and_top_level_module_distinct[{name}]": name
    for name in ("src", "warehouse")
}

SDK_CONTROL_PATHS = {
    SCOPED_RESCUE: ("handlers.py",),
    EMPTY_SCOPE: ("unchanged.py",),
    FULL_SCOPE: ("first.py", "second.py"),
    SAME_NAME_WRAPPERS: ("app.py",),
    UNRELATED_PARAMETERS: ("first.py", "second.py"),
    MAPPED_PARAMETERS: ("runner.py", "tools.py"),
    RUNTIME_EVIDENCE: ("app.py",),
}
SDK_CONTROL_CASES = frozenset(SDK_CONTROL_PATHS)
GREP_CALLS = {
    SCOPED_RESCUE: (True,),
    EMPTY_SCOPE: (True,),
    FULL_SCOPE: (False, False),
    SAME_NAME_WRAPPERS: (True,),
    UNRELATED_PARAMETERS: (True, False),
    MAPPED_PARAMETERS: (True,),
    RUNTIME_EVIDENCE: (False,),
}
PROFILE = "skylos-5.7.0-python-dead-code-phase03"


def require(condition, detail):
    if not condition:
        raise ValueError(detail)


def require_complete(report, paths):
    require(
        report["profile"] == PROFILE
        and report["selected_paths"] == list(paths)
        and report["coverage"] == {
            "status": "complete", "selected_files": len(paths),
            "extracted_files": len(paths), "issues": [],
        }
        and report["analysis_errors"] == [],
        f"required complete coverage of {paths}: {report.get('coverage')}",
    )


def function_names(report):
    return {item["full_name"] for item in report["unused_functions"]}


def grep_summary(report):
    return report["analysis_summary"]["grep_verify"]


def empty_findings(report):
    return all(not value for key, value in report.items() if key.startswith("unused_") and isinstance(value, list))


class ControlReplay:
    """Check raw SDK reports, including controls over evidence absent from the pinned view."""

    def __init__(self, key, fixture, scan, python=None):
        self.key = key
        self.fixture = Path(fixture).resolve()
        self.scan = scan
        self.python = python
        self.observed = 0

    @property
    def proved(self):
        return self.observed == len(GREP_CALLS[self.key])

    def observe(self, path, options, report):
        calls = GREP_CALLS[self.key]
        require(
            Path(path).resolve() == self.fixture and self.observed < len(calls)
            and options.get("conf") == (60 if self.key == MAPPED_PARAMETERS else 0)
            and options.get("grep_verify") is calls[self.observed],
            f"unexpected pinned SDK call in {self.key}",
        )
        require_complete(report, SDK_CONTROL_PATHS[self.key])
        require(
            grep_summary(report)["enabled"] is (calls[self.observed] and self.key != EMPTY_SCOPE),
            f"candidate grep verification state differs in {self.key}",
        )
        if self.key == SCOPED_RESCUE:
            self.verify_scoped_rescue(options, report)
        elif self.key == EMPTY_SCOPE:
            self.verify_empty_scope(options, report)
        elif self.key == FULL_SCOPE:
            report = self.verify_full_scope(options, report)
        elif self.key == SAME_NAME_WRAPPERS:
            require(
                function_names(report) == {
                    "app.PublicClass.same_name_method", "app.PublicClass.different_name_wrapper",
                },
                "the wrappers must remain unused while their actual positive control stays live",
            )
        elif self.key == UNRELATED_PARAMETERS:
            observed = {(row["file"], row["full_name"], row["line"]) for row in report["unused_parameters"]}
            require(
                observed == {
                    ("first.py", "first.target.unused_value", 1),
                    ("second.py", "second.unrelated.unused_value", 1),
                } and grep_summary(report)["rescued_count"] == 0,
                "an unrelated same-name parameter received grep credit",
            )
        elif self.key == RUNTIME_EVIDENCE:
            self.verify_runtime_evidence(options, report)
        elif self.key == MAPPED_PARAMETERS:
            self.verify_mapped_parameters(options, report)
        self.observed += 1
        return report

    def verify_mapped_parameters(self, options, report):
        paths = SDK_CONTROL_PATHS[self.key]
        sources = {name: (self.fixture / name).read_bytes() for name in paths}
        require({name: hashlib.sha256(data).hexdigest() for name, data in sources.items()} == {
            "runner.py": "6e1e9cf425cda7bf8a141758ed0e4ecebc2e10f98417d04d996415e2e3e7bdbb",
            "tools.py": "faaaff27e16898ac099ce9d7f86b8ec975815cd6a13a75d851800f387ca81073",
        }, "the keyword dispatch fixture differs from the frozen source")
        methods = {"tools.build.LocalTool._run", "tools.build.Sizer._measure"}

        def calls(scanned):
            return {row["qualified_name"] for row in scanned["dead_code_evidence"]["symbols"]
                    if {"kind": "closed_registry_call", "certainty": "certain"} in row["evidence"]}

        require("runner.run_job" in calls(report) and not (methods | {"runner.measure"}) & calls(report)
                and not report["unused_parameters"],
                "the empty keyword mapping must stop before either method body is activated")
        verify_cache_and_workers(self.fixture, options, report, self.scan)
        with TemporaryDirectory(prefix="skarmory-keyword-mapping-") as directory:
            project = Path(directory)
            for name, data in sources.items():
                (project / name).write_bytes(data)
            launch = "import runpy, sys; sys.path.insert(0, '.'); runpy.run_path('runner.py')"
            args = [str(self.python), "-I", "-B", "-c", launch]
            original = subprocess.run(args, cwd=project, capture_output=True, text=True, timeout=20)
            require(original.returncode != 0 and not original.stdout and original.stderr.splitlines()[-1] ==
                    "TypeError: build.<locals>.LocalTool._run() missing 3 required positional arguments: 'path', 'prompt', and 'focus'",
                    "CPython no longer rejects the original empty keyword mapping")
            (project / "runner.py").write_bytes(sources["runner.py"].replace(
                b'"params": {}', b'"params": {"path": "x", "prompt": "p", "focus": "f"}'))
            positive = self.scan(project, options)
            require_complete(positive, paths)
            require(methods <= calls(positive) and {
                (row["full_name"], row["confidence"]) for row in positive["unused_parameters"]
            } == {("tools.build.LocalTool._run.prompt", 100), ("tools.build.LocalTool._run.focus", 100),
                  ("tools.build.Sizer._measure.unit", 100)},
                    "the supplied keyword mapping must activate both methods and expose the unread parameters")
            runtime = subprocess.run(args, cwd=project, capture_output=True, text=True, check=True, timeout=20)
            require(runtime.stdout == "('x', 1)\n" and not runtime.stderr,
                    "CPython did not complete the supplied keyword dispatch")
            verify_cache_and_workers(project, options, positive, self.scan)

    def verify_scoped_rescue(self, options, report):
        changed = options.get("changed_files")
        require(
            changed is not None and {Path(path).resolve() for path in changed} == {self.fixture / "handlers.py"}
            and options.get("grep_cache") is False and report.get("report_scope") == "changed_files",
            "the pinned change scope or uncached grep setting changed",
        )
        evidence = report.get("grep_verification_evidence", [])
        require(
            len(evidence) == 1 and all(evidence[0].get(key) == value for key, value in {
                "qualified_name": "handlers.payment_webhook", "definition_path": "handlers.py",
                "definition_line": 1, "path": "routes.yaml", "line": 1,
                "kind": "configuration_module", "certainty": "possible",
            }.items()) and grep_summary(report)["rescued_count"] == 1 and not function_names(report),
            "the changed handler must be rescued by its unchanged configuration file",
        )
        disabled = self.scan(self.fixture, {**options, "grep_verify": False})
        require_complete(disabled, ("handlers.py",))
        require(
            disabled.get("report_scope") == "changed_files"
            and function_names(disabled) == {"handlers.payment_webhook"}
            and not disabled.get("grep_verification_evidence"),
            "disabled verification did not expose the actual changed-file control",
        )

    def verify_empty_scope(self, options, report):
        changed = options.get("changed_files")
        require(
            changed is not None and not changed and report.get("report_scope") == "changed_files"
            and empty_findings(report) and grep_summary(report)["rescued_count"] == 0
            and not report.get("grep_verification_evidence"),
            "the empty changed-file report performed verification or emitted candidates",
        )
        # The frozen mock cannot observe the native verifier. A real verification
        # budget probe proves that the candidate never enters its sidecar scan.
        with TemporaryDirectory(prefix="skarmory-empty-changed-files-") as directory:
            twin = Path(directory)
            (twin / "unchanged.py").write_bytes((self.fixture / "unchanged.py").read_bytes())
            (twin / "routes.yaml").write_bytes(b"#" * (4 * 1024 * 1024 + 1))
            empty = self.scan(twin, options)
            require_complete(empty, ("unchanged.py",))
            require(
                empty.get("report_scope") == "changed_files" and empty_findings(empty)
                and grep_summary(empty)["enabled"] is False,
                "empty changed-file verification visited the oversized configuration control",
            )
            for selected in (None, [twin / "unchanged.py"]):
                active = self.scan(twin, {**options, "changed_files": selected})
                require(
                    active["selected_paths"] == ["unchanged.py"]
                    and active["coverage"]["status"] == "incomplete"
                    and any(issue["kind"] == "grep_verification_limit" for issue in active["coverage"]["issues"]),
                    "the verification budget control did not reach grep for a reportable candidate",
                )

    def verify_full_scope(self, options, report):
        changed = options.get("changed_files")
        expected = {"first._first_dead"}
        if self.observed == 0:
            require(
                changed is not None and {Path(path).resolve() for path in changed} == {self.fixture / "first.py"}
                and report.get("report_scope") == "changed_files",
                "the first scan did not preserve the pinned changed report scope",
            )
        else:
            require(changed is None and not report.get("report_scope"), "the second scan was not unfiltered")
            expected.add("second._second_dead")
        require(function_names(report) == expected, "the report did not preserve the expected definitions")
        # The pinned assertion uses Path.resolve on findings reported as absolute paths.
        unused = [{**row, "file": str(self.fixture / row["file"])} for row in report["unused_functions"]]
        return {**report, "unused_functions": unused}

    def verify_runtime_evidence(self, options, report):
        require(
            options.get("trace_file") is None and options.get("coverage_file") is None
            and (self.fixture / ".skylos_trace").is_file() and (self.fixture / ".coverage").is_file()
            and not report.get("runtime_evidence_issues"),
            "the pinned schema-1 trace and line coverage inputs were not available",
        )
        actual = {
            (event["full_name"], event["artifact"], event["file"], event["line"],
             event["kind"], event["provenance"])
            for event in report.get("runtime_evidence", [])
        }
        require(
            actual == {
                ("app.traced", ".skylos_trace", "app.py", 1, "runtime_trace", "unverified"),
                ("app.covered", ".coverage", "app.py", 4, "runtime_coverage_declaration", "unverified"),
            },
            "the native runtime report did not distinguish both actual imported evidence inputs",
        )
        disabled = self.scan(self.fixture, {**options, "trace_file": False, "coverage_file": False})
        require_complete(disabled, ("app.py",))
        require(
            function_names(disabled) == {"app.traced", "app.covered"} and not disabled.get("runtime_evidence"),
            "disabling both imported evidence channels did not expose the original definitions",
        )


class PackageIdentityCli:
    """Replay the original native CLI package names with exact source admission."""

    def __init__(self, binary, fixture, key):
        self.binary = binary
        self.fixture = Path(fixture).resolve()
        self.package = PACKAGE_CLI_CASES[key]
        self.proved = False

    def run(self, command, **kwargs):
        project = pinned_json_project(command)
        require(project.resolve() == self.fixture and not self.proved, "unexpected pinned package CLI fixture")
        paths = tuple(sorted(("main.py", "worker.py", f"{self.package}/__init__.py", f"{self.package}/worker.py")))
        original = {name: (project / name).read_bytes() for name in paths}
        environments = kwargs.get("env", os.environ)
        kwargs["env"] = {name: value for name, value in environments.items() if not name.startswith(("PYTHON", "SKYLOS_"))}
        completed = run_json_cli(self.binary, project, **kwargs)
        if completed.returncode == 0:
            report = json.loads(completed.stdout)
            require_complete(report, paths)
            require(
                grep_summary(report)["enabled"] is True
                and function_names(report) == {f"{self.package}.worker.render_report"}
                and {name: (project / name).read_bytes() for name in paths} == original,
                "the candidate conflated the live top-level worker and unused package worker",
            )
            self.proved = True
        return completed


def verify_reference_accelerator(upstream, wheel, expected_lock_sha256):
    lock = upstream / "rust" / "Cargo.lock"
    require(
        hashlib.sha256(lock.read_bytes()).hexdigest() == expected_lock_sha256,
        "frozen accelerator Cargo.lock digest differs from the inventory",
    )
    import skylos_fast
    from skylos_fast import skylos_fast as extension
    from skylos import analyzer
    from skylos.core.fast import FAST_AVAILABLE

    require(
        FAST_AVAILABLE and analyzer._fast_discover is extension.discover_files
        and isinstance(extension.__spec__.loader, ExtensionFileLoader),
        "frozen Skylos native discovery is not callable from the installed accelerator",
    )
    package = Path(skylos_fast.__file__).resolve()
    native = Path(extension.__file__).resolve()
    require(
        native.parent == package.parent and package.is_relative_to(Path(sys.prefix).resolve()),
        "reference accelerator must be installed inside the frozen reference environment",
    )
    with ZipFile(wheel) as archive:
        for path in (package, native):
            name = path.relative_to(package.parent.parent).as_posix()
            require(
                name in archive.namelist() and path.read_bytes() == archive.read(name),
                f"installed reference accelerator differs from pinned wheel: {name}",
            )


class AcceleratorReplay:
    excludes = ("venv", "__pycache__", ".git", "node_modules")

    def __init__(self, fixture, scan, original):
        self.fixture = Path(fixture).resolve()
        self.scan = scan
        self.original = original
        self.proved = False

    def verify_backend_discovery(self):
        from skylos import analyzer as reference

        # The frozen analyzer can silently fall back after a failed native call.
        # Check which genuine backend handled this fixture before using its reports.
        with (
            patch.object(reference, "_fast_discover", wraps=reference._fast_discover) as native,
            patch.object(reference, "discover_source_files", wraps=reference.discover_source_files) as fallback,
        ):
            files, root = reference.Skylos()._get_python_files(self.fixture, self.excludes)
            require(native.call_count == 1 and not fallback.called, "frozen native discovery fell back to Python")
            require(files == [self.fixture / "helper.py"] and root == self.fixture, "frozen native source scope differs")
        with (
            patch.object(reference, "_fast_discover", None),
            patch.object(reference, "discover_source_files", wraps=reference.discover_source_files) as fallback,
        ):
            files, root = reference.Skylos()._get_python_files(self.fixture, self.excludes)
            require(fallback.call_count == 1 and files == [self.fixture / "helper.py"] and root == self.fixture,
                    "frozen fallback source scope differs")

    def run(self, target):
        require(Path(target).resolve() == self.fixture and not self.proved, "unexpected pinned accelerator fixture")
        self.verify_backend_discovery()
        fast, fallback = self.original(target)
        report = self.scan(target, {
            "exclude_folders": self.excludes, "conf": 60, "grep_verify": False, "grep_cache": False,
        })
        require_complete(report, ("helper.py",))
        require(grep_summary(report)["enabled"] is False, "the pinned accelerator case disables grep")

        def locations(result):
            return {
                ((self.fixture / item["file"]).resolve().relative_to(self.fixture).as_posix(),
                 item["name"], item["line"])
                for item in result["unused_functions"]
            }

        require(
            locations(report) == locations(fast) == locations(fallback) == {
                ("helper.py", "Helper.run", 3), ("helper.py", "Helper._helper", 6),
            },
            "candidate does not match both frozen backend findings by source, method and line",
        )
        self.proved = True
        return report, fallback
