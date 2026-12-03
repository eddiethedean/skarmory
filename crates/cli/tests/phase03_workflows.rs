use std::fs;
use std::path::Path;
use std::process::Command;

use serde_json::{Value, json};

fn git(root: &Path, args: &[&str]) {
    let result = Command::new("git")
        .current_dir(root)
        .args(args)
        .output()
        .unwrap();
    assert!(result.status.success(), "git {args:?}: {result:?}");
}

fn project(files: &[(&str, &str)]) -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    git(root.path(), &["init", "-q"]);
    git(root.path(), &["config", "user.name", "Fixture"]);
    git(
        root.path(),
        &["config", "user.email", "fixture@example.com"],
    );
    git(root.path(), &["config", "commit.gpgsign", "false"]);
    git(root.path(), &["config", "core.autocrlf", "false"]);
    for (file, source) in files {
        let path = root.path().join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, source).unwrap();
    }
    commit(root.path());
    root
}

fn commit(root: &Path) {
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "Fixture"]);
}

fn scan(root: &Path, args: &[&str], code: i32) -> Value {
    scan_with_grep(root, args, code, false)
}

fn scan_with_grep(root: &Path, args: &[&str], code: i32, grep_verify: bool) -> Value {
    let mut command = Command::new(env!("CARGO_BIN_EXE_skarmory"));
    command
        .current_dir(root)
        .env_remove("SKYLOS_CONFIG_FILE")
        .env_remove("SKYLOS_POLICY_BASE")
        .env_remove("SKYLOS_SYNCED_POLICY_FILE")
        .args([".", "--profile", "skylos-0.3"]);
    if !grep_verify {
        command.arg("--no-grep-verify");
    }
    let result = command.args(args).output().unwrap();
    assert_eq!(
        result.status.code(),
        Some(code),
        "{args:?}: {:?}\n{}",
        result,
        String::from_utf8_lossy(&result.stdout)
    );
    if result.stdout.is_empty() {
        return Value::Null;
    }
    serde_json::from_slice(&result.stdout).unwrap()
}

fn items<'a>(report: &'a Value, section: &str) -> &'a [Value] {
    report[section].as_array().unwrap()
}

fn names<'a>(report: &'a Value, section: &str) -> Vec<&'a str> {
    items(report, section)
        .iter()
        .map(|item| item["name"].as_str().unwrap())
        .collect()
}

#[test]
fn rendered_api_evidence_names_its_documentation_source() {
    let root = project(&[
        (
            "pyproject.toml",
            "[project]\nname = \"lib\"\nversion = \"1\"\n",
        ),
        ("lib/__init__.py", ""),
        (
            "lib/api.py",
            "def surface_api():\n    return 1\n\ndef neighbor_api():\n    return 2\n\nCATALOG_URL = 'catalog'\nOTHER_URL = 'other'\n",
        ),
        ("docs/api.md", "See {func}`lib.api.surface_api`.\n"),
        ("docs/catalog.rst", ".. autodata:: lib.api.CATALOG_URL\n"),
        (
            "CHANGELOG.md",
            "Historical reference: {func}`lib.api.neighbor_api`.\n",
        ),
    ]);
    let report = scan(
        root.path(),
        &["--json", "--confidence", "0", "--workers", "1"],
        0,
    );
    assert_eq!(report["coverage"]["status"], "complete", "{report}");

    let symbols = report["dead_code_evidence"]["symbols"].as_array().unwrap();
    let surface = symbols
        .iter()
        .find(|row| row["qualified_name"] == "lib.api.surface_api")
        .unwrap();
    assert_eq!(surface["documentation_sources"], json!(["docs/api.md"]));
    assert!(items(surface, "evidence").contains(&json!({
        "kind": "api_docs_reference",
        "certainty": "possible"
    })));
    let catalog = symbols
        .iter()
        .find(|row| row["qualified_name"] == "lib.api.CATALOG_URL")
        .unwrap();
    assert_eq!(catalog["file"], "lib/api.py");
    assert_eq!(
        catalog["documentation_sources"],
        json!(["docs/catalog.rst"])
    );
    assert!(items(catalog, "evidence").contains(&json!({
        "kind": "api_docs_reference",
        "certainty": "possible"
    })));
    assert_eq!(names(&report, "unused_variables"), ["OTHER_URL"]);
    assert!(
        items(&report, "unused_functions")
            .iter()
            .any(|row| row["full_name"] == "lib.api.neighbor_api")
    );

    let cache = tempfile::tempdir().unwrap();
    let cache_path = cache.path().to_str().unwrap();
    let cached_args = [
        "--json",
        "--confidence",
        "0",
        "--workers",
        "4",
        "--cache-dir",
        cache_path,
    ];
    for _ in 0..2 {
        let cached = scan(root.path(), &cached_args, 0);
        for field in [
            "coverage",
            "dead_code_evidence",
            "unused_functions",
            "unused_variables",
        ] {
            assert_eq!(cached[field], report[field], "{field}: {cached}");
        }
    }
}

#[test]
fn a_named_initializer_reads_imports_bound_after_its_functions() {
    let module = "def tensor():\n    return arrays.zeros(1)\n\ndef encode():\n    return json.dumps(1)\n\nif __name__ == '__main__':\n    pass\nelse:\n    import torch as arrays\n\nimport json\nimport os\n\ntensor()\nencode()\n";
    let root = project(&[("payload.py", module), ("launch.py", "import payload\n")]);
    let flags = ["--confidence", "0", "--no-trace", "--no-coverage"];
    for grep in [false, true] {
        let report = scan_with_grep(root.path(), &flags, 0, grep);
        assert_eq!(report["coverage"]["status"], "complete", "{report}");
        let imports = items(&report, "unused_imports");
        assert_eq!(
            imports
                .iter()
                .map(|row| row["simple_name"].as_str().unwrap())
                .collect::<Vec<_>>(),
            ["os"],
            "{report}"
        );
    }

    let launch = root.path().join("launch.py");
    for source in [
        "pass\n",
        "import torch\ntorch.set_default_device('meta')\nimport payload\n",
    ] {
        fs::write(&launch, source).unwrap();
        let report = scan(root.path(), &flags, 2);
        assert_eq!(report["coverage"]["status"], "incomplete", "{report}");
    }
    fs::write(&launch, "import payload\n").unwrap();
    fs::write(
        root.path().join("torch.py"),
        "def zeros(size): return size\n",
    )
    .unwrap();
    let report = scan(root.path(), &flags, 2);
    assert_eq!(report["coverage"]["status"], "incomplete", "{report}");

    // PyTorch imports torchgen unconditionally and imports dill when its
    // lookup finds a provider. Either shadow can break initialization.
    for (provider, launcher) in [
        ("torchgen.py", "import torchgen\n"),
        ("dill.py", "import dill\n"),
    ] {
        let shadow = project(&[(provider, module), ("launch.py", launcher)]);
        let report = scan(shadow.path(), &flags, 2);
        assert_eq!(report["coverage"]["status"], "incomplete", "{report}");
    }
}

#[test]
fn stable_weakref_referents_keep_possible_execution_and_coverage_separate() {
    let app = "class App:\n    def make_shell_context(self):\n        def render(): return {}\n        return render()\napp = App()\n";
    let commands = concat!(
        "from app import app\nfrom weakref import proxy\n",
        "def other_shell_context(self): return {'provider': 'other'}\n",
        "class Other:\n    make_shell_context = other_shell_context\n",
        "class Unrelated:\n    def make_shell_context(self): return None\n",
        "other = Other()\n",
        "current_app = proxy(app if __debug__ else other)\n",
        "RESULT = current_app.make_shell_context()\n",
    );
    let root = project(&[("app.py", app), ("commands.py", commands)]);
    let args = ["--json", "--confidence", "0", "--workers", "1"];
    let report = scan(root.path(), &args, 0);
    let evidence = |report: &Value, target, kind, certainty| {
        items(&report["dead_code_evidence"], "symbols")
            .iter()
            .any(|row| {
                row["qualified_name"] == target
                    && items(row, "evidence")
                        .contains(&json!({"kind": kind, "certainty": certainty}))
            })
    };
    let selected = "app.App.make_shell_context";
    let alternate = "commands.other_shell_context";
    let unrelated = "commands.Unrelated.make_shell_context";
    for target in [selected, alternate] {
        assert!(
            evidence(&report, target, "source_proxy_method", "possible"),
            "{report}"
        );
        assert!(
            !evidence(&report, target, "direct_call", "certain"),
            "{report}"
        );
    }
    assert!(
        !evidence(&report, unrelated, "source_proxy_method", "possible"),
        "{report}"
    );
    assert!(
        evidence(
            &report,
            "app.App.make_shell_context.render",
            "direct_call",
            "possible",
        ),
        "{report}"
    );

    let cache = tempfile::tempdir().unwrap();
    let cached_args = [
        "--json",
        "--confidence",
        "0",
        "--workers",
        "2",
        "--cache-dir",
        cache.path().to_str().unwrap(),
    ];
    for hits in [0, 2] {
        let mut cached = scan(root.path(), &cached_args, 0);
        assert_eq!(cached["cache"]["hits"], hits);
        cached.as_object_mut().unwrap().remove("cache");
        assert_eq!(cached, report);
    }

    let path = root.path().join("commands.py");
    let definition = "current_app = proxy(app if __debug__ else other)";
    for (replacement, called, inactive) in [
        ("current_app = proxy(app)", selected, alternate),
        ("current_app = proxy(other)", alternate, selected),
    ] {
        fs::write(&path, commands.replace(definition, replacement)).unwrap();
        let known = scan(root.path(), &args, 0);
        assert!(
            evidence(&known, called, "direct_call", "certain"),
            "{known}"
        );
        for target in [called, inactive] {
            assert!(
                !evidence(&known, target, "source_proxy_method", "possible"),
                "{known}"
            );
        }
        assert!(
            !evidence(&known, inactive, "direct_call", "certain"),
            "{known}"
        );
    }

    for replacement in [
        "current_app = proxy(Other())",
        "current_app = proxy(app, other_shell_context)",
        "current_app = proxy(other)\nother = None",
        "current_app = proxy(other)\nOther.make_shell_context = None",
    ] {
        fs::write(&path, commands.replace(definition, replacement)).unwrap();
        let invalid = scan(root.path(), &args, 2);
        for target in [selected, alternate] {
            assert!(
                !evidence(&invalid, target, "source_proxy_method", "possible"),
                "{invalid}"
            );
        }
    }

    fs::write(&path, commands).unwrap();
    fs::write(
        root.path().join("weakref.py"),
        "def proxy(value): return None\n",
    )
    .unwrap();
    let shadowed = scan(root.path(), &["--exclude", "weakref.py"], 2);
    assert!(
        !evidence(&shadowed, selected, "source_proxy_method", "possible"),
        "{shadowed}"
    );
}

#[test]
fn a_fresh_module_proxy_and_a_module_parameter_read_the_selected_fields() {
    let settings = "LIMIT = 5\nQUOTA = 7\nUNUSED = 11\n";
    let unrelated = "LIMIT = 50\nQUOTA = 70\n";
    let consumer = concat!(
        "import config as selected\n",
        "def size(module): return module.LIMIT\n",
        "class Proxy:\n",
        "    def __getattr__(self, name): return getattr(selected, name)\n",
        "    def quota(self): return self.QUOTA\n",
        "result = (size(selected), Proxy().quota())\n",
    );
    let root = project(&[
        ("config.py", settings),
        ("unrelated.py", unrelated),
        ("consumer.py", consumer),
    ]);
    let report = scan(root.path(), &["--confidence", "0"], 0);
    let symbols = items(&report["dead_code_evidence"], "symbols");
    for target in ["config.LIMIT", "config.QUOTA"] {
        assert!(
            symbols.iter().any(|row| row["qualified_name"] == target
                && items(row, "evidence")
                    .contains(&json!({"kind": "module_attribute_read", "certainty": "possible"}))),
            "{report}"
        );
    }
    assert!(
        items(&report, "unused_variables")
            .iter()
            .any(|row| row["full_name"] == "config.UNUSED"),
        "{report}"
    );
    for target in ["unrelated.LIMIT", "unrelated.QUOTA"] {
        assert!(
            items(&report, "unused_variables")
                .iter()
                .any(|row| row["full_name"] == target),
            "{report}"
        );
    }

    let path = root.path().join("consumer.py");
    for source in [
        format!("{consumer}unbounded = Proxy()\n"),
        consumer.replace("def size", "def getattr(obj, name): return 1\ndef size"),
        consumer.replace("self.QUOTA", "self.MISSING"),
    ] {
        fs::write(&path, source).unwrap();
        let unresolved = scan(root.path(), &["--confidence", "0"], 2);
        assert!(
            items(&unresolved["coverage"], "issues")
                .iter()
                .any(|issue| issue["kind"] == "unresolved_descriptor"),
            "{unresolved}"
        );
    }
}

#[test]
fn a_metaclass_can_store_the_original_namespace_before_class_allocation() {
    let worker = r"
from external import register
class Registry(type):
    def __new__(mcls, name, bases, namespace):
        register(namespace)
        return super().__new__(mcls, name, bases, namespace)
class PacketWorker(metaclass=Registry):
    def advance_phase(self):
        def prepare(): return 9
        prepare()
        return self.finish_phase()
    def finish_phase(self): return self.advance_phase()
worker = PacketWorker()
";
    let root = project(&[
        ("worker.py", worker),
        (
            "external.py",
            "records = []\ndef register(value): records.append(value)\n\
             def unrelated(): return __debug__\n",
        ),
    ]);
    let flags = ["--confidence", "0", "--no-trace", "--no-coverage"];
    for grep in [false, true] {
        let report = scan_with_grep(root.path(), &flags, 0, grep);
        assert_eq!(report["coverage"]["status"], "complete", "{report}");
        assert_eq!(
            names(&report, "unused_functions"),
            ["unrelated"],
            "{report}"
        );
        let symbols = items(&report["dead_code_evidence"], "symbols");
        for method in ["advance_phase", "finish_phase"] {
            let qualified = format!("worker.PacketWorker.{method}");
            let entry = symbols
                .iter()
                .find(|row| row["qualified_name"] == qualified)
                .unwrap();
            let evidence = items(entry, "evidence");
            assert!(
                evidence
                    .iter()
                    .any(|event| event["kind"] == "registry_namespace_binding"),
                "{report}"
            );
            assert!(
                evidence
                    .iter()
                    .all(|event| event["certainty"] == "possible"),
                "{report}"
            );
        }
        let helper = symbols
            .iter()
            .find(|row| row["qualified_name"] == "worker.PacketWorker.advance_phase.prepare")
            .unwrap();
        assert!(
            items(helper, "evidence")
                .iter()
                .any(|event| event["kind"] == "direct_call" && event["certainty"] == "possible"),
            "{report}"
        );
    }

    for altered in [
        worker
            .replace("bases, namespace)", "bases, register)")
            .replace("register(namespace)", "register(register)"),
        worker.replace(
            "mcls, name, bases, namespace)\nclass",
            "mcls, name, bases, {})\nclass",
        ),
    ] {
        fs::write(root.path().join("worker.py"), altered).unwrap();
        let report = scan(root.path(), &flags, 2);
        assert!(
            items(&report["coverage"], "issues")
                .iter()
                .any(|issue| issue["kind"] == "unresolved_metaclass"),
            "{report}"
        );
    }

    fs::write(root.path().join("worker.py"), worker).unwrap();
    fs::write(
        root.path().join("external.py"),
        "records = []\ndef register(value): return value\n",
    )
    .unwrap();
    let report = scan(root.path(), &flags, 2);
    assert!(
        items(&report["coverage"], "issues")
            .iter()
            .any(|issue| issue["kind"] == "unresolved_metaclass"),
        "{report}"
    );
}

