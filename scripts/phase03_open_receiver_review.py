"""Replay open reflection and verify ownership with concrete receiver controls."""

import hashlib
import json
import subprocess
from pathlib import Path
from tempfile import TemporaryDirectory

from phase03_runtime_name_review import SOURCE, summarize


WEAKER_NAME = f"{SOURCE}::test_runtime_name_lookup_reports_unnamed_callbacks_with_weaker_evidence"
UNKNOWN_RECEIVER = f"{SOURCE}::test_unknown_receiver_and_runtime_name_is_weaker_evidence"
BILLING = "c07679d9a832dd9c5f5a94a94d140afb809a65bc266bba37e37914c4bce4e3c6"
CASES = {
    f"{WEAKER_NAME}[class Dispatcher(External):\\n    def dispatch(self, name):\\n        return getattr(self, name)()\\nDispatcher().dispatch(input())\\n]": (
        "missing_base", [18, 188, 189],
        {"dispatch.py": "346fafcfd8549e17ba684b368d7f31fdd8d53ab1447ec9b66aa243428c5377f6", "billing.py": BILLING},
        ("unresolved_subclass_hook", 3, 18), "External", "dispatch.External.perform", "dispatch.Dispatcher.dispatch",
        {"billing.obsolete"},
    ),
    f"{WEAKER_NAME}[def dispatch(receiver, name):\\n    return getattr(receiver, name)()\\ndispatch(input(), input())\\n]": (
        "builtin_string", [18, 188, 189],
        {"dispatch.py": "75e3c6f8cbcbe2afaa1c0a67a889b2e78c6ab027fb20b82a4504bdef6384d71e", "billing.py": BILLING},
        ("unresolved_call", 4, 12), None, "billing.obsolete", "dispatch.dispatch", {"dispatch.callback"},
    ),
    f"{SOURCE}::test_shadowed_sys_does_not_establish_a_known_module_receiver": (
        "shadowed_sys", [18, 159, 160],
        {"dispatch.py": "bd4f6d7f48286c485c9da20947e20482c8b8f61475c2ace874f63db51f5990a8",
         "billing.py": "5b81df2133b6e2d34aaba0aea2bfcc3383d942000108e0cb21507e63d6fee71d"},
        ("unresolved_subscript", 3, 20), "external_receiver", "billing.handle_refund", "dispatch.dispatch", set(),
    ),
    f"{UNKNOWN_RECEIVER}[external_receiver()]": (
        "missing_factory", [18, 249, 250],
        {"dispatch.py": "160b50b0869fc621705a8c099428286896c2fd68a6797a805705f2a39af6fdf1"},
        ("unresolved_call", 5, 9), "external_receiver", "dispatch.Remote.perform", None, set(),
    ),
    f"{UNKNOWN_RECEIVER}[receivers[input()]]": (
        "missing_mapping", [18, 249, 250],
        {"dispatch.py": "a3fc59ff9b86ee48eb4dbbe7f8e3561b2beb6a3680a5056f8b5f4a047a60ebae"},
        ("unresolved_subscript", 5, 9), "receivers", "dispatch.Remote.perform", None, set(),
    ),
}
PREREQUISITES = ["installed-sdk", "runtime-trace-disabled", "grep-verification-disabled"]
ASSERTIONS = [
    "open-receiver-keeps-incomplete-coverage-without-invented-targets",
    "bound-receiver-selects-only-its-matching-source-target",
    "open-receiver-runtime-and-worker-cache-controls-agree",
]


def contract(case):
    return "sdk", SOURCE, [f"{SOURCE}:{line}" for line in CASES[case][1]], ASSERTIONS


def controls(kind, source):
    if kind == "missing_base":
        source = source.replace(b"class Dispatcher", b"class External:\n    def perform(self):\n        return callback()\nclass Dispatcher")
        return source.replace(b".dispatch(input())", b'.dispatch("perform")'), b'"perform"'
    if kind == "builtin_string":
        return b"import billing\n" + source.replace(b"dispatch(input(), input())", b'dispatch(billing, "obsolete")'), b'"obsolete"'
    if kind == "shadowed_sys":
        source = (b"import billing\nfrom types import SimpleNamespace\n" + source
                  .replace(b"sys.modules[__name__]", b'sys.modules["dispatch"]'))
        return source.replace(b'external_receiver(), "refund"',
                              b'SimpleNamespace(modules={"dispatch": billing}), "refund"'), b'"refund"'
    if kind == "missing_factory":
        source = source.replace(b"getattr(external_receiver()", b"def external_receiver():\n    return remote\ngetattr(external_receiver()")
    else:
        source = source.replace(b"getattr(receivers[input()]", b'receivers = {"selected": remote}\ngetattr(receivers["selected"]')
    return source.replace(b"input()", b'"perform"'), b'"perform"'


