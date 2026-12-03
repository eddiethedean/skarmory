"""Verify execution evidence for the pinned source provider fixtures."""

import json
from pathlib import Path
from tempfile import TemporaryDirectory


SOURCE = "test/test_provider_method_precision.py"
PREREQUISITE = "installed-sdk-source-factory-method-evidence"
TARGET = "provider.Provider.inspect_payload"
SELECTED = ("app.py", "provider.py")
FACTORY_METHOD = "source_factory_method"

FACTORY_CASES = {
    f"{SOURCE}::test_expression_bodies_keep_eager_provider_calls_without_inventing_dead_arms"
    "[make_provider().inspect_payload() if False else None-False]": False,
    f"{SOURCE}::test_expression_bodies_keep_eager_provider_calls_without_inventing_dead_arms"
    "[lambda value=make_provider().inspect_payload(): value-True]": True,
    **{
        f"{SOURCE}::test_completed_or_short_circuited_sites_do_not_prove_provider_calls[{body}-{runs}]": runs
        for body, runs in (
            (r"if True:\n    return\nmake_provider().inspect_payload()", False),
            (r"if False:\n    return\nmake_provider().inspect_payload()", True),
            (r"for item in [1]:\n    break\n    make_provider().inspect_payload()", False),
            (r"for item in [1]:\n    continue\n    make_provider().inspect_payload()", False),
            ("False and make_provider().inspect_payload()", False),
            ("True or make_provider().inspect_payload()", False),
            ("True and make_provider().inspect_payload()", True),
            ("False or make_provider().inspect_payload()", True),
            (r"stop()\nmake_provider().inspect_payload()", False),
            (r"finish()\nmake_provider().inspect_payload()", True),
        )
    },
}
DEFERRED_CASES = {
    f"{SOURCE}::test_creating_a_deferred_consumer_does_not_prove_method_execution[{kind}]"
    for kind in ("coroutine", "generator")
}
METHOD_CASES = FACTORY_CASES.keys() | DEFERRED_CASES
CONDITIONAL_FACTORY_CASE = (
    f"{SOURCE}::test_expression_bodies_keep_eager_provider_calls_without_inventing_dead_arms"
    "[make_provider().inspect_payload() if choose() else None-True]"
)
FACTORY_CHOICE_CASES = {
    f"{SOURCE}::test_factory_choices_consume_only_their_possible_provider_methods[{verify}-{confidence}]": (
        confidence, verify,
    )
    for confidence in (0, 80)
    for verify in (False, True)
}
BOUNDED_FACTORY_CASES = FACTORY_CHOICE_CASES.keys() | {CONDITIONAL_FACTORY_CASE}
CHOICE_MODULES = ("pkg/__init__.py", "pkg/pipeline.py", "pkg/providers.py")
CHOICE_CALL = 'RESULT = run("first" if __debug__ else "second")'
CHOICE_METHODS = {
    selector: f"pkg.providers.{selector.title()}.schedule_dates" for selector in ("first", "second")
}
UNRELATED_METHOD = "pkg.providers.Unrelated.schedule_dates"
PROXY_CASES = {
    f"{SOURCE}::test_legacy_proxy_call_requires_an_executing_owner[{verify}-{confidence}]": (
        confidence, verify,
    )
    for confidence in (0, 80)
    for verify in (False, True)
}
PROXY_OWNER = "commands.retired_shell"
PROXY_TARGET = "app.App.make_shell_context"
PROXY_PATHS = ("app.py", "commands.py")
ACTIVE_PROXY_CASE = f"{SOURCE}::test_unresolved_proxy_rescue_remains_uncertainty_without_source_call"
ACTIVE_PROXY_METHOD = "source_proxy_method"
ACTIVE_PROXY_TARGETS = {b"app": PROXY_TARGET, b"other": "commands.other_shell_context"}
ACTIVE_PROXY_CHOICE = b"proxy(app if __debug__ else other)"
RECEIVER_ESCAPE_CASES = {
    f"{SOURCE}::test_proven_provider_call_retains_alive_evidence_with_receiver_escape[{wrapped}]": control
    for wrapped, control in (
        (False, ("top_level_execution", b"Worker().directly_used()\n")),
        (True, ("reachable_from_root", b"def consume():\n    Worker().directly_used()\n\nconsume()\n")),
    )
}