#[test]
fn typing_override_keeps_inherited_parameters_without_rooting_the_method() {
    let program = concat!(
        "from typing_extensions import override as local_override\n",
        "import typing_extensions as hints\n",
        "class Base:\n    def render(self, value, context): return value + context\n",
        "class Child(Base):\n    @local_override\n",
        "    def render(self, value, declared): return value\n",
        "class OtherChild(Base):\n    @hints.override\n",
        "    def render(self, value, qualified): return value\n",
        "class PlainChild(Base):\n    def render(self, value, plain): return value\n",
        "@local_override\ndef unrelated(value, extra): return value\n",
    );
    let root = project(&[("app.py", program)]);
    let report = scan(root.path(), &["--confidence", "0"], 0);
    assert_eq!(report["coverage"]["status"], "complete", "{report}");
    let mut unused = names(&report, "unused_parameters");
    unused.sort_unstable();
    assert_eq!(unused, ["extra", "plain"], "{report}");
    assert!(
        items(&report, "suppressed").iter().any(|item| {
            item["full_name"] == "app.Child.render"
                && item["reason"] == "covered by the unused class finding"
        }),
        "{report}"
    );

    fs::write(
        root.path().join("app.py"),
        program.replace("@hints.override", "@hints.override()"),
    )
    .unwrap();
    let report = scan(root.path(), &["--confidence", "0"], 2);
    assert!(
        items(&report["coverage"], "issues")
            .iter()
            .any(|item| { item["kind"] == "unresolved_decorator" }),
        "{report}"
    );
}

#[test]
fn scalar_instance_fields_and_terminal_arguments_keep_bindings_separate() {
    let client = concat!(
        "from app.settings import TIMEOUT\n",
        "class Policy:\n    def __init__(self): self.RETRIES = 5\n",
        "    def limit(self): return self.RETRIES\n",
        "def run(policy): return policy.RETRIES + TIMEOUT + policy.limit()\n",
        "print(run(Policy()))\n",
    );
    let application = concat!(
        "from app import env\n",
        "def speed(value): return value.SPEED\n",
        "def later(): return 1\n",
        "print(env.DEBUG_MODE, speed(object()), later())\n",
    );
    let root = project(&[
        ("app/__init__.py", ""),
        ("app/settings.py", "RETRIES = 3\nTIMEOUT = 10\n"),
        ("app/env.py", "DEBUG_MODE = True\n"),
        ("app/client.py", client),
        ("app/application.py", application),
    ]);
    let report = scan(root.path(), &["--confidence", "0"], 0);
    assert_eq!(report["coverage"]["status"], "complete", "{report}");
    assert_eq!(names(&report, "unused_variables"), ["RETRIES"], "{report}");
    assert_eq!(names(&report, "unused_functions"), ["later"], "{report}");
    assert!(
        items(&report["dead_code_evidence"], "symbols")
            .iter()
            .any(|item| {
                item["qualified_name"] == "app.client.Policy.limit"
                    && items(item, "evidence")
                        .iter()
                        .any(|edge| edge["kind"] == "direct_call")
            }),
        "{report}"
    );

    let import = "from app.settings import TIMEOUT\n";
    fs::write(
        root.path().join("app/client.py"),
        format!("{}{import}", client.strip_prefix(import).unwrap()),
    )
    .unwrap();
    let late_import = scan(root.path(), &["--confidence", "0"], 2);
    assert_eq!(
        late_import["coverage"]["status"], "incomplete",
        "{late_import}"
    );

    fs::write(
        root.path().join("app/client.py"),
        client.replace(
            "print(run(Policy()))",
            "def execute(): return run(Alias())\nprint(execute())\nAlias = Policy",
        ),
    )
    .unwrap();
    let late_constructor = scan(root.path(), &["--confidence", "0"], 2);
    assert_eq!(
        late_constructor["coverage"]["status"], "incomplete",
        "{late_constructor}"
    );

    fs::write(
        root.path().join("app/client.py"),
        client.replace(
            "    def limit",
            "    def __getattribute__(self, name): return 0\n    def limit",
        ),
    )
    .unwrap();
    let report = scan(root.path(), &["--confidence", "0"], 2);
    assert_eq!(report["coverage"]["status"], "incomplete", "{report}");
}

const COG_DOCUMENT: &str = concat!(
    "Settings\n========\n\n",
    ".. [[[cog\n",
    "    from snippets_doc import render_table\n",
    "    render_table(cog)\n",
    ".. ]]]\n",
    ".. [[[end]]]\n",
);

const COG_RENDERER: &str = concat!(
    "def render_table(cog):\n    cog.out('table')\n",
    "def unused_snippet(cog):\n    cog.out('never')\n",
);

#[test]
fn ordinary_rst_files_do_not_consume_the_cog_configuration_budget() {
    let root = project(&[
        ("app.py", "def abandoned(): return 1\n"),
        ("docs/index.rst", COG_DOCUMENT),
        ("docs/snippets_doc.py", COG_RENDERER),
    ]);
    let docs = root.path().join("docs");
    let ordinary = "Generated records have an identifier and a status.\n".repeat(22_000);
    fs::write(
        docs.join("reference.rst"),
        format!("{ordinary}\nThe example mentions .. [[[cog inline.\n"),
    )
    .unwrap();
    for index in 0..260 {
        fs::write(docs.join(format!("api-{index}.rst")), "Generated page.\n").unwrap();
    }

    let report = scan_with_grep(root.path(), &["--confidence", "0"], 0, true);
    assert_eq!(report["coverage"]["status"], "complete", "{report}");
    let mut unused = names(&report, "unused_functions");
    unused.sort_unstable();
    assert_eq!(unused, ["abandoned", "unused_snippet"], "{report}");
    assert!(
        items(&report, "grep_verification_evidence")
            .iter()
            .any(|row| row["kind"] == "cog_block" && row["path"] == "docs/index.rst"),
        "{report}"
    );

    fs::write(
        docs.join("reference.rst"),
        format!("{ordinary}\n{COG_DOCUMENT}"),
    )
    .unwrap();
    let report = scan_with_grep(root.path(), &["--confidence", "0"], 2, true);
    assert!(
        items(&report["coverage"], "issues").iter().any(|row| {
            row["kind"] == "grep_verification_limit" && row["path"] == "docs/reference.rst"
        }),
        "{report}"
    );
}

#[test]
fn pytest_declarations_and_cog_calls_keep_their_own_evidence() {
    let root = project(&[
        ("pyproject.toml", "[project]\nname = 'fx'\nversion = '0'\n"),
        ("fx/__init__.py", ""),
        (
            "fx/plugin.py",
            "import pytest\ndef _install(): return 1\n\
             def pytest_configure(config): _install()\n\
             def helper_nobody_calls(): return 2\n",
        ),
        (
            "fx/plain.py",
            "def _install_plain(): return 1\n\
             def pytest_configure(config): _install_plain()\n",
        ),
        ("docs/index.rst", COG_DOCUMENT),
        ("docs/snippets_doc.py", COG_RENDERER),
    ]);
    let report = scan_with_grep(root.path(), &["--confidence", "0"], 0, true);
    assert_eq!(report["coverage"]["status"], "complete", "{report}");
    let mut unused = names(&report, "unused_functions");
    unused.sort_unstable();
    assert_eq!(
        unused,
        ["_install_plain", "helper_nobody_calls", "unused_snippet"],
        "{report}"
    );
    assert!(
        items(&report, "grep_verification_evidence")
            .iter()
            .any(|row| {
                row["kind"] == "cog_block"
                    && row["certainty"] == "possible"
                    && row["definition_path"] == "docs/snippets_doc.py"
                    && row["path"] == "docs/index.rst"
                    && row["line"] == 6
            }),
        "{report}"
    );
    assert!(
        items(&report, "whitelisted").iter().any(|row| {
            row["full_name"] == "fx.plain.pytest_configure"
                && row["reason"] == "pytest_hook_declaration"
        }),
        "{report}"
    );

    let report = scan(root.path(), &["--confidence", "0"], 0);
    assert!(
        names(&report, "unused_functions").contains(&"render_table"),
        "{report}"
    );
    assert!(
        !names(&report, "unused_functions").contains(&"_install"),
        "{report}"
    );
}

#[test]
fn cog_does_not_resolve_prior_import_providers_to_siblings() {
    for module in [
        "sys",
        "io",
        "cog",
        "cogapp",
        "argparse",
        "traceback",
        "pathlib",
    ] {
        let document = COG_DOCUMENT.replace("snippets_doc", module);
        let helper = format!("docs/{module}.py");
        let root = project(&[("docs/index.rst", &document), (&helper, COG_RENDERER)]);
        let report = scan_with_grep(root.path(), &["--confidence", "0"], 2, true);
        assert_eq!(report["coverage"]["status"], "incomplete", "{report}");
        assert!(
            items(&report["coverage"], "issues").iter().any(|row| {
                row["path"] == "docs/index.rst" && row["kind"] == "unresolved_cog_call"
            }),
            "{report}"
        );
    }
}

#[test]
fn an_excluded_pytest_shadow_does_not_retain_plugin_hooks() {
    let root = project(&[
        ("pytest.py", "local = True\n"),
        (
            "plugin.py",
            "import pytest\ndef _install(): return 1\ndef pytest_configure(config): _install()\n",
        ),
    ]);
    let report = scan(
        root.path(),
        &["--confidence", "0", "--exclude", "pytest.py"],
        0,
    );
    assert_eq!(report["coverage"]["status"], "complete", "{report}");
    assert_eq!(
        names(&report, "unused_functions"),
        ["pytest_configure"],
        "{report}"
    );
    assert_eq!(names(&report, "unused_imports"), ["pytest"], "{report}");
    assert!(
        items(&report, "dead_code_abstentions").iter().any(|row| {
            row["name"] == "_install" && row["kind"] == "partial_scope_function_reachability"
        }),
        "{report}"
    );
}

#[test]
fn cog_coverage_distinguishes_source_calls_and_module_shadows() {
    let root = project(&[
        ("docs/__init__.py", ""),
        ("docs/index.rst", COG_DOCUMENT),
        ("docs/snippets_doc.py", COG_RENDERER),
        (
            "app.py",
            "from docs.snippets_doc import render_table\nrender_table(input())\n",
        ),
    ]);
    let report = scan_with_grep(root.path(), &["--confidence", "0"], 2, true);
    assert!(
        items(&report["coverage"], "issues").iter().any(|row| {
            row["path"] == "docs/snippets_doc.py" && row["kind"] == "unresolved_call"
        }),
        "{report}"
    );

    let root = project(&[
        ("docs/index.rst", COG_DOCUMENT),
        ("docs/snippets_doc.py", COG_RENDERER),
        ("snippets_doc.py", COG_RENDERER),
    ]);
    let report = scan_with_grep(root.path(), &["--confidence", "0"], 2, true);
    assert!(
        items(&report["coverage"], "issues")
            .iter()
            .any(|row| row["kind"] == "unresolved_cog_import"),
        "{report}"
    );

    let root = project(&[
        (
            "docs/index.rst",
            ".. [[[cog\n    from snippets_doc import render_table\n    render_table(cog)\n.. ]]]\n",
        ),
        ("docs/snippets_doc.py", COG_RENDERER),
    ]);
    let report = scan_with_grep(root.path(), &["--confidence", "0"], 2, true);
    assert!(
        items(&report["coverage"], "issues")
            .iter()
            .any(|row| row["kind"] == "unresolved_cog_block"),
        "{report}"
    );
}

const TERMINAL_LITERAL_LOOKUP: &str = concat!(
    "import importlib as loader\n",
    "def evaluate(info):\n",
    "    target = loader.import_module('data.providers')\n",
    "    return getattr(target, 'numbers').sqrt(9), info['unused']\n",
    "evaluate({'other': 'value'})\n",
);

#[test]
fn literal_module_lookup_reads_the_sqrt_provider_before_the_missing_key() {
    let root = project(&[
        ("data/__init__.py", ""),
        (
            "data/providers.py",
            "import math as numbers\nimport os as unused\n",
        ),
        ("app.py", TERMINAL_LITERAL_LOOKUP),
    ]);
    let report = scan_with_grep(root.path(), &["--confidence", "0"], 0, true);
    assert_eq!(report["coverage"]["status"], "complete", "{report}");
    assert_eq!(names(&report, "unused_imports"), ["os"], "{report}");
    assert!(
        !names(&report, "unused_functions").contains(&"evaluate"),
        "{report}"
    );

    let report = scan(root.path(), &["--confidence", "0"], 2);
    assert_eq!(report["coverage"]["status"], "incomplete", "{report}");
}

#[test]
fn literal_module_lookup_rejects_unproved_operands_and_import_initializers() {
    for (source, init, provider) in [
        (
            TERMINAL_LITERAL_LOOKUP.replace("'other': 'value'", "'unused': 'value'"),
            "",
            "import math as numbers\nimport os as unused\n",
        ),
        (
            TERMINAL_LITERAL_LOOKUP.replace("info['unused']", "info[input()]"),
            "",
            "import math as numbers\nimport os as unused\n",
        ),
        (
            TERMINAL_LITERAL_LOOKUP.to_owned(),
            "input()\n",
            "import math as numbers\nimport os as unused\n",
        ),
        (
            TERMINAL_LITERAL_LOOKUP.to_owned(),
            "",
            "import math as numbers\nimport os as unused\nnumbers.sqrt = input()\n",
        ),
    ] {
        let root = project(&[
            ("data/__init__.py", init),
            ("data/providers.py", provider),
            ("app.py", &source),
        ]);
        let report = scan_with_grep(root.path(), &["--confidence", "0"], 2, true);
        assert_eq!(report["coverage"]["status"], "incomplete", "{report}");
        assert!(
            items(&report["coverage"], "issues")
                .iter()
                .any(|row| { row["path"] == "app.py" && row["kind"] == "unresolved_subscript" }),
            "{report}"
        );
    }
}

#[test]
fn literal_module_lookup_respects_cpython_loader_precedence() {
    for package in ["sys", "abc"] {
        let source =
            TERMINAL_LITERAL_LOOKUP.replace("data.providers", &format!("{package}.providers"));
        let root = project(&[
            (&format!("{package}/__init__.py"), ""),
            (
                &format!("{package}/providers.py"),
                "import math as numbers\nimport os as unused\n",
            ),
            ("app.py", &source),
        ]);
        let report = scan_with_grep(root.path(), &["--confidence", "0"], 2, true);
        assert_eq!(report["coverage"]["status"], "incomplete", "{report}");
        assert!(
            items(&report["coverage"], "issues")
                .iter()
                .any(|row| { row["path"] == "app.py" && row["kind"] == "unresolved_call" }),
            "{report}"
        );
    }
}

