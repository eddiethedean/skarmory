use std::fs;
use std::process::Command;

use serde_json::Value;

const WORKER: &str = "from external import register\n\
    class Local:\n    def accept(self): return 0\n\
    class Remote:\n    def accept(self): return 1\n\
    def dispatch(receiver): return receiver.accept()\n\
    dispatch(Local())\nregister(dispatch, Remote())\n";
const PROVIDER: &str = "from atexit import register as register\n";

fn scan(worker: &str, provider: Option<&str>, grep: bool) -> (i32, Value) {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("worker.py"), worker).unwrap();
    if let Some(provider) = provider {
        fs::write(root.path().join("external.py"), provider).unwrap();
    }
    let mut command = Command::new(env!("CARGO_BIN_EXE_skarmory"));
    command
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
        ]);
    if !grep {
        command.arg("--no-grep-verify");
    }
    let result = command.output().unwrap();
    let code = result.status.code().expect("skarmory exited normally");
    let report = serde_json::from_slice(&result.stdout).unwrap_or_else(|error| {
        panic!("{error}: {result:?}");
    });
    (code, report)
}

fn has_evidence(report: &Value, symbol_name: &str, kind: &str, certainty: &str) -> bool {
    report["dead_code_evidence"]["symbols"]
        .as_array()
        .unwrap()
        .iter()
        .any(|symbol| {
            symbol["qualified_name"] == symbol_name
                && symbol["evidence"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|item| item["kind"] == kind && item["certainty"] == certainty)
        })
}

#[test]
fn terminal_atexit_dispatch_preserves_the_fresh_shutdown_receiver() {
    for grep in [false, true] {
        let (code, report) = scan(WORKER, Some(PROVIDER), grep);
        assert_eq!(code, 0, "{report}");
        assert_eq!(report["coverage"]["status"], "complete", "{report}");
        assert!(
            has_evidence(&report, "worker.Local.accept", "direct_call", "certain"),
            "{report}"
        );
        assert!(
            has_evidence(
                &report,
                "worker.dispatch",
                "atexit_provider_registration",
                "possible"
            ),
            "{report}"
        );
        assert!(
            has_evidence(
                &report,
                "worker.Remote.accept",
                "atexit_provider_call",
                "possible"
            ),
            "{report}"
        );
        assert!(
            !has_evidence(&report, "worker.Remote.accept", "direct_call", "certain"),
            "{report}"
        );
        assert!(
            report["unused_functions"].as_array().unwrap().is_empty(),
            "{report}"
        );
    }

    let direct = WORKER.replace(
        "from external import register",
        "from atexit import register",
    );
    let (code, report) = scan(&direct, None, true);
    assert_eq!(code, 0, "{report}");
    assert!(
        has_evidence(
            &report,
            "worker.Remote.accept",
            "atexit_provider_call",
            "possible"
        ),
        "{report}"
    );
}

#[test]
fn terminal_atexit_dispatch_abstains_for_additional_shutdown_effects() {
    let later_mutation = format!("{WORKER}Remote.accept = Local.accept\n");
    let opaque_registration = WORKER.replace("dispatch(Local())", "register(dispatch, object())");
    let custom_finalizer = WORKER.replace(
        "class Remote:",
        "class Remote:\n    def __del__(self): print('closing')",
    );
    let other_initializer = format!(
        "{PROVIDER}def additional_callback(): print('other')\nregister(additional_callback)\n"
    );
    for (worker, provider) in [
        (&*later_mutation, PROVIDER),
        (&*opaque_registration, PROVIDER),
        (&*custom_finalizer, PROVIDER),
        (WORKER, &*other_initializer),
    ] {
        let (code, report) = scan(worker, Some(provider), true);
        assert_eq!(code, 2, "{report}");
        assert_eq!(report["coverage"]["status"], "incomplete", "{report}");
        assert!(
            !has_evidence(
                &report,
                "worker.Remote.accept",
                "atexit_provider_call",
                "possible"
            ),
            "{report}"
        );
    }
}

#[test]
fn terminal_atexit_dispatch_checks_the_binding_at_each_startup_call() {
    let startup = "def dispatch(receiver): return receiver.accept()\ndispatch(Local())";
    let rebound = WORKER.replace(startup, &format!("class dispatch: pass\n{startup}"));
    let early = WORKER.replace(
        startup,
        "class dispatch: pass\ndispatch(Local())\ndef dispatch(receiver): return receiver.accept()",
    );
    for grep in [false, true] {
        let (code, report) = scan(&rebound, Some(PROVIDER), grep);
        assert_eq!(code, 0, "{report}");
        assert!(
            has_evidence(&report, "worker.Local.accept", "direct_call", "certain"),
            "{report}"
        );
        assert!(
            has_evidence(
                &report,
                "worker.Remote.accept",
                "atexit_provider_call",
                "possible"
            ),
            "{report}"
        );

        let (code, report) = scan(&early, Some(PROVIDER), grep);
        assert_eq!(code, 2, "{report}");
        assert_eq!(report["coverage"]["status"], "incomplete", "{report}");
        assert!(
            !has_evidence(
                &report,
                "worker.Remote.accept",
                "atexit_provider_call",
                "possible"
            ),
            "{report}"
        );
    }
}
