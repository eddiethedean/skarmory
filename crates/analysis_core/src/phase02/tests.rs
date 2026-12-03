use super::*;

#[test]
fn sdk_syntax_errors_preserve_native_coverage_and_source_paths() {
    let fixture = tempfile::tempdir().unwrap();
    let source = fixture.path().join("invalid.py");
    std::fs::write(&source, "def broken(_: object, /, _: object): pass\n").unwrap();
    let options = Options {
        profile: Profile::SkylosPhase03,
        ..Options::default()
    };
    for target in [fixture.path(), source.as_path()] {
        let mut report = scan(target, &options).unwrap();
        let native = serde_json::to_value(&report).unwrap();
        report.format_sdk_syntax_errors("3.11.15");
        let sdk = serde_json::to_value(&report).unwrap();
        assert_eq!(sdk["coverage"], native["coverage"]);
        assert_eq!(native["analysis_errors"][0]["kind"], "parse_error");
        assert_eq!(native["analysis_errors"][0]["file"], "invalid.py");
        assert_eq!(sdk["analysis_errors"][0]["kind"], "syntax_error");
        assert_eq!(
            sdk["analysis_errors"][0]["file"],
            json!(source.canonicalize().unwrap())
        );
        assert_eq!(sdk["analysis_errors"][0]["python_version"], "3.11.15");
        assert_eq!(
            sdk["analysis_errors"][0]["message"],
            "duplicate argument '_' in function definition"
        );
        assert_eq!(
            sdk["analysis_summary"]["grade_unavailable_reason"],
            "analysis_incomplete"
        );
        assert!(sdk.get("grade").is_none());
    }
}

