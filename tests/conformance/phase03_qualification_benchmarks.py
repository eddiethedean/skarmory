"""Run the pinned Phase 0.3 benchmark scorers on verified Python inputs."""

import hashlib
import json
import subprocess
from pathlib import Path
from unittest.mock import patch

from phase03_dispatch import DISPATCH_PROOF, finite_calls
from phase03_framework_corpus import MANIFEST as CORPUS_SOURCE, corpus_assertions
from phase03_registry import (
    TYPE_BENCHMARK_EVIDENCE, TYPE_INPUTS, TYPE_PROOF, TYPE_SOURCE,
    verify_cache_and_workers, verify_type_evidence,
)

BENCHMARK_SOURCE = "benchmarks/dead_code/manifest.json"
TYPE_REGISTRY_SOURCE = "benchmarks/dead_code/adversarial_manifest.json"
TYPE_REGISTRY_FIXTURES = ("closure", "hierarchy", "mismatch", "owner", "private", "rebound", "snapshot")
TYPE_REGISTRY_CASES = frozenset(
    f"{TYPE_REGISTRY_SOURCE}::corpus-type-registry-{name}" for name in TYPE_REGISTRY_FIXTURES
)
MIXED_REGISTRY_CASES = frozenset(
    f"{TYPE_REGISTRY_SOURCE}::{name}"
    for name in ("extreme-grounding-framework-dead-code", "static-blind-plugin-dispatch-dead-code")
)
PROTOCOL_FIELD_CASES = frozenset(
    f"{TYPE_REGISTRY_SOURCE}::corpus-protocol-fields-{name}"
    for name in ("alias", "local", "native", "source")
)
BASE_PROTOCOL_CORPUS = f"{CORPUS_SOURCE}::python-base-class-protocol-members"
CLASS_PROTOCOL_PROOF = "native-class-protocol-evidence-and-cache"
IMPORT_BINDING_CACHE_WORKER = "installed-sdk-import-binding-cache-worker-equivalence"
FINITE_REGISTRY_PROOF = "native-finite-registry-targets-and-cache"
FINITE_REGISTRY_CASES = {
    f"{BENCHMARK_SOURCE}::decorator-factory-registry": {
        "closed_registry_owner": {"routes.ConversionTable.convert"},
        "closed_registry_target": {"app._encode_upper", "app._encode_hex"},
    },
    f"{CORPUS_SOURCE}::python-dotted-path-registry": {
        "dotted_registry_target": {"plugpkg.models.alpha_model.AlphaModel", "plugpkg.models.beta_model.BetaModel"},
    },
}
CORPUS_CASES = frozenset(
    f"{CORPUS_SOURCE}::{name}"
    for name in (
        "python-public-api-exports", "python-pyproject-entrypoint", "python-type-checking-imports",
        "python-dotted-path-registry", "python-local-import-binding",
    )
) | {BASE_PROTOCOL_CORPUS}
DISPATCH_BENCHMARKS = {
    "finite-globals-dispatch": {("app.scale_a", "app.transform")},
    "finite-inherited-method-registry": {("app.Formatter.render_a", "app.Formatter.render"), ("app.Formatter.render_b", "app.Formatter.render")},
    "string-named-backend-dispatch": {
        ("channels.video.VideoChannel._cli_read", "channels.dispatch.run"),
        ("channels.video.VideoChannel._cli_hot", "channels.dispatch.run"),
    },
}
PARAMETER_BENCHMARK = "python-direct-call-parameters"
UNNAMED_RECEIVER_BENCHMARK = "python-unnamed-receiver-methods"
PARAMETER_PROOF = "native-callable-parameter-contract-and-cache"
PARAMETER_CONTRACTS = {
    ("app.Base._step", 55), ("app.Impl._step", 59), ("app.Plain._hook", 64),
    ("app.Special._hook", 69), ("app._alternative", 44), ("app._by_name", 33),
    ("app._default_hook", 37), ("app._on_event", 17), ("app._variadic", 25),
    ("app._wrapped", 21),
}
_DEFAULT_CONFIDENCE_CASES = {"python-module-variable-same-name", "wildcard-provider-binding",
                             "finite-globals-dispatch", "finite-inherited-method-registry", PARAMETER_BENCHMARK,
                             UNNAMED_RECEIVER_BENCHMARK}