def verify_receiver_escape(case_id, path, options, report, scan):
    execution, call = RECEIVER_ESCAPE_CASES[case_id]
    if options != {"conf": 80, "grep_verify": False, "grep_cache": False}:
        return False
    released = "app.Worker.handle_refund"
    invoked = "app.Worker.directly_used"
    publication = ("registry_publication", "possible")
    direct = ("direct_call", "certain")
    original = _receiver_evidence(report)
    if original is None:
        return False
    if original.get(released) != ("uncertain", {publication}):
        return False
    classification, events = original.get(invoked, (None, set()))
    if classification != "alive" or not {direct, (execution, "certain")} <= events:
        return False
    if any(kind != execution and kind in {"top_level_execution", "reachable_from_root"}
           and certainty == "certain" for kind, certainty in events):
        return False

    # The original direct call must remain certain if publication disappears,
    # and the other method must lose its execution when the call is removed.
    source = Path(path)
    app = (source / "app.py").read_bytes()
    provider = (source / "provider.py").read_bytes()
    append = b"records.append(receiver)"
    if not app.endswith(call) or provider.count(append) != 1:
        return False
    with TemporaryDirectory(prefix="skarmory-receiver-escape-control-") as directory:
        project = Path(directory)
        app_path = project / "app.py"
        provider_path = project / "provider.py"
        app_path.write_bytes(app)
        provider_path.write_bytes(provider.replace(append, b"return None"))
        noncapturing = _receiver_evidence(json.loads(scan(project, options)))
        if noncapturing is None or direct not in noncapturing.get(invoked, (None, set()))[1]:
            return False
        if any(kind == "registry_publication" for name in (released, invoked)
               for kind, _ in noncapturing.get(name, (None, set()))[1]):
            return False
        app_path.write_bytes(app.removesuffix(call))
        provider_path.write_bytes(provider)
        uninvoked = _receiver_evidence(json.loads(scan(project, options)))
        return uninvoked is not None and all(
            uninvoked.get(name) == ("uncertain", {publication}) for name in (released, invoked)
        )


def _receiver_evidence(report):
    if (
        report["coverage"]["status"] != "complete"
        or tuple(report["selected_paths"]) != SELECTED
        or report["analysis_summary"]["grep_verify"]["enabled"]
    ):
        return None
    return {
        row["qualified_name"]: (
            row.get("classification"),
            {(event["kind"], event["certainty"]) for event in row["evidence"]},
        )
        for row in report["dead_code_evidence"]["symbols"]
    }


def verify_dormant_proxy(case_id, path, options, report, scan):
    confidence, verify = PROXY_CASES[case_id]
    if options != {"conf": confidence, "grep_verify": verify, "grep_cache": False}:
        return False
    if not _proxy_report(report, verify, coverage="complete"):
        return False
    if not _proxy_unused(report, PROXY_OWNER) or _proxy_called(report):
        return False

    # Preserve the original files. Activate the unresolved receiver in one
    # control and call the actual provider independently in the other.
    original = Path(path)
    app = (original / "app.py").read_bytes()
    commands = (original / "commands.py").read_bytes()
    with TemporaryDirectory(prefix="skarmory-dormant-proxy-control-") as directory:
        project = Path(directory)
        (project / "app.py").write_bytes(app)
        (project / "commands.py").write_bytes(commands + b"\nretired_shell()\n")
        activated = json.loads(scan(project, options))
        if not _proxy_report(activated, verify, coverage="incomplete") or _proxy_called(activated):
            return False
        if not any(
            item["path"] == "commands.py" and item["kind"] == "unresolved_call"
            for item in activated["coverage"]["issues"]
        ):
            return False
        (project / "commands.py").write_bytes(
            commands + b"\nfrom app import app as selected_app\nselected_app.make_shell_context()\n"
        )
        selected = json.loads(scan(project, options))
        return (
            _proxy_report(selected, verify, coverage="complete")
            and _proxy_unused(selected, PROXY_OWNER)
            and not _proxy_unused(selected, PROXY_TARGET)
            and _proxy_called(selected)
        )


def _proxy_report(report, verify, *, coverage):
    return (
        report["coverage"]["status"] == coverage
        and tuple(report["selected_paths"]) == PROXY_PATHS
        and report["analysis_summary"]["grep_verify"]["enabled"] is verify
    )


def _proxy_unused(report, target):
    return any(item["full_name"] == target for item in report["unused_functions"])


def _proxy_called(report):
    return any(
        item["qualified_name"] == PROXY_TARGET
        and any(edge["kind"] == "direct_call" for edge in item["evidence"])
        for item in report["dead_code_evidence"]["symbols"]
    )


def verify_active_proxy(path, options, report, scan):
    if options != {"conf": 80, "grep_verify": False, "grep_cache": False}:
        return False
    if not _proxy_report(report, False, coverage="complete"):
        return False
    targets = set(ACTIVE_PROXY_TARGETS.values())
    rescued = {
        row["name"] for row in report["analysis_summary"]["dead_code_liveness"]["rescued"]
        if row["reason"] == ACTIVE_PROXY_METHOD
    }
    witnessed = {
        row["qualified_name"] for row in report["dead_code_evidence"]["symbols"]
        if row.get("classification") == "uncertain"
        and row["evidence"] == [{"kind": ACTIVE_PROXY_METHOD, "certainty": "possible"}]
    }
    if rescued != targets or not targets <= witnessed:
        return False

    # Each control still calls through a genuine proxy. Pin its referent
    # independently and require only that method to gain definite execution.
    original = Path(path)
    commands = (original / "commands.py").read_bytes()
    if commands.count(ACTIVE_PROXY_CHOICE) != 1:
        return False
    with TemporaryDirectory(prefix="skarmory-active-proxy-control-") as directory:
        project = Path(directory)
        (project / "app.py").write_bytes((original / "app.py").read_bytes())
        for selected, target in ACTIVE_PROXY_TARGETS.items():
            choice = b"proxy(" + selected + b")"
            (project / "commands.py").write_bytes(commands.replace(ACTIVE_PROXY_CHOICE, choice))
            control = json.loads(scan(project, options))
            if not _proxy_report(control, False, coverage="complete"):
                return False
            called = {
                row["qualified_name"] for row in control["dead_code_evidence"]["symbols"]
                if row["qualified_name"] in targets
                and {"kind": "direct_call", "certainty": "certain"} in row["evidence"]
            }
            possible = any(
                row["reason"] == ACTIVE_PROXY_METHOD
                for row in control["analysis_summary"]["dead_code_liveness"]["rescued"]
            )
            if called != {target} or possible:
                return False
    return True


