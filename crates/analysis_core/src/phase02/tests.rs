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
