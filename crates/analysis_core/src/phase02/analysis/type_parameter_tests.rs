use super::*;
use skarmory_python::phase02::{PythonVersion, extract_phase03_for_version};

fn source(module: &str, text: &str) -> AnalyzedFile {
    AnalyzedFile {
        path: format!("{module}.py"),
        module: module.into(),
        is_package: false,
        fastapi_router_mode: FastapiRouterMode::Auto,
        facts: extract_phase03_for_version(text, PythonVersion::PY313).unwrap(),
    }
}

#[test]
fn forcing_an_alias_calls_its_factory_only_from_the_consumer() {
    let declaring = "def build():\n    return int\n\ntype Alias = build()\n";
    for (consumer, called) in [
        ("from sample import Alias\nprint(Alias.__value__)\n", true),
        (
            "from sample import Alias\ndef dormant():\n    print(Alias.__value__)\n",
            false,
        ),
    ] {
        let analysis = analyze_phase03(
            &[source("sample", declaring), source("consuming", consumer)],
            &[],
        );
        assert!(analysis.issues.is_empty(), "{:?}", analysis.issues);
        assert_eq!(
            analysis
                .evidence
                .iter()
                .any(|item| item.full_name == "sample.build" && item.kind == "direct_call"),
            called,
        );
        assert_eq!(
            analysis
                .findings
                .iter()
                .any(|item| item.full_name == "sample.build"),
            !called,
        );
    }
}

#[test]
fn unresolved_alias_evaluation_reports_coverage_at_the_runtime_read() {
    let analysis = analyze_phase03(
        &[
            source(
                "sample",
                "from external import dynamic\ntype Alias = dynamic()\n",
            ),
            source(
                "consuming",
                "from sample import Alias\nprint(Alias.__value__)\n",
            ),
        ],
        &[],
    );
    assert!(
        analysis.issues.iter().any(|issue| {
            issue.kind == "unresolved_type_metadata" && issue.path == "consuming.py"
        }),
        "{:?}",
        analysis.issues
    );
}

#[test]
fn a_cross_module_bound_read_sees_the_completed_declaration_module() {
    let analysis = analyze_phase03(
        &[
            source(
                "sample",
                "from pathlib import Path as Bound\nclass C[T: Bound]:\n    pass\nfrom datetime import date as Bound\n",
            ),
            source(
                "consuming",
                "from sample import C\nprint(C.__type_params__[0].__bound__)\n",
            ),
        ],
        &[],
    );
    assert!(analysis.issues.is_empty(), "{:?}", analysis.issues);
    assert!(analysis.read_imports.contains("datetime.date"));
    assert!(!analysis.read_imports.contains("pathlib.Path"));
}

#[test]
fn passive_local_generic_subscriptions_resolve_their_base() {
    let analysis = analyze_phase03(
        &[source(
            "sample",
            "class Base[T]:\n    pass\n\nclass Child[T](Base[T]):\n    pass\n",
        )],
        &[],
    );
    assert!(analysis.issues.is_empty(), "{:?}", analysis.issues);
    assert!(
        analysis
            .evidence
            .iter()
            .any(|item| item.full_name == "sample.Base" && item.kind == "base_class")
    );
}

#[test]
fn a_custom_generic_subscription_still_requires_a_hook_model() {
    let analysis = analyze_phase03(
        &[source(
            "sample",
            "class Base[T]:\n    def __class_getitem__(cls, key):\n        return cls\n\nclass Child[T](Base[T]):\n    pass\n",
        )],
        &[],
    );
    assert!(
        analysis
            .issues
            .iter()
            .any(|issue| issue.kind == "unresolved_subscript")
    );
    assert!(
        !analysis
            .evidence
            .iter()
            .any(|item| { item.full_name == "sample.Base" && item.kind == "base_class" })
    );
}

#[test]
fn invalid_annotation_scope_syntax_is_rejected_during_extraction() {
    for text in [
        "class C[T = int, U]:\n    pass\n",
        "def f[T = int, U]():\n    pass\n",
        "type Alias[T = int, U] = tuple[T, U]\n",
        "type Alias = (x := int)\n",
        "class C[T: (x := int)]:\n    pass\n",
        "type Alias = (lambda x=(y := int): x)\n",
    ] {
        let error = extract_phase03_for_version(text, PythonVersion::PY313).unwrap_err();
        assert_eq!(error.kind, "parse_error", "{text}: {error:?}");
    }
}

