use std::fs;

use serde_json::Value;
use skarmory_core::phase02::{Options, Profile, scan};

#[test]
fn semantic_uncertainty_preserves_findings_from_unaffected_files() {
    let project = tempfile::tempdir().unwrap();
    let package = project.path().join("lib");
    fs::create_dir_all(&package).unwrap();
    fs::write(package.join("__init__.py"), "").unwrap();
    fs::write(
        package.join("impl.py"),
        "EMPTY_URL = \"https://example.invalid/unused\"\n\"\"\n",
    )
    .unwrap();
    fs::write(package.join("exports.py"), "__all__ = [\"visible\"]\n").unwrap();

    let report = scan(
        project.path(),
        &Options {
            profile: Profile::SkylosPhase03,
            grep_verify: Some(false),
            ..Options::default()
        },
    )
    .unwrap();
    let report: Value = serde_json::from_str(&report.to_json().unwrap()).unwrap();

    assert_eq!(report["coverage"]["status"], "incomplete");
    assert!(
        report["coverage"]["issues"]
            .as_array()
            .unwrap()
            .iter()
            .any(|issue| {
                issue["kind"] == "unresolved_export" && issue["path"] == "lib/exports.py"
            })
    );
    assert!(
        report["unused_variables"]
            .as_array()
            .unwrap()
            .iter()
            .any(|finding| { finding["full_name"] == "lib.impl.EMPTY_URL" })
    );
}
