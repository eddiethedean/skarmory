import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from phase03_factory import (
    ACTIVE_PROXY_CHOICE,
    ACTIVE_PROXY_METHOD,
    ACTIVE_PROXY_TARGETS,
    CHOICE_CALL,
    CHOICE_METHODS,
    CHOICE_MODULES,
    FACTORY_CASES,
    FACTORY_CHOICE_CASES,
    FACTORY_METHOD,
    PROXY_CASES,
    PROXY_OWNER,
    PROXY_TARGET,
    RECEIVER_ESCAPE_CASES,
    TARGET,
    verify_active_proxy,
    verify_bounded_factory,
    verify_dormant_proxy,
    verify_factory_method,
    verify_receiver_escape,
)


def report(executes=False, *, factory=False):
    return {
        "coverage": {"status": "complete"},
        "selected_paths": ["app.py", "provider.py"],
        "analysis_summary": {
            "grep_verify": {"enabled": False},
            "dead_code_liveness": {"rescued": [{"name": TARGET, "reason": FACTORY_METHOD}] if factory else []},
        },
        "dead_code_evidence": {"symbols": [{
            "qualified_name": TARGET,
            "evidence": ([{"kind": "direct_call", "certainty": "certain"}] if executes else [])
            + ([{"kind": FACTORY_METHOD, "certainty": "certain"}] if factory else []),
        }]},
    }


