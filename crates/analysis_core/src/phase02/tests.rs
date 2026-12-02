use super::*;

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
