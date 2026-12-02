use super::*;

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
    let project = preview_source::discover_extensions(&root, &config.selection, &extensions);
    let files: Vec<_> = project.files.iter().map(|file| &file.label).collect();
    let receipt = serde_json::json!({
        "files": files,
        "exclusions": project.exclusions,
        "issues": project.issues,
    });
    std::fs::write(output, serde_json::to_vec(&receipt).unwrap()).unwrap();
}