def assertions(case, observed):
    kind, _, hashes, issue, missing, target, caller, unrelated = CASES[case]
    if observed["fixture_sha256"] != hashes:
        return []
    paths = sorted(hashes)
    counts = {"selected_files": len(paths), "extracted_files": len(paths)}
    complete = {**counts, "status": "complete", "issues": []}
    original, positive, negative = (observed[key] for key in ("original", "matching", "nonmatching"))
    expected_runtime = ([['', None, []], ["AttributeError", "callback", []]] if kind == "builtin_string"
                        else [["NameError", missing, []]])
    called = [target, "dispatch.callback"] if kind == "missing_base" else [target]
    missing_attribute = "handle_other" if kind == "shadowed_sys" else "other"
    expected_runtime.extend([["", None, called], ["AttributeError", missing_attribute, []]])
    checks = (
        original["paths"] == paths and not original["calls"] and not original["unused"]
        and original["coverage"]["status"] == "incomplete"
        and all(original["coverage"][key] == value for key, value in counts.items())
        and issue in {tuple([row["kind"], row["line"], row["column"]])
                      for row in original["coverage"]["issues"] if row["path"] == "dispatch.py"},
        positive["paths"] == negative["paths"] == paths
        and positive["coverage"] == negative["coverage"] == complete
        and positive["calls"] == [[target, caller, ["certain"]]] and negative["calls"] == []
        and unrelated <= set(positive["unused"]) and {target} | unrelated <= set(negative["unused"]),
        observed["runtime"] == expected_runtime and observed["cache_equivalence"] == [[True, True]] * 3,
    )
    return [name for name, passed in zip(ASSERTIONS, checks, strict=True) if passed]


def observe(case, path, options, original, scan, python):
    kind, _, expected, _, _, target, _, _ = CASES[case]
    sources = {file.relative_to(path).as_posix(): file.read_bytes() for file in path.rglob("*.py")}
    hashes = {name: hashlib.sha256(data).hexdigest() for name, data in sources.items()}
    if hashes != expected or any(options.get(key) != value for key, value in {
        "conf": 60, "grep_verify": False, "trace_file": False,
    }.items()):
        raise ValueError("Receiver review requires the exact frozen sources and scan settings")
    launch = """
import json
import pathlib
import runpy
import sys
target = sys.argv[1:]
calls = []
def record(frame, event, _arg):
    if event == 'call':
        code = frame.f_code
        path = pathlib.Path(code.co_filename)
        name = path.stem + '.' + code.co_qualname
        if name in target and path.resolve().parent == pathlib.Path.cwd():
            calls.append(name)
sys.path.insert(0, '.')
sys.setprofile(record)
try:
    runpy.run_path('dispatch.py')
except (AttributeError, NameError) as error:
    result = [type(error).__name__, error.name, calls]
else:
    result = ['', None, calls]
finally:
    sys.setprofile(None)
print(json.dumps(result))
"""
    result = {"fixture_sha256": hashes, "runtime": [], "cache_equivalence": []}
    source = sources["dispatch.py"]
    positive, name = controls(kind, source)
    negative = positive.replace(name, b'"other"')
    original_inputs = ["start\nupper\n", "start\ncallback\n"] if kind == "builtin_string" else ["perform\n"]
    with TemporaryDirectory(prefix="skarmory-open-receiver-") as directory:
        root = Path(directory)
        project = root / "project"
        project.mkdir()
        for filename, data in sources.items():
            (project / filename).write_bytes(data)
        for label, data, inputs in (("original", source, original_inputs), ("matching", positive, [""]),
                                    ("nonmatching", negative, [""])):
            (project / "dispatch.py").write_bytes(data)
            for input_text in inputs:
                runtime = subprocess.run([str(python), "-I", "-B", "-c", launch, target, "dispatch.callback"],
                                         cwd=project, input=input_text, capture_output=True, text=True, check=True, timeout=20)
                result["runtime"].append(json.loads(runtime.stdout))
            report = original if label == "original" else scan(project, options)
            result[label] = summarize(report)
            equivalent = []
            for workers, hits in ((1, 0), (4, len(sources))):
                cached = scan(project, {**options, "cache_dir": root / label, "workers": workers})
                cache = cached.pop("cache")
                equivalent.append(cached == report and (cache["hits"], cache["misses"]) == (hits, len(sources) - hits))
            result["cache_equivalence"].append(equivalent)
    return result