BENCHMARK_CASES = frozenset(
    f"{BENCHMARK_SOURCE}::{name}"
    for name in ("annotation-metadata-import-scope", "celery-task-entrypoints", "fastapi-route-used",
                 "package-entrypoints", "dynamic-registry-used", "local-registration-decorator-entrypoints", "decorator-factory-registry",
                 *_DEFAULT_CONFIDENCE_CASES, "string-named-backend-dispatch", "package-service-layers",
                 "explicit-same-name-reexports", "importlib-plugin-loading")
)
MANIFEST_CASES = CORPUS_CASES | BENCHMARK_CASES | TYPE_REGISTRY_CASES | MIXED_REGISTRY_CASES | PROTOCOL_FIELD_CASES

CORPUS_ABSENT = "test/test_corpus_ci.py::test_manifest_runner_reports_absent_violation"
CORPUS_SCOPE = (
    "test/test_corpus_ci_completeness.py::test_declared_file_scope_does_not_use_neighbouring_callers"
)
CORPUS_SYNTAX = (
    "test/test_corpus_ci_completeness.py::test_real_parse_error_is_unscored_and_valid_twin_passes"
)
IMPORT_IDENTITY = (
    "test/test_dead_code_benchmark.py::test_same_external_import_in_another_file_does_not_rescue_unused_local_import"
)
BENCHMARK_SYNTAX = (
    "test/test_dead_code_benchmark_completeness.py::test_real_syntax_error_cannot_pass_used_only_contract"
)
TYPE_WRAPPER_CASES = {
    f"{TYPE_SOURCE}::test_all_source_frozen_type_registry_contracts[{name}]": name
    for name in TYPE_REGISTRY_FIXTURES
}
TYPE_WRAPPER_INPUTS = TYPE_INPUTS + " Replay the exact named Python case from benchmarks/dead_code/adversarial_manifest.json and its pinned fixture. validate both false-positive and false-negative counts."
WRAPPER_CASES = frozenset({
    CORPUS_ABSENT, CORPUS_SCOPE, CORPUS_SYNTAX, IMPORT_IDENTITY, BENCHMARK_SYNTAX,
    *TYPE_WRAPPER_CASES,
})

DISABLED_ANALYSIS = {"enable_danger": False, "enable_secrets": False}
STATIC_SCAN = {
    "trace_file": False,
    "grep_cache": False,
    "enable_ai_defects": False,
    "enable_sca": False,
    "enable_dependency_hallucinations": False,
}
BENCHMARK_OPTIONS = {"conf": 0, "enable_quality": False, "grep_verify": True, **DISABLED_ANALYSIS}
CORPUS_OPTIONS = {**BENCHMARK_OPTIONS, **STATIC_SCAN}
BENCHMARK_SYNTAX_OPTIONS = {**BENCHMARK_OPTIONS, **STATIC_SCAN, "conf": 60}
IMPORT_OPTIONS = {"conf": 0, "grep_verify": False}

# Each entry names the staged scan target, exactly selected source files and any
# required parse-error location. Only the original invalid twins are allowed to
# submit incomplete analysis to the scorer.
WRAPPER_SCANS = {
    CORPUS_ABSENT: (("bad_case", ("demo.py",), None),),
    CORPUS_SCOPE: (("app.py", ("app.py",), None),),
    CORPUS_SYNTAX: (("sample", ("app.py",), None), ("sample", ("app.py",), 6)),
    IMPORT_IDENTITY: ((None, ("unused_import.py", "used_import.py"), None),),
    BENCHMARK_SYNTAX: (("valid", ("app.py",), None), ("invalid", ("app.py",), 6)),
}
WRAPPER_OPTIONS = {
    CORPUS_ABSENT: CORPUS_OPTIONS,
    CORPUS_SCOPE: CORPUS_OPTIONS,
    CORPUS_SYNTAX: CORPUS_OPTIONS,
    IMPORT_IDENTITY: IMPORT_OPTIONS,
    BENCHMARK_SYNTAX: BENCHMARK_SYNTAX_OPTIONS,
}

