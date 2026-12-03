use std::fs;
use std::process::Command;

use serde_json::Value;

const REPRESENTATION: &str = r#"
class Shape:
    def __repr__(self):
        return str(self.CORNERS)

class Hexagon(Shape):
    CORNERS = 6

class Triangle(Shape):
    CORNERS = 3
"#;

fn scan(source: &str) -> Value {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("scene.py"), source).unwrap();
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
    serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|error| panic!("invalid report: {error}: {output:?}"))
}

fn evidence(report: &Value, target: &str) -> Vec<Value> {
    report["dead_code_evidence"]["symbols"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["qualified_name"] == target)
        .map(|row| row["evidence"].as_array().unwrap().clone())
        .unwrap_or_default()
}

fn unused_variable(report: &Value, name: &str) -> bool {
    report["unused_variables"]
        .as_array()
        .unwrap()
        .iter()
        .any(|row| row["full_name"] == name)
}

#[test]
fn inherited_reads_and_stock_print_retain_fields_on_the_actual_receivers() {
    let inherited = scan(
        r#"
class Base:
    def value(self):
        return self.UNIT

class Active(Base):
    UNIT = 'metric'

class Neighbor(Base):
    UNIT = 'imperial'

print(Active().value())
"#,
    );
    assert_eq!(inherited["coverage"]["status"], "complete", "{inherited}");
    assert!(
        evidence(&inherited, "scene.Active.UNIT")
            .iter()
            .any(|event| event["kind"] == "class_attribute_read"),
        "{inherited}"
    );
    assert!(
        unused_variable(&inherited, "scene.Neighbor.UNIT"),
        "{inherited}"
    );

    let printed = scan(&format!("{REPRESENTATION}print(Hexagon())\n"));
    assert_eq!(printed["coverage"]["status"], "complete", "{printed}");
    assert!(
        evidence(&printed, "scene.Hexagon.CORNERS")
            .iter()
            .any(|event| event["kind"] == "class_attribute_read"),
        "{printed}"
    );
    assert!(
        evidence(&printed, "scene.Shape.__repr__")
            .iter()
            .any(|event| event["kind"] == "print_formatting" && event["certainty"] == "possible"),
        "{printed}"
    );
    assert!(
        unused_variable(&printed, "scene.Triangle.CORNERS"),
        "{printed}"
    );
}

#[test]
fn print_without_stock_options_or_after_a_raising_argument_cannot_prove_a_later_repr() {
    for call in [
        "print(Hexagon(), sep=42)\n",
        "print(Hexagon(), file=42)\n",
        "import builtins\ndef discard(*values): pass\nbuiltins.print = discard\nprint(Hexagon())\n",
    ] {
        let report = scan(&format!("{REPRESENTATION}{call}"));
        assert!(
            evidence(&report, "scene.Shape.__repr__").is_empty(),
            "{report}"
        );
        assert!(
            evidence(&report, "scene.Hexagon.CORNERS").is_empty(),
            "{report}"
        );
    }

    let report = scan(&format!(
        "{REPRESENTATION}\nclass First:\n    def __str__(self): raise ValueError('stop')\nprint(First(), Hexagon())\n"
    ));
    assert!(
        evidence(&report, "scene.Shape.__repr__")
            .iter()
            .all(|event| event["certainty"] != "certain"),
        "{report}"
    );
}