class FactoryMethodProofTests(unittest.TestCase):
    def test_active_proxy_requires_possible_rescue_and_distinct_definite_controls(self):
        options = {"conf": 80, "grep_verify": False, "grep_cache": False}
        possible = {
            "coverage": {"status": "complete"},
            "selected_paths": ["app.py", "commands.py"],
            "analysis_summary": {
                "grep_verify": {"enabled": False},
                "dead_code_liveness": {"rescued": [
                    {"name": target, "reason": ACTIVE_PROXY_METHOD}
                    for target in ACTIVE_PROXY_TARGETS.values()
                ]},
            },
            "dead_code_evidence": {"symbols": [
                {"qualified_name": target, "classification": "uncertain",
                 "evidence": [{"kind": ACTIVE_PROXY_METHOD, "certainty": "possible"}]}
                for target in ACTIVE_PROXY_TARGETS.values()
            ]},
        }
        with TemporaryDirectory() as directory:
            project = Path(directory)
            (project / "app.py").write_bytes(b"provider")
            original = b"current_app = " + ACTIVE_PROXY_CHOICE + b"\n"
            (project / "commands.py").write_bytes(original)
            choices = []

            def scan(control, settings):
                self.assertEqual(options, settings)
                self.assertNotEqual(project, control)
                source = (control / "commands.py").read_bytes()
                choice = next(value for value in ACTIVE_PROXY_TARGETS
                              if source == b"current_app = proxy(" + value + b")\n")
                choices.append(choice)
                return json.dumps({
                    **possible,
                    "analysis_summary": {
                        **possible["analysis_summary"], "dead_code_liveness": {"rescued": []},
                    },
                    "dead_code_evidence": {"symbols": [{
                        "qualified_name": ACTIVE_PROXY_TARGETS[choice],
                        "evidence": [{"kind": "direct_call", "certainty": "certain"}],
                    }]},
                })

            self.assertTrue(verify_active_proxy(project, options, possible, scan))
            self.assertEqual(choices, list(ACTIVE_PROXY_TARGETS))
            self.assertFalse(verify_active_proxy(project, options, possible, lambda *_: json.dumps(possible)))
            possible["dead_code_evidence"]["symbols"][0]["evidence"].append(
                {"kind": "top_level_execution", "certainty": "certain"}
            )
            self.assertFalse(verify_active_proxy(project, options, possible, scan))

    def test_receiver_escape_requires_publication_distinct_from_independent_execution(self):
        options = {"conf": 80, "grep_verify": False, "grep_cache": False}
        published = ("registry_publication", "possible")
        direct = ("direct_call", "certain")

        def receiver_report(refund, invoked):
            result = report()
            result["dead_code_evidence"]["symbols"] = [
                {
                    "qualified_name": f"app.Worker.{name}",
                    "classification": classification,
                    "evidence": [{"kind": kind, "certainty": certainty} for kind, certainty in events],
                }
                for name, (classification, events) in [("handle_refund", refund), ("directly_used", invoked)]
            ]
            return result

        for case_id, (execution, call) in RECEIVER_ESCAPE_CASES.items():
            with self.subTest(case_id=case_id), TemporaryDirectory() as directory:
                project = Path(directory)
                app = b"Worker().dispatch()\n" + call
                provider = b"records = []\ndef external(receiver): records.append(receiver)\n"
                (project / "app.py").write_bytes(app)
                (project / "provider.py").write_bytes(provider)
                uncertain = ("uncertain", [published])
                original = receiver_report(uncertain, ("alive", [published, direct, (execution, "certain")]))
                seen = []

                def scan(control, settings):
                    self.assertEqual(settings, options)
                    self.assertNotEqual(control, project)
                    current_provider = (control / "provider.py").read_bytes()
                    current_app = (control / "app.py").read_bytes()
                    captured = current_provider == provider
                    seen.append(captured)
                    if captured:
                        self.assertEqual(current_app, app.removesuffix(call))
                        return json.dumps(receiver_report(uncertain, uncertain))
                    self.assertEqual(current_provider, provider.replace(b"records.append(receiver)", b"return None"))
                    self.assertEqual(current_app, app)
                    return json.dumps(receiver_report((None, []), (None, [direct])))

                self.assertTrue(verify_receiver_escape(case_id, project, options, original, scan))
                self.assertEqual(seen, [False, True])
                self.assertFalse(verify_receiver_escape(
                    case_id, project, options,
                    receiver_report(uncertain, ("alive", [published, direct, (execution, "possible")])), scan,
                ))
                self.assertFalse(verify_receiver_escape(
                    case_id, project, options, original, lambda *_: json.dumps(original),
                ))

    def test_bounded_factory_requires_distinct_targets_in_literal_controls(self):
        case_id, (confidence, verify) = next(iter(FACTORY_CHOICE_CASES.items()))
        options = {"conf": confidence, "grep_verify": verify, "grep_cache": False}

        def choice_report(targets):
            result = report()
            result["selected_paths"] = list(CHOICE_MODULES)
            result["analysis_summary"]["grep_verify"]["enabled"] = verify
            result["analysis_summary"]["dead_code_liveness"]["rescued"] = [
                {"name": target, "reason": FACTORY_METHOD} for target in targets
            ]
            result["dead_code_evidence"]["symbols"] = [
                {"qualified_name": target, "evidence": [
                    {"kind": kind} for kind in ("direct_call", FACTORY_METHOD)
                ]} for target in targets
            ]
            return result

        with TemporaryDirectory() as directory:
            project = Path(directory)
            (project / "pkg").mkdir()
            (project / "pkg/__init__.py").touch()
            (project / "pkg/providers.py").write_text("class First: pass\n", encoding="utf-8")
            (project / "pkg/pipeline.py").write_text(f"{CHOICE_CALL}\n", encoding="utf-8")

            def scan(control, settings):
                self.assertEqual(settings, options)
                self.assertEqual((control / "pkg/providers.py").read_bytes(),
                                 (project / "pkg/providers.py").read_bytes())
                expression = (control / "pkg/pipeline.py").read_text(encoding="utf-8").strip()
                selector = expression.removeprefix('RESULT = run("').removesuffix('")')
                return json.dumps(choice_report([CHOICE_METHODS[selector]]))

            candidate = choice_report(CHOICE_METHODS.values())
            self.assertTrue(verify_bounded_factory(case_id, project, options, candidate, scan))
            self.assertFalse(verify_bounded_factory(
                case_id, project, options, candidate, lambda *_: json.dumps(candidate),
            ))

    def test_original_and_paired_controls_must_disagree_on_execution(self):
        case_id = next(case for case, executes in FACTORY_CASES.items() if not executes)
        options = {"conf": 0, "grep_verify": False, "grep_cache": False}
        with TemporaryDirectory() as directory:
            path = Path(directory)
            provider = path / "provider.py"
            provider.write_text("class Provider: pass\n", encoding="utf-8")
            observed = []

            def scan(project, settings):
                self.assertNotEqual(project, path)
                self.assertEqual(settings, options)
                self.assertEqual((project / "provider.py").read_bytes(), provider.read_bytes())
                runs = "RESULT = consume()" in (project / "app.py").read_text(encoding="utf-8")
                observed.append(runs)
                return json.dumps(report(runs, factory=runs))

            self.assertTrue(verify_factory_method(case_id, path, options, report(), scan))
            self.assertEqual(observed, [False, True])
            self.assertFalse(verify_factory_method(
                case_id, path, options, report(True, factory=True), scan,
            ))
            self.assertFalse(verify_factory_method(
                case_id, path, options, report(), lambda *_: json.dumps(report()),
            ))


    def test_dormant_proxy_requires_both_native_controls(self):
        case_id = next(iter(PROXY_CASES))
        options = {"conf": 0, "grep_verify": False, "grep_cache": False}

        def proxy_report(*, invoked=False, uncertain=False):
            unused = [] if uncertain else [{"full_name": PROXY_OWNER}]
            issues = [{"path": "commands.py", "kind": "unresolved_call"}] if uncertain else []
            return {
                "selected_paths": ["app.py", "commands.py"],
                "coverage": {"status": "incomplete" if uncertain else "complete", "issues": issues},
                "analysis_summary": {"grep_verify": {"enabled": False}},
                "dead_code_evidence": {
                    "symbols": [{
                        "qualified_name": PROXY_TARGET,
                        "evidence": [{"kind": "direct_call", "certainty": "certain"}],
                    }] if invoked else [],
                },
                "unused_functions": unused,
            }

        with TemporaryDirectory() as directory:
            path = Path(directory)
            (path / "app.py").write_text("app = None\n", encoding="utf-8")
            (path / "commands.py").write_text("def retired_shell(): pass\n", encoding="utf-8")
            observed = []

            def scan(project, settings):
                self.assertNotEqual(project, path)
                self.assertEqual(settings, options)
                action = (project / "commands.py").read_text(encoding="utf-8").splitlines()[-1]
                observed.append(action)
                return json.dumps(
                    proxy_report(uncertain=action == "retired_shell()",
                                 invoked=action == "selected_app.make_shell_context()")
                )

            self.assertTrue(verify_dormant_proxy(case_id, path, options, proxy_report(), scan))
            self.assertEqual(observed, ["retired_shell()", "selected_app.make_shell_context()"])
            self.assertFalse(verify_dormant_proxy(case_id, path, options, proxy_report(invoked=True), scan))
            self.assertFalse(verify_dormant_proxy(
                case_id, path, options, proxy_report(), lambda *_: json.dumps(proxy_report()),
            ))


if __name__ == "__main__":
    unittest.main()