#[test]
fn typed_dict_total_and_fresh_literal_write_require_resolved_source() {
    let fixture = tempfile::tempdir().unwrap();
    let source = fixture.path().join("app.py");
    let options = Options {
        profile: Profile::SkylosPhase03,
        confidence: Some(0),
        grep_verify: Some(false),
        ..Options::default()
    };
    let inspect = || serde_json::to_value(scan(fixture.path(), &options).unwrap()).unwrap();
    std::fs::write(
        &source,
        concat!(
            "from typing import TypedDict\n",
            "def scan_row():\n",
            "    class Row(TypedDict, total=False):\n",
            "        label: str\n",
            "    row: Row = {}\n",
            "    row['label'] = 'visible'\n",
            "    stale = 1\n",
            "    return row['label']\n",
            "print(scan_row())\n",
        ),
    )
    .unwrap();
    let report = inspect();
    assert_eq!(report["coverage"]["status"], "complete", "{report}");
    assert_eq!(
        report["unused_variables"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["simple_name"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["stale"]
    );

    std::fs::write(
        &source,
        "class TypedDict: pass\nclass Row(TypedDict, total=False): pass\n",
    )
    .unwrap();
    let report = inspect();
    assert_eq!(report["coverage"]["status"], "incomplete");
    assert!(
        report["coverage"]["issues"]
            .as_array()
            .unwrap()
            .iter()
            .any(|issue| issue["message"]
                == "class total keyword requires a resolved TypedDict declaration")
    );
}

#[test]
fn comparison_chains_short_circuit_and_preserve_uncertain_operands() {
    let temp = tempfile::tempdir().unwrap();
    let input = temp.path().join("app.py");
    let options = Options {
        profile: Profile::SkylosPhase03,
        grep_verify: Some(false),
        ..Options::default()
    };
    let read =
        |options: &Options| serde_json::to_value(scan(temp.path(), options).unwrap()).unwrap();
    std::fs::write(
        &input,
        concat!(
            "def unused(): return 0\n",
            "def midpoint(): return 2\n",
            "def possible(): return 3\n",
            "def check(number):\n",
            "    return -1 < number <= possible()\n",
            "False is True == unused()\n",
            "3 < 2 < unused()\n",
            "check(midpoint())\n",
        ),
    )
    .unwrap();
    let report = read(&options);
    assert_eq!(report["coverage"]["status"], "complete", "{report}");
    assert_eq!(
        report["unused_functions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["full_name"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["app.unused"]
    );
    for workers in [1, 4] {
        let mut cached = read(&Options {
            cache_dir: Some(temp.path().join(".cache")),
            workers,
            ..options.clone()
        });
        cached.as_object_mut().unwrap().remove("cache");
        assert_eq!(cached, report);
    }

    std::fs::write(
        &input,
        concat!(
            "class Token:\n",
            "    def __lt__(self, other): return True\n",
            "Token() < 1 < 2\n",
        ),
    )
    .unwrap();
    let report = read(&options);
    assert_eq!(report["coverage"]["status"], "incomplete");
    assert!(
        report["coverage"]["issues"]
            .as_array()
            .unwrap()
            .iter()
            .any(|issue| issue["kind"] == "unresolved_comparison" && issue["line"] == 3)
    );
}

#[test]
fn optional_import_fallback_evidence_requires_a_reachable_call_and_builtin_matcher() {
    let temp = tempfile::tempdir().unwrap();
    let input = temp.path().join("app.py");
    let options = Options {
        profile: Profile::SkylosPhase03,
        grep_verify: Some(false),
        ..Options::default()
    };
    let read =
        |options: &Options| serde_json::to_value(scan(temp.path(), options).unwrap()).unwrap();
    let fallback = concat!(
        "class MissingProvider(Exception): pass\n",
        "try:\n",
        "    from optional_package import factory as create\n",
        "except (ImportError, ModuleNotFoundError):\n",
        "    def create(*args, **kwargs): raise MissingProvider('missing')\n",
        "def run(): return create()\n",
    );
    let rescued =
        |report: &Value| report["analysis_summary"]["dead_code_liveness"]["rescued"].clone();
    std::fs::write(&input, fallback).unwrap();
    let dormant = read(&options);
    assert_eq!(dormant["coverage"]["status"], "complete", "{dormant}");
    assert_eq!(rescued(&dormant), json!([]));

    std::fs::write(&input, format!("{fallback}run()\n")).unwrap();
    let active = read(&options);
    assert_eq!(active["coverage"]["status"], "complete", "{active}");
    assert_eq!(
        rescued(&active),
        json!([
            {"full_name": "app.create", "name": "app.create", "reason": "optional_import_fallback"}
        ])
    );
    for workers in [1, 4] {
        let mut cached = read(&Options {
            cache_dir: Some(temp.path().join(".cache")),
            workers,
            ..options.clone()
        });
        cached.as_object_mut().unwrap().remove("cache");
        assert_eq!(cached, active);
    }

    std::fs::write(&input, format!("ImportError = object()\n{fallback}run()\n")).unwrap();
    let shadowed = read(&options);
    assert_eq!(shadowed["coverage"]["status"], "incomplete");
    assert_eq!(rescued(&shadowed), json!([]));
    assert!(
        shadowed["coverage"]["issues"]
            .as_array()
            .unwrap()
            .iter()
            .any(|issue| issue["kind"] == "unresolved_optional_import" && issue["line"] == 5)
    );
}

#[test]
fn dictionary_expansion_uses_the_last_value_for_each_key() {
    let temp = tempfile::tempdir().unwrap();
    let input = temp.path().join("app.py");
    let options = Options {
        profile: Profile::SkylosPhase03,
        grep_verify: Some(false),
        ..Options::default()
    };
    let read =
        |options: &Options| serde_json::to_value(scan(temp.path(), options).unwrap()).unwrap();
    std::fs::write(
        &input,
        concat!(
            "def older(): return 1\n",
            "def selected(): return 2\n",
            "def retained(): return 3\n",
            "callbacks = {**{'target': older, 'keep': retained}, **{'target': selected}}\n",
            "callbacks['target']()\n",
            "callbacks['keep']()\n",
        ),
    )
    .unwrap();
    let report = read(&options);
    assert_eq!(report["coverage"]["status"], "complete", "{report}");
    let called: BTreeSet<_> = report["dead_code_evidence"]["symbols"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| {
            row["evidence"]
                .as_array()
                .unwrap()
                .iter()
                .any(|event| event["kind"] == "direct_call")
        })
        .map(|row| row["qualified_name"].as_str().unwrap())
        .collect();
    assert_eq!(called, BTreeSet::from(["app.selected", "app.retained"]));
    let cache_dir = temp.path().join(".cache");
    for workers in [1, 4] {
        let mut cached = read(&Options {
            cache_dir: Some(cache_dir.clone()),
            workers,
            ..options.clone()
        });
        cached.as_object_mut().unwrap().remove("cache");
        assert_eq!(cached, report);
    }
    for source in [
        "value = {**unbounded}\n",
        "value = {**{1: 2}}\n",
        "base = {'key': 1}\nvalue = {**base}\n",
    ] {
        std::fs::write(&input, source).unwrap();
        let report = read(&options);
        assert_eq!(report["coverage"]["status"], "incomplete");
        assert_eq!(report["coverage"]["extracted_files"], 1);
        assert_eq!(
            report["coverage"]["issues"][0]["kind"],
            "unresolved_dictionary_unpack"
        );
    }
}

#[test]
fn documented_instance_method_retains_only_the_rendered_source_binding() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    std::fs::create_dir(root.join("docs")).unwrap();
    std::fs::write(
        root.join("app.py"),
        concat!(
            "class App:\n",
            "    def documented(self, value): return value\n",
            "    def quoted_only(self): return 2\n",
            "    def example(self): return 3\n",
            "app = App()\n",
        ),
    )
    .unwrap();
    std::fs::write(
        root.join("other.py"),
        "class Other:\n    def documented(self, value): return value\nother = Other()\n",
    )
    .unwrap();
    std::fs::write(
        root.join("docs/api.rst"),
        concat!(
            "Call ``app.documented('ok')``. app.quoted_only() appears as prose.\n\n",
            ".. code-block:: python\n\n",
            "    app.example()\n",
        ),
    )
    .unwrap();
    let report = serde_json::to_value(
        scan(
            root,
            &Options {
                profile: Profile::SkylosPhase03,
                grep_verify: Some(false),
                ..Options::default()
            },
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(report["coverage"]["status"], "complete", "{report}");
    let documented: Vec<_> = report["dead_code_evidence"]["symbols"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| {
            row["evidence"].as_array().unwrap().iter().any(|event| {
                event["kind"] == "api_docs_reference" && event["certainty"] == "possible"
            })
        })
        .map(|row| (&row["qualified_name"], &row["documentation_sources"]))
        .collect();
    assert_eq!(
        documented,
        [(&json!("app.App.documented"), &json!(["docs/api.rst"]))]
    );
    let unused = report["unused_functions"].as_array().unwrap();
    for name in [
        "app.App.quoted_only",
        "app.App.example",
        "other.Other.documented",
    ] {
        assert!(unused.iter().any(|row| row["full_name"] == name), "{name}");
    }
}

#[test]
fn directory_rollups_count_listed_findings_and_distinct_files() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    std::fs::create_dir_all(root.join("src/api")).unwrap();
    std::fs::write(
        root.join("src/api/views.py"),
        "def stale(): return 1\ndef unused(): return 2\n",
    )
    .unwrap();
    std::fs::write(root.join("src/api/active.py"), "print('active')\n").unwrap();
    std::fs::write(root.join("other.py"), "def standalone(): return 3\n").unwrap();
    let report = serde_json::to_value(
        scan(
            root,
            &Options {
                profile: Profile::SkylosPhase03,
                grep_verify: Some(false),
                ..Options::default()
            },
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(report["coverage"]["status"], "complete", "{report}");
    assert_eq!(
        report["analysis_summary"]["by_directory"],
        json!([
            {"path":"src/api", "total":2, "files":1, "dead_code":2, "rules":{"SKY-U001":2}, "severities":{"LOW":2}},
            {"path":".", "total":1, "files":1, "dead_code":1, "rules":{"SKY-U001":1}, "severities":{"LOW":1}},
        ])
    );
}

#[test]
fn builtin_slice_reads_preserve_order_and_stop_at_unknown_boundaries() {
    let temp = tempfile::tempdir().unwrap();
    let input = temp.path().join("app.py");
    let options = Options {
        profile: Profile::SkylosPhase03,
        grep_verify: Some(false),
        ..Options::default()
    };
    let read =
        |options: &Options| serde_json::to_value(scan(temp.path(), options).unwrap()).unwrap();
    std::fs::write(
        &input,
        concat!(
            "def first(): return 1\n",
            "def middle(): return 2\n",
            "def last(): return 3\n",
            "items = (first, middle, last)\n",
            "chosen, other = items[::-2]\n",
            "if 'a界🙂z'[1:-1][::-1] == '🙂界' and 'abc'[2:-1:-1] == '' and 'abc'[:-1] == 'ab' and 'abc'[1:] == 'bc':\n",
            "    chosen()\n",
            "else:\n",
            "    middle()\n",
        ),
    )
    .unwrap();
    let report = read(&options);
    assert_eq!(report["coverage"]["status"], "complete", "{report}");
    let used: Vec<_> = report["dead_code_evidence"]["symbols"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| {
            row["evidence"]
                .as_array()
                .unwrap()
                .iter()
                .any(|event| event["kind"] == "direct_call" && event["certainty"] == "certain")
        })
        .map(|row| row["qualified_name"].as_str().unwrap())
        .collect();
    assert_eq!(used, ["app.last"]);
    let cache_dir = temp.path().join(".cache");
    for workers in [1, 4] {
        let mut cached = read(&Options {
            cache_dir: Some(cache_dir.clone()),
            workers,
            ..options.clone()
        });
        cached.as_object_mut().unwrap().remove("cache");
        assert_eq!(cached, report);
    }

    for source in [
        "value = 'abc'[::0]\n",
        "value = receiver[1:3]\n",
        "value = 'abc'[start:2]\n",
        "items = [1, 2]\nvalue = items[:]\n",
    ] {
        std::fs::write(&input, source).unwrap();
        let report = read(&options);
        assert_eq!(report["coverage"]["status"], "incomplete");
        assert_eq!(report["coverage"]["extracted_files"], 1);
        assert_eq!(
            report["coverage"]["issues"][0]["kind"],
            "unresolved_subscript"
        );
    }
}

#[test]
#[ignore = "invoked by the pinned uncertainty ledger adapter"]
fn pinned_uncertainty_ledger() {
    #[derive(serde::Deserialize)]
    struct DefinitionInput {
        name: String,
        file: String,
        line: usize,
        heuristic_refs: BTreeMap<String, f64>,
    }
    let input = std::env::var_os("SKARMORY_UNCERTAINTY_INPUT").unwrap();
    let output = std::env::var_os("SKARMORY_UNCERTAINTY_OUTPUT").unwrap();
    let input: DefinitionInput = serde_json::from_slice(&std::fs::read(input).unwrap()).unwrap();
    let evidence = input
        .heuristic_refs
        .iter()
        .map(|(marker, weight)| {
            assert_eq!(*weight, 1.0);
            let (kind, certainty) = match marker.as_str() {
                UNRESOLVED_RECEIVER => (UNRESOLVED_RECEIVER, "possible"),
                UNRESOLVED_CALLBACK => (UNRESOLVED_CALLBACK, "possible"),
                "reachable_from_root" => ("reachable_from_root", "certain"),
                _ => unreachable!("not a native proof in the pinned uncertainty cases"),
            };
            Evidence {
                file: input.file.clone(),
                line: input.line,
                full_name: input.name.clone(),
                kind,
                certainty,
                documentation_sources: Vec::new(),
                suppression: None,
            }
        })
        .collect();
    let findings = Categories::default();
    let ledger =
        RetainedEvidence::for_profile(Profile::SkylosPhase03, evidence, &[], &findings, 60);
    let summary = workflow::EvidenceSummary::new(
        1,
        0,
        &findings,
        &[],
        ledger.classifications(),
        ledger.uncertainty_reasons(),
    );
    std::fs::write(
        output,
        serde_json::to_vec(&json!({"ledger":ledger,"summary":summary})).unwrap(),
    )
    .unwrap();
}

#[test]
fn opaque_callback_retains_its_possible_descendants_without_proving_execution() {
    let temp = tempfile::tempdir().unwrap();
    let input = temp.path().join("app.py");
    let definitions = concat!(
        "from external_registry import subscribe\n",
        "def leaf(): return 1\n",
        "def callback(): return leaf()\n",
    );
    let options = Options {
        profile: Profile::SkylosPhase03,
        grep_verify: Some(false),
        ..Options::default()
    };
    let report = |suffix| {
        std::fs::write(&input, format!("{definitions}{suffix}")).unwrap();
        serde_json::to_value(scan(temp.path(), &options).unwrap()).unwrap()
    };
    let possible = report("subscribe(callback)\n");
    let row = |report: &Value, name| {
        report["dead_code_evidence"]["symbols"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["qualified_name"] == name)
            .unwrap()
            .clone()
    };
    let callback = row(&possible, "app.callback");
    assert_eq!(callback["classification"], "uncertain");
    assert_eq!(callback["decision"]["live_evidence_count"], 0);
    assert_eq!(callback["decision"]["uncertainty_count"], 1);
    assert!(
        row(&possible, "app.leaf")["evidence"]
            .as_array()
            .unwrap()
            .iter()
            .any(|event| event["kind"] == "direct_call" && event["certainty"] == "possible")
    );
    let confirmed = row(&report("subscribe(callback)\ncallback()\n"), "app.callback");
    assert_eq!(confirmed["classification"], "alive");
    assert_eq!(confirmed["decision"]["live_evidence_count"], 1);
    assert_eq!(confirmed["decision"]["uncertainty_count"], 1);
}

#[test]
fn opaque_method_argument_retains_the_declaration_until_a_call_resolves() {
    let temp = tempfile::tempdir().unwrap();
    let input = temp.path().join("app.py");
    let definitions = concat!(
        "from external_registry import subscribe\n",
        "def leaf(path): return path\n",
        "class Client:\n",
        "    @staticmethod\n",
        "    def download(path): return leaf(path)\n",
        "subscribe(Client.download)\n",
    );
    let options = Options {
        profile: Profile::SkylosPhase03,
        grep_verify: Some(false),
        ..Options::default()
    };
    let report = |suffix| {
        std::fs::write(&input, format!("{definitions}{suffix}")).unwrap();
        serde_json::to_value(scan(temp.path(), &options).unwrap()).unwrap()
    };
    let evidence = |report: &Value, name| {
        report["dead_code_evidence"]["symbols"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["qualified_name"] == name)
            .and_then(|row| row["evidence"].as_array())
            .into_iter()
            .flatten()
            .map(|event| (event["kind"].clone(), event["certainty"].clone()))
            .collect::<Vec<_>>()
    };
    let registered = report("");
    assert_eq!(registered["coverage"]["status"], "incomplete");
    assert_eq!(
        evidence(&registered, "app.Client.download"),
        [(json!(OPAQUE_CALLBACK_ARGUMENT), json!("possible"))]
    );
    assert!(evidence(&registered, "app.leaf").is_empty());

    let called = report("Client.download('index')\n");
    assert!(evidence(&called, "app.leaf").contains(&(json!("direct_call"), json!("certain"))));
}

#[test]
fn explicit_fstring_conversion_selects_only_its_runtime_hook() {
    let temp = tempfile::tempdir().unwrap();
    let input = temp.path().join("app.py");
    let definitions = concat!(
        "class Render:\n",
        "    def __repr__(self): return 'representation'\n",
        "    def __str__(self): return 'display'\n",
        "    def __format__(self, spec): return 'formatted'\n",
    );
    let options = Options {
        profile: Profile::SkylosPhase03,
        grep_verify: Some(false),
        ..Options::default()
    };
    let scan_report =
        |options: &Options| serde_json::to_value(scan(temp.path(), options).unwrap()).unwrap();
    let cache_dir = temp.path().join(".cache");
    for (flag, selected) in [
        ("!r", "__repr__"),
        ("!a", "__repr__"),
        ("!s", "__str__"),
        ("", "__format__"),
    ] {
        std::fs::write(
            &input,
            format!("{definitions}print(f'{{Render(){flag}}}')\n"),
        )
        .unwrap();
        let report = scan_report(&options);
        assert_eq!(report["coverage"]["status"], "complete", "{flag}: {report}");
        let hooks: Vec<_> = report["dead_code_evidence"]["symbols"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|row| {
                row["evidence"].as_array().unwrap().iter().any(|event| {
                    event["kind"] == "formatting_hook" && event["certainty"] == "certain"
                })
            })
            .map(|row| row["qualified_name"].as_str().unwrap())
            .collect();
        assert_eq!(hooks, [format!("app.Render.{selected}")]);
        for workers in [1, 4] {
            let mut cached = scan_report(&Options {
                cache_dir: Some(cache_dir.clone()),
                workers,
                ..options.clone()
            });
            cached.as_object_mut().unwrap().remove("cache");
            assert_eq!(cached, report);
        }
    }

    for (source, line) in [
        (
            "def render(value): return f'{value!r}'\nrender(external)\n",
            1,
        ),
        (
            "class Broken:\n    def __repr__(self): return 42\nprint(f'{Broken()!r}')\n",
            3,
        ),
    ] {
        std::fs::write(&input, source).unwrap();
        let report = scan_report(&options);
        assert_eq!(report["coverage"]["status"], "incomplete");
        assert_eq!(report["coverage"]["extracted_files"], 1);
        assert!(
            report["coverage"]["issues"]
                .as_array()
                .unwrap()
                .iter()
                .any(|issue| issue["kind"] == "unresolved_formatting" && issue["line"] == line)
        );
    }
}

#[test]
fn literal_fstring_format_requires_a_compatible_builtin_operand() {
    let temp = tempfile::tempdir().unwrap();
    let input = temp.path().join("app.py");
    let options = Options {
        profile: Profile::SkylosPhase03,
        grep_verify: Some(false),
        ..Options::default()
    };
    for (format, complete) in [
        ("print(f\"{'abc':<14} {42:,} {42:4d} {42:.2f}\")\n", true),
        ("print(f\"{'abc':4d}\")\n", false),
        ("print(f'{4:12345d}')\n", false),
        ("print(f'{external:4d}')\n", false),
    ] {
        std::fs::write(&input, format).unwrap();
        let report = serde_json::to_value(scan(temp.path(), &options).unwrap()).unwrap();
        assert_eq!(report["coverage"]["extracted_files"], 1);
        assert_eq!(
            report["coverage"]["status"] == "complete",
            complete,
            "{report}"
        );
        assert_eq!(
            report["coverage"]["issues"]
                .as_array()
                .unwrap()
                .iter()
                .any(|issue| issue["kind"] == "unresolved_formatting" && issue["line"] == 1),
            !complete
        );
    }
}

#[test]
fn bounded_wildcard_initializer_exports_public_provider_declarations() {
    let temp = tempfile::tempdir().unwrap();
    let package = temp.path().join("package");
    std::fs::create_dir(&package).unwrap();
    std::fs::write(
        package.join("__init__.py"),
        "from package.provider import *\nfrom outside import *\n",
    )
    .unwrap();
    std::fs::write(
        package.join("provider.py"),
        "from helper import imported\ndef public(): return 1\ndef _private(): return 2\n",
    )
    .unwrap();
    std::fs::write(temp.path().join("helper.py"), "def imported(): return 3\n").unwrap();
    std::fs::write(temp.path().join("outside.py"), "def external(): return 4\n").unwrap();
    let report = scan(
        temp.path(),
        &Options {
            profile: Profile::SkylosPhase03,
            grep_verify: Some(false),
            ..Options::default()
        },
    )
    .unwrap();
    let report = serde_json::to_value(report).unwrap();
    assert_eq!(report["coverage"]["status"], "complete", "{report}");
    let unused: BTreeSet<_> = report["unused_functions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["full_name"].as_str().unwrap())
        .collect();
    assert_eq!(
        unused,
        BTreeSet::from([
            "helper.imported",
            "outside.external",
            "package.provider._private"
        ])
    );
    assert!(
        report["dead_code_evidence"]["symbols"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["qualified_name"] == "package.provider.public"
                && row["evidence"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|event| event["kind"] == "public_export"))
    );
}

#[test]
fn opaque_lazy_export_retains_only_an_unshadowed_source_callable() {
    let temp = tempfile::tempdir().unwrap();
    std::fs::write(
        temp.path().join("app.py"),
        "from worker import alias\nalias()\n",
    )
    .unwrap();
    let worker = temp.path().join("worker.py");
    let options = Options {
        profile: Profile::SkylosPhase03,
        grep_verify: Some(false),
        ..Options::default()
    };
    for (parameter, retained) in [("name", true), ("leaf", false)] {
        std::fs::write(&worker, format!("def leaf(): return 1\ndef other(): return 2\ndef __getattr__({parameter}): return leaf\n")).unwrap();
        let report = serde_json::to_value(scan(temp.path(), &options).unwrap()).unwrap();
        assert_eq!(report["coverage"]["status"], "incomplete");
        assert!(
            report["coverage"]["issues"]
                .as_array()
                .unwrap()
                .iter()
                .any(|issue| issue["kind"] == "unresolved_lazy_export"
                    && issue["path"] == "app.py"
                    && issue["line"] == 1)
        );
        let events: Vec<_> = report["dead_code_evidence"]["symbols"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|row| {
                row["evidence"].as_array().unwrap().iter().any(|event| {
                    event["kind"] == "uncertainty"
                        && event["certainty"] == "possible"
                        && event["details"]["retention_reason"] == "unresolved_callback"
                })
            })
            .map(|row| row["qualified_name"].as_str().unwrap())
            .collect();
        assert_eq!(
            events,
            if retained {
                vec!["worker.leaf"]
            } else {
                Vec::new()
            }
        );
    }
}

#[test]
#[ignore = "invoked by the pinned confidence threshold adapter"]
fn pinned_confidence_threshold() {
    #[derive(serde::Deserialize)]
    struct Candidate {
        name: String,
        confidence: u8,
    }
    #[derive(serde::Deserialize)]
    struct Request {
        threshold: u8,
        candidates: Vec<Candidate>,
    }
    let input = std::env::var_os("SKARMORY_CONFIDENCE_INPUT").unwrap();
    let output = std::env::var_os("SKARMORY_CONFIDENCE_OUTPUT").unwrap();
    let request: Request = serde_json::from_slice(&std::fs::read(input).unwrap()).unwrap();
    let listed: Vec<_> = request
        .candidates
        .into_iter()
        .filter(|entry| passes_confidence(Category::Function, entry.confidence, request.threshold))
        .map(|entry| json!({"name": entry.name, "confidence": entry.confidence}))
        .collect();
    std::fs::write(
        output,
        serde_json::to_vec(&json!({"unused_functions": listed})).unwrap(),
    )
    .unwrap();
}

#[test]
#[ignore = "invoked by the pinned exclusion matcher adapter"]
fn pinned_source_exclusion_matcher() {
    let root = PathBuf::from(std::env::var_os("SKARMORY_DISCOVERY_ROOT").unwrap());
    let output = std::env::var_os("SKARMORY_DISCOVERY_OUTPUT").unwrap();
    let excludes = std::env::var("SKARMORY_DISCOVERY_EXCLUDES").unwrap();
    let path = std::env::var("SKARMORY_DISCOVERY_LABEL").unwrap();
    let options = Options {
        profile: Profile::SkylosPhase03,
        excludes: serde_json::from_str(&excludes).unwrap(),
        ..Options::default()
    };
    let config = config::load_for_scan(&root, &options, None).unwrap();
    let rejection = config.selection.exclusion(&path);
    std::fs::write(
        output,
        serde_json::to_vec(&json!({"reason": rejection})).unwrap(),
    )
    .unwrap();
}

#[test]
fn starred_sequence_preserves_target_order_and_requires_a_bounded_iterable() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("app.py");
    let code = concat!(
        "def dormant(): return 0\n",
        "def used(): return 1\n",
        "callbacks = (used, dormant)\n",
        "first, second = [*callbacks]\n",
        "first()\n",
    );
    std::fs::write(&path, code).unwrap();
    let options = Options {
        profile: Profile::SkylosPhase03,
        grep_verify: Some(false),
        ..Options::default()
    };
    let report =
        |options: &Options| serde_json::to_value(scan(temp.path(), options).unwrap()).unwrap();
    let known = report(&options);
    assert_eq!(
        known["coverage"]["status"], "complete",
        "{}",
        known["coverage"]
    );
    let unused = known["unused_functions"].as_array().unwrap();
    assert!(unused.iter().any(|item| item["name"] == "dormant"));
    assert!(!unused.iter().any(|item| item["name"] == "used"));

    let cache = tempfile::tempdir().unwrap();
    for workers in [1, 4] {
        let mut replay = report(&Options {
            cache_dir: Some(cache.path().to_owned()),
            workers,
            ..options.clone()
        });
        replay.as_object_mut().unwrap().remove("cache");
        assert_eq!(replay, known);
    }

    std::fs::write(&path, code.replace("(used, dormant)", "[used, dormant]")).unwrap();
    let opaque = report(&options);
    assert_eq!(opaque["coverage"]["status"], "incomplete");
    assert!(
        opaque["coverage"]["issues"]
            .as_array()
            .unwrap()
            .iter()
            .any(|issue| {
                issue["kind"] == "unresolved_sequence_unpack"
                    && issue["line"] == 4
                    && issue["column"] == 18
            })
    );
}

#[test]
fn globals_attribute_guard_follows_dict_attributes_instead_of_keys() {
    let project = tempfile::tempdir().unwrap();
    let source = project.path().join("app.py");
    let options = Options {
        profile: Profile::SkylosPhase03,
        grep_verify: Some(false),
        ..Options::default()
    };
    for (attribute, unused) in [("branch", true), ("keys", false)] {
        std::fs::write(
            &source,
            format!(
                "def branch(): return 1\nif hasattr(globals(), {attribute:?}):\n    branch()\n"
            ),
        )
        .unwrap();
        let report = scan(project.path(), &options).unwrap();
        assert_eq!(
            report.coverage.status, "complete",
            "{:?}",
            report.coverage.issues
        );
        assert_eq!(
            report
                .categories
                .unused_functions
                .iter()
                .any(|item| item.name.as_deref() == Some("branch")),
            unused,
        );
    }
}

#[test]
fn dictionary_parameter_read_requires_fresh_literals_at_every_reachable_caller() {
    let project = tempfile::tempdir().unwrap();
    let source = project.path().join("app.py");
    let code = concat!(
        "def read(payload):\n",
        "    value = payload.get('id')\n",
        "    return value\n",
        "read({'id': 'known'})\n",
    );
    let options = Options {
        profile: Profile::SkylosPhase03,
        grep_verify: Some(false),
        ..Options::default()
    };
    std::fs::write(&source, code).unwrap();
    let bounded = scan(project.path(), &options).unwrap();
    assert_eq!(
        bounded.coverage.status, "complete",
        "{:?}",
        bounded.coverage.issues
    );

    std::fs::write(&source, format!("{code}read(object())\n")).unwrap();
    let unknown = scan(project.path(), &options).unwrap();
    assert_eq!(unknown.coverage.status, "incomplete");
    assert!(
        unknown
            .coverage
            .issues
            .iter()
            .any(|issue| issue.kind == "unresolved_call"
                && issue.line == Some(2)
                && issue.message.contains("fresh builtin dictionary"))
    );
}

#[test]
fn builtin_exception_paths_keep_reachable_handlers_and_withhold_unknown_handler_proofs() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    let input = root.join("worker.py");
    let code = concat!(
        "def dormant(): return 0\n",
        "def fallback(): return 1\n",
        "def constant():\n",
        "    try:\n        return 2\n",
        "    except ValueError:\n        return dormant()\n",
        "def parse(value):\n",
        "    try:\n        return int(value)\n",
        "    except (ValueError, OSError):\n        return fallback()\n",
        "constant()\nparse(input())\n",
    );
    std::fs::write(&input, code).unwrap();
    let options = Options {
        profile: Profile::SkylosPhase03,
        grep_verify: Some(false),
        ..Options::default()
    };
    let scan_json = |options: &Options| serde_json::to_value(scan(root, options).unwrap()).unwrap();
    let known = scan_json(&options);
    assert_eq!(
        known["coverage"]["status"], "complete",
        "{}",
        known["coverage"]
    );
    let names = known["unused_functions"].as_array().unwrap();
    assert!(names.iter().any(|finding| finding["name"] == "dormant"));
    assert!(!names.iter().any(|finding| finding["name"] == "fallback"));

    let cache = tempfile::tempdir().unwrap();
    let cached = Options {
        cache_dir: Some(cache.path().to_owned()),
        workers: 2,
        ..options
    };
    for _ in 0..2 {
        let replay = scan_json(&cached);
        assert_eq!(replay["coverage"], known["coverage"]);
        assert_eq!(replay["unused_functions"], known["unused_functions"]);
    }
    std::fs::write(&input, format!("ValueError = 0\n{code}")).unwrap();
    let unknown = scan_json(&cached);
    assert_eq!(unknown["coverage"]["status"], "incomplete");
    assert!(
        unknown["coverage"]["issues"]
            .as_array()
            .unwrap()
            .iter()
            .any(|issue| {
                issue["kind"] == "unresolved_exception_matcher" && issue["line"] == 12
            })
    );
}

#[test]
fn simple_exception_paths_keep_fresh_locals_and_resolve_qualified_matchers() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    let source = root.join("worker.py");
    let code = concat!(
        "import builtins as errors\n",
        "def recover(message): return message\n",
        "def recover_all(): return -1\n",
        "def dormant(): return 0\n",
        "def parse(value):\n",
        "    try:\n",
        "        message = 'bad input'\n",
        "        return int(value)\n",
        "    except (errors.ValueError, errors.TypeError):\n",
        "        return recover(message)\n",
        "def parse_all(value):\n",
        "    try:\n        return int(value)\n",
        "    except:\n        return recover_all()\n",
        "def constant():\n",
        "    try:\n        return 1\n",
        "    except errors.ValueError:\n        return dormant()\n",
        "parse(input())\nparse_all(input())\nconstant()\n",
    );
    let options = Options {
        profile: Profile::SkylosPhase03,
        grep_verify: Some(false),
        ..Options::default()
    };
    let scan_json = |options: &Options| serde_json::to_value(scan(root, options).unwrap()).unwrap();
    std::fs::write(&source, code).unwrap();
    let baseline = scan_json(&options);
    assert_eq!(baseline["coverage"]["status"], "complete", "{baseline}");
    let findings = baseline["unused_functions"].as_array().unwrap();
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0]["full_name"], "worker.dormant");
    assert!(baseline["unused_variables"].as_array().unwrap().is_empty());

    let cache = tempfile::tempdir().unwrap();
    for workers in [1, 4] {
        let mut replay = scan_json(&Options {
            cache_dir: Some(cache.path().to_owned()),
            workers,
            ..options.clone()
        });
        replay.as_object_mut().unwrap().remove("cache");
        assert_eq!(replay, baseline);
    }

    std::fs::write(
        &source,
        code.replace("import builtins as errors", "errors = object()"),
    )
    .unwrap();
    let unresolved = scan_json(&options);
    assert_eq!(unresolved["coverage"]["status"], "incomplete");
    assert_eq!(unresolved["coverage"]["extracted_files"], 1);
    assert!(
        unresolved["coverage"]["issues"]
            .as_array()
            .unwrap()
            .iter()
            .any(|issue| issue["kind"] == "unresolved_exception_matcher" && issue["line"] == 9)
    );

    std::fs::write(
        &source,
        code.replace(
            "def parse(value):\n",
            "def parse(value):\n    message = object()\n",
        ),
    )
    .unwrap();
    let overwrite = scan_json(&options);
    assert_eq!(overwrite["coverage"]["status"], "incomplete");
    assert!(
        overwrite["coverage"]["issues"]
            .as_array()
            .unwrap()
            .iter()
            .any(|issue| issue["kind"] == "unsupported_construct" && issue["line"] == 7)
    );
}

#[test]
fn augmented_assignments_rebind_proven_values_and_abstain_on_in_place_mutation() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    let source = root.join("app.py");
    let options = Options {
        profile: Profile::SkylosPhase03,
        confidence: Some(0),
        grep_verify: Some(false),
        ..Options::default()
    };
    let report = |options: &Options| serde_json::to_value(scan(root, options).unwrap()).unwrap();
    std::fs::write(
        &source,
        concat!(
            "def first(): return 1\n",
            "def second(): return 2\n",
            "def stale(): return 3\n",
            "def dispatch():\n",
            "    count = 6\n",
            "    label = 'run_'\n",
            "    calls = (first,)\n",
            "    alias = calls\n",
            "    if count == 6:\n",
            "        count += 2\n",
            "        count -= 1\n",
            "        count |= 8\n",
            "        label += 'calls'\n",
            "        calls += (second,)\n",
            "    if count == 15 and label == 'run_calls' and len(alias) == 1:\n",
            "        alias[0]()\n",
            "        calls[1]()\n",
            "    else:\n",
            "        stale()\n",
            "dispatch()\n",
        ),
    )
    .unwrap();

    let baseline = report(&options);
    assert_eq!(baseline["coverage"]["status"], "complete", "{baseline}");
    let functions = baseline["unused_functions"].as_array().unwrap();
    assert_eq!(functions.len(), 1);
    assert_eq!(functions[0]["full_name"], "app.stale");
    let cache = tempfile::tempdir().unwrap();
    for workers in [1, 4] {
        let mut replay = report(&Options {
            cache_dir: Some(cache.path().to_owned()),
            workers,
            ..options.clone()
        });
        replay.as_object_mut().unwrap().remove("cache");
        assert_eq!(replay, baseline);
    }

    std::fs::write(
        &source,
        concat!(
            "def first(): return 1\n",
            "def second(): return 2\n",
            "calls = [first]\n",
            "alias = calls\n",
            "calls += [second]\n",
            "alias[1]()\n",
        ),
    )
    .unwrap();
    let incomplete = report(&options);
    assert_eq!(incomplete["coverage"]["status"], "incomplete");
    assert_eq!(incomplete["coverage"]["extracted_files"], 1);
    assert!(
        incomplete["coverage"]["issues"]
            .as_array()
            .unwrap()
            .iter()
            .any(|issue| issue["kind"] == "unresolved_augmented_assignment" && issue["line"] == 5)
    );
    assert!(
        incomplete["unused_functions"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn while_loops_follow_normal_exit_break_and_continue_with_a_step_budget() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    let source = root.join("app.py");
    let options = Options {
        profile: Profile::SkylosPhase03,
        confidence: Some(0),
        grep_verify: Some(false),
        ..Options::default()
    };
    let report = |options: &Options| serde_json::to_value(scan(root, options).unwrap()).unwrap();
    std::fs::write(
        &source,
        concat!(
            "def after_continue(): return 1\n",
            "def exhausted(): return 2\n",
            "def skipped_else(): return 3\n",
            "def skipped_body(): return 4\n",
            "def run():\n",
            "    count = 0\n",
            "    while count < 2:\n",
            "        count += 1\n",
            "        if count == 1:\n",
            "            continue\n",
            "        after_continue()\n",
            "    else:\n",
            "        exhausted()\n",
            "    while True:\n",
            "        break\n",
            "    else:\n",
            "        skipped_else()\n",
            "    while False:\n",
            "        skipped_body()\n",
            "run()\n",
        ),
    )
    .unwrap();

    let baseline = report(&options);
    assert_eq!(baseline["coverage"]["status"], "complete", "{baseline}");
    let functions = baseline["unused_functions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["full_name"].as_str().unwrap())
        .collect::<BTreeSet<_>>();
    assert_eq!(
        functions,
        BTreeSet::from(["app.skipped_body", "app.skipped_else"])
    );

    let cache = tempfile::tempdir().unwrap();
    for workers in [1, 4] {
        let mut replay = report(&Options {
            cache_dir: Some(cache.path().to_owned()),
            workers,
            ..options.clone()
        });
        replay.as_object_mut().unwrap().remove("cache");
        assert_eq!(replay, baseline);
    }

    std::fs::write(
        &source,
        "def tail(): return 1\nif True:\n    while True: pass\ntail()\n",
    )
    .unwrap();
    let bounded_out = report(&options);
    assert_eq!(bounded_out["coverage"]["extracted_files"], 1);
    assert_eq!(bounded_out["coverage"]["status"], "incomplete");
    assert!(
        bounded_out["coverage"]["issues"]
            .as_array()
            .unwrap()
            .iter()
            .any(|issue| issue["kind"] == "registry_step_budget" && issue["line"] == 3)
    );
    assert!(
        bounded_out["dead_code_evidence"]["symbols"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    std::fs::write(
        &source,
        concat!(
            "def shadowed(): return 1\n",
            "def run():\n",
            "    while False: pass\n",
            "    if False:\n",
            "        (shadowed := 0)\n",
            "    shadowed()\n",
            "run()\n",
        ),
    )
    .unwrap();
    let dormant_store = report(&options);
    assert_eq!(dormant_store["coverage"]["status"], "incomplete");
    assert!(
        dormant_store["dead_code_evidence"]["symbols"]
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row["qualified_name"] != "app.shadowed")
    );
}

#[test]
fn phase03_uses_git_visibility_and_respects_explicit_sources() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    let git = |args: &[&str]| {
        let output = std::process::Command::new("git")
            .current_dir(root)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    git(&["init", "-q"]);
    for name in ["tracked.py", "ignored.py", "visible.py"] {
        std::fs::write(root.join(name), "def helper(): return 1\n").unwrap();
    }
    std::fs::write(root.join(".gitignore"), "tracked.py\nignored.py\n").unwrap();
    git(&["add", "-f", "tracked.py"]);
    let options = Options {
        profile: Profile::SkylosPhase03,
        grep_verify: Some(false),
        ..Options::default()
    };
    let report = scan(root, &options).unwrap();
    assert!(report.is_complete());
    assert_eq!(report.selected_paths, ["tracked.py", "visible.py"]);
    assert!(
        report
            .exclusions
            .iter()
            .any(|entry| entry.path == "ignored.py" && entry.reason == "gitignore")
    );

    let explicit = scan(&root.join("ignored.py"), &options).unwrap();
    assert!(explicit.is_complete());
    assert_eq!(explicit.selected_paths, ["ignored.py"]);

    let forced = Options {
        includes: vec!["ignored.py".into()],
        ..options
    };
    let all = scan(root, &forced).unwrap();
    assert!(all.is_complete());
    assert_eq!(
        all.selected_paths,
        ["ignored.py", "tracked.py", "visible.py"]
    );
}

#[test]
#[ignore = "invoked by the pinned source admission adapter"]
fn pinned_source_snapshot() {
    let input = PathBuf::from(std::env::var_os("SKARMORY_SOURCE_SNAPSHOT").unwrap());
    let root = PathBuf::from(std::env::var_os("SKARMORY_SOURCE_ROOT").unwrap());
    let output = std::env::var_os("SKARMORY_SOURCE_RECEIPT").unwrap();
    let limit = std::env::var("SKARMORY_SOURCE_LIMIT")
        .unwrap()
        .parse()
        .unwrap();
    let label = input.strip_prefix(&root).unwrap().to_str().unwrap();
    let snapshot = preview_source::reject_symlink_components(&root, input.parent().unwrap())
        .map_err(|message| Issue::new("unsupported_file", label, message))
        .and_then(|()| preview_source::read_snapshot_bounded(&input, label, None, limit));
    let receipt = match snapshot {
        Ok((bytes, _)) => {
            let text = source::decode(bytes, label).unwrap();
            let facts = extract_with_project_wildcards(&text).unwrap();
            let definitions: Vec<_> = facts
                .body
                .iter()
                .filter_map(|stmt| {
                    if let skarmory_python::phase02::StatementKind::Define(definition) = &stmt.kind
                    {
                        Some(&definition.name.text)
                    } else {
                        None
                    }
                })
                .collect();
            json!({"source_lines": text.split_inclusive('\n').collect::<Vec<_>>(), "definitions": definitions, "issue": null})
        }
        Err(issue) => json!({"source_lines": [], "definitions": [], "issue": issue}),
    };
    std::fs::write(output, serde_json::to_vec(&receipt).unwrap()).unwrap();
}

#[test]
fn python_set_literals_resolve_only_builtin_hashing_and_comparisons() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    let source = root.join("app.py");
    let options = Options {
        profile: Profile::SkylosPhase03,
        grep_verify: Some(false),
        ..Options::default()
    };
    let scan_json = |options: &Options| serde_json::to_value(scan(root, options).unwrap()).unwrap();
    std::fs::write(
        &source,
        "def used(): return 1\ndef dead(): return 0\nvalue = 'name'\nif 1 in {True, value, None}:\n    used()\nelse:\n    dead()\n",
    )
    .unwrap();
    let bounded = scan_json(&options);
    assert_eq!(
        bounded["coverage"]["status"], "complete",
        "{}",
        bounded["coverage"]
    );
    let findings = bounded["unused_functions"].as_array().unwrap();
    assert!(findings.iter().any(|row| row["full_name"] == "app.dead"));
    assert!(!findings.iter().any(|row| row["full_name"] == "app.used"));

    let cache = tempfile::tempdir().unwrap();
    let cached = Options {
        workers: 2,
        cache_dir: Some(cache.path().to_owned()),
        ..options
    };
    for _ in 0..2 {
        let report = scan_json(&cached);
        assert_eq!(report["coverage"], bounded["coverage"]);
        assert_eq!(report["unused_functions"], bounded["unused_functions"]);
    }

    std::fs::write(&source, "from external import value\nselected = {value}\n").unwrap();
    let opaque = scan_json(&cached);
    assert_eq!(opaque["coverage"]["status"], "incomplete");
    assert!(
        opaque["coverage"]["issues"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| { row["kind"] == "unresolved_set_element" && row["line"] == 2 })
    );
}

#[test]
fn static_import_graph_uses_source_imports_and_requires_complete_coverage() {
    let fixture = tempfile::tempdir().unwrap();
    let project = fixture.path();
    let package = project.join("pkg");
    std::fs::create_dir(&package).unwrap();
    for (name, source) in [
        ("__init__.py", "from .used import helper\n"),
        ("used.py", "def helper(): return 1\n"),
        ("orphan.py", "def detached(): return 2\n"),
    ] {
        std::fs::write(package.join(name), source).unwrap();
    }
    let options = Options {
        profile: Profile::SkylosPhase03,
        grep_verify: Some(false),
        ..Options::default()
    };
    let scan_json =
        |options: &Options| serde_json::to_value(scan(project, options).unwrap()).unwrap();
    let original = scan_json(&options);
    assert_eq!(original["coverage"]["status"], "complete");
    let graph = original["analysis_summary"]["static_import_graph"].clone();
    assert_eq!(
        graph,
        json!({"entry_points": ["pkg"], "disconnected_modules": ["pkg.orphan"]})
    );
    let cache = tempfile::tempdir().unwrap();
    let cached = Options {
        workers: 2,
        cache_dir: Some(cache.path().to_owned()),
        ..options
    };
    for _ in 0..2 {
        assert_eq!(
            scan_json(&cached)["analysis_summary"]["static_import_graph"],
            graph
        );
    }
    std::fs::write(package.join("broken.py"), "def invalid(:\n").unwrap();
    let incomplete = scan_json(&cached);
    assert_eq!(incomplete["coverage"]["status"], "incomplete");
    assert!(
        incomplete["analysis_summary"]
            .get("static_import_graph")
            .is_none()
    );
}

#[test]
#[ignore = "invoked by the pinned module graph adapter"]
fn pinned_module_graph() {
    #[derive(serde::Deserialize)]
    #[serde(untagged)]
    enum Request {
        Resolve {
            known: BTreeSet<String>,
            name: String,
        },
        Graph(module_graph::Inputs),
    }

    let input = std::env::var_os("SKARMORY_MODULE_GRAPH_INPUT").unwrap();
    let output = std::env::var_os("SKARMORY_MODULE_GRAPH_OUTPUT").unwrap();
    let request: Request = serde_json::from_slice(&std::fs::read(input).unwrap()).unwrap();
    let response = match request {
        Request::Resolve { known, name } => {
            let modules = known.iter().map(String::as_str).collect();
            json!({"target": module_graph::resolve_target(&modules, &name)})
        }
        Request::Graph(inputs) => {
            let graph = module_graph::analyze(&inputs);
            json!({"summary": graph.summary, "imports": graph.imports})
        }
    };
    std::fs::write(output, serde_json::to_vec(&response).unwrap()).unwrap();
}

#[test]
fn package_retention_preserves_the_resolved_caller_graph() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path().join("application");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join("__init__.py"), "").unwrap();
    std::fs::write(root.join("worker.py"), "def leaf(): return 1\n").unwrap();
    let launcher = "from .worker import leaf as callback\ndef launch(): return callback()\n";
    let options = Options {
        profile: Profile::SkylosPhase03,
        grep_verify: Some(false),
        ..Options::default()
    };
    let read = |options| serde_json::to_value(scan(&root, options).unwrap()).unwrap();
    let events = |report: &Value| {
        report["dead_code_evidence"]["symbols"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["qualified_name"] == "application.worker.leaf")
            .and_then(|row| row["evidence"].as_array())
            .into_iter()
            .flatten()
            .map(|event| event["kind"].as_str().unwrap().to_owned())
            .collect::<BTreeSet<_>>()
    };

    std::fs::write(root.join("entry.py"), launcher).unwrap();
    let dormant = read(&options);
    assert_eq!(dormant["coverage"]["status"], "complete");
    assert!(events(&dormant).contains("unrooted_package_call"));
    assert!(events(&dormant).contains("package_call_reference"));
    assert!(
        dormant["unused_functions"]
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row["full_name"] != "application.worker.leaf")
    );
    let cache = fixture.path().join("facts");
    let cached = Options {
        cache_dir: Some(cache),
        workers: 2,
        ..options.clone()
    };
    assert_eq!(events(&dormant), events(&read(&cached)));
    assert_eq!(events(&dormant), events(&read(&cached)));

    std::fs::write(root.join("broken.py"), "def invalid(:\n").unwrap();
    let incomplete = read(&cached);
    assert_eq!(incomplete["coverage"]["status"], "incomplete");
    assert!(!events(&incomplete).contains("unrooted_package_call"));
    std::fs::remove_file(root.join("broken.py")).unwrap();

    std::fs::write(root.join("entry.py"), format!("{launcher}launch()\n")).unwrap();
    let called = read(&cached);
    assert_eq!(called["coverage"]["status"], "complete");
    assert!(events(&called).contains("direct_call"));
    assert!(!events(&called).contains("unrooted_package_call"));
}

