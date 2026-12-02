"""Compare native source selection to both pinned discovery backends."""

import hashlib
import json
from pathlib import Path
import subprocess
import sys
from unittest.mock import patch

from phase03_core_package import tracked_package_files

SOURCE = "test/test_fast_parity.py"
VARIANT = "linux-x86_64-cp311-python-and-skylos-fast-engine"
TEST = "phase02::tests::pinned_core_source_discovery"
PREFIX = f"{SOURCE}::TestFileDiscoveryParity::"
CASES = {
    f"{PREFIX}{name}": ([f"{SOURCE}:{line}" for line in lines], [
        "locked CPython 3.11 environment",
        "original skylos_fast wheel built from the pinned Cargo.lock",
        "independently exercised native-accelerated and Python fallback discovery",
        control,
    ])
    for name, lines, control in (
        ("test_empty_directory", (264,), "Both walkers select no paths."),
        ("test_multi_extension_match", (259,),
         "Equal selected path sets from both walkers. language analyzers are not invoked."),
        ("test_nested_excludes", (284, 285), "Both walkers select the same one path after exclusion."),
        ("test_python_files_match", (248,), "Equal selected Python paths from native and Python walkers."),
        ("test_single_file_directory", (271,), "Both walkers select the same single Python path."),
    )
}


def replay_core_discovery(key, source, fixture, argv, env, trace):
    name = key.removeprefix(PREFIX)
    test = getattr(source["TestFileDiscoveryParity"](), name)
    accelerated = test.__globals__["discover_files"]
    output = fixture / "paths.json"
    mixed = name == "test_multi_extension_match"
    frozen = mixed or name == "test_python_files_match"
    expected_extensions = ["py", "go", "ts", "tsx"] if mixed else ["py"]
    outcome = None
    hashes = {}
    details = {}

    def discover(root, extensions, excludes):
        nonlocal outcome
        original = Path(root)
        expected = source["SKYLOS_PKG"] if frozen else fixture
        if outcome is not None or extensions != expected_extensions or original != expected:
            raise ValueError("Pinned discovery changed its source root, call count, or extension")
        native_root = fixture / original.name if frozen else original
        if frozen:
            for name, data in tracked_package_files(original.parent).items():
                path = native_root / name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_bytes(data)
        hashes.update({
            path.relative_to(native_root).as_posix(): hashlib.sha256(path.read_bytes()).hexdigest()
            for path in sorted(native_root.rglob("*")) if path.is_file()
        })
        outcome = subprocess.run(
            argv,
            env={
                **env,
                "SKARMORY_DISCOVERY_ROOT": str(native_root),
                "SKARMORY_DISCOVERY_OUTPUT": str(output),
                "SKARMORY_DISCOVERY_EXCLUDES": json.dumps(excludes),
                "SKARMORY_DISCOVERY_EXTENSIONS": json.dumps(extensions),
            },
            capture_output=True, text=True, timeout=60, check=False,
        )
        if outcome.returncode:
            raise ValueError("Native source discovery probe failed")
        report = json.loads(output.read_text(encoding="utf-8"))
        if report["issues"]:
            raise ValueError("Native source discovery reported an incomplete walk")
        reference = accelerated(root, extensions, excludes)
        original_paths = {Path(path).relative_to(original).as_posix() for path in reference}
        native_paths = set(report["files"])
        if original_paths != native_paths:
            raise ValueError("Native source discovery differed from the pinned accelerator")
        if mixed and sum(path.endswith(".go") for path in native_paths) != 45:
            raise ValueError("Native source discovery did not include the frozen Go paths")
        details.update({"selected_files": sorted(native_paths), "exclusions": report["exclusions"]})
        return [str(original / path) for path in sorted(native_paths)]

    previous = sys.gettrace()
    failure = None
    try:
        with patch.dict(test.__globals__, {"discover_files": discover}):
            sys.settrace(trace)
            test() if frozen else test(fixture)
    except (AssertionError, OSError, ValueError) as error:
        failure = str(error) or "Native source discovery differed from the pinned fallback"
    finally:
        sys.settrace(previous)
    if outcome is None:
        raise ValueError(f"Pinned discovery did not call the native port: {failure}")
    return outcome, hashes, {**details, "assertion_error": failure}
