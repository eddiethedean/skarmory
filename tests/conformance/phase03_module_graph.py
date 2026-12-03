"""Run pinned synthetic module graphs through the native import graph."""

import hashlib
import json
import subprocess
import sys
from unittest.mock import patch

SOURCE = "test/test_module_reachability.py"
TEST = "phase02::tests::pinned_module_graph"
PROOF = "native-python-import-graph"
CASES = {
    f"{SOURCE}::{name}": [f"{SOURCE}:{line}" for line in lines]
    for name, lines in {
        "TestDiamond::test_diamond_all_reachable": (108,),
        "TestDynamicModules::test_dynamic_module_marks_siblings_reachable": (256, 261),
        "TestExternalImportsIgnored::test_external_not_in_graph": (333, 334),
        "TestGetattrPackage::test_getattr_only_applies_to_init_py": (159,),
        "TestGetattrPackage::test_siblings_reachable_via_getattr": (128, 129, 137, 138),
        "TestLinearChain::test_all_reachable": (44,),
        "TestNoEntryPoints::test_no_entry_points_returns_empty": (285,),
        "TestOrphanModule::test_orphan_detected": (64, 65, 66),
        "TestPyprojectEntrypoints::test_pyproject_script_marks_module": (235, 236),
        "TestResolveTarget::test_exact_match": (292,),
        "TestResolveTarget::test_no_match": (307,),
        "TestResolveTarget::test_partial_match": (297,),
        "TestResolveTarget::test_root_fallback": (302,),
        "TestSingleFile::test_single_file": (269,),
    }.items()
}


def replay_module_graph(key, source, fixture, argv, env, trace):
    cls, name = key.removeprefix(f"{SOURCE}::").split("::")
    original = getattr(source[cls](), name)
    outcomes = []
    hashes = {}
    observations = []

    def native(request):
        index = len(outcomes)
        inputs = fixture / f"graph-{index}.json"
        output = fixture / f"observed-{index}.json"
        data = json.dumps(request, sort_keys=True).encode()
        inputs.write_bytes(data)
        hashes[inputs.name] = hashlib.sha256(data).hexdigest()
        outcome = subprocess.run(
            argv,
            env={
                **env,
                "SKARMORY_MODULE_GRAPH_INPUT": str(inputs),
                "SKARMORY_MODULE_GRAPH_OUTPUT": str(output),
            },
            capture_output=True, text=True, timeout=60, check=False,
        )
        outcomes.append(outcome)
        if outcome.returncode:
            raise ValueError("Native module import graph failed")
        response = json.loads(output.read_text(encoding="utf-8"))
        observations.append(response)
        return response

    class Analyzer:
        def build(self, modmap, all_raw_imports, pyproject_entrypoints=None, dynamic_modules=None, file_defs=None):
            result = native({
                "modules": {path.as_posix(): name for path, name in modmap.items()},
                "imports": {
                    path.as_posix(): [row[0] for row in imports]
                    for path, imports in all_raw_imports.items()
                },
                "script_targets": sorted(pyproject_entrypoints or ()),
                "dynamic_roots": sorted(dynamic_modules or ()),
                "getattr_initializers": [
                    path.as_posix()
                    for path, definitions in (file_defs or {}).items()
                    if any(row.simple_name == "__getattr__" and row.type == "function" for row in definitions)
                ],
            })
            self.graph = result["imports"]
            self.entry_points = set(result["summary"]["entry_points"])
            self.disconnected_modules = set(result["summary"]["disconnected_modules"])

        def _resolve_target(self, name):
            return native({"known": sorted(self.all_modules), "name": name})["target"]

    def find_unreachable(*args, **kwargs):
        analyzer = Analyzer()
        analyzer.build(*args, **kwargs)
        return analyzer.disconnected_modules

    previous = sys.gettrace()
    failure = None
    try:
        with patch.dict(original.__globals__, {
            "ModuleReachabilityAnalyzer": Analyzer,
            "find_unreachable_modules": find_unreachable,
        }):
            sys.settrace(trace)
            original()
    except (AssertionError, OSError, ValueError) as error:
        failure = str(error) or "Native module graph differed from the pinned assertion"
    finally:
        sys.settrace(previous)
    if not outcomes:
        raise ValueError(f"Pinned graph did not call the native port: {failure}")
    return outcomes[-1], hashes, {"assertion_error": failure, "graphs": observations}