WRAPPER_PREREQUISITES = {
    CORPUS_ABSENT: {
        "Use the original tiny Python fixture and contradictory absent label. run real analysis.",
    },
    CORPUS_SCOPE: {
        "locked CPython 3.11", "original test fixtures and source scope",
        "Real scan of one Python file reports unused paint_banner even with an external selected-directory sibling that calls it.",
    },
    CORPUS_SYNTAX: {
        "locked CPython 3.11", "original test fixtures and source scope",
        "Real malformed Python pass cannot consume matcher assertions. a valid sibling passes.",
    },
    IMPORT_IDENTITY: {
        "Keep both original same-name imports and analyze the real two-file project.",
    },
    BENCHMARK_SYNTAX: {
        "locked CPython 3.11", "original test fixtures and source scope",
        "Real valid and malformed twins preserve one true negative and a separately unscored candidate.",
    },
}


def _sdk_options(options, expected):
    if options != expected:
        raise ValueError(f"pinned benchmark scan options changed: expected {expected}, found {options}")
    # The native compatibility API has no secondary AI, security, or SCA
    # scanners. These options are required disabled at the call boundary above.
    return {name: value for name, value in options.items() if name not in {
        "enable_danger", "enable_secrets", "enable_ai_defects", "enable_sca",
    }}


def _verify_native_scope(report, paths, options):
    coverage = report["coverage"]
    summary = report["analysis_summary"]
    if (
        sorted(report["selected_paths"]) != list(paths)
        or coverage["selected_files"] != len(paths)
        or summary["total_files"] != len(paths)
        or report["confidence_threshold"] != options["conf"]
        or summary["grep_verify"]["enabled"] is not options["grep_verify"]
    ):
        raise ValueError(f"native benchmark scan did not preserve scope and options: {coverage!r}")


def _verify_native_scan(report, paths, options, parse_line=None, target=None):
    _verify_native_scope(report, paths, options)
    coverage = report["coverage"]
    errors = report["analysis_errors"]
    if parse_line is None:
        if (
            coverage["status"] != "complete"
            or coverage["extracted_files"] != len(paths)
            or coverage["issues"]
            or errors
        ):
            raise ValueError(f"native benchmark scan requires complete coverage: {coverage!r}")
    else:
        source = target if target.is_file() else target / paths[0]
        if (
            coverage["status"] != "incomplete"
            or coverage["extracted_files"] != 0
            or [(issue["kind"], issue["path"], issue["line"]) for issue in coverage["issues"]]
            != [("parse_error", paths[0], parse_line)]
            or [(issue["kind"], issue["file"], issue["line"]) for issue in errors]
            != [("syntax_error", str(source.resolve()), parse_line)]
        ):
            raise ValueError(f"native benchmark scan did not report the pinned parse failure: {coverage!r}")


def _fixture_files(target):
    if target.is_file():
        return {target.name: target.read_bytes()}
    return {path.relative_to(target).as_posix(): path.read_bytes()
            for path in target.rglob("*") if path.is_file()}


def _fixture_tree(upstream, manifest, original, expected_files):
    target = (manifest.parent / original["path"]).resolve()
    prefix = target.relative_to(upstream)
    tracked = subprocess.check_output(
        ["git", "ls-files", "-z", "--", prefix.as_posix()], cwd=upstream,
    ).decode("utf-8").split("\0")
    names = {name for name in tracked if name}
    if not names or names != set(expected_files):
        raise ValueError("the benchmark inventory must name exactly the pinned fixture tree")
    anchor = prefix.parent if target.is_file() else prefix
    actual = {}
    hashes = {}
    for name in sorted(names):
        content = (upstream / name).read_bytes()
        actual[Path(name).relative_to(anchor).as_posix()] = content
        hashes[name] = hashlib.sha256(content).hexdigest()
    return actual, hashes


def _dead_code_assertions(original):
    labels = ["complete analysis before grading"]
    for mode in ("unused", "used"):
        labels.extend(
            f"{mode}:{item['kind']}:{item['file']}:{item['symbol']}"
            for item in original["expect"].get(mode, ())
        )
    if budget := original.get("budget"):
        labels.append(f"max_seconds: {budget['max_seconds']}")
    return labels


def _finite_registry_evidence(case_id, report):
    identities = {(row["name"], row["file"], row["line"]) for row in report["definitions"].values()}
    result = {}
    for kind, expected in FINITE_REGISTRY_CASES[case_id].items():
        events = {
            ((row["qualified_name"], row["file"], row["line"]), event["certainty"])
            for row in report["dead_code_evidence"]["symbols"]
            for event in row["evidence"] if event["kind"] == kind
        }
        selected = {identity for identity, _ in events}
        if ({identity[0] for identity in selected} != expected or selected - identities
                or {certainty for _, certainty in events} != {"possible"}):
            raise ValueError(f"Unexpected native {kind} evidence: {events}")
        result[kind] = sorted(selected)
    return result


