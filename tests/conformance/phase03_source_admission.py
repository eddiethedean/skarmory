"""Replay the pinned source read and configured discovery controls."""

import ast
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
from unittest.mock import Mock, patch

SOURCE = "test/test_analyzer.py"
READ_TEST = "phase02::tests::pinned_source_snapshot"
DISCOVERY_TEST = "phase02::tests::pinned_core_source_discovery"
MATCHER_TEST = "phase02::tests::pinned_source_exclusion_matcher"
READ_PROOF = "native-bounded-source-snapshot"
DISCOVERY_PROOF = "native-nested-source-exclusion"
GIT_CASE = "test_get_python_files_fallback_honors_gitignore"
DIRECTORY_CASE = "test_get_python_files_directory"
FILE_CASE = "test_get_python_files_single_file"
MOCKED_DISCOVERY_CASES = {DIRECTORY_CASE, FILE_CASE}
CASES = {
    f"{SOURCE}::{name}": (
        [f"{SOURCE}:{line}" for line in lines],
        [f"{SOURCE}:{line}" for line in omissions],
        test, proof,
    )
    for name, lines, omissions, test, proof in (
        ("TestProcFile::test_proc_file_accepts_source_at_size_limit",
         (3033, 3034, 3035), (3031, 3032), READ_TEST, READ_PROOF),
        ("TestProcFile::test_proc_file_rejects_oversized_python_source",
         (3012, 3014, 3015), (3010, 3011, 3013), READ_TEST, READ_PROOF),
        ("TestProcFile::test_proc_file_rejects_symlinked_python_source",
         (2995, 2997, 2998, 2999), (2993, 2994, 2996), READ_TEST, READ_PROOF),
        ("TestSkylos::test_get_python_files_fast_discovery_honors_nested_excludes",
         (456, 457), (), DISCOVERY_TEST, DISCOVERY_PROOF),
        (f"TestSkylos::{GIT_CASE}", (433, 434), (), DISCOVERY_TEST, "native-git-source-selection"),
        (f"TestSkylos::{DIRECTORY_CASE}", (407, 408), (373,), DISCOVERY_TEST, "native-python-directory-selection"),
        (f"TestSkylos::{FILE_CASE}", (358, 359), (), DISCOVERY_TEST, "native-python-file-selection"),
        ("TestSkylos::test_should_exclude_file", (272, 275, 278, 281, 283), (),
         MATCHER_TEST, "native-source-exclusion-matcher"),
    )
}


def original_assertions(test, retained, omitted):
    filename = test.__code__.co_filename
    tree = ast.parse(Path(filename).read_bytes(), filename=filename)
    [original] = [
        node for node in ast.walk(tree)
        if isinstance(node, ast.FunctionDef)
        and min([node.lineno, *(decorator.lineno for decorator in node.decorator_list)])
        == test.__code__.co_firstlineno
    ]
    def check(node):
        return isinstance(node, ast.Assert) or (
            isinstance(node, ast.Expr) and isinstance(node.value, ast.Call)
            and isinstance(node.value.func, ast.Attribute)
            and node.value.func.attr == "assert_called_once_with"
        )

    all_lines = {f"{SOURCE}:{node.lineno}" for node in original.body if check(node)}
    if all_lines != set(retained) | set(omitted):
        raise ValueError("Pinned source-admission assertions differ from the reviewed scope")
    original.body = [
        node for node in original.body
        if not check(node) or f"{SOURCE}:{node.lineno}" not in omitted
    ]
    original.decorator_list = []
    namespace = {}
    exec(compile(ast.Module(body=[original], type_ignores=[]), filename, "exec", optimize=0),
         test.__globals__, namespace)
    return namespace[original.name]