#[test]
fn quoted_bounds_and_defaults_use_the_declaring_type_scope() {
    let source = "from model import Boundary, Fallback, T\n\
                  class Holder[T: \"Boundary\" = \"Fallback\"]:\n    field: T\n";
    let file = AnalyzedFile {
        path: "sample.py".into(),
        module: "sample".into(),
        is_package: false,
        fastapi_router_mode: FastapiRouterMode::Auto,
        facts: extract_phase03_for_version(source, PythonVersion::PY313).unwrap(),
    };
    let analysis = analyze_phase03(&[file], &[]);
    assert!(analysis.issues.is_empty(), "{:?}", analysis.issues);
    assert_eq!(
        analysis.read_imports,
        BTreeSet::from(["model.Boundary".into(), "model.Fallback".into()])
    );
}

#[test]
#[ignore = "invoked by the pinned Phase 0.3 type parameter conformance adapter"]
fn pinned_type_parameter_import_reads() {
    let input = PathBuf::from(std::env::var_os("SKARMORY_TYPE_PARAMETER_INPUT").unwrap());
    let output = PathBuf::from(std::env::var_os("SKARMORY_TYPE_PARAMETER_OUTPUT").unwrap());
    let source = std::fs::read_to_string(input).unwrap();
    let mode = std::env::var("SKARMORY_TYPE_PARAMETER_MODE").unwrap();
    let target = match mode.as_str() {
        "source-312" | "injected-default-312" => PythonVersion::PY312,
        "source-default-313" => PythonVersion::PY313,
        _ => panic!("unrecognized type-parameter replay mode: {mode}"),
    };
    assert_eq!(
        skarmory_python::phase02::extract(&source).unwrap_err().kind,
        "unsupported_syntax_version"
    );
    if mode == "source-default-313" {
        assert_eq!(
            extract_phase03_for_version(&source, PythonVersion::PY312)
                .unwrap_err()
                .kind,
            "unsupported_syntax_version"
        );
    }
    let mut file = AnalyzedFile {
        path: "sample.py".into(),
        module: "sample".into(),
        is_package: false,
        fastapi_router_mode: FastapiRouterMode::Auto,
        facts: extract_phase03_for_version(&source, target).unwrap(),
    };
    let mut original_reads = None;
    if mode == "injected-default-312" {
        original_reads = Some(analyze_phase03(std::slice::from_ref(&file), &[]).read_imports);
        let default = std::env::var("SKARMORY_TYPE_PARAMETER_DEFAULT").unwrap();
        assert!(skarmory_python::simple_name(&default));
        let [
            Statement {
                kind: StatementKind::Import(import),
                ..
            },
            Statement {
                kind: StatementKind::Define(definition),
                ..
            },
        ] = file.facts.body.as_mut_slice()
        else {
            panic!("the injected default fixture no longer has one import and one class");
        };
        assert_eq!(import.local.text, default);
        assert_eq!(definition.kind, DefinitionKind::Class);
        let [parameter] = definition.type_parameters.as_mut_slice() else {
            panic!("expected one type parameter");
        };
        assert!(parameter.default.is_none());
        // Replay the original 3.12 AST insertion as an equivalent lowered
        // Name, after extracting the original source at the 3.12 target.
        parameter.default = Some(Expression {
            at: parameter.name.at,
            kind: ExpressionKind::Name(default),
        });
    }
    let analysis = analyze_phase03(&[file], &[]);
    if let Some(before) = &original_reads {
        assert_eq!(analysis.read_imports.len(), before.len() + 1);
        assert!(before.is_subset(&analysis.read_imports));
    }
    let parameters: BTreeSet<_> = analysis
        .definitions
        .values()
        .filter(|definition| definition.kind == "type_parameter")
        .map(|definition| &definition.name)
        .collect();
    assert!(!parameters.is_empty());
    std::fs::write(
        output,
        serde_json::to_vec(&serde_json::json!({
            "mode": mode,
            "read_imports": analysis.read_imports,
            "original_reads": original_reads,
            "type_parameters": parameters,
            "issues": analysis.issues,
        }))
        .unwrap(),
    )
    .unwrap();
}