def _class_protocol_evidence(case_id, report):
    metadata = "callback_metadata_read"
    future = "future_callback_dispatch"
    expected = {
        "corpus-protocol-fields-alias": {
            metadata: {("adapter.py", 7, "adapter.Observer.attach.invoke_record"),
                       ("adapter.py", 11, "adapter.Observer.attach.Entry.runTest")},
            future: {("adapter.py", 14, "adapter.Observer.attach.complete")},
        },
        "corpus-protocol-fields-local": {
            metadata: set(),
            future: {("adapter.py", 10, "adapter.attach.complete")},
        },
        "corpus-protocol-fields-native": {
            metadata: {("adapter.py", 15, "adapter.attach.Entry.runTest")},
            future: {("adapter.py", 24, "adapter.attach.complete")},
            "asyncio_event_loop_task": {("adapter.py", 31, "adapter.perform")},
        },
        "corpus-protocol-fields-source": {
            metadata: {("adapter.py", 12, "adapter.publish.Entry.render_summary")},
            future: set(),
        },
        "python-base-class-protocol-members": {
            "twisted_http_dispatch": {
                ("cmdpkg/site.py", 6, "cmdpkg.site.Status.render_GET"),
                ("cmdpkg/site.py", 14, "cmdpkg.site.Action.render_POST"),
            },
            "framework_class_attribute_declaration": {
                ("cmdpkg/build.py", 5, "cmdpkg.build.build_cmdclass.cmd_report.description"),
                ("cmdpkg/build.py", 6, "cmdpkg.build.build_cmdclass.cmd_report.user_options"),
                ("cmdpkg/build.py", 7, "cmdpkg.build.build_cmdclass.cmd_report.boolean_options"),
                ("cmdpkg/build.py", 10, "cmdpkg.build.build_cmdclass.cmd_report.initialize_options"),
                ("cmdpkg/build.py", 13, "cmdpkg.build.build_cmdclass.cmd_report.finalize_options"),
                ("cmdpkg/build.py", 16, "cmdpkg.build.build_cmdclass.cmd_report.run"),
                ("cmdpkg/toplevel.py", 5, "cmdpkg.toplevel.cmd_clean.user_options"),
                ("cmdpkg/toplevel.py", 6, "cmdpkg.toplevel.cmd_clean.negative_opt"),
                ("cmdpkg/toplevel.py", 9, "cmdpkg.toplevel.cmd_clean.initialize_options"),
                ("cmdpkg/toplevel.py", 12, "cmdpkg.toplevel.cmd_clean.finalize_options"),
                ("cmdpkg/toplevel.py", 15, "cmdpkg.toplevel.cmd_clean.run"),
                ("cmdpkg/settings.py", 7, "cmdpkg.settings.Settings.Config"),
            },
        },
    }[case_id]
    report_rows = report["dead_code_evidence"]["symbols"]
    observed = {
        kind: {(row["file"], row["line"], row["qualified_name"]) for row in report_rows
               if any(event["kind"] == kind for event in row["evidence"])}
        for kind in expected
    }
    if observed != expected:
        raise ValueError(f"{case_id}: unexpected native class protocol evidence {observed}")
    if future in expected:
        attached = {(row["file"], row["line"], row["name"]) for row in report["definitions"].values()
                    if row.get("declaration") == "future_callback_attachment"}
        if attached != expected[future]:
            raise ValueError(f"{case_id}: native attachment does not match the registered callback")
    return {kind: sorted(rows) for kind, rows in observed.items()}


