use super::*;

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
    let options = Options {
        profile: Profile::SkylosPhase03,
        excludes: serde_json::from_str(&excludes).unwrap(),
        no_default_excludes: true,
        ..Options::default()
    };
    let config = config::load_for_scan(&root, &options, None).unwrap();
    let project = preview_source::discover_sources(
        &root,
        &[],
        FileEntry::None,
        Some(&config.selection),
        false,
        true,
    );
    let files: Vec<_> = project
        .files
        .iter()
        .filter(|file| {
            Path::new(&file.label)
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("py"))
        })
        .map(|file| &file.label)
        .collect();
    let receipt = serde_json::json!({
        "files": files,
        "exclusions": project.exclusions,
        "issues": project.issues,
    });
    std::fs::write(output, serde_json::to_vec(&receipt).unwrap()).unwrap();
}