#[test]
fn literal_module_lookup_respects_module_data_descriptors() {
    for member in ["__class__", "__dict__"] {
        let source = TERMINAL_LITERAL_LOOKUP.replace("numbers", member);
        let provider = format!("import math as {member}\nimport os as unused\n");
        let root = project(&[
            ("data/__init__.py", ""),
            ("data/providers.py", &provider),
            ("app.py", &source),
        ]);
        let report = scan_with_grep(root.path(), &["--confidence", "0"], 2, true);
        assert_eq!(report["coverage"]["status"], "incomplete", "{report}");
    }
}

#[test]
fn stdlib_clock_logging_and_mock_patch_keep_only_read_imports() {
    let tests = concat!(
        "import logging\n",
        "import time\n",
        "from unittest import mock\n",
        "from pkg.mod import json\n",
        "def test_imports():\n",
        "    logging.info(time.time())\n",
        "    with mock.patch('pkg.mod.os'):\n",
        "        assert json\n",
    );
    let source = "import json\nimport logging\nimport os\nimport time\n";
    let run = |tests: &str, status| {
        let root = project(&[
            ("pkg/__init__.py", ""),
            ("pkg/mod.py", source),
            ("tests/test_mod.py", tests),
        ]);
        scan(root.path(), &["--confidence", "0"], status)
    };
    let report = run(tests, 0);
    assert_eq!(report["coverage"]["status"], "complete", "{report}");
    let unused: Vec<_> = items(&report, "unused_imports")
        .iter()
        .filter(|item| item["file"] == "pkg/mod.py")
        .map(|item| item["name"].as_str().unwrap())
        .collect();
    assert_eq!(unused, ["logging", "time"], "{report}");

    for invalid in [
        tests.replace("pkg.mod.os", "pkg.mod.missing"),
        tests.replace("assert json", "print(json)"),
        tests.replace("time.time()", "time.time(5)"),
    ] {
        let report = run(&invalid, 2);
        assert_eq!(report["coverage"]["status"], "incomplete", "{report}");
    }

    let local = concat!(
        "from unittest import mock\nimport time\nimport os\n",
        "with mock.patch('app.os'):\n    assert time\n",
    );
    let root = project(&[("app.py", local)]);
    let report = scan(root.path(), &["--confidence", "0"], 0);
    assert!(items(&report, "unused_imports").is_empty(), "{report}");

    for early in [
        concat!(
            "from unittest import mock\nimport time\n",
            "with mock.patch('app.os'):\n    assert time\n",
            "import os\n",
        ),
        concat!(
            "from unittest import mock\nimport time\n",
            "def prepare():\n    with mock.patch('app.os'):\n        assert time\n",
            "prepare()\nimport os\n",
        ),
    ] {
        let root = project(&[("app.py", early)]);
        let report = scan(root.path(), &["--confidence", "0"], 2);
        assert_eq!(report["coverage"]["status"], "incomplete", "{report}");
    }
}

#[test]
fn stdlib_mock_patch_requires_a_completed_target_initializer() {
    let app = concat!(
        "from unittest import mock\nimport time\n",
        "with mock.patch('pkg.target.os'):\n    assert time\n",
    );
    let run = |package, target, status| {
        let root = project(&[
            ("app.py", app),
            ("pkg/__init__.py", package),
            ("pkg/target.py", target),
        ]);
        scan(root.path(), &["--confidence", "0"], status)
    };
    let report = run("", "import os\ndef main(): return 1\nmain()\n", 0);
    assert_eq!(report["coverage"]["status"], "complete", "{report}");
    assert!(items(&report, "unused_imports").is_empty(), "{report}");

    for (package, target) in [
        ("", "raise RuntimeError('unavailable')\nimport os\n"),
        ("", "import os\nraise RuntimeError('unavailable')\n"),
        ("raise RuntimeError('unavailable')\n", "import os\n"),
    ] {
        let report = run(package, target, 2);
        assert!(
            items(&report, "analysis_errors")
                .iter()
                .any(|issue| { issue["kind"] == "unresolved_context_manager" }),
            "{report}"
        );
    }
}

#[test]
fn stdlib_mock_patch_rejects_replaced_module_lookup() {
    let app = concat!(
        "from unittest import mock\nimport json\nimport time\n",
        "def observe(name):\n    print(name)\n    raise AttributeError(name)\n",
        "setattr(json, '__getattr__', observe)\n",
        "with mock.patch('target.json'):\n    assert time\n",
    );
    let root = project(&[("app.py", app), ("target.py", "import json\n")]);
    let report = scan(root.path(), &["--confidence", "0"], 2);
    assert!(
        items(&report, "analysis_errors")
            .iter()
            .any(|issue| { issue["kind"] == "unresolved_context_manager" }),
        "{report}"
    );

    let app = concat!(
        "from unittest import mock\nimport inspect\nimport time\n",
        "def replaced(obj): raise RuntimeError('changed')\n",
        "setattr(inspect, 'iscoroutinefunction', replaced)\n",
        "with mock.patch('target.os'):\n    assert time\n",
    );
    let root = project(&[("app.py", app), ("target.py", "import os\n")]);
    let report = scan(root.path(), &["--confidence", "0"], 2);
    assert!(
        items(&report, "analysis_errors")
            .iter()
            .any(|issue| { issue["kind"] == "unresolved_context_manager" }),
        "{report}"
    );
}

#[test]
fn stdlib_logging_and_mock_patch_reject_shadowed_import_dependencies() {
    let mock =
        "from unittest import mock\nimport time\nwith mock.patch('target.os'):\n    assert time\n";
    let resolver = "import target\ndef resolve_name(name): return target\n";
    let root = project(&[
        ("app.py", mock),
        ("target.py", "import os\n"),
        ("pkgutil.py", resolver),
    ]);
    for selection in [
        vec!["--confidence", "0"],
        vec!["--confidence", "0", "--exclude", "pkgutil.py"],
    ] {
        let report = scan(root.path(), &selection, 2);
        assert!(
            items(&report, "analysis_errors")
                .iter()
                .any(|issue| { issue["kind"] == "unresolved_context_manager" }),
            "{report}"
        );
    }

    let modified_resolver = format!(
        "import functools\ndef replacement(*args): raise RuntimeError('changed')\n\
         setattr(functools, 'partial', replacement)\n{mock}"
    );
    let root = project(&[("app.py", &modified_resolver), ("target.py", "import os\n")]);
    let report = scan(root.path(), &["--confidence", "0"], 2);
    assert!(
        items(&report, "analysis_errors")
            .iter()
            .any(|issue| { issue["kind"] == "unresolved_context_manager" }),
        "{report}"
    );

    let root = project(&[
        (
            "app.py",
            "import json\nimport logging\nlogging.info('ready')\n",
        ),
        ("_json.py", "def make_scanner(context): return str\n"),
    ]);
    let report = scan(root.path(), &["--confidence", "0"], 2);
    assert!(
        items(&report, "analysis_errors").iter().any(|issue| {
            issue["message"] == "logging call may depend on a configured or replaced provider"
        }),
        "{report}"
    );
    let report = scan(
        root.path(),
        &["--confidence", "0", "--exclude", "_json.py"],
        2,
    );
    assert_eq!(report["selected_paths"], serde_json::json!(["app.py"]));
    assert!(
        items(&report, "analysis_errors").iter().any(|issue| {
            issue["kind"] == "unresolved_call" && issue["file"] == "app.py" && issue["line"] == 3
        }),
        "{report}"
    );
}

#[test]
fn phase03_configured_entrypoints_match_methods_and_short_qualified_names() {
    let root = project(&[
        (
            "pyproject.toml",
            "[[tool.skylos.dead_code.entrypoints]]\n\
             type = 'method'\nname = 'Main.create'\nparent = { base_classes = ['Application'] }\n\
             [[tool.skylos.dead_code.entrypoints]]\n\
             type = 'function'\ndecorators = ['runtime_hook']\n\
             [[tool.skylos.dead_code.entrypoints]]\n\
             type = 'class'\nname = 'Other.Nested'\n",
        ),
        (
            "app.py",
            "class Application: pass\n\
             def runtime_hook(fn): return fn\n\
             class Main(Application):\n    def create(self): return 1\n\
             def create(): return 2\n\
             @runtime_hook\ndef boot(): return 3\n\
             class Other(Application):\n    class Nested: pass\n    @runtime_hook\n    def unselected(self): return 4\n\
             Main()\nOther()\n",
        ),
    ]);
    let report = scan(root.path(), &["--json", "--confidence", "0"], 0);
    let functions: Vec<_> = items(&report, "unused_functions")
        .iter()
        .map(|item| item["full_name"].as_str().unwrap())
        .collect();
    assert_eq!(
        functions,
        ["app.create", "app.Other.unselected"],
        "{report}"
    );
    assert!(
        items(&report, "unused_classes")
            .iter()
            .any(|item| item["full_name"] == "app.Other.Nested"),
        "{report}"
    );
}

#[test]
fn configured_class_entrypoints_preserve_the_first_matching_reason() {
    let declaration = "from framework import Application\n\
                       class OtherBase: pass\n\
                       class _Main(Application):\n    def __init__(self): start()\n\
                       def start(): pass\n\
                       class _Other(Application): pass\n\
                       class _Default: pass\n";
    let root = project(&[
        (
            "pyproject.toml",
            "[[tool.skylos.dead_code.entrypoints]]\n\
             type = 'class'\nname = '_Main'\npath = 'app/main.py'\nbase_classes = ['Application']\n\
             reason = 'custom app entrypoint'\n\
             [[tool.skylos.dead_code.entrypoints]]\n\
             type = 'class'\nname = '_Main'\npath = 'app/main.py'\nbase_classes = ['Application']\n\
             reason = 'later rule'\n\
             [[tool.skylos.dead_code.entrypoints]]\n\
             type = 'class'\nname = '_Default'\n",
        ),
        ("framework.py", "class Application: pass\n"),
        ("app/main.py", declaration),
        (
            "app/other.py",
            "from framework import Application\nclass _Main(Application): pass\n",
        ),
    ]);
    let matched = |report: &Value| {
        report["dead_code_evidence"]["symbols"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|symbol| {
                symbol["evidence"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|edge| edge["kind"] == "configured_entrypoint")
                    .map(move |edge| {
                        (
                            symbol["qualified_name"].clone(),
                            edge["suppression"].clone(),
                        )
                    })
            })
            .collect::<Vec<_>>()
    };
    let report = scan(root.path(), &["--json", "--confidence", "0"], 0);
    let default = (
        json!("app.main._Default"),
        json!({"confidence": 0, "reason": "configured dead-code entrypoint", "suppression_code": "configured_entrypoint"}),
    );
    assert_eq!(
        matched(&report),
        [
            default.clone(),
            (
                json!("app.main._Main"),
                json!({"confidence": 0, "reason": "custom app entrypoint", "suppression_code": "configured_entrypoint"}),
            ),
        ]
    );
    assert!(!names(&report, "unused_functions").contains(&"start"));
    fs::write(
        root.path().join("app/main.py"),
        declaration.replace("class _Main(Application)", "class _Main(OtherBase)"),
    )
    .unwrap();
    let report = scan(root.path(), &["--json", "--confidence", "0"], 0);
    assert_eq!(matched(&report), [default]);
    assert!(names(&report, "unused_functions").contains(&"start"));
}