def run_manifest_cases(args, cases, scan_candidate):
    """Run only the exact selected manifest cases and preserve scorer results."""
    from skylos.benchmarks import corpus_ci, dead_code

    import phase03_mixed_registry as mixed_registry
    import phase03_unnamed_receiver_review as unnamed_receiver
    from phase03_replacement import replacement_evidence, summarize

    if cases.keys() - MANIFEST_CASES:
        raise ValueError("unknown Phase 0.3 qualification benchmark")
    results = {}
    for case_id, case in cases.items():
        source, _, name = case_id.partition("::")
        manifest = args.upstream / source
        module = corpus_ci if case_id in CORPUS_CASES else dead_code
        corpus = module is corpus_ci
        expected_options = CORPUS_OPTIONS if corpus else BENCHMARK_OPTIONS
        if name in _DEFAULT_CONFIDENCE_CASES or case_id in TYPE_REGISTRY_CASES:
            expected_options = {**expected_options, "conf": 60}
        [original] = [entry for entry in module.load_manifest(manifest)["cases"] if entry["id"] == name]
        expected_files, fixture_hashes = _fixture_tree(args.upstream, manifest, original, case["fixtures"])
        paths = tuple(sorted(path for path in expected_files if path.endswith(".py")))
        if not paths or source != case["source"] or original.get("scan_paths"):
            raise ValueError(f"{case_id}: expected an entire pinned Python fixture tree")
        expectations = corpus_assertions(original) if corpus else _dead_code_assertions(original)
        if case["assertions"] != expectations:
            raise ValueError(f"{case_id}: inventory changes the pinned scorer assertions")

        frozen_analyze = module.analyze
        calls = 0
        candidate_coverage = None
        registry = None
        dispatch = None
        parameter_contracts = None
        class_protocol = None
        cache_workers_verified = False
        original_native = None
        scan_options = None
        replacement = (case_id in MIXED_REGISTRY_CASES or case_id == unnamed_receiver.BENCHMARK) and "reviewed_replacement" in case

        def unscored_original(outcome):
            if case_id == unnamed_receiver.BENCHMARK:
                return unnamed_receiver.unscored_original(outcome)
            return mixed_registry.unscored_original(case_id, outcome)

        def analyze(path, **options):
            nonlocal calls, registry, dispatch, parameter_contracts, class_protocol
            nonlocal cache_workers_verified, original_native, scan_options
            nonlocal candidate_coverage
            calls += 1
            if _fixture_files(Path(path)) != expected_files:
                raise ValueError("staged benchmark files differ from the pinned fixture tree")
            native_options = _sdk_options(options, expected_options)
            if args.mode == "candidate":
                raw = scan_candidate(args.sdk_python, path, native_options)
                report = json.loads(raw)
                candidate_coverage = report.get("coverage")
                if replacement:
                    _verify_native_scope(report, paths, native_options)
                    original_native = report if case_id == unnamed_receiver.BENCHMARK else summarize(report)
                    scan_options = native_options
                else:
                    _verify_native_scan(report, paths, native_options)
                if case_id in TYPE_REGISTRY_CASES:
                    registry = verify_type_evidence(report, TYPE_BENCHMARK_EVIDENCE[name.removeprefix("corpus-type-registry-")])
                if case_id in FINITE_REGISTRY_CASES:
                    registry = _finite_registry_evidence(case_id, report)
                    verify_cache_and_workers(path, native_options, report, lambda project, settings: json.loads(
                        scan_candidate(args.sdk_python, project, settings)
                    ))
                if name in DISPATCH_BENCHMARKS:
                    targets = finite_calls(report)
                    if targets != DISPATCH_BENCHMARKS[name]:
                        raise ValueError(f"Unexpected active benchmark dispatch: {targets}")
                    verify_cache_and_workers(path, native_options, report, lambda project, settings: json.loads(
                        scan_candidate(args.sdk_python, project, settings)
                    ))
                    dispatch = sorted(targets)
                if name == PARAMETER_BENCHMARK:
                    parameter_contracts = verify_parameter_contracts(report)
                    verify_cache_and_workers(path, native_options, report, lambda project, settings: json.loads(
                        scan_candidate(args.sdk_python, project, settings)
                    ))
                if case_id in PROTOCOL_FIELD_CASES or case_id == BASE_PROTOCOL_CORPUS:
                    class_protocol = _class_protocol_evidence(name, report)
                    verify_cache_and_workers(path, native_options, report, lambda project, settings: json.loads(
                        scan_candidate(args.sdk_python, project, settings)
                    ))
                if IMPORT_BINDING_CACHE_WORKER in case["prerequisites"]:
                    verify_cache_and_workers(path, native_options, report, lambda project, settings: json.loads(
                        scan_candidate(args.sdk_python, project, settings)
                    ))
                    cache_workers_verified = True
                return raw
            raw = frozen_analyze(path, **options)
            if json.loads(raw)["analysis_summary"]["total_files"] != len(paths):
                raise ValueError("reference benchmark did not analyze the declared Python scope")
            return raw

        extra = {} if corpus else {"scanner": "skylos", "strict_labels": False}
        try:
            with patch.object(module, "analyze", analyze):
                summary = module.run_manifest(manifest, selected_cases={name}, **extra)
        except Exception as error:
            results[case_id] = manifest_case_failure(
                args.mode,
                error,
                case["prerequisites"],
                fixture_hashes,
                candidate_coverage,
            )
            continue
        outcome, = summary["cases"]
        if calls != 1 or outcome["id"] != name or summary.get("skipped_cases"):
            raise ValueError(f"{case_id}: pinned scorer did not run exactly once")
        if _fixture_tree(args.upstream, manifest, original, case["fixtures"])[1] != fixture_hashes:
            raise ValueError(f"{case_id}: pinned fixture changed during scoring")
        passed = outcome["scored"] and outcome["analysis_status"] == "complete" and not outcome["failures"]
        if corpus:
            passed = passed and outcome["checked_expectation_count"] == len(expectations)
        else:
            expected_unused = len(original["expect"].get("unused", ()))
            expected_used = len(original["expect"].get("used", ()))
            passed = passed and (
                outcome["true_positives"] == expected_unused
                and outcome["true_negatives"] == expected_used
                and outcome["false_negatives"] == outcome["false_positives"] == 0
                and outcome["symbol_identity"] == "simple"
            )

        checks = {
            "installed-sdk": args.mode == "candidate",
            "tracked fixture tree available": calls == 1,
            f"confidence={expected_options['conf']}": calls == 1,
            "grep-verification": calls == 1,
            TYPE_PROOF: registry is not None,
            FINITE_REGISTRY_PROOF: registry is not None,
            DISPATCH_PROOF: dispatch is not None,
            PARAMETER_PROOF: parameter_contracts is not None,
            CLASS_PROTOCOL_PROOF: class_protocol is not None,
            IMPORT_BINDING_CACHE_WORKER: cache_workers_verified,
            "present and absent corpus categories, exact location ranges for object labels": corpus and passed,
            "simple kind/file/symbol match, strict_labels=false, original max_seconds when specified": (
                not corpus and (passed or replacement and unscored_original(outcome))
            ),
        }
        prerequisites = {
            name: "passed" if checks.get(name) else "blocked" for name in case["prerequisites"]
        }
        verified = passed and (
            args.mode == "reference" or all(status == "passed" for status in prerequisites.values())
        )
        result = {
            "status": "passed" if verified else "failed",
            "assertions": expectations if passed else [],
            "prerequisites": prerequisites,
            "fixture_sha256": fixture_hashes,
            "corpus" if corpus else "benchmark": outcome,
        }
        if dispatch is not None:
            result["dispatch"] = dispatch
        if parameter_contracts is not None:
            result["parameter_contracts"] = parameter_contracts
        if class_protocol is not None:
            result["class_protocol"] = class_protocol
        if replacement and args.mode == "candidate":
            def scan(project, settings):
                return json.loads(scan_candidate(args.sdk_python, project, settings))

            if case_id == unnamed_receiver.BENCHMARK:
                observations = unnamed_receiver.observe(case_id, expected_files, scan_options, original_native, scan, args.sdk_python)
            else:
                observations = {
                    "original_tree_sha256": mixed_registry.tree_digest(expected_files),
                    "original": original_native,
                    "controls": mixed_registry.observe_controls(case_id, expected_files, scan_options, scan,
                                                                args.sdk_python, summarize),
                }
            result.update(
                original_candidate_status="blocked" if unscored_original(outcome) else result["status"],
                original_candidate_assertions=result["assertions"],
                candidate_failed_assertion=None,
                replacement_evidence=observations,
            )
            result["assertions"] = replacement_evidence(case_id, result)
            result["status"] = "passed" if (
                all(status == "passed" for status in prerequisites.values())
                and result["assertions"] == case["reviewed_replacement"]["assertions"]
            ) else "failed"
        results[case_id] = result
        if registry is not None:
            results[case_id]["registry_proof"] = registry
    return results


