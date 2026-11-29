use std::fs;
use std::process::Command;

use serde_json::Value;

fn scan(files: &[(&str, &str)]) -> (i32, Value) {
    let root = tempfile::tempdir().unwrap();
    for (path, source) in files {
        let path = root.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, source).unwrap();
    }
    let output = Command::new(env!("CARGO_BIN_EXE_skarmory"))
        .current_dir(root.path())
        .env_remove("SKYLOS_CONFIG_FILE")
        .env_remove("SKYLOS_POLICY_BASE")
        .env_remove("SKYLOS_SYNCED_POLICY_FILE")
        .args([
            ".",
            "--profile",
            "skylos-0.3",
            "--json",
            "--confidence",
            "0",
        ])
        .output()
        .unwrap();
    assert!(output.status.code().is_some(), "{output:?}");
    let report = serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!("{error}: {output:?}");
    });
    (output.status.code().unwrap(), report)
}

fn findings<'a>(report: &'a Value, category: &str) -> &'a [Value] {
    report[category].as_array().unwrap()
}

fn assert_incomplete(files: &[(&str, &str)], expected_kind: &str, path: &str) {
    let (code, report) = scan(files);
    assert_eq!(code, 2, "{report}");
    assert_eq!(report["coverage"]["status"], "incomplete", "{report}");
    assert!(
        findings(&report["coverage"], "issues")
            .iter()
            .any(|item| item["kind"] == expected_kind && item["path"] == path),
        "{report}"
    );
}