def replay_source_admission(key, source, fixture, argv, env, trace):
    import pytest
    from skylos.analysis import file_worker

    cls, name = key.removeprefix(f"{SOURCE}::").split("::")
    retained, omitted, test, _ = CASES[key]
    instance = source[cls]()
    method = getattr(instance, name)
    original = original_assertions(
        method.__wrapped__ if name in MOCKED_DISCOVERY_CASES else method, retained, omitted
    )
    output = fixture / "source-admission.json"
    outcomes = []
    details = {}
    hashes = {}

    def native(**inputs):
        if outcomes and test != MATCHER_TEST:
            raise ValueError("Pinned source-admission control called native analysis twice")
        if output.exists():
            output.unlink()
        outcome = subprocess.run(argv, env={**env, **inputs}, capture_output=True, text=True,
                                 timeout=60, check=False)
        outcomes.append(outcome)
        if outcome.returncode:
            raise ValueError("Native source-admission control failed")
        receipt = json.loads(output.read_text(encoding="utf-8"))
        if test == MATCHER_TEST:
            details.setdefault("matches", []).append({"label": inputs["SKARMORY_DISCOVERY_LABEL"], **receipt})
        else:
            details.update(receipt)
        return receipt

    def proc_file(path, module, *, project_root):
        path = Path(path)
        if not path.is_relative_to(project_root) or module != path.stem:
            raise ValueError("Pinned source snapshot changed its module or project root")
        receipt = native(
            SKARMORY_SOURCE_SNAPSHOT=str(path),
            SKARMORY_SOURCE_ROOT=str(project_root),
            SKARMORY_SOURCE_RECEIPT=str(output),
            SKARMORY_SOURCE_LIMIT=str(file_worker.MAX_PYTHON_SOURCE_BYTES),
        )
        issue = receipt["issue"]
        error = None
        if issue is not None:
            expected = "unsupported_file" if path.is_symlink() else "source_limit"
            if issue["kind"] != expected or issue["path"] != path.relative_to(project_root).as_posix():
                raise ValueError("Native source admission reported a different failure")
            error = {"rule_id": "SKY-ANALYSIS-INCOMPLETE", "kind": "source_read_error",
                     "error_type": "SourceReadError"}
        return {
            0: receipt["definitions"], 19: receipt["source_lines"], 25: error,
            28: {"definition_count": len(receipt["definitions"])},
        }

    class Analyzer:
        def _should_exclude_file(self, path, root, exclude_folders):
            label = path.relative_to(root).as_posix()
            excludes = sorted(exclude_folders or [])
            inputs = json.dumps({"label": label, "excludes": excludes}).encode()
            hashes[f"exclusion-{len(outcomes) + 1}.json"] = hashlib.sha256(inputs).hexdigest()
            result = native(
                SKARMORY_DISCOVERY_ROOT=str(fixture),
                SKARMORY_DISCOVERY_OUTPUT=str(output),
                SKARMORY_DISCOVERY_EXCLUDES=json.dumps(excludes),
                SKARMORY_DISCOVERY_LABEL=label,
            )
            return result["reason"] is not None

        def _get_python_files(self, project, *, exclude_folders=None):
            from skylos import analyzer

            if name in MOCKED_DISCOVERY_CASES:
                return self._discover_mocked_paths(project)
            git = name == GIT_CASE
            extra = {"SKARMORY_DISCOVERY_PYTHON": "1"} if git else {}
            if git:
                if analyzer._fast_discover is not None or not (project / ".git").is_dir():
                    raise ValueError("Pinned Git fixture did not establish fallback discovery")
            else:
                available = set(analyzer._fast_discover(str(project), [".py"], exclude_folders))
                if available != {str(path) for path in project.rglob("*.py")}:
                    raise ValueError("Pinned accelerator double changed its input paths")
            receipt = native(
                SKARMORY_DISCOVERY_ROOT=str(project),
                SKARMORY_DISCOVERY_OUTPUT=str(output),
                SKARMORY_DISCOVERY_EXCLUDES=json.dumps(exclude_folders or []),
                SKARMORY_DISCOVERY_EXTENSIONS='["py"]',
                **extra,
            )
            expected = "gitignore" if git else "configured_exclusion"
            if receipt["issues"] or not any(item["reason"] == expected for item in receipt["exclusions"]):
                raise ValueError("Native walk did not account for the configured exclusion")
            return [project / label for label in receipt["files"]], project.resolve()

        def _discover_mocked_paths(self, raw_path):
            original_path = Path(raw_path)
            mocked_path = mocked_resolver.return_value.resolve.return_value
            mocked_files = (
                [original_path] if mocked_path.is_file() else mocked_discovery.return_value
            )
            original_root = mocked_path.parent if mocked_path.is_file() else original_path
            root = fixture / original_root.name
            root.mkdir()
            for path in mocked_files:
                (root / path.relative_to(original_root)).touch()
            selected = root / original_path.name if mocked_path.is_file() else root
            receipt = native(
                SKARMORY_DISCOVERY_ROOT=str(selected),
                SKARMORY_DISCOVERY_OUTPUT=str(output),
                SKARMORY_DISCOVERY_EXCLUDES="[]",
                SKARMORY_DISCOVERY_EXTENSIONS='["py"]',
                SKARMORY_DISCOVERY_PYTHON="1",
            )
            if receipt["issues"] or receipt["exclusions"] or Path(receipt["root"]) != root.resolve():
                raise ValueError("Native discovery did not preserve the original source root")
            files = [original_root / label for label in receipt["files"]]
            if mocked_path.is_file():
                return [mocked_path if path == original_path else path for path in files], original_root
            return files, mocked_path

    mocked_resolver = Mock()
    mocked_discovery = Mock()
    previous = sys.gettrace()
    failure = None
    try:
        with pytest.MonkeyPatch.context() as monkeypatch, patch.dict(original.__globals__, {"proc_file": proc_file}):
            sys.settrace(trace)
            if name == FILE_CASE:
                original(instance, mocked_resolver, Analyzer())
            elif name == DIRECTORY_CASE:
                original(instance, mocked_resolver, mocked_discovery, Analyzer())
            elif test == DISCOVERY_TEST:
                original(instance, Analyzer(), fixture, monkeypatch)
            elif test == MATCHER_TEST:
                original(instance, Analyzer())
            elif name.endswith("symlinked_python_source"):
                original(instance, fixture)
            else:
                original(instance, monkeypatch, fixture)
    except (AssertionError, OSError, ValueError) as error:
        failure = str(error) or "Native source admission differed from the pinned assertion"
    finally:
        sys.settrace(previous)
    if not outcomes:
        raise ValueError(f"Pinned source admission did not call the native port: {failure}")
    for path in fixture.rglob("*"):
        if path == output or ".git" in path.relative_to(fixture).parts or not (path.is_symlink() or path.is_file()):
            continue
        data = os.fsencode(Path(os.readlink(path)).relative_to(fixture)) if path.is_symlink() else path.read_bytes()
        hashes[path.relative_to(fixture).as_posix()] = hashlib.sha256(data).hexdigest()
    return outcomes[-1], hashes, {**details, "assertion_error": failure}
