"""Check actual native worker execution on a runnable paired dispatch fixture."""

import hashlib
import json
import subprocess
from pathlib import Path
from tempfile import TemporaryDirectory

import phase03_signal_dispatch_review as signals


SOURCE = signals.SOURCE
CASE = f"{SOURCE}::test_parallel_scan_keeps_dynamic_patterns_found_in_workers"
FROZEN = [f"{SOURCE}:{line}" for line in range(147, 152)]
PREREQUISITES = ["installed-sdk", "grep-verification-disabled"]
ASSERTIONS = [
    "frozen-parallel-project-retains-its-incomplete-scope",
    "native-worker-pool-executes-the-runnable-paired-fixture",
    "parallel-reports-retain-exact-setter-and-signal-edges-across-cache-states",
]
SOURCES = {f"other/{name}": digest for name, digest in signals.SOURCES.items()} | {
    "pkg/__init__.py": signals.SOURCES["pkg/__init__.py"],
    "pkg/app.py": "2d029350cea9d7d9f10320bdf906c175f2691a4f214a3923d141ac3586fd85fe",
    "pkg/state.py": "d18a08cb052dd3d68fab73dae2e35fb5c005437488a614bb242025e2b1fe1cfd",
}
WORKERS = """
import json
import os
import subprocess
import sys
import threading
from skarmory.compat.skylos import analyze

path = sys.argv[1]
count = int(sys.argv[2])
def threads():
    if sys.platform == "linux":
        return len(os.listdir("/proc/self/task"))
    result = subprocess.run(["ps", "-M", "-p", str(os.getpid())], check=True,
                            capture_output=True, text=True)
    return len(result.stdout.splitlines()) - 1

started = threading.Event()
finished = threading.Event()
baseline = []
peak = []
def sample():
    baseline.append(threads())
    started.set()
    while not finished.is_set():
        peak.append(threads())

observer = threading.Thread(target=sample)
observer.start()
if not started.wait(10):
    raise RuntimeError("Unable to start native thread observation")
try:
    for _ in range(48):
        report = analyze(path, profile="skylos-0.3", conf=0, grep_verify=False, workers=count)
        if max(peak, default=0) >= baseline[0] + 2:
            break
finally:
    finished.set()
    observer.join()
print(json.dumps({"workers": max(peak, default=baseline[0]) - baseline[0], "report": json.loads(report)}))
"""


def assertions(observed):
    if observed["fixture_sha256"] != SOURCES:
        return []
    known = observed["known"]
    expected = [
        ["other.pkg.arbiter.Arbiter.handle_term", "other.pkg.arbiter.Arbiter.run"],
        ["pkg.state.State.set_mode", "pkg.state.State.__setattr__"],
    ]
    checks = (
        observed["original"]["paths"] == sorted(SOURCES)
        and observed["original"]["coverage"]["status"] == "incomplete"
        and observed["original"]["coverage"]["issues"],
        observed["requested_workers"] == 2 and observed["worker_activity"] == [0, 2],
        known["paths"] == sorted({*SOURCES, "other/__init__.py"})
        and known["coverage"] == {"status": "complete", "selected_files": 6, "extracted_files": 6, "issues": []}
        and known["calls"] == expected and known["certain"] == [target for target, _ in expected]
        and {"pkg.state.State.unused_state_helper", "other.pkg.arbiter.Arbiter.stale_helper"} <= set(known["unused"])
        and observed["cache_equivalence"] == [True, True, True],
    )
    return [name for name, passed in zip(ASSERTIONS, checks, strict=True) if passed]


def observe(path, options, original, scan, python):
    sources = {file.relative_to(path).as_posix(): file.read_bytes() for file in path.rglob("*.py")}
    hashes = {name: hashlib.sha256(data).hexdigest() for name, data in sources.items()}
    if hashes != SOURCES or any(options.get(key) != value for key, value in {
        "conf": 0, "grep_verify": False, "workers": 2,
    }.items()):
        raise ValueError("Parallel dispatch requires the exact original mixed fixture and requested workers")
    result = {"fixture_sha256": hashes, "requested_workers": options["workers"],
              "original": signals.summarize(original), "worker_activity": [], "cache_equivalence": []}
    with TemporaryDirectory(prefix="skarmory-parallel-dispatch-") as directory:
        root = Path(directory)
        project = root / "project"
        for name, data in sources.items():
            file = project / name
            file.parent.mkdir(parents=True, exist_ok=True)
            file.write_bytes(data)
        (project / "other/__init__.py").write_bytes(b"")
        app = project / "pkg/app.py"
        app.write_bytes(b"from other.pkg.arbiter import Arbiter\n" + sources["pkg/app.py"]
                        + b"\nArbiter().run(15)\n")
        arbiter = project / "other/pkg/arbiter.py"
        arbiter.write_bytes(sources["other/pkg/arbiter.py"].replace(b"import signal\n", b"from pkg.state import State\n")
                            .replace(b"{getattr(signal, n): n[3:].lower() for n in dir(signal)}", b"{15: 'term'}")
                            .replace(b"\nArbiter().run(15)\n", b"\n"))
        expected = scan(project, {**options, "workers": 1})
        result["known"] = signals.summarize(expected)
        for workers in (1, 2):
            native = subprocess.run([str(python), "-I", "-B", "-c", WORKERS, str(project), str(workers)],
                                    cwd=project, capture_output=True, text=True, check=True, timeout=30)
            observation = json.loads(native.stdout)
            if observation["report"] != expected:
                raise ValueError("Native worker observation changed the fixture's report")
            result["worker_activity"].append(observation["workers"])
        for workers in (1, 2, 4):
            replay = scan(project, {**options, "cache_dir": root / "cache", "workers": workers})
            cache = replay.pop("cache")
            result["cache_equivalence"].append(replay == expected and (workers == 1 or cache["hits"] == 6))
    return result