#[test]
fn literal_globals_keep_read_declarations_without_executing_them() {
    let source = "def helper(): return unresolved_runtime_call()\n\
                  class Worker: pass\n\
                  def unused(): return 1\n\
                  def lookup(name): return globals()[name]\n\
                  def worker(): return globals()['Worker']\n\
                  lookup('helper')\nworker()\n";
    let (code, report) = scan(&[("app.py", source)]);
    assert_eq!(code, 0, "{report}");
    assert_eq!(report["coverage"]["status"], "complete", "{report}");
    assert!(findings(&report, "unused_classes").is_empty(), "{report}");
    let names: Vec<_> = findings(&report, "unused_functions")
        .iter()
        .map(|item| item["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["unused"], "{report}");
    for target in ["app.helper", "app.Worker"] {
        assert!(
            findings(&report["dead_code_evidence"], "symbols")
                .iter()
                .any(|symbol| {
                    symbol["qualified_name"] == target
                        && findings(symbol, "evidence")
                            .iter()
                            .any(|item| item["kind"] == "global_namespace_reference")
                }),
            "{report}"
        );
    }
}

#[test]
fn literal_globals_require_the_original_builtins_namespace() {
    let source = "__builtins__ = {}\nimport json\n\
                  def lookup(): return globals()['json']\nlookup()\n";
    assert_incomplete(&[("app.py", source)], "unresolved_subscript", "app.py");

    let source = "import json\ndef lookup(): return globals()['json']\n\
                  __builtins__ = {}\nlookup()\n";
    let (code, report) = scan(&[("app.py", source)]);
    assert_eq!(code, 0, "{report}");
    assert_eq!(report["coverage"]["status"], "complete", "{report}");
    assert!(findings(&report, "unused_imports").is_empty(), "{report}");
}

#[test]
fn local_import_wrappers_abstain_when_an_import_shadows_the_parameter() {
    for source in [
        "def join(path):\n    from os import path\n    return path.join(path, 'sub')\njoin('base')\n",
        "def encode(**data):\n    from json import dumps as data\n    return data(data)\nencode(item=1)\n",
    ] {
        assert_incomplete(&[("app.py", source)], "unresolved_call", "app.py");
    }
}

#[test]
fn local_stdlib_calls_abstain_when_an_initializer_dependency_is_shadowed() {
    let json =
        "def encode(**data):\n    from json import dumps\n    return dumps(data)\nencode(item=1)\n";
    let cookies = "def cookies():\n    from http import cookiejar\n    cookiejar = cookiejar.CookieJar()\n    return cookiejar\ncookies()\n";
    for (source, dependencies) in [
        (json, ["re.py", "enum.py"]),
        (cookies, ["calendar.py", "urllib.py"]),
    ] {
        let (code, report) = scan(&[("app.py", source)]);
        assert_eq!(code, 0, "{report}");
        assert_eq!(report["coverage"]["status"], "complete", "{report}");
        for path in dependencies {
            assert_incomplete(
                &[("app.py", source), (path, "sentinel = 1\n")],
                "unresolved_call",
                "app.py",
            );
        }
    }
}

#[test]
fn flat_wildcards_require_a_project_import_provider() {
    for name in ["os", "sys", "time"] {
        assert_incomplete(
            &[
                ("app.py", &format!("from {name} import *\nprint(payload)\n")),
                (&format!("{name}.py"), "payload = 'local'\n"),
            ],
            "unsupported_construct",
            "app.py",
        );
    }

    let (code, report) = scan(&[
        ("app.py", "from utilities import *\nprint(payload)\n"),
        ("utilities.py", "payload = 'local'\n"),
    ]);
    assert_eq!(code, 0, "{report}");
    assert_eq!(report["coverage"]["status"], "complete", "{report}");
    assert!(findings(&report, "unused_variables").is_empty(), "{report}");
}

#[test]
fn wildcard_reads_follow_a_guarded_relative_reexport_to_the_original_import() {
    let (code, report) = scan(&[
        ("config.py", "VALUE = 1\n"),
        ("unrelated.py", "import config\n"),
        ("package/__init__.py", ""),
        ("package/leaf.py", "import config\n"),
        (
            "package/provider.py",
            "ACTIVE = True\nif ACTIVE:\n    from .leaf import *\nelse:\n    from .missing import *\n",
        ),
        (
            "package/consumer.py",
            "from .provider import *\ndef run():\n    return config.VALUE\n",
        ),
        ("app.py", "from package.consumer import run\nprint(run())\n"),
    ]);
    assert_eq!(code, 0, "{report}");
    let imports = report["unused_imports"].as_array().unwrap();
    assert_eq!(imports.len(), 1, "{report}");
    assert_eq!(imports[0]["file"], "unrelated.py", "{report}");
    let symbols = report["dead_code_evidence"]["symbols"].as_array().unwrap();
    assert!(
        symbols.iter().any(|row| {
            row["qualified_name"] == "package.leaf.config"
                && row["file"] == "package/leaf.py"
                && row["line"] == 1
                && row["evidence"].as_array().unwrap().iter().any(|event| {
                    event["kind"] == "wildcard_binding_read" && event["certainty"] == "possible"
                })
        }),
        "{report}"
    );
}

#[test]
fn wildcard_reads_keep_unresolved_provider_exports_incomplete() {
    for provider in [
        "import config\n__all__ = input()\n",
        "import config\nif input():\n    __all__ = ['config']\n",
        "import config\nfrom consumer import *\n",
    ] {
        assert_incomplete(
            &[
                ("config.py", "VALUE = 1\n"),
                ("provider.py", provider),
                (
                    "consumer.py",
                    "from provider import *\nprint(config.VALUE)\n",
                ),
            ],
            "unsupported_construct",
            "consumer.py",
        );
    }
    assert_incomplete(
        &[
            ("provider.py", "VALUE = 1\n"),
            (
                "consumer.py",
                "import provider\nsetattr(provider, '__all__', ())\nfrom provider import *\n",
            ),
        ],
        "unresolved_attribute_write",
        "consumer.py",
    );
}

#[test]
fn wildcard_branch_input_does_not_change_unknown_calls_in_other_modules() {
    assert_incomplete(
        &[
            ("provider.py", "VALUE = 1\n"),
            (
                "consumer.py",
                "from provider import *\nif input():\n    print(VALUE)\n",
            ),
            ("unrelated.py", "value = input()\n"),
        ],
        "unresolved_call",
        "unrelated.py",
    );
}