def verify_bounded_factory(case_id, path, options, report, scan):
    if case_id == CONDITIONAL_FACTORY_CASE:
        return verify_factory_method(case_id, path, options, report, scan)
    confidence, verify = FACTORY_CHOICE_CASES[case_id]
    if options != {"conf": confidence, "grep_verify": verify, "grep_cache": False}:
        return False
    if not _matches_choices(report, verify, set(CHOICE_METHODS.values())):
        return False

    # Keep the factory and provider classes. Pin one literal selector
    # per control so the other provider must lose its source dispatch evidence.
    original = Path(path)
    pipeline = (original / "pkg/pipeline.py").read_bytes()
    choice_call = CHOICE_CALL.encode()
    if pipeline.count(choice_call) != 1:
        return False
    with TemporaryDirectory(prefix="skarmory-factory-choice-control-") as directory:
        project = Path(directory)
        (project / "pkg").mkdir()
        for source in ("pkg/providers.py", "pkg/__init__.py"):
            (project / source).write_bytes((original / source).read_bytes())
        for selector, target in CHOICE_METHODS.items():
            call = f'RESULT = run("{selector}")'.encode()
            (project / "pkg/pipeline.py").write_bytes(pipeline.replace(choice_call, call))
            control = json.loads(scan(project, options))
            if not _matches_choices(control, verify, {target}):
                return False
    return True


def _matches_choices(report, verify, targets):
    if (report["coverage"]["status"] != "complete"
            or tuple(report["selected_paths"]) != CHOICE_MODULES
            or report["analysis_summary"]["grep_verify"]["enabled"] is not verify):
        return False
    relevant = {*CHOICE_METHODS.values(), UNRELATED_METHOD}
    called = {row["qualified_name"] for row in report["dead_code_evidence"]["symbols"]
              if row["qualified_name"] in relevant
              and any(event["kind"] == "direct_call" for event in row["evidence"])}
    proved = {row["qualified_name"] for row in report["dead_code_evidence"]["symbols"]
              if row["qualified_name"] in relevant
              and any(event["kind"] == FACTORY_METHOD for event in row["evidence"])}
    rescued = {row["name"] for row in report["analysis_summary"]["dead_code_liveness"]["rescued"]
               if row["name"] in relevant and row["reason"] == FACTORY_METHOD}
    return called == proved == rescued == targets


def verify_factory_method(case_id, path, options, report, scan):
    conditional = case_id == CONDITIONAL_FACTORY_CASE
    factory = conditional or case_id in FACTORY_CASES
    if not conditional and case_id not in METHOD_CASES:
        return False
    if options != {"conf": 0, "grep_verify": False, "grep_cache": False}:
        return False
    executes = conditional or FACTORY_CASES.get(case_id, False)
    if not _matches(report, factory=factory, executes=executes):
        return False

    # Keep the original provider source. The independent controls differ only
    # in whether they invoke the wrapper that performs the method lookup.
    provider = (Path(path) / "provider.py").read_bytes()
    receiver = "make_provider" if factory else "Provider"
    wrapper = (
        f"from provider import {receiver}\n"
        f"def consume(): return {receiver}().inspect_payload()\n"
    )
    with TemporaryDirectory(prefix="skarmory-factory-method-control-") as directory:
        project = Path(directory)
        (project / "provider.py").write_bytes(provider)
        for runs in (False, True):
            (project / "app.py").write_text(
                wrapper + ("RESULT = consume()\n" if runs else ""), encoding="utf-8"
            )
            control = json.loads(scan(project, options))
            if not _matches(control, factory=factory, executes=runs):
                return False
    return True


def _matches(report, *, factory, executes):
    if (
        report["coverage"]["status"] != "complete"
        or tuple(report["selected_paths"]) != SELECTED
        or report["analysis_summary"]["grep_verify"]["enabled"]
    ):
        return False
    events = [
        event
        for row in report["dead_code_evidence"]["symbols"]
        if row["qualified_name"] == TARGET
        for event in row["evidence"]
    ]
    called = any(event["kind"] == "direct_call" for event in events)
    proved_factory = any(event["kind"] == FACTORY_METHOD for event in events)
    rescued = any(
        row["name"] == TARGET and row["reason"] == FACTORY_METHOD
        for row in report["analysis_summary"]["dead_code_liveness"]["rescued"]
    )
    return called == executes and proved_factory == rescued == (factory and executes)