#[test]
#[ignore = "invoked by the pinned source reachability adapter"]
fn pinned_core_source_reachability() {
    let root = PathBuf::from(std::env::var_os("SKARMORY_CORE_FIXTURE").unwrap());
    let output = PathBuf::from(std::env::var_os("SKARMORY_CORE_REPORT").unwrap());
    let options = Options {
        profile: Profile::SkylosPhase03,
        grep_verify: Some(false),
        confidence: Some(0),
        trace_file: EvidenceInput::Disabled,
        coverage_file: EvidenceInput::Disabled,
        ..Options::default()
    };
    let report = scan(&root, &options).unwrap().to_json().unwrap();
    std::fs::write(output, report).unwrap();
}

#[test]
#[ignore = "invoked by the pinned source reachability adapter"]
fn pinned_core_module_identities() {
    let root = PathBuf::from(std::env::var_os("SKARMORY_CORE_FIXTURE").unwrap());
    let output = PathBuf::from(std::env::var_os("SKARMORY_CORE_REPORT").unwrap());
    let modules: BTreeMap<String, String> =
        serde_json::from_str(&std::env::var("SKARMORY_CORE_MODULES").unwrap()).unwrap();
    let files = modules
        .into_iter()
        .map(|(path, module)| {
            let source = std::fs::read_to_string(root.join(&path)).unwrap();
            AnalyzedFile {
                is_package: Path::new(&path).file_name() == Some(OsStr::new("__init__.py")),
                path,
                module,
                fastapi_router_mode: config::FastapiRouterMode::Auto,
                facts: skarmory_python::phase02::extract_with_project_wildcards(&source).unwrap(),
            }
        })
        .collect::<Vec<_>>();
    let analysis = analysis::analyze_with_verification(
        &files,
        &[],
        None,
        None,
        None,
        true,
        analysis::FrameworkInputs::default(),
    );
    let report = json!({
        "modules": analysis.source_module_identities,
        "issues": analysis.issues,
        "definitions": analysis.definitions,
        "evidence": analysis.evidence,
        "unreachable": analysis.unreachable_function_evidence,
    });
    std::fs::write(output, serde_json::to_vec(&report).unwrap()).unwrap();
}