#[test]
fn module_subclass_discovery_retains_only_classes_in_the_scanned_namespace() {
    let source = r#"import importlib
import inspect
from base import Plugin
def discover():
    module = importlib.import_module('extensions')
    found = []
    for value in module.__dict__.values():
        if inspect.isclass(value) and issubclass(value, Plugin):
            found.append(value)
    return found
discover()
"#;
    let base = "class Plugin: pass\n";
    let extensions = "from base import Plugin\nclass Extension(Plugin): pass\nclass Other: pass\n";
    let unloaded = "from base import Plugin\nclass Unloaded(Plugin): pass\n";
    let root = project(&[
        ("app.py", source),
        ("base.py", base),
        ("extensions.py", extensions),
        ("unloaded.py", unloaded),
    ]);
    for grep in [false, true] {
        let report = scan_with_grep(root.path(), &["--json", "--confidence", "0"], 0, grep);
        let unused: Vec<_> = items(&report, "unused_classes")
            .iter()
            .map(|item| item["full_name"].as_str().unwrap())
            .collect();
        assert_eq!(
            unused,
            ["extensions.Other", "unloaded.Unloaded"],
            "{report}"
        );
        let symbols = report["dead_code_evidence"]["symbols"].as_array().unwrap();
        assert!(symbols.iter().any(|symbol| {
            symbol["qualified_name"] == "extensions.Extension"
                && symbol["evidence"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|edge| edge["kind"] == "subclass_discovery")
        }));
    }

    let alias_root = project(&[
        ("app.py", source),
        ("base.py", base),
        (
            "extensions.py",
            "from base import Plugin as Found\nfrom base import Plugin as Replaced\nReplaced = 0\n",
        ),
        ("unloaded.py", "from base import Plugin as Unscanned\n"),
    ]);
    let report = scan(alias_root.path(), &["--json", "--confidence", "0"], 0);
    assert_eq!(report["coverage"]["status"], "complete", "{report}");
    let unused_imports: Vec<_> = items(&report, "unused_imports")
        .iter()
        .map(|item| {
            (
                item["file"].as_str().unwrap(),
                item["line"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        unused_imports,
        [("extensions.py", 2), ("unloaded.py", 1)],
        "{report}"
    );

    for (file, original, replacement) in [
        (
            "app.py",
            source,
            source.replace("\ndiscover()", "\nselected = discover()"),
        ),
        (
            "unloaded.py",
            unloaded,
            format!("{unloaded}import extensions\nextensions.Extension = Unloaded\n"),
        ),
        (
            "base.py",
            base,
            "class Plugin:\n    def __init_subclass__(cls): print('loaded')\n".into(),
        ),
        (
            "app.py",
            source,
            source
                .replace("import importlib", "import importlib as __builtins__")
                .replace("importlib.import_module", "__builtins__.import_module"),
        ),
    ] {
        fs::write(root.path().join(file), replacement).unwrap();
        let report = scan(root.path(), &["--json", "--confidence", "0"], 2);
        assert_eq!(report["coverage"]["status"], "incomplete");
        fs::write(root.path().join(file), original).unwrap();
    }
    fs::write(
        root.path().join("inspect.py"),
        "def isclass(value): return False\n",
    )
    .unwrap();
    let report = scan(root.path(), &["--json", "--confidence", "0"], 2);
    assert_eq!(report["coverage"]["status"], "incomplete");
}

#[test]
fn phase03_dotted_import_respects_a_package_binding_after_indirect_loading() {
    let root = project(&[
        (
            "pkg/__init__.py",
            "from . import loader\nfrom . import alternative as sub\n",
        ),
        ("pkg/loader.py", "import pkg.sub\n"),
        ("pkg/sub.py", "def which(): return 'original'\n"),
        ("pkg/alternative.py", "def which(): return 'alternative'\n"),
        (
            "app.py",
            "import pkg.sub\ndef run(): return pkg.sub.which()\nprint(run())\n",
        ),
    ]);
    let root = root.path();
    let report = scan(root, &["--json", "--confidence", "0", "--workers", "1"], 2);
    assert_eq!(report["coverage"]["status"], "incomplete");
    assert!(names(&report, "unused_functions").is_empty(), "{report}");
    assert!(
        report["coverage"]["issues"]
            .as_array()
            .unwrap()
            .iter()
            .any(|issue| issue["kind"] == "ambiguous_binding" && issue["path"] == "app.py")
    );
    assert!(
        !report["dead_code_evidence"]["symbols"]
            .as_array()
            .unwrap()
            .iter()
            .any(|symbol| symbol["qualified_name"] == "pkg.sub.which"
                && symbol["evidence"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|edge| edge["kind"] == "direct_call")),
        "{report}"
    );
    let cache = tempfile::tempdir().unwrap();
    let flags = [
        "--json",
        "--confidence",
        "0",
        "--workers",
        "4",
        "--cache-dir",
        cache.path().to_str().unwrap(),
    ];
    for _ in 0..2 {
        let mut cached = scan(root, &flags, 2);
        cached.as_object_mut().unwrap().remove("cache");
        assert_eq!(cached, report);
    }

    // When the initializer itself loads the child first, the later package
    // binding wins. Without a package binding, the dotted import attaches it.
    for (initializer, unused) in [
        (
            "import pkg.sub\nfrom . import alternative as sub\n",
            "pkg.sub.which",
        ),
        ("", "pkg.alternative.which"),
    ] {
        fs::write(root.join("pkg/__init__.py"), initializer).unwrap();
        let complete = scan(root, &["--json", "--confidence", "0"], 0);
        assert!(
            items(&complete, "unused_functions")
                .iter()
                .any(|item| item["full_name"] == unused),
            "{complete}"
        );
        assert_eq!(items(&complete, "unused_functions").len(), 1);
    }
}

#[test]
fn phase03_guarded_import_tracks_the_selected_binding_and_the_caught_raise() {
    let root = project(&[
        ("pkg/__init__.py", ""),
        ("pkg/core.py", "def read(value): return value\n"),
        ("app.py", ""),
    ]);
    let root = root.path();
    let prefix = "try:\n    from pkg.core import read\n";
    let handler = "except ImportError:\n    def read(value): return 0\n";
    let use_binding = "def run(): return read(1)\nrun()\n";
    let cache = tempfile::tempdir().unwrap();
    for (tail, unused) in [
        ("", &[][..]),
        ("    raise ImportError('fallback')\n", &["read"][..]),
    ] {
        fs::write(
            root.join("app.py"),
            format!("{prefix}{tail}{handler}{use_binding}"),
        )
        .unwrap();
        let report = scan(root, &["--json", "--confidence", "0", "--workers", "1"], 0);
        assert_eq!(names(&report, "unused_imports"), unused, "{report}");
        for _ in 0..2 {
            let flags = [
                "--json",
                "--confidence",
                "0",
                "--workers",
                "4",
                "--cache-dir",
                cache.path().to_str().unwrap(),
            ];
            let mut cached = scan(root, &flags, 0);
            cached.as_object_mut().unwrap().remove("cache");
            assert_eq!(cached, report);
        }
    }

    for source in [
        format!(
            "class ImportError: pass\n{prefix}    raise ImportError('fallback')\n{handler}{use_binding}"
        ),
        format!(
            "{}    raise ImportError('fallback')\n{handler}{use_binding}",
            prefix.replace("import read", "import read as ImportError")
        ),
    ] {
        fs::write(root.join("app.py"), source).unwrap();
        let report = scan(root, &["--json", "--confidence", "0"], 2);
        assert!(
            report["coverage"]["issues"]
                .as_array()
                .unwrap()
                .iter()
                .any(|issue| issue["kind"] == "unresolved_optional_import")
        );
    }

    fs::write(
        root.join("app.py"),
        format!("{prefix}{handler}{use_binding}"),
    )
    .unwrap();
    fs::write(
        root.join("pkg/core.py"),
        "raise ImportError('initializer')\ndef read(value): return value\n",
    )
    .unwrap();
    let report = scan(root, &["--json", "--confidence", "0"], 2);
    assert!(
        report["coverage"]["issues"]
            .as_array()
            .unwrap()
            .iter()
            .any(|issue| issue["kind"] == "unresolved_optional_import")
    );
}

#[test]
fn phase03_guarded_import_rejects_mutated_source_members() {
    let root = project(&[
        ("pkg/__init__.py", ""),
        (
            "pkg/core.py",
            "def read(value): return value\ndef other(): return 0\n",
        ),
        ("app.py", ""),
    ]);
    let root = root.path();
    let guarded = concat!(
        "try:\n    from pkg.core import read\n",
        "except ImportError:\n    print('fallback')\n",
        "else:\n    print(read(1))\n",
    );
    let cache = tempfile::tempdir().unwrap();
    for (mutation, expected) in [
        ("delattr(core, 'other')", 0),
        ("False and delattr(core, 'read')", 0),
        ("delattr(core, 'read')", 2),
        ("enabled = True\nenabled and delattr(core, 'read')", 2),
        ("removed = delattr(core, 'read')", 2),
        ("print(delattr(core, 'read'))", 2),
        ("def unused(arg=delattr(core, 'read')): pass", 2),
        ("name = 'read'\ndelattr(core, name)", 2),
        ("def remove(): delattr(core, 'read')\nremove()", 2),
        (
            "def remove(module): delattr(module, 'read')\nremove(core)",
            2,
        ),
        (
            "def remove(module): delattr(module, 'read')\nFalse and remove(core)",
            0,
        ),
        (
            "def remove(module): delattr(module, 'read')\nTrue and remove(core)",
            2,
        ),
    ] {
        fs::write(
            root.join("app.py"),
            format!("import pkg.core as core\n{mutation}\n{guarded}"),
        )
        .unwrap();
        let report = scan(root, &["--json", "--confidence", "0"], expected);
        if expected == 2 {
            assert!(
                report["coverage"]["issues"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|issue| issue["kind"] == "unresolved_optional_import"),
                "{report}"
            );
            assert!(
                report["dead_code_evidence"]["symbols"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|symbol| {
                        symbol["qualified_name"] != "pkg.core.read"
                            || symbol["evidence"]
                                .as_array()
                                .unwrap()
                                .iter()
                                .all(|edge| edge["kind"] != "direct_call")
                    }),
                "{report}"
            );
        }
        if mutation.starts_with("enabled = True") {
            let flags = [
                "--json",
                "--confidence",
                "0",
                "--workers",
                "4",
                "--cache-dir",
                cache.path().to_str().unwrap(),
            ];
            for _ in 0..2 {
                let mut cached = scan(root, &flags, expected);
                cached.as_object_mut().unwrap().remove("cache");
                assert_eq!(cached, report);
            }
        }
    }
}

#[test]
fn phase03_settled_import_rejects_cross_module_rebinding() {
    let root = project(&[
        ("pkg/__init__.py", ""),
        ("pkg/core.py", "def read(): print('IMPORTED')\n"),
        (
            "api.py",
            concat!(
                "from pkg.core import read\n",
                "def read(): print('MODULE')\n",
                "print('INIT')\n",
                "def use(): return read()\n",
            ),
        ),
        ("app.py", ""),
    ]);
    let root = root.path();
    for (member, status) in [("unrelated", 0), ("read", 2)] {
        fs::write(
            root.join("app.py"),
            format!(
                "import api\ndef replacement(): print('REPLACEMENT')\nsetattr(api, '{member}', replacement)\napi.use()\n"
            ),
        )
        .unwrap();
        let report = scan(root, &["--json", "--confidence", "0"], status);
        let reads_original =
            report["dead_code_evidence"]["symbols"]
                .as_array()
                .unwrap()
                .iter()
                .any(|symbol| {
                    symbol["qualified_name"] == "api.read"
                        && symbol["evidence"].as_array().unwrap().iter().any(|edge| {
                            edge["kind"] == "direct_call" && edge["certainty"] == "certain"
                        })
                });
        assert_eq!(reads_original, status == 0, "{report}");
    }
}

#[test]
fn phase03_warning_dispatch_rejects_a_nested_reflective_sink() {
    let root = project(&[(
        "app.py",
        concat!(
            "import warnings\n",
            "def emit(message, category, filename, lineno, file=None, line=None): print('WARNING')\n",
            "_registered = setattr(warnings, 'showwarning', emit)\n",
            "warnings.warn('message', FutureWarning)\n",
        ),
    )]);
    let report = scan(root.path(), &["--json", "--confidence", "0"], 2);
    assert!(
        !items(&report, "unused_functions")
            .iter()
            .any(|item| item["full_name"] == "app.emit"),
        "{report}"
    );
}

#[test]
fn phase03_selected_packages_resolve_bounded_sibling_calls() {
    for container in ["", "src/", "lib/", "python/"] {
        let package = format!("{container}pkg");
        let root = project(&[
            (&format!("{package}/__init__.py"), ""),
            (
                &format!("{package}/api.py"),
                "from .payload import action as _action\ndef action(): return _action()\n",
            ),
            (
                &format!("{package}/payload.py"),
                "def action(): return 1\ndef side(): return opaque()\ndef unused(): return 3\n",
            ),
            (
                &format!("{package}/consumer.py"),
                "import pkg.api as api\nfrom pkg import payload\ndef run(): return api.action(), payload.side()\n",
            ),
            ("outside.py", "def outside(): return 4\n"),
        ]);
        let requested = if container.is_empty() {
            root.path().join(package)
        } else {
            root.path().to_owned()
        };
        let report = scan(
            &requested,
            &["--json", "--confidence", "0", "--workers", "1"],
            0,
        );
        let mut unused: Vec<_> = items(&report, "unused_functions")
            .iter()
            .map(|item| item["full_name"].as_str().unwrap())
            .collect();
        unused.sort_unstable();
        let prefix = match container {
            "lib/" => "lib.pkg",
            "python/" => "python.pkg",
            _ => "pkg",
        };
        let mut expected = vec![
            format!("{prefix}.consumer.run"),
            format!("{prefix}.payload.unused"),
        ];
        if !container.is_empty() {
            expected.push("outside.outside".into());
        }
        expected.sort_unstable();
        assert_eq!(unused, expected, "{report}");
        for member in ["api.action", "payload.action", "payload.side"] {
            let name = format!("{prefix}.{member}");
            assert!(
                report["dead_code_evidence"]["symbols"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|symbol| {
                        symbol["qualified_name"] == name
                            && symbol["evidence"]
                                == serde_json::json!([
                                    {"kind": "package_call_reference", "certainty": "possible"}
                                ])
                    }),
                "{name}: {report}"
            );
        }
        let cache = tempfile::tempdir().unwrap();
        let flags = [
            "--json",
            "--confidence",
            "0",
            "--workers",
            "4",
            "--cache-dir",
            cache.path().to_str().unwrap(),
        ];
        for _ in 0..2 {
            let mut cached = scan(&requested, &flags, 0);
            cached.as_object_mut().unwrap().remove("cache");
            assert_eq!(cached, report);
        }
    }
}

#[test]
fn phase03_inferred_package_roots_respect_source_exclusion() {
    let root = project(&[
        ("pyproject.toml", "[tool.skylos]\nexclude = ['lib']\n"),
        ("lib/pkg/__init__.py", ""),
        ("lib/pkg/hidden.py", "def hidden(): return 1\n"),
        ("app.py", "def stale(): return 2\n"),
    ]);
    let report = scan(root.path(), &["--json", "--confidence", "0"], 0);
    assert_eq!(report["selected_paths"], serde_json::json!(["app.py"]));
    assert_eq!(names(&report, "unused_functions"), ["stale"]);
}

#[test]
fn phase03_inferred_source_roots_preserve_unrelated_and_competing_packages() {
    let root = project(&[
        ("pkg/__init__.py", ""),
        (
            "app.py",
            concat!(
                "try:\n    from pkg import Missing\n",
                "except ImportError:\n    class Missing:\n        pass\n",
                "value = Missing()\ndef stale(): return 1\n",
            ),
        ),
    ]);
    let root = root.path();
    fs::create_dir(root.join("lib")).unwrap();
    for sibling in [None, Some("unrelated"), Some("pkg")] {
        if let Some(sibling) = sibling {
            let package = root.join("lib").join(sibling);
            fs::create_dir(&package).unwrap();
            fs::write(package.join("__init__.py"), "").unwrap();
            fs::write(package.join("member.py"), "def member(): return 1\n").unwrap();
        }
        let report = scan(root, &["--json", "--confidence", "0"], 0);
        assert!(
            names(&report, "unused_functions").contains(&"stale"),
            "{report}"
        );
        if let Some(sibling) = sibling {
            let expected = format!("lib.{sibling}.member.member");
            assert!(
                items(&report, "unused_functions")
                    .iter()
                    .any(|item| item["full_name"] == expected),
                "{report}"
            );
        }
    }
}

#[test]
fn phase03_preserves_existing_import_and_entrypoint_names_in_package_layouts() {
    for directory in ["lib", "python"] {
        let root = project(&[
            (&format!("{directory}/pkg/__init__.py"), ""),
            (
                &format!("{directory}/pkg/worker.py"),
                "def work(): return 1\ndef callback(): return 2\ndef stale(): return 3\n",
            ),
            (
                "app.py",
                &format!("from {directory}.pkg.worker import work\nprint(work())\n"),
            ),
            (
                "pyproject.toml",
                &format!(
                    "[[tool.skylos.dead_code.entrypoints]]\nfull_name = '{directory}.pkg.worker.callback'\n"
                ),
            ),
        ]);
        let report = scan(root.path(), &["--json", "--confidence", "0"], 0);
        assert_eq!(names(&report, "unused_functions"), ["stale"], "{report}");
        for (function, kind) in [
            ("work", "direct_call"),
            ("callback", "configured_entrypoint"),
        ] {
            let full_name = format!("{directory}.pkg.worker.{function}");
            assert!(
                items(&report["dead_code_evidence"], "symbols")
                    .iter()
                    .any(|row| {
                        row["qualified_name"] == full_name
                            && items(row, "evidence")
                                .iter()
                                .any(|edge| edge["kind"] == kind)
                    }),
                "{report}"
            );
        }
    }

    let root = project(&[
        ("pkg/__init__.py", ""),
        (
            "pkg/worker.py",
            "def work(): return 1\ndef callback(): return 2\ndef stale(): return 3\n",
        ),
        ("pkg/app.py", "from worker import work\nprint(work())\n"),
        (
            "pyproject.toml",
            "[[tool.skylos.dead_code.entrypoints]]\nmodule = 'worker'\nfull_name = 'worker.callback'\n",
        ),
    ]);
    let report = scan(
        &root.path().join("pkg"),
        &["--json", "--confidence", "0"],
        0,
    );
    assert_eq!(names(&report, "unused_functions"), ["stale"], "{report}");
}

#[test]
fn phase03_package_call_references_require_a_caller_outside_a_dormant_cycle() {
    let root = project(&[
        ("pkg/__init__.py", ""),
        (
            "pkg/a.py",
            "def alpha():\n    from .b import beta\n    return beta()\n",
        ),
        (
            "pkg/b.py",
            "def beta():\n    from .a import alpha\n    return alpha()\n",
        ),
        ("pkg/consumer.py", "def stale(): return 3\n"),
    ]);
    let package = root.path().join("pkg");
    let flags = ["--json", "--confidence", "0"];
    let closed = scan(&package, &flags, 0);
    assert_eq!(
        names(&closed, "unused_functions"),
        ["alpha", "beta", "stale"],
        "{closed}"
    );
    assert!(
        !items(&closed["dead_code_evidence"], "symbols")
            .iter()
            .any(|row| {
                items(row, "evidence")
                    .iter()
                    .any(|edge| edge["kind"] == "package_call_reference")
            }),
        "{closed}"
    );

    fs::write(
        package.join("consumer.py"),
        "from .a import alpha\ndef use(): return alpha()\n",
    )
    .unwrap();
    let referenced = scan(&package, &flags, 0);
    assert_eq!(
        names(&referenced, "unused_functions"),
        ["use"],
        "{referenced}"
    );
    for target in ["pkg.a.alpha", "pkg.b.beta"] {
        assert!(
            items(&referenced["dead_code_evidence"], "symbols")
                .iter()
                .any(|row| {
                    row["qualified_name"] == target
                        && items(row, "evidence").iter().any(|edge| {
                            edge["kind"] == "package_call_reference"
                                && edge["certainty"] == "possible"
                        })
                }),
            "{referenced}"
        );
    }
}

#[test]
fn phase03_package_exports_keep_explicit_edits_authoritative() {
    let root = project(&[
        (
            "explicit/__init__.py",
            "__all__: list[str] = ['FIRST']\n\
             __all__ += ('SECOND',)\n__all__.append('third')\n__all__.extend(['fourth'])\n\
             FIRST = 1\nSECOND = 2\n\
             def third(): return 3\n\
             def fourth(): return 4\n\
             def stale(): return 5\n",
        ),
        ("support.py", "print('selected source')\n"),
    ]);
    let cache = tempfile::tempdir().unwrap();
    let cache = cache.path().to_str().unwrap();
    let report = scan(
        root.path(),
        &["--json", "--confidence", "0", "--workers", "1"],
        0,
    );
    assert_eq!(names(&report, "unused_functions"), ["stale"], "{report}");
    assert!(names(&report, "unused_variables").is_empty(), "{report}");
    for hits in [0, 2] {
        let cached = scan(
            root.path(),
            &[
                "--json",
                "--confidence",
                "0",
                "--workers",
                "4",
                "--cache-dir",
                cache,
            ],
            0,
        );
        assert_eq!(cached["unused_functions"], report["unused_functions"]);
        assert_eq!(cached["coverage"], report["coverage"]);
        assert_eq!(cached["dead_code_evidence"], report["dead_code_evidence"]);
        assert_eq!(cached["cache"]["hits"], hits);
        assert_eq!(cached["cache"]["misses"], 2 - hits);
    }

    fs::write(
        root.path().join("explicit/__init__.py"),
        "__all__ = ('first',)\n__all__.append('second')\n",
    )
    .unwrap();
    let unsupported = scan(root.path(), &["--json", "--confidence", "0"], 2);
    assert_eq!(unsupported["coverage"]["status"], "incomplete");
}

#[test]
fn phase03_unused_methods_report_the_class_and_simple_name() {
    let project = project(&[(
        "helper.py",
        "class Helper:\n    def run(self): return self._helper()\n    def _helper(self): return 1\n    def live(self): return 2\nHelper().live()\n",
    )]);
    let report = scan(project.path(), &["--json", "--confidence", "0"], 0);
    let methods: Vec<_> = items(&report, "unused_functions")
        .iter()
        .map(|item| {
            (
                item["name"].as_str().unwrap(),
                item["simple_name"].as_str().unwrap(),
                item["full_name"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        methods,
        [
            ("Helper.run", "run", "helper.Helper.run"),
            ("Helper._helper", "_helper", "helper.Helper._helper"),
        ]
    );
}

#[test]
fn strict_filters_keep_a_new_unused_method_when_its_class_is_outside_the_report() {
    let root = project(&[("model.py", "class Dormant:\n    pass\n")]);
    let baseline = ".skylos/baseline.json";
    scan(root.path(), &["--write-baseline", baseline], 0);
    fs::write(
        root.path().join("model.py"),
        "class Dormant:\n    def old_method(self): return 1\n",
    )
    .unwrap();

    for filters in [
        ["--select", "SKY-U001"],
        ["--diff", "HEAD"],
        ["--baseline", baseline],
    ] {
        let report = scan(root.path(), &["--strict", filters[0], filters[1]], 1);
        assert_eq!(report["gate"]["verdict"], "failed");
        assert_eq!(names(&report, "unused_functions"), ["Dormant.old_method"]);
        assert_eq!(report["unused_functions"][0]["simple_name"], "old_method");
        assert!(items(&report, "unused_classes").is_empty());
        assert!(items(&report, "suppressed").is_empty());
    }

    let by_file = scan(root.path(), &["--diff-base", "HEAD", "--strict"], 1);
    assert_eq!(names(&by_file, "unused_classes"), ["Dormant"]);
    assert!(items(&by_file, "unused_functions").is_empty());
    assert_eq!(names(&by_file, "suppressed"), ["old_method"]);

    fs::write(
        root.path().join("model.py"),
        "class Dormant:  # Revised description\n    def old_method(self): return 1\n",
    )
    .unwrap();
    let impact = scan(
        root.path(),
        &["--diff", "HEAD", "--diff-mode", "impact", "--strict"],
        1,
    );
    assert_eq!(names(&impact, "unused_classes"), ["Dormant"]);
    assert_eq!(impact["unused_functions"][0]["change_status"], "introduced");

    scan(root.path(), &["--write-baseline", baseline], 0);
    let reapplied = scan(root.path(), &["--baseline", baseline, "--strict"], 0);
    assert_eq!(
        reapplied["analysis_summary"]["baseline"]["matched_count"],
        2
    );
    assert_eq!(reapplied["gate"]["verdict"], "passed");
    let baselined_impact = scan(
        root.path(),
        &[
            "--diff",
            "HEAD",
            "--diff-mode",
            "impact",
            "--baseline",
            baseline,
            "--strict",
        ],
        0,
    );
    assert_eq!(
        baselined_impact["analysis_summary"]["pr_impact"]["introduced_count"],
        1
    );
}

#[test]
fn impact_compares_method_identities_before_grouping() {
    let class = "class Dormant:\n    def already_unused(self): return 1\n\n    def old_method(self): return 2\n";
    let source = format!("{class}\nDormant().old_method()\n");
    let root = project(&[("model.py", &source)]);
    fs::write(root.path().join("model.py"), class).unwrap();

    let impact = ["--diff", "HEAD", "--diff-mode", "impact", "--strict"];
    let selected = scan(
        root.path(),
        &[&impact[..], &["--select", "SKY-U001"]].concat(),
        1,
    );
    assert_eq!(selected["gate"]["verdict"], "failed");
    assert_eq!(names(&selected, "unused_functions"), ["Dormant.old_method"]);
    assert_eq!(selected["unused_functions"][0]["simple_name"], "old_method");
    assert_eq!(
        selected["unused_functions"][0]["change_status"],
        "introduced"
    );
    assert_eq!(
        selected["analysis_summary"]["pr_impact"]["introduced_count"],
        1
    );

    let grouped = scan(root.path(), &impact, 1);
    assert_eq!(names(&grouped, "unused_classes"), ["Dormant"]);
    assert!(items(&grouped, "unused_functions").is_empty());
    assert_eq!(names(&grouped, "suppressed"), ["old_method"]);
    assert_eq!(
        grouped["analysis_summary"]["pr_impact"]["introduced_count"],
        1
    );
}

#[test]
fn impact_flags_removed_last_caller_outside_changed_lines() {
    let root = project(&[
        (
            "app.py",
            "def legacy():\n    return 7\n\ndef already_dead():\n    return 8\n",
        ),
        ("caller.py", "from app import legacy\nlegacy()\n"),
    ]);
    fs::write(root.path().join("caller.py"), "print('done')\n").unwrap();
    let lines = scan(root.path(), &["--diff", "HEAD", "--strict"], 0);
    assert!(items(&lines, "unused_functions").is_empty());
    assert_eq!(
        lines["selected_paths"],
        serde_json::json!(["app.py", "caller.py"])
    );
    let impact = scan(
        root.path(),
        &["--diff", "HEAD", "--diff-mode", "impact", "--strict"],
        1,
    );
    assert_eq!(names(&impact, "unused_functions"), ["legacy"]);
    let item = &impact["unused_functions"][0];
    assert_eq!(item["report_scope"], "dependency_impact");
    assert_eq!(item["change_status"], "introduced");
    assert!(
        item["dead_code_evidence"]
            .as_array()
            .is_some_and(|events| !events.is_empty())
    );
    let receipt = &impact["analysis_summary"]["pr_impact"];
    assert_eq!(receipt["status"], "complete");
    assert_eq!(receipt["introduced_count"], 1);

    let cache = tempfile::tempdir().unwrap();
    for workers in ["1", "4", "4"] {
        let mut cached = scan(
            root.path(),
            &[
                "--diff",
                "HEAD",
                "--diff-mode",
                "impact",
                "--strict",
                "--cache-dir",
                cache.path().to_str().unwrap(),
                "--workers",
                workers,
            ],
            1,
        );
        cached.as_object_mut().unwrap().remove("cache");
        assert_eq!(cached, impact);
    }
}

#[test]
fn impact_reports_new_unreachable_statements_and_matches_shifted_existing_tails() {
    let root = project(&[(
        "app.py",
        "def old():\n    return\n    print('work')\n\ndef run():\n    print('work')\n\nold()\nrun()\n",
    )]);
    fs::write(
        root.path().join("app.py"),
        "# Shift the existing finding.\ndef old():\n    return\n    print('work')\n\ndef run():\n    return\n    print('work')\n\nold()\nrun()\n",
    )
    .unwrap();
    let lines = scan(root.path(), &["--diff", "HEAD", "--quality", "--strict"], 0);
    assert!(items(&lines, "quality").is_empty());
    let flags = [
        "--diff",
        "HEAD",
        "--diff-mode",
        "impact",
        "--quality",
        "--strict",
    ];
    let impact = scan(root.path(), &flags, 1);
    let [item] = items(&impact, "quality") else {
        panic!("expected only the introduced tail: {impact}");
    };
    assert_eq!(item["rule_id"], "SKY-UC001");
    assert_eq!(item["line"], 8);
    assert_eq!(item["change_status"], "introduced");
    assert_eq!(
        impact["analysis_summary"]["pr_impact"]["introduced_count"],
        1
    );

    let cache = tempfile::tempdir().unwrap();
    let cached_flags = [
        &flags[..],
        &[
            "--workers",
            "2",
            "--cache-dir",
            cache.path().to_str().unwrap(),
        ],
    ]
    .concat();
    for _ in 0..2 {
        let mut cached = scan(root.path(), &cached_flags, 1);
        cached.as_object_mut().unwrap().remove("cache");
        assert_eq!(cached, impact);
    }
}

#[test]
fn changed_lines_use_full_project_and_working_tree_sources() {
    let root = project(&[
        (
            "app.py",
            "def live():\n    return 1\n\ndef old():\n    return 2\n",
        ),
        ("caller.py", "from app import live\nlive()\n"),
    ]);
    git(root.path(), &["tag", "base"]);
    fs::write(
        root.path().join("committed.py"),
        "def committed():\n    return 7\n",
    )
    .unwrap();
    commit(root.path());
    fs::write(root.path().join("app.py"),
        "def live():  # modified definition still has a caller\n    return 1\n\ndef old():\n    return 2\n\ndef staged():\n    return 3\n").unwrap();
    git(root.path(), &["add", "app.py"]);
    use std::io::Write;
    writeln!(
        fs::OpenOptions::new()
            .append(true)
            .open(root.path().join("app.py"))
            .unwrap(),
        "\ndef unstaged():\n    return 4"
    )
    .unwrap();
    fs::write(
        root.path().join("new file.py"),
        "def untracked():\n    return 5\n",
    )
    .unwrap();
    fs::write(root.path().join(".gitignore"), "ignored.py\n").unwrap();
    fs::write(
        root.path().join("ignored.py"),
        "def ignored():\n    return 6\n",
    )
    .unwrap();
    let report = scan(
        root.path(),
        &["--diff", "HEAD", "--strict", "--select", "SKY-U001"],
        1,
    );
    assert_eq!(
        names(&report, "unused_functions"),
        ["staged", "unstaged", "untracked"]
    );
    let since_base = scan(root.path(), &["--diff", "base", "--select", "SKY-U001"], 0);
    assert_eq!(
        names(&since_base, "unused_functions"),
        ["staged", "unstaged", "committed", "untracked"]
    );
    let files = scan(
        root.path(),
        &["--diff-base", "HEAD", "--select", "SKY-U001"],
        0,
    );
    assert_eq!(
        names(&files, "unused_functions"),
        ["old", "staged", "unstaged", "untracked"]
    );
}

#[test]
fn line_shift_and_base_policy_are_stable_and_operator_config_applies_to_both() {
    let root = project(&[
        ("service/app.py", "def existing_dead():\n    return 1\n"),
        (
            "pyproject.toml",
            "[tool.skylos]\nwhitelist = [\"existing_dead\"]\n",
        ),
        (
            "service/nested/skylos.toml",
            "whitelist = [\"nested_dead\"]\n",
        ),
        (
            "service/nested/mod.py",
            "def nested_dead():\n    return 2\n",
        ),
    ]);
    let subdir = root.path().join("service");
    fs::write(
        subdir.join("app.py"),
        "# new header\n\ndef existing_dead():\n    return 1\n",
    )
    .unwrap();
    fs::write(
        root.path().join("pyproject.toml"),
        "[tool.skylos]\nwhitelist = []\n",
    )
    .unwrap();
    fs::remove_file(subdir.join("nested/skylos.toml")).unwrap();
    let args = ["--diff", "HEAD", "--diff-mode", "impact", "--strict"];
    let inherited = scan(&subdir, &args, 0);
    assert!(items(&inherited, "unused_functions").is_empty());
    assert_eq!(items(&inherited, "whitelisted").len(), 2);
    let operator = tempfile::tempdir().unwrap();
    let config = operator.path().join("operator.toml");
    fs::write(&config, "[tool.skylos]\n").unwrap();
    let explicit = scan(
        &subdir,
        &[
            args.as_slice(),
            &["--config-file", config.to_str().unwrap()],
        ]
        .concat(),
        0,
    );
    assert!(items(&explicit, "unused_functions").is_empty());
    assert!(items(&explicit, "whitelisted").is_empty());
    assert_eq!(
        explicit["analysis_summary"]["pr_impact"]["introduced_count"],
        0
    );
    assert_eq!(
        explicit["analysis_summary"]["pr_impact"]["status"],
        "complete"
    );
}

#[test]
fn impact_identifies_incomplete_base_head_and_both() {
    for (base, head, reason) in [
        (
            "def broken(\n",
            "def new_dead():\n    return 1\n",
            "base_analysis_incomplete",
        ),
        (
            "def helper():\n    return 1\n",
            "from app import helper\nhelper(\n",
            "head_analysis_incomplete",
        ),
        (
            "def broken(\n",
            "also_broken(\n",
            "base_and_head_analysis_incomplete",
        ),
    ] {
        let root = project(&[("app.py", base)]);
        fs::write(root.path().join("app.py"), head).unwrap();
        let report = scan(
            root.path(),
            &["--diff", "HEAD", "--diff-mode", "impact", "--gate"],
            2,
        );
        let impact = &report["analysis_summary"]["pr_impact"];
        assert_eq!(impact["status"], "incomplete");
        assert_eq!(impact["reason"], reason);
        assert_eq!(
            impact["base"]["status"],
            if base.starts_with("def broken") {
                "incomplete"
            } else {
                "complete"
            }
        );
        assert_eq!(
            impact["head"]["status"],
            if head.starts_with("def new") {
                "complete"
            } else {
                "incomplete"
            }
        );
        assert!(
            items(&report, "analysis_errors")
                .iter()
                .any(|item| item["kind"] == "pr_impact_incomplete")
        );
        assert!(
            items(&report, "unused_functions")
                .iter()
                .all(|item| item.get("change_status").is_none())
        );
    }
}

#[test]
fn impact_of_a_new_project_directory_has_an_empty_base() {
    let root = project(&[("app.py", "print('existing')\n")]);
    let service = root.path().join("service");
    fs::create_dir(&service).unwrap();
    fs::write(service.join("app.py"), "def new_dead():\n    return 1\n").unwrap();
    let report = scan(
        &service,
        &["--diff", "HEAD", "--diff-mode", "impact", "--strict"],
        1,
    );
    assert_eq!(names(&report, "unused_functions"), ["new_dead"]);
    assert_eq!(report["unused_functions"][0]["change_status"], "introduced");
    assert_eq!(
        report["analysis_summary"]["pr_impact"]["base"]["selected_files"],
        0
    );
}

#[test]
fn baseline_tracks_shifted_and_stale_findings_and_can_be_read_from_git() {
    let root = project(&[(
        "app.py",
        "def existing():\n    return 1\n\ndef fixed():\n    return 2\n",
    )]);
    let path = ".skylos/baseline.json";
    let written = scan(root.path(), &["--write-baseline", path], 0);
    assert_eq!(written["analysis_summary"]["baseline"]["status"], "written");
    commit(root.path());
    let baseline = fs::read(root.path().join(path)).unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&baseline).unwrap()["schema_version"],
        1
    );

    fs::write(root.path().join("app.py"),
        "# shifted\n\ndef existing():\n    return 1\n\ndef fixed():\n    return 2\n\nfixed()\n\ndef new():\n    return 3\n").unwrap();
    let report = scan(root.path(), &["--baseline", "--strict"], 1);
    assert_eq!(names(&report, "unused_functions"), ["new"]);
    assert_eq!(report["analysis_summary"]["baseline"]["matched_count"], 1);
    assert_eq!(report["analysis_summary"]["baseline"]["stale_count"], 1);

    fs::write(
        root.path().join(path),
        "{\"schema_version\":99,\"findings\":[]}",
    )
    .unwrap();
    assert_eq!(
        scan(root.path(), &["--baseline-ref", "HEAD", "--strict"], 1),
        report
    );
    let unavailable = scan(root.path(), &["--baseline", "--gate"], 2);
    assert_eq!(unavailable["gate"]["verdict"], "incomplete");
    assert_eq!(unavailable["coverage"]["status"], "complete");
    assert_eq!(
        unavailable["analysis_summary"]["baseline"]["status"],
        "unavailable"
    );
    assert_eq!(names(&unavailable, "unused_functions"), ["existing", "new"]);

    fs::write(root.path().join("app.py"), "def broken(\n").unwrap();
    let incomplete = scan(root.path(), &["--write-baseline", path], 2);
    assert_eq!(
        incomplete["analysis_summary"]["baseline"]["status"],
        "incomplete"
    );
    assert_eq!(
        fs::read_to_string(root.path().join(path)).unwrap(),
        "{\"schema_version\":99,\"findings\":[]}"
    );
}

#[test]
fn python_baseline_round_trips_in_a_mixed_repository() {
    let root = project(&[
        ("app.py", "def old():\n    return 1\n"),
        ("package.json", r#"{"main":"main.js"}"#),
        ("main.js", "console.log('entry');\n"),
        ("unused.js", "console.log('unused');\n"),
    ]);
    let path = ".skylos/baseline.json";
    let saved = scan(root.path(), &["--write-baseline", path], 0);
    assert_eq!(names(&saved, "unused_functions"), ["old"]);
    let baseline: Value =
        serde_json::from_slice(&fs::read(root.path().join(path)).unwrap()).unwrap();
    assert_eq!(
        baseline["findings"],
        serde_json::json!([{"rule": "SKY-U001", "path": "app.py", "symbol": "app.old"}])
    );

    let applied = scan(root.path(), &["--baseline", path], 0);
    assert_eq!(applied["analysis_summary"]["baseline"]["matched_count"], 1);
    assert!(items(&applied, "unused_functions").is_empty());
    assert_eq!(applied["unused_files"], saved["unused_files"]);
}

#[test]
fn malformed_discovered_ignore_replaces_parent_rules_in_strict_gate() {
    let root = project(&[
        (
            ".skylos.toml",
            "root = true\nignore = ['SKY-U001']\n[gate]\nmax_dead_code = 0\n",
        ),
        ("package/pyproject.toml", "[tool.skylos]\nignore = 1\n"),
        ("package/app.py", "def abandoned():\n    return 1\n"),
    ]);
    let package = root.path().join("package");
    let args = ["--gate", "--strict"];

    let recovered = scan(&package, &args, 1);
    assert_eq!(recovered["gate"]["verdict"], "failed");
    assert_eq!(recovered["coverage"]["status"], "complete");
    assert_eq!(names(&recovered, "unused_functions"), ["abandoned"]);

    fs::write(package.join("pyproject.toml"), "[tool.skylos]\n").unwrap();
    let inherited = scan(&package, &args, 0);
    assert_eq!(inherited["gate"]["verdict"], "passed");
    assert!(items(&inherited, "unused_functions").is_empty());
}

#[test]
fn gate_coverage_is_independent_of_the_verdict_and_display_filters() {
    let root = project(&[
        ("a.py", "print(1)\n"),
        ("b.py", "print(2)\n"),
        ("c.py", "def broken(\n"),
    ]);
    let report = scan(root.path(), &["--gate"], 0);
    assert_eq!(report["coverage"]["status"], "incomplete");
    assert_eq!(report["gate"]["verdict"], "passed");
    assert_eq!(report["gate"]["coverage_status"], "partial");
    assert_eq!(
        report["gate"]["coverage_warnings"][0],
        "Incomplete coverage: 1 of 3 source files could not be analysed"
    );
    assert_eq!(report["analysis_coverage"]["unchecked_files"][0], "c.py");
    assert_eq!(
        report["analysis_coverage"]["unchecked_scope"][0],
        "project_dead_code_reachability"
    );
    assert!(
        !report["gate"]["coverage_warning_details"][0]["details"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let unchanged = scan(root.path(), &["--gate", "--diff", "HEAD"], 0);
    assert_eq!(unchanged["gate"]["coverage_status"], "partial");

    for flag in ["--strict", "--require-complete"] {
        let strict = scan(root.path(), &["--gate", flag], 2);
        assert_eq!(strict["gate"]["verdict"], "incomplete");
        assert_eq!(strict["gate"]["coverage_status"], "partial");
    }
    fs::write(root.path().join("b.py"), "also_broken(\n").unwrap();
    let majority = scan(root.path(), &["--gate"], 2);
    assert_eq!(majority["gate"]["coverage_status"], "incomplete");
    fs::write(root.path().join("b.py"), "print(2)\n").unwrap();

    let changed = root.path().join("c.py");
    fs::write(&changed, "def STILL_BROKEN(\n").unwrap();
    let in_diff = scan(root.path(), &["--gate", "--diff", "HEAD"], 2);
    assert_eq!(in_diff["gate"]["coverage_status"], "incomplete");

    let config = root.path().join(".skylos.toml");
    fs::write(&config, "[gate.coverage]\nrequire_complete = true\n").unwrap();
    let required = scan(root.path(), &["--gate", "--force"], 2);
    assert_eq!(required["gate"]["verdict"], "incomplete");
    assert_eq!(required["gate"]["forced"], false);
    fs::write(&config, "[gate]\nstrict = true\n").unwrap();
    assert_eq!(
        scan(root.path(), &["--gate"], 2)["gate"]["verdict"],
        "incomplete"
    );

    fs::write(changed, "def old():\n    return 1\n").unwrap();
    fs::write(&config, "[gate]\nmax_dead_code = 1\n").unwrap();
    assert_eq!(
        scan(root.path(), &["--gate"], 0)["gate"]["coverage_status"],
        "complete"
    );
    fs::write(&config, "[gate]\nmax_dead_code = 0\n").unwrap();
    let failed = scan(root.path(), &["--gate", "--severity", "medium"], 1);
    let forced = scan(root.path(), &["--gate", "--force"], 0);
    assert_eq!(forced["gate"]["verdict"], "failed");
    assert_eq!(forced["gate"]["forced"], true);
    assert_eq!(failed["gate"]["verdict"], "failed");
    assert!(items(&failed, "unused_functions").is_empty());
    assert!(
        failed["gate"]["reason_details"][0]["details"][0]
            .as_str()
            .unwrap()
            .contains("c.py:1")
    );
}

#[test]
fn a_protocol_base_does_not_call_implementation_methods_when_the_class_is_referenced() {
    let source = concat!(
        "from typing import Protocol\n",
        "class Handler(Protocol):\n",
        "    def handle(self, payload: str) -> str: ...\n",
        "class LegacyHandler(Handler):\n",
        "    def handle(self, payload: str) -> str: return payload.lower()\n",
        "REGISTRY = {'legacy': LegacyHandler}\n",
    );
    let root = project(&[("service.py", source)]);
    let report = scan(root.path(), &["--json", "--confidence", "0"], 0);
    assert_eq!(report["coverage"]["status"], "complete", "{report}");
    assert!(items(&report, "unused_classes").is_empty(), "{report}");
    assert!(
        names(&report, "unused_functions").contains(&"LegacyHandler.handle"),
        "{report}"
    );
    let replaced_hook = concat!(
        "from typing import Protocol\n",
        "def configure(cls): pass\n",
        "Protocol.__init_subclass__ = classmethod(configure)\n",
    );
    fs::write(
        root.path().join("service.py"),
        source.replacen("from typing import Protocol\n", replaced_hook, 1),
    )
    .unwrap();
    let report = scan(root.path(), &["--json", "--confidence", "0"], 2);
    assert!(
        items(&report["coverage"], "issues")
            .iter()
            .any(|issue| issue["kind"] == "unresolved_subclass_hook"),
        "{report}"
    );

    let missing = source.replacen("payload: str", "payload: Request", 1);
    let path = root.path().join("service.py");
    fs::write(&path, &missing).unwrap();
    let report = scan(root.path(), &["--json", "--confidence", "0"], 2);
    assert!(
        items(&report["coverage"], "issues")
            .iter()
            .any(|issue| issue["kind"] == "unresolved_subclass_hook"),
        "{report}"
    );

    for proven in [
        format!("from __future__ import annotations\n{missing}"),
        format!("class Request: pass\n{missing}"),
    ] {
        fs::write(&path, proven).unwrap();
        let report = scan(root.path(), &["--json", "--confidence", "0"], 0);
        assert!(
            names(&report, "unused_functions").contains(&"LegacyHandler.handle"),
            "{report}"
        );
    }
}

#[test]
fn source_dispatch_proves_a_string_parameter_from_a_literal_forwarded_argument() {
    let source = concat!(
        "from typing import Protocol\n",
        "class Handler(Protocol):\n",
        "    def handle(self, payload: str) -> str: ...\n",
        "class Live:\n",
        "    def handle(self, payload: str) -> str: return payload.upper()\n",
        "class Dormant:\n",
        "    def handle(self, payload: str) -> str: return payload.lower()\n",
        "def forward(handler: Handler) -> str: return handler.handle('welcome')\n",
        "forward(Live())\n",
        "def stale(): return forward(Dormant())\n",
    );
    let root = project(&[("service.py", source)]);
    let report = scan(root.path(), &["--json", "--confidence", "0"], 0);
    assert_eq!(report["coverage"]["status"], "complete", "{report}");
    assert!(
        names(&report, "unused_classes").contains(&"Dormant"),
        "{report}"
    );
    assert!(
        !names(&report, "unused_functions").contains(&"Live.handle"),
        "{report}"
    );

    for dynamic in [
        format!("{source}Live().handle(13)\n"),
        source.replace(
            "class Live:\n",
            "class Live:\n    def __del__(self): print('released')\n",
        ),
    ] {
        let root = project(&[("service.py", &dynamic)]);
        let report = scan(root.path(), &["--json", "--confidence", "0"], 2);
        assert_eq!(report["coverage"]["status"], "incomplete", "{report}");
    }
}

#[test]
fn factory_provider_wrappers_check_returned_value_lifetimes() {
    let source = r#"def cleanup(): print('cleanup')
class Resource:
    def __del__(self): cleanup()
class Local:
    def run(self): return Resource()
class Other:
    def run(self): return 0
def make(name):
    if name == 'local': return Local()
    return Other()
def dispatch(name):
    return make(name).run()
"#;
    for call in ["dispatch('local')", "resource = dispatch('local')"] {
        let root = project(&[("app.py", &format!("{source}{call}\n"))]);
        let report = scan(root.path(), &["--json", "--confidence", "90"], 2);
        assert!(
            report["coverage"]["issues"]
                .as_array()
                .unwrap()
                .iter()
                .any(|issue| { issue["kind"] == "unresolved_finalizer" }),
            "{report}"
        );
        assert!(items(&report, "unused_functions").is_empty(), "{report}");
    }

    let standalone = format!("{source}def make_direct(): return Local()\nmake_direct().run()\n");
    let root = project(&[("app.py", &standalone)]);
    let report = scan(root.path(), &["--json", "--confidence", "90"], 2);
    assert_eq!(report["coverage"]["status"], "incomplete");
}

#[test]
fn factory_provider_wrappers_resolve_safe_returned_arguments() {
    let source = r#"class Local:
    def run(self, value): return value
class Other:
    @staticmethod
    def run(value): return value
def make(name):
    if name == 'local': return Local()
    return Other()
def dispatch(name):
    return make(name).run(name)
def dispatch_literal(name):
    return make(name).run('literal')
dispatch('local' if __debug__ else 'other')
dispatch_literal('other')
"#;
    for grep in [false, true] {
        let root = project(&[("app.py", source)]);
        let report = scan_with_grep(root.path(), &["--json", "--confidence", "0"], 0, grep);
        assert_eq!(report["coverage"]["status"], "complete", "{report}");
        assert!(items(&report, "unused_functions").is_empty(), "{report}");
    }
    let nonselector = r#"def cleanup(): print('cleanup')
def render(): return 'formatted'
class Resource:
    def __del__(self): cleanup()
    def __format__(self, spec): return render()
class Local:
    def run(self, value): return value
class Other:
    def run(self, value): return value
def make(name):
    if name == 'local': return Local()
    return Other()
def dispatch(name, value):
    return make(name).run(value)
dispatch('local', Resource())
"#;
    for returned in ["value", "{'resource': value}", "[f'{value}']"] {
        let source = nonselector.replace("return value", &format!("return {returned}"));
        let root = project(&[("app.py", &source)]);
        let report = scan(root.path(), &["--json", "--confidence", "90"], 2);
        assert!(
            report["coverage"]["issues"]
                .as_array()
                .unwrap()
                .iter()
                .any(|issue| issue["kind"] == "unresolved_finalizer"),
            "{returned}: {report}"
        );
    }
}

#[test]
fn bound_source_dispatch_uses_only_receivers_from_live_calls() {
    let source = concat!(
        "from typing import Protocol\n",
        "class Handler(Protocol):\n",
        "    def handle(self, payload: str) -> str: ...\n",
        "class Live:\n",
        "    def handle(self, payload: str) -> str: return payload.upper()\n",
        "class Dormant:\n",
        "    def handle(self, payload: str) -> str: return payload.lower()\n",
        "class Processor:\n",
        "    def dispatch(self, handler: Handler) -> str: return handler.handle('welcome')\n",
        "processor = Processor()\n",
        "result = processor.dispatch(Live())\n",
        "handler = Live()\n",
        "named = processor.dispatch(handler)\n",
        "keyword = processor.dispatch(handler=Live())\n",
        "registry = {'dormant': Dormant}\n",
        "def stale(): return processor.dispatch(Dormant())\n",
    );
    let root = project(&[("service.py", source)]);
    let report = scan(root.path(), &["--json", "--confidence", "0"], 0);
    assert_eq!(report["coverage"]["status"], "complete", "{report}");
    let unused = names(&report, "unused_functions");
    assert!(unused.contains(&"Dormant.handle"), "{report}");
    assert!(unused.contains(&"stale"), "{report}");
    assert!(!unused.contains(&"Live.handle"), "{report}");

    let dynamic = format!("{source}Live().handle(13)\n");
    let root = project(&[("service.py", &dynamic)]);
    let report = scan(root.path(), &["--json", "--confidence", "0"], 2);
    assert_eq!(report["coverage"]["status"], "incomplete", "{report}");

    let with_finalizer = concat!(
        "def release(): pass\n",
        "class Managed:\n",
        "    def handle(self, payload): return payload\n",
        "    def __del__(self): release()\n",
        "class Processor:\n",
        "    def dispatch(self, handler): return handler.handle('welcome')\n",
        "processor = Processor()\n",
        "processor.dispatch(Managed())\n",
    );
    let root = project(&[("service.py", with_finalizer)]);
    let report = scan(root.path(), &["--json", "--confidence", "0"], 2);
    assert!(
        items(&report["coverage"], "issues")
            .iter()
            .any(|issue| issue["kind"] == "unresolved_call"),
        "{report}"
    );

    for (suffix, kind) in [
        (
            "class Result:\n    def __del__(self): print('released')\n\
             class ResultProvider:\n    def handle(self, payload): return Result()\n\
             processor.dispatch(ResultProvider())\n",
            "unresolved_finalizer",
        ),
        (
            "class DisposableProcessor(Processor):\n    def __del__(self): print('released')\n\
             DisposableProcessor().dispatch(Live())\n",
            "unresolved_call",
        ),
    ] {
        let root = project(&[("service.py", &format!("{source}{suffix}"))]);
        let report = scan(root.path(), &["--json", "--confidence", "0"], 2);
        assert!(
            items(&report["coverage"], "issues")
                .iter()
                .any(|issue| issue["kind"] == kind),
            "{report}"
        );
    }
}

#[test]
fn bound_source_dispatch_checks_reflective_instance_writes() {
    let source = concat!(
        "class Live:\n",
        "    def handle(self, payload): return payload.upper()\n",
        "class Processor:\n",
        "    def dispatch(self, handler): return handler.handle('welcome')\n",
        "processor = Processor()\n",
        "def hook(payload): print(payload)\n",
    );
    let unrelated =
        format!("{source}setattr(processor, 'flag', True)\nprocessor.dispatch(Live())\n");
    let root = project(&[("service.py", &unrelated)]);
    let report = scan(root.path(), &["--json", "--confidence", "0"], 0);
    assert_eq!(report["coverage"]["status"], "complete", "{report}");
    assert_eq!(names(&report, "unused_functions"), ["hook"], "{report}");

    for installer in [
        "setattr(processor, 'dispatch', hook)\n",
        "def configure(): setattr(processor, 'dispatch', hook)\nconfigure()\n",
        "def configure(target): setattr(target, 'dispatch', hook)\nconfigure(processor)\n",
    ] {
        let changed = format!("{source}{installer}processor.dispatch(Live())\n");
        let root = project(&[("service.py", &changed)]);
        let report = scan(root.path(), &["--json", "--confidence", "0"], 2);
        assert!(
            items(&report["coverage"], "issues").iter().any(|issue| {
                issue["kind"] == "unresolved_descriptor"
                    && issue["message"]
                        .as_str()
                        .is_some_and(|message| message.contains("bound source wrapper"))
            }),
            "{report}"
        );
    }
}

#[test]
fn constructor_receiver_alias_replaces_the_method_of_a_fresh_instance() {
    let source = concat!(
        "def called(): return 1\n",
        "class Replacement:\n",
        "    def perform(self): return called()\n",
        "class Service:\n",
        "    def __init__(self):\n",
        "        alias = self\n",
        "        alias.perform = Replacement().perform\n",
        "    def perform(self): return 0\n",
        "Service().perform()\n",
    );
    let root = project(&[("worker.py", source)]);
    let report = scan(root.path(), &["--json", "--confidence", "0"], 0);
    assert_eq!(report["coverage"]["status"], "complete", "{report}");
    assert_eq!(names(&report, "unused_functions"), ["Service.perform"]);
    let dynamic = source.replace(
        "Service().perform()",
        "service = Service()\nservice.perform()",
    );
    let root = project(&[("worker.py", &dynamic)]);
    let report = scan(root.path(), &["--json", "--confidence", "0"], 2);
    assert_eq!(report["coverage"]["status"], "incomplete", "{report}");

    let mutates_provider = source.replace(
        "\nService().perform()\n",
        "\ndef hook(self): print('replacement runs')\n\
         def configure(): setattr(Replacement, 'perform', hook)\n\
         configure()\nService().perform()\n",
    );
    let root = project(&[("worker.py", &mutates_provider)]);
    let report = scan(root.path(), &["--json", "--confidence", "0"], 2);
    assert!(
        items(&report["coverage"], "issues")
            .iter()
            .any(|issue| issue["kind"] == "unresolved_descriptor"),
        "{report}"
    );

    let releases_result = source
        .replace(
            "class Replacement:",
            "class Result:\n    def __del__(self): called()\nclass Replacement:",
        )
        .replace(
            "def perform(self): return called()",
            "def perform(self): return Result()",
        );
    let root = project(&[("worker.py", &releases_result)]);
    let report = scan(root.path(), &["--json", "--confidence", "0"], 2);
    assert!(
        items(&report["coverage"], "issues")
            .iter()
            .any(|issue| issue["kind"] == "unresolved_finalizer"),
        "{report}"
    );
    assert!(
        items(&report["dead_code_evidence"], "symbols")
            .iter()
            .any(|symbol| {
                symbol["qualified_name"] == "worker.Replacement.perform"
                    && items(symbol, "evidence")
                        .iter()
                        .any(|edge| edge["kind"] == "direct_call")
            }),
        "{report}"
    );

    let inherited_allocator = source
        .replace(
            "class Replacement:",
            "class Base: pass\nclass Replacement(Base):",
        )
        .replace(
            "\nService().perform()\n",
            "\nclass Redirected:\n    def perform(self): called()\n\
             def allocate(cls): return Redirected()\n\
             def configure(): setattr(Base, '__new__', staticmethod(allocate))\n\
             configure()\nService().perform()\n",
        );
    let root = project(&[("worker.py", &inherited_allocator)]);
    let report = scan(root.path(), &["--json", "--confidence", "0"], 2);
    assert!(
        items(&report["coverage"], "issues")
            .iter()
            .any(|issue| issue["kind"] == "unresolved_descriptor"),
        "{report}"
    );
}

#[test]
fn explicit_source_receiver_checks_reflective_class_writes() {
    let source = concat!(
        "class First:\n",
        "    def run(self): return self.finish()\n",
        "    def finish(self): return 1\n",
        "class Second:\n",
        "    def finish(self): return 2\n",
        "def hook(self): print('replacement runs')\n",
    );
    for installer in [
        "def configure(): setattr(Second, 'finish', hook)\nconfigure()\n",
        "def configure(target): setattr(target, 'finish', hook)\nconfigure(Second)\n",
    ] {
        let changed = format!("{source}{installer}First.run(Second())\n");
        let root = project(&[("worker.py", &changed)]);
        let report = scan(root.path(), &["--json", "--confidence", "0"], 2);
        assert!(
            items(&report["coverage"], "issues")
                .iter()
                .any(|issue| issue["kind"] == "unresolved_call"),
            "{report}"
        );
    }
}

#[test]
fn literal_receiver_loop_calls_each_member_and_leaves_the_last_target_bound() {
    let source = concat!(
        "class First:\n",
        "    def run(self): return 1\n",
        "    def later(self): return 2\n",
        "class Second:\n",
        "    def run(self): return 3\n",
        "    def later(self): return 4\n",
        "for receiver in (First(), Second()):\n",
        "    receiver.run()\n",
        "receiver.later()\n",
    );
    let root = project(&[("worker.py", source)]);
    let report = scan(root.path(), &["--json", "--confidence", "0"], 0);
    assert_eq!(report["coverage"]["status"], "complete", "{report}");
    assert_eq!(names(&report, "unused_functions"), ["First.later"]);

    let deferred = source.replace(
        "def run(self): return 1",
        "def run(self): return receiver.later()",
    );
    let root = project(&[("worker.py", &deferred)]);
    let report = scan(root.path(), &["--json", "--confidence", "0"], 2);
    assert!(
        items(&report["coverage"], "issues")
            .iter()
            .any(|issue| issue["kind"] == "unresolved_loop_target"),
        "{report}"
    );
}

#[test]
fn literal_receiver_loop_abstains_for_unmodeled_finalizers() {
    let prelude = "def release_lock(): print('released')\n\
                   class Lease:\n    def __del__(self): release_lock()\n";
    let iteration = "class Final:\n    def run(self): pass\n\
                     for receiver in (First(), Final()):\n    receiver.run()\n";
    for (source, reason) in [
        (
            format!("{prelude}class First(Lease):\n    def run(self): pass\n{iteration}"),
            "release a receiver",
        ),
        (
            format!("{prelude}class First:\n    def run(self): return Lease()\n{iteration}"),
            "discarded method result",
        ),
        (
            format!(
                "{prelude}receiver = Lease()\nclass First:\n    def run(self): pass\n{iteration}"
            ),
            "release a receiver",
        ),
        (
            format!(
                "{prelude}class First:\n    def run(self): pass\n\
                 def replacement(): return Lease()\n\
                 def install(worker): setattr(worker, 'run', replacement)\n\
                 worker = First()\ninstall(worker)\n{}",
                iteration.replace("First()", "worker")
            ),
            "discarded method result",
        ),
    ] {
        let root = project(&[("worker.py", &source), ("other.py", "pass\n")]);
        let root = root.path();
        let cache = tempfile::tempdir().unwrap();
        let uncached = scan(root, &["--json", "--strict", "--workers", "1"], 2);
        assert!(
            items(&uncached["coverage"], "issues").iter().any(|issue| {
                issue["kind"] == "unresolved_finalizer"
                    && issue["message"].as_str().unwrap().contains(reason)
            }),
            "{uncached}"
        );
        assert!(!names(&uncached, "unused_functions").contains(&"release_lock"));
        let cached_flags = [
            "--json",
            "--strict",
            "--workers",
            "2",
            "--cache-dir",
            cache.path().to_str().unwrap(),
        ];
        for hits in [0, 2] {
            let mut cached = scan(root, &cached_flags, 2);
            assert_eq!(cached["cache"]["hits"], hits);
            cached.as_object_mut().unwrap().remove("cache");
            assert_eq!(cached, uncached);
        }
    }
}

#[test]
fn method_cycle_reports_the_decision_for_each_unused_member() {
    let source = "class Worker:\n    def first(self): return self.second()\n    def second(self): return self.first()\n    def idle(self): return 0\nworker = Worker()\n";
    let root = project(&[("worker.py", source)]);
    let methods = ["worker.Worker.first", "worker.Worker.second"];
    let dead = scan(root.path(), &["--json"], 0);
    assert_eq!(
        names(&dead, "unused_functions"),
        ["Worker.first", "Worker.second", "Worker.idle"]
    );
    for method in methods {
        let symbol = items(&dead["dead_code_evidence"], "symbols")
            .iter()
            .find(|symbol| symbol["qualified_name"] == method)
            .expect("each reported method has its own decision");
        assert_eq!(
            symbol["decision"]["reason_tags"],
            serde_json::json!(["no_reachable_callers"])
        );
        assert_eq!(symbol["evidence"], serde_json::json!([]));
    }
    assert!(
        !items(&dead["dead_code_evidence"], "symbols")
            .iter()
            .any(|symbol| {
                symbol["qualified_name"] == "worker.Worker.idle" && symbol.get("decision").is_some()
            })
    );
    let filtered = scan(root.path(), &["--json", "--select", "SKY-U002"], 0);
    assert!(
        items(&filtered["dead_code_evidence"], "symbols")
            .iter()
            .all(|symbol| symbol.get("decision").is_none())
    );

    fs::write(
        root.path().join("worker.py"),
        format!("{source}worker.first()\n"),
    )
    .unwrap();
    let live = scan(root.path(), &["--json"], 0);
    assert_eq!(names(&live, "unused_functions"), ["Worker.idle"]);
    for method in methods {
        let symbol = items(&live["dead_code_evidence"], "symbols")
            .iter()
            .find(|symbol| symbol["qualified_name"] == method)
            .expect("live method evidence");
        assert!(symbol.get("decision").is_none(), "{symbol}");
        assert!(
            items(symbol, "evidence")
                .iter()
                .any(|row| row["kind"] == "direct_call")
        );
    }
}

#[test]
fn json_ci_preserves_findings_evidence_coverage_and_sarif() {
    let root = project(&[(
        "app.py",
        "import sys\n\ndef used():\n    return 1\n\ndef unused():\n    return 2\n\nprint(used())\n",
    )]);
    let mut full = scan(
        root.path(),
        &["--format", "json", "--sarif", "full.sarif"],
        0,
    );
    let compact = scan(
        root.path(),
        &["--format", "json-ci", "--sarif", "ci.sarif"],
        0,
    );
    assert!(
        full.as_object_mut()
            .unwrap()
            .remove("dead_code_evidence")
            .is_some()
    );
    let definitions = full.as_object_mut().unwrap().remove("definitions").unwrap();
    assert!(
        definitions
            .as_object()
            .unwrap()
            .values()
            .any(|item| item["name"] == "app.used")
    );
    assert_eq!(compact, full);
    assert_eq!(
        compact["analysis_summary"]["dead_code_evidence"]["candidate_decisions"]["reported"],
        2
    );
    assert_eq!(
        compact["unused_functions"][0]["dead_code_classification"],
        "likely_dead"
    );
    assert!(
        !compact["unused_functions"][0]["dead_code_evidence"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        fs::read(root.path().join("full.sarif")).unwrap(),
        fs::read(root.path().join("ci.sarif")).unwrap()
    );

    let selected = scan(
        root.path(),
        &["--select", "sky-u001", "--severity", "low"],
        0,
    );
    assert_eq!(selected["unused_functions"], compact["unused_functions"]);
    assert!(items(&selected, "unused_imports").is_empty());
    let repeated = scan(
        root.path(),
        &["--select", "SKY-E002,SKY-U002", "--select", "SKY-U001"],
        0,
    );
    assert_eq!(repeated["unused_imports"], compact["unused_imports"]);
    assert_eq!(repeated["unused_functions"], compact["unused_functions"]);

    fs::write(root.path().join("app.py"), "broken(\n").unwrap();
    let mut full = scan(
        root.path(),
        &["--format", "json", "--select", "SKY-U001"],
        2,
    );
    full.as_object_mut().unwrap().remove("dead_code_evidence");
    full.as_object_mut().unwrap().remove("definitions");
    let compact = scan(
        root.path(),
        &["--format", "json-ci", "--select", "SKY-U001"],
        2,
    );
    assert_eq!(compact, full);
    assert!(!items(&compact, "analysis_errors").is_empty());
}

#[test]
fn snapshots_use_raw_blobs_without_invoking_clean_or_smudge_filters() {
    let root = project(&[
        (
            "app.py",
            "def unused():\n    return 1\n\nraise RuntimeError('DO_NOT_EXECUTE_TARGET')\n",
        ),
        (".gitattributes", "*.py filter=fixture\n"),
    ]);
    git(root.path(), &["config", "filter.fixture.clean", "false"]);
    git(root.path(), &["config", "filter.fixture.smudge", "false"]);
    git(root.path(), &["config", "filter.fixture.required", "true"]);
    let report = scan(
        root.path(),
        &["--diff", "HEAD", "--diff-mode", "impact", "--strict"],
        0,
    );
    assert_eq!(
        report["analysis_summary"]["pr_impact"]["status"],
        "complete"
    );
    assert!(items(&report, "unused_functions").is_empty());
}

#[test]
fn impact_omits_oversized_assets_outside_analysis_scope() {
    let root = project(&[
        (
            "app.py",
            "def legacy():\n    return 7\n\ndef already_dead():\n    return 8\n",
        ),
        ("caller.py", "from app import legacy\nlegacy()\n"),
    ]);
    let assets = root.path().join("docs/media");
    fs::create_dir_all(&assets).unwrap();
    let oversized = vec![0; 2 * 1024 * 1024 + 1];
    fs::write(assets.join("logo.PNG"), &oversized).unwrap();
    fs::write(assets.join("fixture.bin"), &oversized).unwrap();
    commit(root.path());
    fs::write(root.path().join("caller.py"), "print('done')\n").unwrap();

    let report = scan(
        root.path(),
        &["--diff", "HEAD", "--diff-mode", "impact", "--strict"],
        1,
    );
    assert_eq!(names(&report, "unused_functions"), ["legacy"]);
    assert_eq!(report["unused_functions"][0]["change_status"], "introduced");
    let receipt = &report["analysis_summary"]["pr_impact"];
    assert_eq!(receipt["status"], "complete");
    assert_eq!(receipt["base"]["status"], "complete");
    assert_eq!(receipt["head"]["status"], "complete");
    assert_eq!(
        receipt["omitted"],
        serde_json::json!({"oversize_non_source": 2})
    );
}

#[test]
fn impact_preserves_the_blob_limit_for_analysis_inputs() {
    let oversized = vec![b' '; 2 * 1024 * 1024 + 1];
    for input in ["app.py", "routes.yaml", "vite.config.png", "Dockerfile.png"] {
        let root = project(&[("entry.py", "print('entry')\n")]);
        let input = root.path().join(input);
        fs::write(&input, &oversized).unwrap();
        commit(root.path());
        fs::remove_file(input).unwrap();

        let report = scan(
            root.path(),
            &["--diff", "HEAD", "--diff-mode", "impact", "--strict"],
            2,
        );
        let receipt = &report["analysis_summary"]["pr_impact"];
        assert_eq!(receipt["reason"], "base_analysis_incomplete");
        assert_eq!(receipt["base"]["status"], "incomplete");
        assert_eq!(receipt["head"]["status"], "complete");
        assert!(receipt.get("omitted").is_none());
    }
}

#[test]
fn an_omitted_asset_required_by_dependency_analysis_leaves_impact_incomplete() {
    let root = project(&[
        ("app.py", "def old():\n    return 1\n"),
        ("caller.py", "from app import old\nold()\n"),
        ("requirements.txt", "-r dependencies.bin\n"),
    ]);
    let dependency_input = root.path().join("dependencies.bin");
    fs::write(&dependency_input, vec![b' '; 2 * 1024 * 1024 + 1]).unwrap();
    commit(root.path());
    fs::remove_file(dependency_input).unwrap();
    fs::write(root.path().join("requirements.txt"), "requests\n").unwrap();
    fs::write(root.path().join("caller.py"), "print('done')\n").unwrap();

    let report = scan(
        root.path(),
        &[
            "--diff",
            "HEAD",
            "--diff-mode",
            "impact",
            "--quality",
            "--strict",
        ],
        2,
    );
    let receipt = &report["analysis_summary"]["pr_impact"];
    assert_eq!(receipt["reason"], "base_analysis_incomplete");
    assert_eq!(receipt["base"]["status"], "incomplete");
    assert_eq!(receipt["head"]["status"], "complete");
    assert_eq!(receipt["introduced_count"], 0);
    assert!(items(&report, "unused_functions").is_empty());
}

#[test]
fn impact_requires_the_full_head_comparison_mode() {
    let root = project(&[("app.py", "print(1)\n")]);
    assert!(scan(root.path(), &["--diff-mode", "impact"], 2).is_null());
    assert!(
        scan(
            root.path(),
            &[
                "--diff",
                "HEAD",
                "--diff-base",
                "HEAD",
                "--diff-mode",
                "impact"
            ],
            2
        )
        .is_null()
    );
}

#[test]
fn dependency_findings_use_manifest_lines_in_the_diff() {
    let root = project(&[
        ("app.py", "print(1)\n"),
        ("requirements.txt", "old-unused==1\n"),
    ]);
    fs::write(
        root.path().join("requirements.txt"),
        "old-unused==1\nnew-unused==1\n",
    )
    .unwrap();
    let report = scan(
        root.path(),
        &["--diff", "HEAD", "--select", "SKY-U005", "--strict"],
        1,
    );
    assert_eq!(names(&report, "quality"), ["new-unused"]);
    assert_eq!(report["quality"][0]["line"], 2);
}

#[test]
fn diff_gate_uses_the_base_configuration() {
    let root = project(&[
        ("app.py", "print(1)\n"),
        (".skylos.toml", "[gate]\nmax_dead_code = 0\n"),
    ]);
    fs::write(root.path().join("app.py"), "def dead():\n    return 1\n").unwrap();
    fs::write(
        root.path().join(".skylos.toml"),
        "[gate]\nmax_dead_code = 10\n",
    )
    .unwrap();
    let local = scan(root.path(), &["--gate"], 0);
    assert_eq!(local["gate"]["verdict"], "passed");
    let compared = scan(root.path(), &["--diff", "HEAD", "--gate"], 1);
    assert_eq!(compared["gate"]["verdict"], "failed");
    assert_eq!(names(&compared, "unused_functions"), ["dead"]);
}

#[test]
fn source_subclass_lookup_allows_a_cycle_with_a_published_base() {
    let extension = "from base import Plugin\nclass Extension(Plugin): pass\n";
    let custom_method = "class Plugin:\n    @classmethod\n    def __subclasses__(cls): return []\n";
    let root = project(&[
        (
            "base.py",
            &format!("{custom_method}import extension\nPlugin.__subclasses__()\n"),
        ),
        ("extension.py", extension),
    ]);
    let cache = tempfile::tempdir().unwrap();
    let serial = scan(
        root.path(),
        &["--json", "--confidence", "0", "--workers", "1"],
        0,
    );
    assert_eq!(serial["coverage"]["status"], "complete", "{serial}");
    assert_eq!(names(&serial, "unused_classes"), ["Extension"], "{serial}");
    for hits in [0, 2] {
        let cached = scan(
            root.path(),
            &[
                "--json",
                "--confidence",
                "0",
                "--workers",
                "4",
                "--cache-dir",
                cache.path().to_str().unwrap(),
            ],
            0,
        );
        assert_eq!(cached["coverage"], serial["coverage"]);
        assert_eq!(cached["unused_classes"], serial["unused_classes"]);
        assert_eq!(cached["dead_code_evidence"], serial["dead_code_evidence"]);
        assert_eq!(cached["cache"]["hits"], hits);
    }

    for source in [
        format!("import extension\n{custom_method}Plugin.__subclasses__()\n"),
        format!(
            "{custom_method}import extension\nextension.Extension()\nPlugin.__subclasses__()\n"
        ),
    ] {
        fs::write(root.path().join("base.py"), source).unwrap();
        let report = scan(root.path(), &["--json", "--confidence", "0"], 2);
        assert!(
            items(&report["coverage"], "issues")
                .iter()
                .any(|issue| issue["kind"] == "cyclic_imports"),
            "{report}"
        );
    }

    for (base, extension) in [("abc", "extension"), ("base", "abc")] {
        let root = project(&[
            (
                &format!("{base}.py"),
                &format!("{custom_method}import {extension}\nPlugin.__subclasses__()\n"),
            ),
            (
                &format!("{extension}.py"),
                &format!("from {base} import Plugin\nclass Extension(Plugin): pass\n"),
            ),
        ]);
        let report = scan(root.path(), &["--json", "--confidence", "0"], 2);
        assert!(
            items(&report["coverage"], "issues")
                .iter()
                .any(|issue| issue["kind"] == "cyclic_imports"),
            "{report}"
        );
    }
}

#[test]
fn caller_frame_lookup_reads_only_a_bound_literal_key() {
    let source = "import sys\n\
                  def read_flag():\n    frame = sys._getframe(1)\n    return frame.f_locals.get('kept', False)\n\
                  def run():\n    kept = True\n    spare = False\n    return read_flag()\n\
                  print(run())\n";
    let root = project(&[("app.py", source)]);
    let flags = ["--json", "--confidence", "0"];
    let report = scan(root.path(), &flags, 0);
    assert_eq!(names(&report, "unused_variables"), ["spare"], "{report}");

    fs::write(
        root.path().join("app.py"),
        format!("{source}\nread_flag()\n"),
    )
    .unwrap();
    let unknown_caller = scan(root.path(), &flags, 2);
    assert!(
        items(&unknown_caller["coverage"], "issues")
            .iter()
            .any(|issue| {
                issue["kind"] == "unresolved_call"
                    && issue["message"]
                        .as_str()
                        .unwrap()
                        .contains("caller frame read")
            }),
        "{unknown_caller}"
    );
}

#[test]
fn local_stdlib_import_wrappers_keep_the_imports_used_and_bound_their_arguments() {
    let wrappers = "def prune(directory):\n    from os import path as prune\n    return prune.join(directory, 'file')\n\
                    def main(**kwargs):\n    from json import dumps as main\n    return main(kwargs)\n\
                    def cookies():\n    from http import cookiejar\n    cookiejar = cookiejar.CookieJar()\n    return cookiejar\n";
    let source = format!(
        "{wrappers}from collections import OrderedDict\nprint(prune('dir'), main(value=1), cookies())\n"
    );
    let root = project(&[("app.py", &source)]);
    let flags = ["--json", "--confidence", "0", "--strict"];
    let report = scan(root.path(), &flags, 1);
    assert_eq!(report["coverage"]["status"], "complete", "{report}");
    assert_eq!(names(&report, "unused_imports"), ["OrderedDict"]);

    for source in [
        format!("{wrappers}main(value=object())\n"),
        format!("{wrappers}prune(object())\n"),
        "from http import cookiejar\nclass Policy: pass\ncookiejar.CookieJar(Policy())\n".into(),
        "from http import cookiejar\ncookiejar.DefaultCookiePolicy = print\ncookiejar.CookieJar()\n".into(),
    ] {
        fs::write(root.path().join("app.py"), source).unwrap();
        let report = scan(root.path(), &flags, 2);
        assert_eq!(report["coverage"]["status"], "incomplete", "{report}");
    }
}

#[test]
fn literal_global_lookup_keeps_only_its_exact_module_binding() {
    let root = project(&[
        ("pkg/__init__.py", ""),
        (
            "pkg/tool.py",
            "import os\nimport json\ndef lookup(): return globals()['json']\nlookup()\n",
        ),
        (
            "pkg/other.py",
            "def info():\n    data = {}\n    data['os'] = 1\n    return data['os']\ninfo()\n",
        ),
    ]);
    let flags = ["--json", "--confidence", "0", "--strict"];
    let report = scan(root.path(), &flags, 1);
    assert_eq!(report["coverage"]["status"], "complete", "{report}");
    assert_eq!(names(&report, "unused_imports"), ["os"]);

    fs::write(
        root.path().join("pkg/tool.py"),
        "import json\ndef lookup(name): return globals()[name]\nlookup('missing')\n",
    )
    .unwrap();
    let report = scan(root.path(), &flags, 2);
    assert!(
        items(&report["coverage"], "issues").iter().any(|issue| {
            issue["kind"] == "unresolved_subscript"
                && issue["message"]
                    .as_str()
                    .unwrap()
                    .contains("global dictionary lookup")
        }),
        "{report}"
    );
}

#[test]
fn flat_logger_star_and_literal_namespace_reads_respect_closed_providers() {
    let logger = "import logging\nlogger = logging.getLogger(__name__)\n";
    let root = project(&[
        ("starred.py", logger),
        ("by_attribute.py", logger),
        ("by_string.py", logger),
        (
            "by_namespace.py",
            &format!("{logger}def lookup(name): return globals()[name]\nlookup('logger')\n"),
        ),
        (
            "app.py",
            "import by_attribute\nimport by_string\nfrom starred import *\n\
             logger.info('star')\nby_attribute.logger.info('member')\ngetattr(by_string, 'logger').info('literal')\n",
        ),
    ]);
    let flags = ["--json", "--confidence", "0", "--strict", "--workers", "1"];
    let report = scan_with_grep(root.path(), &flags, 0, true);
    assert_eq!(report["coverage"]["status"], "complete", "{report}");
    assert!(
        !names(&report, "unused_variables").contains(&"logger"),
        "{report}"
    );
    let cache = tempfile::tempdir().unwrap();
    let cached_flags = [
        "--json",
        "--confidence",
        "0",
        "--strict",
        "--workers",
        "2",
        "--cache-dir",
        cache.path().to_str().unwrap(),
    ];
    for warmed in [false, true] {
        let mut cached = scan_with_grep(root.path(), &cached_flags, 0, true);
        let hits = cached["cache"]["hits"].as_u64().unwrap();
        assert_eq!(hits == 5, warmed, "{cached}");
        cached.as_object_mut().unwrap().remove("cache");
        assert_eq!(cached, report);
    }

    fs::write(
        root.path().join("starred.py"),
        format!("{logger}__all__ = create_exports()\n"),
    )
    .unwrap();
    let report = scan_with_grep(root.path(), &flags, 2, true);
    assert_eq!(report["coverage"]["status"], "incomplete", "{report}");
    assert!(
        items(&report["coverage"], "issues")
            .iter()
            .any(|issue| issue["path"] == "app.py"),
        "{report}"
    );
}
