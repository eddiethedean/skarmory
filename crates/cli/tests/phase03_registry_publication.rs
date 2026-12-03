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

const CALLBACKS: &str = r#"from sqlite_utils import Migrations as MigrationGroup
from utility import remember
pending = []
register = pending.append
listeners = set()
listen = listeners.add
schema = MigrationGroup("metadata")

@register
def initialize(db):
    return db

@listen
def open_ui():
    return 1

@schema()
def create_schema(db):
    return db

@remember
def memoized():
    return 2

def dormant():
    return 3

def upgrade(db):
    for callback in pending:
        callback(db)

@pending.append
def refresh(db):
    return db
"#;

fn callback_project(plugins: &str, consumer: Option<&str>) -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    fs::create_dir(root.path().join("pkg")).unwrap();
    fs::write(root.path().join("pkg/__init__.py"), "").unwrap();
    fs::write(root.path().join("pkg/plugins.py"), plugins).unwrap();
    fs::write(
        root.path().join("utility.py"),
        "from functools import cache as remember\n",
    )
    .unwrap();
    if let Some(consumer) = consumer {
        fs::write(root.path().join("pkg/start.py"), consumer).unwrap();
    }
    root
}

fn callback_registry_event(report: &Value, symbol: &str, event: &str) -> bool {
    report["dead_code_evidence"]["symbols"]
        .as_array()
        .unwrap()
        .iter()
        .any(|row| {
            row["qualified_name"] == symbol
                && row["evidence"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|edge| edge["kind"] == event && edge["certainty"] == "certain")
        })
}

#[test]
fn registration_and_invocation_are_separate_for_bound_registry_decorators() {
    let launch = "from pkg.plugins import upgrade as run\nrun(None)\n";
    for (consumer, invoked) in [(Some(launch), true), (None, false)] {
        let project = callback_project(CALLBACKS, consumer);
        let (code, report) = scan_project(project.path(), true, &["--workers", "1"]);
        assert_eq!(code, 0, "{report}");
        assert_eq!(report["coverage"]["status"], "complete");
        for name in ["initialize", "refresh", "open_ui", "create_schema"] {
            let full_name = format!("pkg.plugins.{name}");
            assert!(
                callback_registry_event(&report, &full_name, "callback_registry_declaration"),
                "{report}"
            );
            assert_eq!(
                callback_registry_event(&report, &full_name, "callback_registry_call"),
                invoked && matches!(name, "initialize" | "refresh"),
                "{report}"
            );
        }
        let unused: Vec<_> = report["unused_functions"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|row| row["full_name"].as_str())
            .collect();
        assert!(unused.contains(&"pkg.plugins.memoized"), "{report}");
        assert!(unused.contains(&"pkg.plugins.dormant"), "{report}");
        assert!(!unused.contains(&"pkg.plugins.open_ui"), "{report}");
        assert!(!unused.contains(&"pkg.plugins.create_schema"), "{report}");

        let cache = tempfile::tempdir().unwrap();
        let cache_path = cache.path().to_str().unwrap();
        for warm in [false, true] {
            let (code, mut cached) = scan_project(
                project.path(),
                true,
                &["--workers", "4", "--cache-dir", cache_path],
            );
            assert_eq!(code, 0, "{cached}");
            let stats = cached.as_object_mut().unwrap().remove("cache").unwrap();
            if warm {
                assert_eq!(stats["hits"], report["coverage"]["selected_files"]);
            } else {
                assert_eq!(stats["misses"], report["coverage"]["selected_files"]);
            }
            assert_eq!(cached, report);
        }
    }
}

#[test]
fn registry_proof_rejects_mutation_shadowing_and_incompatible_signatures() {
    let launch = "from pkg.plugins import upgrade\nupgrade(None)\n";
    for plugins in [
        format!("{CALLBACKS}\npending.clear()\n"),
        CALLBACKS.replace("def refresh(db)", "def refresh(db, extra)"),
        CALLBACKS.replace("@pending.append", "@pending()"),
        CALLBACKS.replace("    return db\n\n@listen", "    pending.clear()\n\n@listen"),
    ] {
        let project = callback_project(&plugins, Some(launch));
        let (code, report) = scan_project(project.path(), true, &[]);
        assert_eq!(code, 2, "{report}");
        assert_eq!(report["coverage"]["status"], "incomplete");
    }

    let project = callback_project(CALLBACKS, Some(launch));
    fs::write(
        project.path().join("sqlite_utils.py"),
        "class Migrations: pass\n",
    )
    .unwrap();
    let (code, report) = scan_project(project.path(), true, &[]);
    assert_eq!(code, 2, "{report}");
    assert!(!callback_registry_event(
        &report,
        "pkg.plugins.create_schema",
        "callback_registry_declaration"
    ));
}
