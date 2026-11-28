use std::fs;
use std::path::Path;
use std::process::Command;

use serde_json::Value;

const RECEIVER: &str = "class Worker:\n    def start(self): return self.finish()\n    def finish(self): return self.start()\n";
const APPEND: &str = "published = []\ndef accept(value): published.append(value)\n";
const EXTEND: &str = "published = []\ndef accept(value): published.extend(value)\n";
const DESCRIPTOR: &str = "published = []\nfrom functools import partial as capture\nclass Publisher:\n    def __get__(self, instance, owner): return capture(published.append, instance)\n";

fn scan(source: &str, external: &str, grep_verify: bool) -> (i32, Value) {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("worker.py"), source).unwrap();
    fs::write(root.path().join("bridge.py"), external).unwrap();
    scan_project(root.path(), grep_verify, &[])
}

fn scan_project(root: &Path, grep_verify: bool, flags: &[&str]) -> (i32, Value) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_skarmory"));
    command
        .current_dir(root)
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
        .args(flags);
    if !grep_verify {
        command.arg("--no-grep-verify");
    }
    let result = command.output().unwrap();
    let exit = result.status.code().expect("skarmory exited normally");
    let json = serde_json::from_slice(&result.stdout)
        .unwrap_or_else(|error| panic!("{error}: {result:?}"));
    (exit, json)
}

fn publication_evidence(report: &Value, name: &str) -> bool {
    report["dead_code_evidence"]["symbols"]
        .as_array()
        .unwrap()
        .iter()
        .any(|symbol| {
            symbol["qualified_name"] == name
                && symbol["evidence"].as_array().unwrap().iter().any(|edge| {
                    edge["kind"] == "registry_publication" && edge["certainty"] == "possible"
                })
        })
}

#[test]
fn terminal_publication_tracks_receivers_in_a_source_owned_list() {
    let chooser = format!("{APPEND}def choose(): return __debug__\n");
    for (caller, provider) in [
        (
            "from bridge import accept\na = Worker()\naccept(a)\n",
            APPEND,
        ),
        (
            "from bridge import accept\na = Worker()\naccept(a.start)\n",
            APPEND,
        ),
        (
            "from bridge import accept\naccept(Worker().__class__)\n",
            APPEND,
        ),
        (
            "from bridge import accept\naccept(Worker() or None)\n",
            APPEND,
        ),
        (
            "from bridge import accept, choose\naccept(Worker() if choose() else None)\n",
            &chooser,
        ),
        (
            "from bridge import accept\naccept([Worker() for _ in (1,)])\n",
            APPEND,
        ),
        (
            "from bridge import accept\naccept(Worker() for _ in (1,))\n",
            EXTEND,
        ),
    ] {
        for grep in [false, true] {
            let (code, report) = scan(&format!("{RECEIVER}{caller}"), provider, grep);
            assert_eq!(code, 0, "{report}");
            assert_eq!(report["coverage"]["status"], "complete", "{report}");
            assert!(
                publication_evidence(&report, "worker.Worker.start"),
                "{report}"
            );
            for name in ["start", "finish"] {
                assert!(
                    !report["unused_functions"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|item| item["name"] == name),
                    "{report}"
                );
            }
        }
    }
}

#[test]
fn publication_requires_known_storage_and_bounded_receiver_operands() {
    for (caller, provider) in [
        (
            "accept(Worker())\n",
            "def accept(value): unknown_consumer(value)\n",
        ),
        ("accept(Worker())\nprint('later')\n", APPEND),
        ("accept(Worker() for _ in (1,))\n", APPEND),
        ("accept([Worker() for _ in (1,) if check()])\n", APPEND),
        ("accept(unknown_receiver())\n", APPEND),
    ] {
        let source = format!("{RECEIVER}from bridge import accept\n{caller}");
        let (code, report) = scan(&source, provider, true);
        assert_eq!(code, 2, "{report}");
        assert_eq!(report["coverage"]["status"], "incomplete", "{report}");
        assert!(
            !publication_evidence(&report, "worker.Worker.start"),
            "{report}"
        );
    }
}

#[test]
fn a_new_class_method_can_publish_its_bound_receiver() {
    let call =
        "Alias = Worker\nfrom bridge import accept\nAlias.publish = accept\nWorker().publish()\n";
    let source = format!("{RECEIVER}{call}");
    let (code, report) = scan(&source, APPEND, true);
    assert_eq!(code, 0, "{report}");
    assert_eq!(report["coverage"]["status"], "complete", "{report}");
    assert!(
        publication_evidence(&report, "worker.Worker.start"),
        "{report}"
    );

    for invalid in [
        source.replace("Alias = Worker", "class Other: pass\nAlias = Other"),
        source.replace(
            "class Worker:",
            "class Worker:\n    def publish(self): return None",
        ),
        format!("{source}Worker.publish = None\n"),
    ] {
        let (code, report) = scan(&invalid, APPEND, true);
        assert_eq!(code, 2, "{report}");
        assert_eq!(report["coverage"]["status"], "incomplete", "{report}");
        assert!(
            !publication_evidence(&report, "worker.Worker.start"),
            "{report}"
        );
    }
}