def manifest_case_failure(mode, error, prerequisites, fixture_hashes, coverage=None):
    """Keep a rejected manifest case local to its receipt row."""
    incomplete = mode == "candidate" and isinstance(coverage, dict) and coverage.get("status") == "incomplete"
    return {
        "status": "blocked" if incomplete else "error",
        "assertions": [],
        "prerequisites": {name: "blocked" for name in prerequisites},
        "fixture_sha256": fixture_hashes,
        "manifest_failure": {
            "mode": mode,
            "stage": "native-coverage" if incomplete else "case-runner",
            "message": str(error),
            "coverage": coverage,
        },
    }


def verify_parameter_contracts(report):
    contracts = {
        (row["qualified_name"], row["file"], row["line"], event["certainty"])
        for row in report["dead_code_evidence"]["symbols"]
        for event in row["evidence"] if event["kind"] == "callable_parameter_contract"
    }
    expected = {(name, "app.py", line, "certain") for name, line in PARAMETER_CONTRACTS}
    if contracts != expected:
        raise ValueError(f"Unexpected native parameter contracts: {contracts}")
    findings = {(row["full_name"], row["confidence"]) for row in report["unused_parameters"]}
    if findings != {("app._scale.factor", 100), ("app.Report._line.width", 100)}:
        raise ValueError(f"Unexpected directly called parameter findings: {findings}")
    return sorted(contracts)