#[test]
#[ignore = "invoked by the pinned accelerator discovery adapter"]
fn pinned_core_source_discovery() {
    let root = PathBuf::from(std::env::var_os("SKARMORY_DISCOVERY_ROOT").unwrap());
    let output = PathBuf::from(std::env::var_os("SKARMORY_DISCOVERY_OUTPUT").unwrap());
    let excludes = std::env::var("SKARMORY_DISCOVERY_EXCLUDES").unwrap();
    let extensions = std::env::var("SKARMORY_DISCOVERY_EXTENSIONS").unwrap();
    let extensions: Vec<String> = serde_json::from_str(&extensions).unwrap();
    let options = Options {
        profile: Profile::SkylosPhase03,
        excludes: serde_json::from_str(&excludes).unwrap(),
        no_default_excludes: true,
        ..Options::default()
    };
    let config = config::load_for_scan(&root, &options, None).unwrap();
    let project = if std::env::var_os("SKARMORY_DISCOVERY_PYTHON").is_some() {
        preview_source::discover_sources(
            &root,
            &[],
            FileEntry::None,
            Some(&config.selection),
            false,
            true,
        )
    } else {
        preview_source::discover_extensions(&root, &config.selection, &extensions)
    };
    let files: Vec<_> = project.files.iter().map(|file| &file.label).collect();
    let receipt = serde_json::json!({
        "root": project.base(),
        "files": files,
        "exclusions": project.exclusions,
        "issues": project.issues,
    });
    std::fs::write(output, serde_json::to_vec(&receipt).unwrap()).unwrap();
}
