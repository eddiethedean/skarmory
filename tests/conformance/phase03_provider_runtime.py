"""Run staged Phase 0.3 provider cases in the locked CPython environment."""

import json
import subprocess
from pathlib import Path


IMPORT_SOURCE = "test/test_dead_code_import_evidence.py"
TENSOR_CASE = f"{IMPORT_SOURCE}::test_an_import_after_the_functions_that_use_it_is_used"
SQLITE_CASE = f"{IMPORT_SOURCE}::test_functions_registered_through_bound_container_methods_or_instances_are_live"
COMPOUND_CASE = (
    "test/test_dead_code_local_bindings.py::test_attribute_reads_that_may_reach_the_variable_keep_it"
)
BACKPORT_PREFIX = (
    "test/test_dead_code_proof_regressions.py::"
    "test_proved_deprecated_api_still_has_confidence_cap[from warnings import deprecated"
)
PREREQUISITES = frozenset({
    "runtime-pytorch-initializer", "runtime-sqlite-registry",
    "runtime-compound-attribute-reads", "runtime-pep702-backport",
})


def provider_prerequisite(case_id):
    if case_id == TENSOR_CASE:
        return "runtime-pytorch-initializer"
    if case_id == SQLITE_CASE:
        return "runtime-sqlite-registry"
    if case_id == COMPOUND_CASE:
        return "runtime-compound-attribute-reads"
    if case_id.startswith(BACKPORT_PREFIX):
        return "runtime-pep702-backport"
    return None


WORKER = r"""
from contextlib import redirect_stdout
import functools
import importlib.metadata
import io
import json
from pathlib import Path
import runpy
import sys
import warnings

root = Path(sys.argv[1]).resolve()
kind = sys.argv[2]
assert sys.version_info[:2] == (3, 11)
sys.path.insert(0, str(root))
site = Path(sys.prefix).resolve()

def installed(module):
    return Path(module.__file__).resolve().is_relative_to(site)

if kind == 'runtime-pytorch-initializer':
    values = []
    def observe(frame, event, value):
        if event == 'return' and frame.f_code.co_filename == str(root / 'mod.py'):
            if frame.f_code.co_name in {'f', 'g'}:
                values.append((frame.f_code.co_name, frame.f_globals['__name__'], value))

    sys.setprofile(observe)
    try:
        runpy.run_path(str(root / 'launch.py'), run_name='__main__')
    finally:
        sys.setprofile(None)
    torch = sys.modules['torch']
    version = importlib.metadata.version('torch')
    assert installed(torch) and version == ('2.6.0+cpu' if sys.platform == 'linux' else '2.6.0')
    assert torch.zeros.__module__ == 'torch'
    [(first, first_module, tensor), (second, second_module, encoded)] = values
    assert (first, second, first_module, second_module) == ('f', 'g', 'mod', 'mod')
    assert type(tensor) is torch.Tensor and tensor.device.type == 'cpu' and tensor.tolist() == [0.0]
    assert encoded == '1'
    try:
        runpy.run_path(str(root / 'mod.py'), run_name='__main__')
    except NameError as error:
        assert error.name == 'torch'
    else:
        raise AssertionError('direct script execution must leave the Torch name unbound')
elif kind == 'runtime-sqlite-registry':
    invoked = []
    def observe(frame, event, _value):
        if event == 'call' and frame.f_code.co_filename == str(root / 'app/plugins.py'):
            invoked.append(frame.f_code.co_name)
    sys.setprofile(observe)
    try:
        runpy.run_module('app.cli', run_name='__main__')
        from app import plugins
        from helpers import cache
        import sqlite_utils
        assert installed(sqlite_utils) and importlib.metadata.version('sqlite-utils') == '4.2.1'
        assert type(plugins.embeddings) is sqlite_utils.Migrations
        assert plugins.m001_initial is None and plugins.on_start is None
        assert [fn.__name__ for fn in plugins.MIGRATIONS] == ['m001_initial']
        assert [fn.__name__ for fn in plugins.hooks] == ['on_start']
        [migration] = plugins.embeddings._migrations
        assert migration.fn is plugins.m001_create
        assert cache is functools.cache and plugins.cached_but_unused.cache_info().misses == 0
        assert invoked == ['<module>', 'migrate', 'm001_initial']
        plugins.embeddings.apply(sqlite_utils.Database(':memory:'))
        assert invoked == ['<module>', 'migrate', 'm001_initial', 'm001_create']
    finally:
        sys.setprofile(None)
elif kind == 'runtime-compound-attribute-reads':
    output = io.StringIO()
    with redirect_stdout(output):
        from app import use
    import celery
    import django
    from django.conf import settings
    assert installed(celery) and importlib.metadata.version('celery') == '5.5.3'
    assert installed(django) and importlib.metadata.version('django') == '5.2.1'
    assert settings.configured and settings.CUSTOM_FLAG is True
    assert type(use.worker_app) is celery.Celery and use.broker_value == 'redis://'
    assert use.Article._meta.ordering == ['-id'] and use.Comment._meta.ordering == ['id']
    assert output.getvalue().split()[:10] == ['5', '50', 'True', 'redis://', '7', 'm2', 'base', 'red', '6', '4']
elif kind == 'runtime-pep702-backport':
    import typing_extensions
    assert installed(typing_extensions) and importlib.metadata.version('typing_extensions') == '4.15.0'
    assert not hasattr(warnings, 'deprecated')
    namespace = runpy.run_path(str(root / 'app.py'))
    assert namespace['deprecated'] is typing_extensions.deprecated
    assert namespace['candidate'].__deprecated__ == 'use new API'
    with warnings.catch_warnings(record=True) as captured:
        warnings.simplefilter('always')
        assert namespace['candidate']() == 1
    [issued] = captured
    assert issued.category is DeprecationWarning and str(issued.message) == 'use new API'
else:
    raise AssertionError(kind)

print(json.dumps({'runtime': kind, 'site_packages': str(Path(__import__('sysconfig').get_path('purelib')))}))
"""


def verify_provider_runtime(python, project, prerequisite, env):
    if prerequisite not in PREREQUISITES:
        raise ValueError("unsupported provider runtime prerequisite")
    outcome = subprocess.run(
        [str(python), "-I", "-B", "-c", WORKER, str(Path(project).resolve()), prerequisite],
        env=env, capture_output=True, text=True, timeout=90, check=False,
    )
    if outcome.returncode:
        raise ValueError(f"{prerequisite} failed against the staged fixture: {outcome.stderr.strip()}")
    report = json.loads(outcome.stdout)
    if report.get("runtime") != prerequisite:
        raise ValueError("provider runtime did not report the required observation")
    dependency_root = Path(report["site_packages"])
    if not dependency_root.is_dir():
        raise ValueError("provider runtime lacks its dependency root")
    return dependency_root
