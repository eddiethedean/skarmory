//! Report the bounded Python statement-tail rule through the compatibility profile.

use std::path::Path;

use super::{AnalyzedFile, QualityFinding, preview_source};

pub(super) const RULE: &str = "SKY-UC001";

pub(super) fn findings<'a>(
    file: &'a AnalyzedFile,
    root: &'a Path,
) -> impl Iterator<Item = QualityFinding> + 'a {
    file.facts.unreachable_tails.iter().filter_map(|tail| {
        if file.facts.inline_ignores.iter().any(|entry| {
            entry.line == tail.at.line
                && (entry.rules.is_empty()
                    || entry
                        .rules
                        .iter()
                        .any(|rule| rule.eq_ignore_ascii_case(RULE)))
        }) {
            return None;
        }
        let path = root.join(&file.path);
        let after = tail.after.as_str();
        Some(QualityFinding {
            rule_id: RULE,
            kind: "quality",
            severity: "MEDIUM",
            finding_type: "unreachable",
            name: "unreachable".into(),
            simple_name: "unreachable".into(),
            value: after,
            threshold: 0,
            message: format!("Unreachable code: statement follows a {after}"),
            file: preview_source::display(&path),
            relative_file: Some(file.path.clone()),
            basename: path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            line: tail.at.line,
            col: tail.at.column - 1,
            change_status: None,
        })
    })
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::super::{Options, Profile, scan, workflow};
    use super::RULE;

    #[test]
    fn reports_decorated_statement_headers_and_respects_header_ignores() {
        let fixture = tempfile::tempdir().unwrap();
        let project = fixture.path();
        std::fs::write(
            project.join("app.py"),
            "def decorator(item):\n    return item\n\n\
             def function_tail():\n    return\n    @decorator\n    def inner():  # skylos: ignore[SKY-UC001]\n        pass\n\n\
             def async_tail():\n    return\n    @(\n        decorator\n    )\n    async def inner():\n        pass\n\n\
             def class_tail():\n    return\n    @decorator\n    class Inner:\n        pass\n\n\
             function_tail()\nasync_tail()\nclass_tail()\n",
        )
        .unwrap();
        let report = scan(
            project,
            &Options {
                profile: Profile::SkylosPhase03,
                enable_quality: Some(true),
                grep_verify: Some(false),
                ..Options::default()
            },
        )
        .unwrap();
        assert!(report.is_complete(), "{}", report.to_json().unwrap());
        let result: Vec<_> = report
            .quality
            .unwrap()
            .into_iter()
            .map(|item| (item.line, item.col))
            .collect();
        assert_eq!(result, [(15, 4), (21, 4)]);
    }

    #[test]
    fn reports_unreachable_statements_and_honors_the_exact_ignored_rule() {
        let fixture = tempfile::tempdir().unwrap();
        let project = fixture.path();
        std::fs::write(
            project.join("module.py"),
            "import json\n\ndef unused():\n    return 1\n\n\
             class UnusedClass:\n    pass\n\n\
             def used():\n    return 1\n    print('unreachable')\n\nused()\n",
        )
        .unwrap();
        let options = Options {
            profile: Profile::SkylosPhase03,
            confidence: Some(0),
            enable_quality: Some(true),
            grep_verify: Some(false),
            ..Options::default()
        };
        let read = |options: &Options| {
            let report = scan(project, options).unwrap();
            assert!(report.is_complete());
            serde_json::to_value(report).unwrap()
        };
        let active = read(&options);
        let [item] = active["quality"].as_array().unwrap().as_slice() else {
            panic!(
                "expected one statement-tail finding: {:?}",
                active["quality"]
            );
        };
        assert_eq!(item["rule_id"], RULE);
        assert_eq!(item["type"], "unreachable");
        assert_eq!(item["value"], "return");
        assert_eq!(item["line"], 11);
        assert_eq!(item["col"], 4);

        let cache = tempfile::tempdir().unwrap();
        let cached = Options {
            cache_dir: Some(cache.path().to_owned()),
            workers: 2,
            ..options.clone()
        };
        assert_eq!(read(&cached)["quality"], active["quality"]);
        assert_eq!(read(&cached)["quality"], active["quality"]);

        for rules in [
            vec!["SKY-U005".into()],
            vec!["SKY-U001".into(), "SKY-U005".into()],
        ] {
            let selected = workflow::run(
                project,
                &options,
                &workflow::Settings {
                    rules,
                    ..Default::default()
                },
            )
            .unwrap()
            .report;
            let selected = serde_json::to_value(selected).unwrap();
            assert_eq!(selected["quality"], json!([]));
        }
        let ordinary = read(&Options {
            enable_quality: Some(false),
            ..options.clone()
        });
        assert_eq!(ordinary["quality"], Value::Null);

        std::fs::write(
            project.join("pyproject.toml"),
            "[tool.skylos]\nignore = [\"SKY-UC001\"]\n",
        )
        .unwrap();
        let ignored = read(&cached);
        assert_eq!(ignored["quality"], json!([]));
        for field in ["unused_functions", "unused_classes", "unused_imports"] {
            assert_eq!(ignored[field], active[field]);
        }
    }
}