#[test]
fn an_installed_descriptor_can_publish_its_captured_receiver() {
    let source = format!(
        "{RECEIVER}Alias = Worker\nfrom bridge import Publisher\nAlias.publish = Publisher()\nWorker().publish()\n"
    );
    let (code, report) = scan(&source, DESCRIPTOR, true);
    assert_eq!(code, 0, "{report}");
    assert_eq!(report["coverage"]["status"], "complete", "{report}");
    assert!(
        publication_evidence(&report, "worker.Worker.start"),
        "{report}"
    );
    assert!(
        publication_evidence(&report, "worker.Worker.finish"),
        "{report}"
    );
    for provider in [
        DESCRIPTOR.replace("functools", "unknown_provider"),
        DESCRIPTOR.replace("append, instance", "append, owner"),
        DESCRIPTOR.replace(
            "    def __get__",
            "    def __init__(self): pass\n    def __get__",
        ),
        DESCRIPTOR.replace("    def __get__", "    @staticmethod\n    def __get__"),
    ] {
        let (code, report) = scan(&source, &provider, true);
        assert_eq!(code, 2, "{report}");
        assert_eq!(report["coverage"]["status"], "incomplete", "{report}");
        assert!(
            !publication_evidence(&report, "worker.Worker.start"),
            "{report}"
        );
    }
}

#[test]
fn descriptor_publication_requires_a_complete_source_selection() {
    let root = tempfile::tempdir().unwrap();
    fs::write(
        root.path().join("worker.py"),
        format!("{RECEIVER}Alias = Worker\nfrom bridge import Publisher\nAlias.publish = Publisher()\nWorker().publish()\n"),
    )
    .unwrap();
    fs::write(root.path().join("bridge.py"), DESCRIPTOR).unwrap();
    fs::write(
        root.path().join("sitecustomize.py"),
        "import bridge\ndef no_capture(callback, instance): return lambda: None\nbridge.capture = no_capture\n",
    )
    .unwrap();
    let (code, report) = scan_project(root.path(), true, &["--exclude", "sitecustomize.py"]);
    assert_eq!(code, 2, "{report}");
    assert!(
        !publication_evidence(&report, "worker.Worker.start"),
        "{report}"
    );
}

#[test]
fn a_receiver_published_by_a_method_can_have_separate_execution_evidence() {
    let classes = "class Worker:\n    def publish(self): accept(self)\n    def available(self): return 1\n    def executed(self): return 2\n";
    let provider = format!("{APPEND}__all__ = ['accept']\n");
    let header = format!("from bridge import *\n{classes}Worker().publish()\n");
    for (call, evidence) in [
        ("Worker().executed()\n", "top_level_execution"),
        (
            "def run(): Worker().executed()\nrun()\n",
            "reachable_from_root",
        ),
    ] {
        let (code, report) = scan(&format!("{header}{call}"), &provider, false);
        assert_eq!(code, 0, "{report}");
        assert_eq!(report["coverage"]["status"], "complete", "{report}");
        let symbols = report["dead_code_evidence"]["symbols"].as_array().unwrap();
        for (member, classification) in [("available", "uncertain"), ("executed", "alive")] {
            let symbol = symbols
                .iter()
                .find(|entry| entry["qualified_name"] == format!("worker.Worker.{member}"))
                .unwrap();
            assert_eq!(symbol["classification"], classification, "{report}");
            if member == "executed" {
                assert!(
                    symbol["evidence"].as_array().unwrap().iter().any(|event| {
                        event["kind"] == evidence && event["certainty"] == "certain"
                    }),
                    "{report}"
                );
            }
        }
        assert!(
            publication_evidence(&report, "worker.Worker.available"),
            "{report}"
        );
        assert_eq!(
            report["analysis_summary"]["dead_code_evidence"]["classifications"]["uncertain"],
            1
        );
    }
    let direct =
        format!("from bridge import accept\n{classes}Worker().publish()\nWorker().executed()\n");
    let (code, report) = scan(&direct, APPEND, false);
    assert_eq!(code, 0, "{report}");
    assert!(
        publication_evidence(&report, "worker.Worker.available"),
        "{report}"
    );

    for (source, provider) in [
        (
            format!("{classes}Worker().publish()\nfrom bridge import accept\n"),
            provider.clone(),
        ),
        (
            header.replace("Worker().publish()", "Worker().executed()"),
            provider.clone(),
        ),
        (format!("{header}accept(computed())\n"), provider.clone()),
        (
            header.clone(),
            provider.replace("['accept']", "['missing']"),
        ),
        (
            header.replace("Worker().publish()", "Worker.publish(None)"),
            provider.clone(),
        ),
        (
            header.replace(
                "Worker().publish()",
                "before_publication()\nWorker().publish()",
            ),
            provider.clone(),
        ),
    ] {
        let (code, report) = scan(&source, &provider, false);
        assert_eq!(code, 2, "{report}");
        assert_eq!(report["coverage"]["status"], "incomplete", "{report}");
        assert!(
            !publication_evidence(&report, "worker.Worker.available"),
            "{report}"
        );
    }
}