class BenchmarkWrapper:
    """Supply real SDK reports at the exact analyzer call in a pinned test."""

    def __init__(self, key, scan):
        self.key = key
        self.scan = scan
        self.observed = []

    def install(self, patch, item):
        from skylos.benchmarks import corpus_ci, dead_code

        if self.key == IMPORT_IDENTITY:
            patch.setattr(item.module, "analyze", self.analyze)
        else:
            module = dead_code if self.key == BENCHMARK_SYNTAX else corpus_ci
            patch.setattr(module, "analyze", self.analyze)

    def analyze(self, path, **options):
        checks = WRAPPER_SCANS[self.key]
        if len(self.observed) >= len(checks):
            raise ValueError("pinned wrapper ran an unexpected additional scan")
        name, paths, parse_line = checks[len(self.observed)]
        target = Path(path)
        if name is not None and target.name != name:
            raise ValueError(f"pinned wrapper changed scan target: expected {name}, found {target.name}")
        if tuple(sorted(_fixture_files(target))) != paths:
            raise ValueError(f"pinned wrapper changed the isolated Python source scope: {paths}")
        if self.key == CORPUS_SCOPE and (
            not target.is_file() or tuple(target.parent.iterdir()) != (target,)
        ):
            raise ValueError("pinned corpus single-file case was not isolated from its neighboring caller")
        native_options = _sdk_options(options, WRAPPER_OPTIONS[self.key])
        raw = self.scan(path, native_options)
        report = json.loads(raw)
        _verify_native_scan(report, paths, native_options, parse_line, target)
        self.observed.append({
            "selected_paths": report["selected_paths"],
            "coverage": report["coverage"],
        })
        return raw

    @property
    def proved(self):
        return len(self.observed) == len(WRAPPER_SCANS[self.key])

    @property
    def prerequisites(self):
        return (
            WRAPPER_PREREQUISITES[self.key] | {"installed-sdk"}
            if self.proved else set()
        )


class TypeRegistryWrapper:
    """Run the original wrapper assertions against the exact installed scan."""

    def __init__(self, key, scan, upstream):
        from skylos.benchmarks import dead_code

        self.fixture = TYPE_WRAPPER_CASES[key]
        self.scan = scan
        manifest = upstream / TYPE_REGISTRY_SOURCE
        [case] = [
            row for row in dead_code.load_manifest(manifest)["cases"]
            if row["id"] == f"corpus-type-registry-{self.fixture}"
        ]
        self.files = _fixture_files(manifest.parent / case["path"])
        self.observed = []

    def install(self, patch, item):
        from skylos.benchmarks import dead_code

        patch.setattr(dead_code, "analyze", self.analyze)

    def analyze(self, path, **options):
        if self.observed or _fixture_files(Path(path)) != self.files:
            raise ValueError("Type registry wrapper changed its original staged source tree")
        native_options = _sdk_options(options, {**BENCHMARK_OPTIONS, "conf": 60})
        raw = self.scan(path, native_options)
        report = json.loads(raw)
        _verify_native_scan(report, tuple(sorted(self.files)), native_options)
        self.observed.append(verify_type_evidence(report, TYPE_BENCHMARK_EVIDENCE[self.fixture]))
        return raw

    @property
    def proved(self):
        return len(self.observed) == 1

    @property
    def prerequisites(self):
        return {TYPE_WRAPPER_INPUTS, TYPE_PROOF, "installed-sdk"} if self.proved else set()
