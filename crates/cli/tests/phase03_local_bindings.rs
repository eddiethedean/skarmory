use std::fs;
use std::path::Path;
use std::process::Command;

use serde_json::Value;

fn scan(files: &[(&str, &str)]) -> (i32, Value) {
    scan_with_options(files, &[])
}

fn scan_with_options(files: &[(&str, &str)], options: &[&str]) -> (i32, Value) {
    let root = fixture(files);
    scan_project(root.path(), options)
}

fn fixture(files: &[(&str, &str)]) -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    for (path, source) in files {
        let path = root.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, source).unwrap();
    }
    root
}

fn scan_project(root: &Path, options: &[&str]) -> (i32, Value) {
    let output = Command::new(env!("CARGO_BIN_EXE_skarmory"))
        .current_dir(root)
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
        .args(options)
        .output()
        .unwrap();
    assert!(output.status.code().is_some(), "{output:?}");
    let report = serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!("{error}: {output:?}");
    });
    (output.status.code().unwrap(), report)
}

fn findings<'a>(report: &'a Value, category: &str) -> &'a [Value] {
    report[category].as_array().unwrap()
}

fn assert_incomplete(files: &[(&str, &str)], expected_kind: &str, path: &str) {
    let (code, report) = scan(files);
    assert_eq!(code, 2, "{report}");
    assert_eq!(report["coverage"]["status"], "incomplete", "{report}");
    assert!(
        findings(&report["coverage"], "issues")
            .iter()
            .any(|item| item["kind"] == expected_kind && item["path"] == path),
        "{report}"
    );
}

#[test]
fn literal_globals_keep_read_declarations_without_executing_them() {
    let source = "def helper(): return unresolved_runtime_call()\n\
                  class Worker: pass\n\
                  def unused(): return 1\n\
                  def lookup(name): return globals()[name]\n\
                  def worker(): return globals()['Worker']\n\
                  lookup('helper')\nworker()\n";
    let (code, report) = scan(&[("app.py", source)]);
    assert_eq!(code, 0, "{report}");
    assert_eq!(report["coverage"]["status"], "complete", "{report}");
    assert!(findings(&report, "unused_classes").is_empty(), "{report}");
    let names: Vec<_> = findings(&report, "unused_functions")
        .iter()
        .map(|item| item["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["unused"], "{report}");
    for target in ["app.helper", "app.Worker"] {
        assert!(
            findings(&report["dead_code_evidence"], "symbols")
                .iter()
                .any(|symbol| {
                    symbol["qualified_name"] == target
                        && findings(symbol, "evidence")
                            .iter()
                            .any(|item| item["kind"] == "global_namespace_reference")
                }),
            "{report}"
        );
    }
}

#[test]
fn finite_reflection_is_scoped_to_the_called_receiver_and_preserves_cache_equivalence() {
    let project = fixture(&[
        (
            "peer.py",
            "class Peer:\n    def do_open_now(self): return 2\n",
        ),
        (
            "app.py",
            "from peer import Peer\n\
                      class Worker:\n\
                      \x20   def dispatch(self, operation):\n\
                      \x20       name = f'do_{operation}_now'\n\
                      \x20       return getattr(self, name)()\n\
                      \x20   def do_open_now(self): return 1\n\
                      \x20   def do_close_now(self): return 0\n\
                      Peer()\nWorker().dispatch('open')\n",
        ),
    ]);
    let (code, report) = scan_project(project.path(), &["--no-grep-verify", "--workers", "1"]);
    assert_eq!(code, 0, "{report}");
    assert_eq!(report["coverage"]["status"], "complete", "{report}");
    let unused: Vec<_> = findings(&report, "unused_functions")
        .iter()
        .map(|row| row["full_name"].as_str().unwrap())
        .collect();
    assert_eq!(
        unused,
        ["app.Worker.do_close_now", "peer.Peer.do_open_now"],
        "{report}"
    );
    let selected = report["definitions"]
        .as_object()
        .unwrap()
        .values()
        .find(|row| row["name"] == "app.Worker.do_open_now")
        .unwrap();
    assert_eq!(
        selected["dispatch_callers"],
        serde_json::json!([
            {"file": "app.py", "line": 3, "name": "app.Worker.dispatch", "kind": "finite_dispatch_call"},
        ]),
        "{report}"
    );
    assert!(
        findings(&report["dead_code_evidence"], "symbols")
            .iter()
            .any(|symbol| {
                symbol["qualified_name"] == "app.Worker.do_open_now"
                    && symbol["file"] == "app.py"
                    && symbol["line"] == 6
                    && findings(symbol, "evidence").iter().any(|edge| {
                        edge["kind"] == "finite_reflective_member" && edge["certainty"] == "certain"
                    })
            }),
        "{report}"
    );
    let cache = tempfile::tempdir().unwrap();
    for (workers, hits) in [("1", 0), ("4", 2)] {
        let (code, mut cached) = scan_project(
            project.path(),
            &[
                "--no-grep-verify",
                "--workers",
                workers,
                "--cache-dir",
                cache.path().to_str().unwrap(),
            ],
        );
        assert_eq!(code, 0, "{cached}");
        let stats = cached.as_object_mut().unwrap().remove("cache").unwrap();
        assert_eq!(stats["hits"], hits);
        assert_eq!(stats["misses"], 2 - hits);
        assert_eq!(cached, report);
    }
}

#[test]
fn unknown_reflection_keeps_coverage_incomplete() {
    let source = "class Worker:\n    def dispatch(self, name): return getattr(self, name)()\n\
                  \x20   def handle(self): return 1\nWorker().dispatch(input())\n";
    assert_incomplete(&[("app.py", source)], "unresolved_call", "app.py");
}

#[test]
fn filtered_directory_loops_preserve_the_final_python_binding() {
    let source = r#"
class Target:
    def a(self): return 'a'
    def z(self): return 'z'

target = Target()
for name in dir(target):
    if name.startswith('a'):
        getattr(target, name)()
"#;
    for (stop, expected_unused) in [("", vec![]), ("        break\n", vec!["app.Target.z"])] {
        let source = format!("{source}{stop}getattr(target, name)()\n");
        let (code, report) = scan_with_options(&[("app.py", &source)], &["--no-grep-verify"]);
        assert_eq!(code, 0, "{report}");
        let unused: Vec<_> = findings(&report, "unused_functions")
            .iter()
            .map(|row| row["full_name"].as_str().unwrap())
            .collect();
        assert_eq!(unused, expected_unused, "{report}");
    }

    let dunder_last = source
        .replace("def a(", "def A(")
        .replace("def z(", "def Z(")
        .replace("startswith('a')", "startswith('A')")
        + "getattr(target, name)()\n";
    assert_incomplete(&[("app.py", &dunder_last)], "unresolved_call", "app.py");
}

#[test]
fn runtime_attribute_misses_keep_possible_fallback_calls() {
    let source = r#"
class Target:
    def run(self): return 'selected'

def helper(): return 'fallback'
def fallback(): return helper()
getattr(Target(), input(), fallback)()
"#;
    let (code, report) = scan_with_options(&[("app.py", source)], &["--no-grep-verify"]);
    assert_eq!(code, 2, "{report}");
    let symbols = findings(&report["dead_code_evidence"], "symbols");
    for (target, kind) in [
        ("app.Target.run", "finite_dispatch_call"),
        ("app.fallback", "finite_dispatch_call"),
        ("app.helper", "closed_registry_call"),
    ] {
        assert!(
            symbols.iter().any(|row| row["qualified_name"] == target
                && findings(row, "evidence")
                    .contains(&serde_json::json!({"kind": kind, "certainty": "possible"}))),
            "{report}"
        );
    }
    assert!(findings(&report, "unused_functions").is_empty(), "{report}");
}

#[test]
fn external_playlist_callbacks_require_a_live_source_caller() {
    let source = "from m3u8 import load\n\
                  def decode(uri): return uri, ''\n\
                  class Client:\n\
                  \x20   @staticmethod\n\
                  \x20   def download(uri, *_): return decode(uri)\n\
                  \x20   def unrelated(self): return None\n\
                  def fetch(uri): return load(uri, http_client=Client())\n";
    for (entry, local, active) in [
        ("", false, false),
        ("fetch('s3://example/playlist')\n", false, true),
        ("fetch('s3://example/playlist')\n", true, false),
    ] {
        let source = format!("{source}{entry}");
        let mut files = vec![("app.py", source.as_str())];
        if local {
            files.push(("m3u8.py", "def load(uri, http_client): return uri\n"));
        }
        let (code, report) = scan_with_options(&files, &["--no-grep-verify"]);
        assert_eq!(code, 0, "{report}");
        assert_eq!(report["coverage"]["status"], "complete", "{report}");
        let callback = report["definitions"]
            .as_object()
            .unwrap()
            .values()
            .find(|row| row["name"] == "app.Client.download")
            .unwrap();
        assert_eq!(callback["line"], 5, "{report}");
        if active {
            assert_eq!(
                callback["dispatch_callers"],
                serde_json::json!([
                    {"file": "app.py", "line": 7, "name": "app.fetch", "kind": "external_protocol"},
                ]),
                "{report}"
            );
            assert!(
                findings(&report["dead_code_evidence"], "symbols")
                    .iter()
                    .any(|row| {
                        row["qualified_name"] == "app.decode"
                            && findings(row, "evidence")
                                .iter()
                                .any(|edge| edge["kind"] == "direct_call")
                    }),
                "{report}"
            );
        } else {
            assert!(callback.get("dispatch_callers").is_none(), "{report}");
        }
    }
}

#[test]
fn playlist_callback_reaches_only_the_selected_source_plugin() {
    let source = "import importlib\nfrom m3u8 import load\n\
                  PATHS = {'playlist': 'plugins:decode'}\n\
                  class Client:\n\
                  \x20   @staticmethod\n\
                  \x20   def download(uri, *_):\n\
                  \x20       path = PATHS['playlist']\n\
                  \x20       module, name = path.split(':')\n\
                  \x20       handler = getattr(importlib.import_module(module), name)\n\
                  \x20       return handler(uri), ''\n\
                  def fetch(uri): return load(uri, http_client=Client())\n";
    let plugins = "def decode(uri): return uri\ndef unused(uri): return uri\n";
    for (entry, replacement, active) in [
        ("", None, false),
        ("fetch('https://example.org/playlist')\n", None, true),
        (
            "fetch('https://example.org/playlist')\n",
            Some("def import_module(name): return None\n"),
            false,
        ),
    ] {
        let entry = format!("{source}{entry}");
        let mut files = vec![("playlist.py", entry.as_str()), ("plugins.py", plugins)];
        if let Some(replacement) = replacement {
            files.push(("importlib.py", replacement));
        }
        let (code, report) = scan_with_options(&files, &["--no-grep-verify"]);
        let definitions = report["definitions"].as_object().unwrap();
        let decode = definitions
            .values()
            .find(|row| row["name"] == "plugins.decode")
            .unwrap();
        if active {
            assert_eq!(code, 0, "{report}");
            assert_eq!(
                decode["dispatch_callers"],
                serde_json::json!([
                    {"file": "playlist.py", "line": 6, "name": "playlist.Client.download", "kind": "finite_dispatch_call"},
                ]),
                "{report}"
            );
        } else {
            assert!(decode.get("dispatch_callers").is_none(), "{report}");
        }
        assert_eq!(code, if replacement.is_some() { 2 } else { 0 }, "{report}");
        assert!(definitions.values().any(|row| {
            row["name"] == "plugins.unused" && row.get("dispatch_callers").is_none()
        }));
    }
}

#[test]
fn external_callback_cycle_requires_its_client_bindings_and_a_live_root() {
    let first = "from m3u8 import load\n\
                 class First:\n\
                 \x20   @staticmethod\n\
                 \x20   def download(uri, *_): return load(uri, http_client=Second())\n";
    let second = "class Second:\n\
                  \x20   @staticmethod\n\
                  \x20   def download(uri, *_): return load(uri, http_client=First())\n";
    let entry = "load('https://example.org/playlist', http_client=First())\n";
    for (source, second_caller, code) in [
        (format!("{first}{second}"), None, 0),
        (
            format!("{first}{second}{entry}"),
            Some("app.First.download"),
            0,
        ),
        (format!("{first}{entry}{second}"), None, 2),
    ] {
        let (status, report) = scan_with_options(&[("app.py", &source)], &["--no-grep-verify"]);
        assert_eq!(status, code, "{report}");
        let callback = report["definitions"]
            .as_object()
            .unwrap()
            .values()
            .find(|row| row["name"] == "app.Second.download")
            .unwrap();
        assert_eq!(
            callback["dispatch_callers"][0]["name"].as_str(),
            second_caller,
            "{report}"
        );
    }
}

#[test]
fn constructor_field_preserves_the_nested_playlist_callback_edge() {
    let source = "from m3u8 import load\n\
                  class Inner:\n\
                  \x20   @staticmethod\n\
                  \x20   def download(uri, *_): return uri, ''\n\
                  class Decoder:\n\
                  \x20   def __init__(self):\n\
                  \x20       self.contents = load('https://example.org/inner', http_client=Inner())\n\
                  \x20   def result(self): return self.contents\n\
                  class Outer:\n\
                  \x20   @staticmethod\n\
                  \x20   def download(uri, *_): return Decoder().result()\n";
    let entry = "load('https://example.org/outer', http_client=Outer())\n";
    for (entry, caller) in [("", None), (entry, Some("app.Decoder.__init__"))] {
        let source = format!("{source}{entry}");
        let (code, report) = scan_with_options(&[("app.py", &source)], &["--no-grep-verify"]);
        assert_eq!(code, 0, "{report}");
        let callback = report["definitions"]
            .as_object()
            .unwrap()
            .values()
            .find(|row| row["name"] == "app.Inner.download")
            .unwrap();
        assert_eq!(
            callback["dispatch_callers"][0]["name"].as_str(),
            caller,
            "{report}"
        );
    }
    let source = source.replace(
        "    def result(self):",
        "    @property\n    def contents(self): return None\n    def result(self):",
    );
    let source = format!("{source}{entry}");
    assert_incomplete(
        &[("app.py", &source)],
        "unresolved_attribute_write",
        "app.py",
    );
}

#[test]
fn named_decorators_retain_only_the_callbacks_written_into_their_registry() {
    let source = "COMMANDS = {}\nRESOLVERS = {}\n\
                  def register(fn):\n\
                  \x20   COMMANDS[fn.__name__] = fn\n\
                  \x20   return fn\n\
                  def resolves(kind):\n\
                  \x20   def put(fn):\n\
                  \x20       RESOLVERS[kind] = fn\n\
                  \x20       return fn\n\
                  \x20   return put\n\
                  @register\n\
                  def command(): return unmodeled_command()\n\
                  @resolves(str)\n\
                  def resolve(value): return unmodeled_resolver(value)\n\
                  def unused(): return None\n";
    let (code, report) = scan_with_options(&[("app.py", source)], &["--no-grep-verify"]);
    assert_eq!(code, 0, "{report}");
    let unused: Vec<_> = findings(&report, "unused_functions")
        .iter()
        .map(|row| row["full_name"].as_str().unwrap())
        .collect();
    assert_eq!(unused, ["app.unused"], "{report}");
    for target in ["app.command", "app.resolve"] {
        assert!(
            findings(&report["dead_code_evidence"], "symbols")
                .iter()
                .any(|symbol| symbol["qualified_name"] == target
                    && findings(symbol, "evidence")
                        == [serde_json::json!({
                            "kind": "callback_registry_declaration", "certainty": "certain",
                        })]),
            "{report}"
        );
    }
}

#[test]
fn nested_callback_publication_follows_only_live_container_references() {
    let source = r#"
class Target:
    def _callback(self): return unmodeled_callback_body()
    def publish(self, queue): queue.append(self._callback)

registry = {'callbacks': []}
registry['cycle'] = registry
getattr(Target(), 'publish')(registry['callbacks'])
"#;
    for (after, published) in [("", true), ("registry['callbacks'] = []\n", false)] {
        let source = format!("{source}{after}");
        let (code, report) = scan_with_options(&[("app.py", &source)], &["--no-grep-verify"]);
        assert_eq!(code, 0, "{report}");
        let original = findings(&report["dead_code_evidence"], "symbols")
            .iter()
            .find(|row| row["qualified_name"] == "app.Target._callback");
        if published {
            assert_eq!(
                findings(original.unwrap(), "evidence"),
                [
                    serde_json::json!({"kind": "callback_registry_declaration", "certainty": "certain"})
                ],
                "{report}"
            );
        } else {
            assert!(original.is_none(), "{report}");
            assert!(
                findings(&report, "unused_functions")
                    .iter()
                    .any(|row| { row["full_name"] == "app.Target._callback" }),
                "{report}"
            );
        }
    }
}

#[test]
fn imported_class_registry_writes_follow_module_initialization_order() {
    let app = "class Renderer:\n\
               \x20   modes = {'active': 'draw'}\n\
               \x20   def render(self):\n\
               \x20       method = Renderer.modes.get('active')\n\
               \x20       if method is not None:\n\
               \x20           return getattr(self, method)()\n\
               \x20   def draw(self): return 1\n\
               Renderer()\n";
    let driver = "import renderer\nrenderer.Renderer.modes = {}\nrenderer.Renderer().render()\n";
    for filename in ["a_driver.py", "z_driver.py"] {
        let (code, report) = scan_with_options(
            &[("renderer.py", app), (filename, driver)],
            &["--no-grep-verify"],
        );
        assert_eq!(code, 0, "{report}");
        let unused: Vec<_> = findings(&report, "unused_functions")
            .iter()
            .map(|row| row["full_name"].as_str().unwrap())
            .collect();
        assert_eq!(unused, ["renderer.Renderer.draw"], "{report}");
    }
    assert_incomplete(
        &[
            ("renderer.py", app),
            ("update.py", driver),
            (
                "render.py",
                "import renderer\nrenderer.Renderer().render()\n",
            ),
        ],
        "unresolved_attribute_write",
        "update.py",
    );
}

#[test]
fn variadic_identity_factory_shadows_builtin_attribute_lookup() {
    let source = "getattr = lambda *args: lambda value: value\n\
                  class Renderer:\n\
                  \x20   def render(self): return getattr(self, 'draw')(1)\n\
                  \x20   def draw(self): return 2\n\
                  Renderer().render()\n";
    let (code, report) = scan_with_options(&[("app.py", source)], &["--no-grep-verify"]);
    assert_eq!(code, 0, "{report}");
    let unused = findings(&report, "unused_functions");
    assert_eq!(unused.len(), 1, "{report}");
    assert_eq!(unused[0]["full_name"], "app.Renderer.draw", "{report}");
}

#[test]
fn bounded_attribute_hook_runs_only_for_missing_members() {
    let source = "def fallback(): return 2\n\
                  class Router:\n\
                  \x20   def __getattr__(self, name): return fallback\n\
                  \x20   def present(self): return 1\n";
    for (name, used, unused) in [
        ("present", "app.Router.present", "app.fallback"),
        ("absent", "app.fallback", "app.Router.present"),
    ] {
        let source = format!("{source}getattr(Router(), '{name}')()\n");
        let (code, report) = scan_with_options(&[("app.py", &source)], &["--no-grep-verify"]);
        assert_eq!(code, 0, "{report}");
        let definitions = report["definitions"].as_object().unwrap();
        assert!(
            definitions.values().any(|row| row["name"] == used
                && row["dispatch_callers"][0]["kind"] == "finite_dispatch_call"),
            "{report}"
        );
        assert!(
            findings(&report, "unused_functions")
                .iter()
                .any(|row| row["full_name"] == unused),
            "{report}"
        );
    }
}

#[test]
fn reflective_lookup_handles_only_attribute_errors_from_a_proxy() {
    let source = r#"
class Target:
    def present(self): return 'present'
    @property
    def broken(self): raise ValueError()

class Proxy:
    def __init__(self): self.target = Target()
    def __getattr__(self, name): return getattr(self.target, name)

def fallback(): return 'fallback'
"#;
    for (entry, target, kind) in [
        (
            "getattr(Proxy(), 'missing', fallback)()\n",
            "app.fallback",
            "finite_dispatch_call",
        ),
        (
            "if hasattr(Proxy(), 'missing'):\n    pass\nelse:\n    fallback()\n",
            "app.fallback",
            "closed_registry_call",
        ),
        (
            "getattr(Proxy(), 'present', fallback)()\n",
            "app.Target.present",
            "finite_dispatch_call",
        ),
        (
            "getattr(Proxy(), 'broken', fallback)()\n",
            "app.Target.broken",
            "closed_registry_call",
        ),
    ] {
        let source = format!("{source}{entry}");
        let (code, report) = scan_with_options(&[("app.py", &source)], &["--no-grep-verify"]);
        assert_eq!(code, 0, "{entry}: {report}");
        let symbols = findings(&report["dead_code_evidence"], "symbols");
        assert!(
            symbols.iter().any(|row| row["qualified_name"] == target
                && findings(row, "evidence")
                    .contains(&serde_json::json!({"kind": kind, "certainty": "certain"}))),
            "{entry}: {report}"
        );
        assert_eq!(
            symbols
                .iter()
                .any(|row| row["qualified_name"] == "app.fallback"
                    && findings(row, "evidence")
                        .iter()
                        .any(|event| event["kind"] == "closed_registry_call"
                            || event["kind"] == "finite_dispatch_call")),
            target == "app.fallback",
            "{entry}: {report}"
        );
    }

    let descriptor_miss = source
        .replace("raise ValueError()", "raise AttributeError('broken')")
        .replace(
            "class Proxy:",
            "    def __getattr__(self, name): return recovered\n\nclass Proxy:",
        )
        + "def recovered(): return 'recovered'\ngetattr(Proxy(), 'broken', fallback)()\n";
    let (code, report) = scan_with_options(&[("app.py", &descriptor_miss)], &["--no-grep-verify"]);
    assert_eq!(code, 0, "{report}");
    assert!(
        findings(&report["dead_code_evidence"], "symbols")
            .iter()
            .any(|row| {
                row["qualified_name"] == "app.recovered"
                    && findings(row, "evidence").contains(&serde_json::json!({
                        "kind": "finite_dispatch_call", "certainty": "certain",
                    }))
            }),
        "{report}"
    );
}

#[test]
fn literal_sys_modules_lookup_preserves_import_name_uncertainty() {
    let source = "import sys\ndef handle_open(): return 1\n\
                  def route(action): return getattr(sys.modules['dispatch'], f'handle_{action}')()\n\
                  route('open')\n";
    let (code, report) = scan_with_options(
        &[
            ("dispatch.py", source),
            ("peer.py", "def handle_open(): return 2\n"),
        ],
        &["--no-grep-verify"],
    );
    assert_eq!(code, 0, "{report}");
    assert!(
        findings(&report["dead_code_evidence"], "symbols")
            .iter()
            .any(|row| {
                row["qualified_name"] == "dispatch.handle_open"
                    && findings(row, "evidence").contains(&serde_json::json!({
                        "kind": "finite_dispatch_call", "certainty": "possible",
                    }))
            }),
        "{report}"
    );
    assert!(
        findings(&report, "unused_functions")
            .iter()
            .any(|row| { row["full_name"] == "peer.handle_open" }),
        "{report}"
    );
}

#[test]
fn literal_globals_require_the_original_builtins_namespace() {
    let source = "__builtins__ = {}\nimport json\n\
                  def lookup(): return globals()['json']\nlookup()\n";
    assert_incomplete(&[("app.py", source)], "unresolved_subscript", "app.py");

    let source = "import json\ndef lookup(): return globals()['json']\n\
                  __builtins__ = {}\nlookup()\n";
    let (code, report) = scan(&[("app.py", source)]);
    assert_eq!(code, 0, "{report}");
    assert_eq!(report["coverage"]["status"], "complete", "{report}");
    assert!(findings(&report, "unused_imports").is_empty(), "{report}");
}

#[test]
fn local_import_wrappers_abstain_when_an_import_shadows_the_parameter() {
    for source in [
        "def join(path):\n    from os import path\n    return path.join(path, 'sub')\njoin('base')\n",
        "def encode(**data):\n    from json import dumps as data\n    return data(data)\nencode(item=1)\n",
    ] {
        assert_incomplete(&[("app.py", source)], "unresolved_call", "app.py");
    }
}

#[test]
fn local_stdlib_calls_abstain_when_an_initializer_dependency_is_shadowed() {
    let json =
        "def encode(**data):\n    from json import dumps\n    return dumps(data)\nencode(item=1)\n";
    let cookies = "def cookies():\n    from http import cookiejar\n    cookiejar = cookiejar.CookieJar()\n    return cookiejar\ncookies()\n";
    for (source, dependencies) in [
        (json, ["re.py", "enum.py"]),
        (cookies, ["calendar.py", "urllib.py"]),
    ] {
        let (code, report) = scan(&[("app.py", source)]);
        assert_eq!(code, 0, "{report}");
        assert_eq!(report["coverage"]["status"], "complete", "{report}");
        for path in dependencies {
            assert_incomplete(
                &[("app.py", source), (path, "sentinel = 1\n")],
                "unresolved_call",
                "app.py",
            );
        }
    }
}

#[test]
fn flat_wildcards_require_a_project_import_provider() {
    for name in ["os", "sys", "time"] {
        assert_incomplete(
            &[
                ("app.py", &format!("from {name} import *\nprint(payload)\n")),
                (&format!("{name}.py"), "payload = 'local'\n"),
            ],
            "unsupported_construct",
            "app.py",
        );
    }

    let (code, report) = scan(&[
        ("app.py", "from utilities import *\nprint(payload)\n"),
        ("utilities.py", "payload = 'local'\n"),
    ]);
    assert_eq!(code, 0, "{report}");
    assert_eq!(report["coverage"]["status"], "complete", "{report}");
    assert!(findings(&report, "unused_variables").is_empty(), "{report}");
}

#[test]
fn wildcard_reads_follow_a_guarded_relative_reexport_to_the_original_import() {
    let (code, report) = scan(&[
        ("config.py", "VALUE = 1\n"),
        ("unrelated.py", "import config\n"),
        ("package/__init__.py", ""),
        ("package/leaf.py", "import config\n"),
        (
            "package/provider.py",
            "ACTIVE = True\nif ACTIVE:\n    from .leaf import *\nelse:\n    from .missing import *\n",
        ),
        (
            "package/consumer.py",
            "from .provider import *\ndef run():\n    return config.VALUE\n",
        ),
        ("app.py", "from package.consumer import run\nprint(run())\n"),
    ]);
    assert_eq!(code, 0, "{report}");
    let imports = report["unused_imports"].as_array().unwrap();
    assert_eq!(imports.len(), 1, "{report}");
    assert_eq!(imports[0]["file"], "unrelated.py", "{report}");
    let symbols = report["dead_code_evidence"]["symbols"].as_array().unwrap();
    assert!(
        symbols.iter().any(|row| {
            row["qualified_name"] == "package.leaf.config"
                && row["file"] == "package/leaf.py"
                && row["line"] == 1
                && row["evidence"].as_array().unwrap().iter().any(|event| {
                    event["kind"] == "wildcard_binding_read" && event["certainty"] == "possible"
                })
        }),
        "{report}"
    );
}

#[test]
fn wildcard_reads_keep_unresolved_provider_exports_incomplete() {
    for provider in [
        "import config\n__all__ = input()\n",
        "import config\nif input():\n    __all__ = ['config']\n",
        "import config\nfrom consumer import *\n",
    ] {
        assert_incomplete(
            &[
                ("config.py", "VALUE = 1\n"),
                ("provider.py", provider),
                (
                    "consumer.py",
                    "from provider import *\nprint(config.VALUE)\n",
                ),
            ],
            "unsupported_construct",
            "consumer.py",
        );
    }
    assert_incomplete(
        &[
            ("provider.py", "VALUE = 1\n"),
            (
                "consumer.py",
                "import provider\nsetattr(provider, '__all__', ())\nfrom provider import *\n",
            ),
        ],
        "unresolved_attribute_write",
        "consumer.py",
    );
}

#[test]
fn wildcard_branch_input_does_not_change_unknown_calls_in_other_modules() {
    assert_incomplete(
        &[
            ("provider.py", "VALUE = 1\n"),
            (
                "consumer.py",
                "from provider import *\nif input():\n    print(VALUE)\n",
            ),
            ("unrelated.py", "value = unknown_branch()\n"),
        ],
        "unresolved_call",
        "unrelated.py",
    );
}

#[test]
fn wildcard_deletion_before_import_does_not_hide_an_earlier_binding() {
    let (code, report) = scan(&[
        ("config.py", "VALUE = 1\n"),
        ("provider.py", "import config\nREADY = 1\n"),
        (
            "app.py",
            "import provider\nconfig = 2\ndel provider.config\nfrom provider import *\nprint(config)\n",
        ),
    ]);
    assert_eq!(code, 2, "{report}");
    assert_eq!(report["coverage"]["status"], "incomplete", "{report}");
    assert!(
        findings(&report["coverage"], "issues").iter().any(|item| {
            item["kind"] == "unresolved_attribute_write"
                && item["path"] == "app.py"
                && item["line"] == 4
        }),
        "{report}"
    );
    assert!(findings(&report, "unused_variables").is_empty(), "{report}");

    let (code, report) = scan(&[
        ("config.py", "VALUE = 1\n"),
        ("provider.py", "import config\n"),
        (
            "app.py",
            "import provider\nfrom provider import *\ndel provider.config\nprint(config.VALUE)\n",
        ),
    ]);
    assert_eq!(code, 0, "{report}");
    assert_eq!(report["coverage"]["status"], "complete", "{report}");
    assert!(findings(&report, "unused_imports").is_empty(), "{report}");
}

#[test]
fn wildcard_chains_keep_an_independent_import_at_any_hop() {
    for (app_prefix, bridge_prefix, unused_file) in [
        ("", "", None),
        ("import config\n", "", Some("provider.py")),
        ("", "import config\n", Some("provider.py")),
        (
            "import config\nglobals()['config'] = 2\n",
            "",
            Some("app.py"),
        ),
    ] {
        let (code, report) = scan(&[
            ("config.py", "VALUE = 1\n"),
            ("provider.py", "import config\n"),
            (
                "bridge.py",
                &format!("{bridge_prefix}from provider import *\n"),
            ),
            (
                "app.py",
                &format!("{app_prefix}from bridge import *\nprint(config.VALUE)\n"),
            ),
        ]);
        assert_eq!(code, 0, "{report}");
        assert_eq!(report["coverage"]["status"], "complete", "{report}");
        let imports = findings(&report, "unused_imports");
        assert_eq!(
            imports.len(),
            usize::from(unused_file.is_some()),
            "{report}"
        );
        assert_eq!(
            findings(&report["dead_code_evidence"], "symbols")
                .iter()
                .any(|row| {
                    row["qualified_name"] == "provider.config"
                        && findings(row, "evidence")
                            .iter()
                            .any(|item| item["kind"] == "wildcard_binding_read")
                }),
            unused_file != Some("provider.py"),
            "{report}"
        );
        if let Some(file) = unused_file {
            assert_eq!(imports[0]["file"], file, "{report}");
        }
    }
}

#[test]
fn wildcard_imports_resolve_package_from_lists() {
    for (provider, package) in [
        ("package/provider.py", ""),
        ("package/__init__.py", "from . import config\n"),
    ] {
        let mut files = vec![
            ("package/__init__.py", package),
            ("package/config.py", "VALUE = 1\n"),
        ];
        let app = if provider == "package/provider.py" {
            files.push((provider, "from . import config\n"));
            "from package.provider import *\nprint(config.VALUE)\n"
        } else {
            "from package import *\nprint(config.VALUE)\n"
        };
        files.push(("app.py", app));
        let (code, report) = scan(&files);
        assert_eq!(code, 0, "{report}");
        assert_eq!(report["coverage"]["status"], "complete", "{report}");
        assert!(findings(&report, "unused_imports").is_empty(), "{report}");
        assert!(
            findings(&report["dead_code_evidence"], "symbols")
                .iter()
                .any(|row| {
                    row["file"] == provider
                        && row["line"] == 1
                        && findings(row, "evidence")
                            .iter()
                            .any(|item| item["kind"] == "wildcard_binding_read")
                }),
            "{report}"
        );
    }

    let (code, report) = scan(&[
        ("package/__init__.py", "config = 3\n"),
        ("package/config.py", "VALUE = 1\n"),
        ("provider.py", "from package import config\n"),
        ("app.py", "from provider import *\nprint(config)\n"),
    ]);
    assert_eq!(code, 0, "{report}");
    assert_eq!(report["coverage"]["status"], "complete", "{report}");
    assert!(findings(&report, "unused_imports").is_empty(), "{report}");
    let unused = findings(&report, "unused_variables");
    assert_eq!(unused.len(), 1, "{report}");
    assert_eq!(unused[0]["file"], "package/config.py", "{report}");
}

#[test]
fn wildcard_imports_resolve_children_attached_under_their_original_names() {
    let (code, report) = scan(&[
        ("package/__init__.py", "from . import config as selected\n"),
        ("package/config.py", "def run(): print('actual')\n"),
        (
            "app.py",
            "class Previous:\n    @staticmethod\n    def run(): print('stale')\nconfig = Previous\nfrom package import *\nconfig.run()\n",
        ),
    ]);
    assert_eq!(code, 0, "{report}");
    assert_eq!(report["coverage"]["status"], "complete", "{report}");
    let unused = findings(&report, "unused_functions");
    assert_eq!(unused.len(), 1, "{report}");
    assert_eq!(unused[0]["full_name"], "app.Previous.run", "{report}");
}

#[test]
fn finite_dictionary_keys_preserve_aliases_and_copy_order() {
    let (code, report) = scan(&[(
        "app.py",
        "def retained(): return 1\n\
         def overwritten(): return 2\n\
         def run():\n\
         \x20   handlers = {}\n\
         \x20   alias = handlers\n\
         \x20   key = 'route'\n\
         \x20   alias[key] = retained\n\
         \x20   saved = handlers.copy()\n\
         \x20   alias[key] = overwritten\n\
         \x20   del alias[key]\n\
         \x20   key = 'unrelated'\n\
         \x20   return saved.get('route')()\n\
         run()\n",
    )]);
    assert_eq!(code, 0, "{report}");
    assert_eq!(report["coverage"]["status"], "complete", "{report}");
    let unused = findings(&report, "unused_functions");
    assert_eq!(unused.len(), 1, "{report}");
    assert_eq!(unused[0]["full_name"], "app.overwritten", "{report}");
}

#[test]
fn finite_dictionary_keys_follow_registry_reads_and_capture_tuple_elements() {
    let project = fixture(&[
        (
            "handlers.py",
            "def selected(): return 1\ndef overwritten(): return 2\n",
        ),
        (
            "app.py",
            "from handlers import selected, overwritten\n\
             def run():\n\
             \x20   names = {'route': 'original'}\n\
             \x20   kind = 'original'\n\
             \x20   key = (kind, True)\n\
             \x20   registry = {}\n\
             \x20   registry[(names['route'], 1)] = overwritten\n\
             \x20   kind = 'rebound'\n\
             \x20   registry[key] = selected\n\
             \x20   return registry[(names.get('route'), True)]()\n\
             run()\n",
        ),
    ]);
    let (code, report) = scan_project(project.path(), &["--no-grep-verify", "--workers", "1"]);
    assert_eq!(code, 0, "{report}");
    assert_eq!(report["coverage"]["status"], "complete", "{report}");
    let unused = findings(&report, "unused_functions");
    assert_eq!(unused.len(), 1, "{report}");
    assert_eq!(unused[0]["full_name"], "handlers.overwritten", "{report}");
    assert!(
        findings(&report["dead_code_evidence"], "symbols")
            .iter()
            .any(|row| row["qualified_name"] == "handlers.selected"
                && row["file"] == "handlers.py"
                && row["line"] == 1
                && findings(row, "evidence").iter().any(|event| {
                    event["kind"] == "direct_call" && event["certainty"] == "certain"
                })),
        "{report}"
    );
    let cache = tempfile::tempdir().unwrap();
    for (workers, hits) in [("1", 0), ("4", 2)] {
        let (code, mut cached) = scan_project(
            project.path(),
            &[
                "--no-grep-verify",
                "--workers",
                workers,
                "--cache-dir",
                cache.path().to_str().unwrap(),
            ],
        );
        assert_eq!(code, 0, "{cached}");
        let stats = cached.as_object_mut().unwrap().remove("cache").unwrap();
        assert_eq!(stats["hits"], hits);
        assert_eq!(stats["misses"], 2 - hits);
        assert_eq!(cached, report);
    }
}

#[test]
fn local_dictionary_get_evaluates_the_default_before_lookup() {
    let source = "def selected(): return 1\n\
                  def dormant(): return 2\n\
                  def run():\n\
                  \x20   names = {'route': 'before'}\n\
                  \x20   def default():\n\
                  \x20       key = 'route'\n\
                  \x20       names[key] = 'open'\n\
                  \x20       return 'fallback'\n\
                  \x20   registry = {}\n";
    for (lookup, expected_key) in [
        ("names.get('route', default())", "open"),
        ("names.get('missing', default())", "fallback"),
    ] {
        let app = format!(
            "{source}    registry[{lookup}] = selected\n    return registry['{expected_key}']()\nrun()\n"
        );
        let (code, report) = scan_with_options(&[("app.py", &app)], &["--no-grep-verify"]);
        assert_eq!(code, 0, "{report}");
        assert_eq!(report["coverage"]["status"], "complete", "{report}");
        let unused = findings(&report, "unused_functions");
        assert_eq!(unused.len(), 1, "{report}");
        assert_eq!(unused[0]["full_name"], "app.dormant", "{report}");
    }
}

#[test]
fn computed_writes_abstain_for_unknown_keys_and_escaping_tables() {
    for source in [
        "def run(key):\n    table = {}\n    table[key] = 1\n    return 1\nrun(input())\n",
        "def run(key):\n    table = {}\n    table[(key,)] = 1\n    return 1\nrun(input())\n",
        "def run():\n    names = {'route': 'item'}\n    table = {}\n    table[names.get('route', input())] = 1\n    return table['item']\nrun()\n",
        "def run():\n    table = {}\n    key = 'item'\n    table[key] = 1\n    return table\nrun()\n",
        "def run():\n    table = {}\n    key = 'item'\n    table[key] = 1\n    del table['missing']\n    return table[key]\nrun()\n",
    ] {
        assert_incomplete(
            &[("app.py", source)],
            "unresolved_attribute_write",
            "app.py",
        );
    }
}

#[test]
fn registry_proofs_reject_loop_control_without_a_loop_in_the_same_scope() {
    let prefix = "def selected(): return 1\n\
                  def dormant(): return 2\n\
                  table = {int: {'route': selected}, str: {'route': dormant}}\n\
                  table[type(1)]['route']()\n";
    for (suffix, line) in [
        ("def never_called():\n    break\n", 6),
        ("raise ValueError()\ncontinue\n", 6),
        ("for key in ():\n    def invalid():\n        break\n", 7),
        ("for key in ():\n    class Invalid:\n        continue\n", 7),
    ] {
        let source = format!("{prefix}{suffix}");
        let (code, report) = scan(&[("app.py", &source)]);
        assert_eq!(code, 2, "{report}");
        assert_eq!(report["coverage"]["status"], "incomplete", "{report}");
        assert!(
            findings(&report["coverage"], "issues").iter().any(|issue| {
                issue["kind"] == "parse_error" && issue["path"] == "app.py" && issue["line"] == line
            }),
            "{report}"
        );
        assert!(findings(&report, "unused_functions").is_empty(), "{report}");
    }
}

#[test]
fn registry_proofs_accept_loop_control_inside_a_nested_branch() {
    let (code, report) = scan(&[(
        "app.py",
        "def selected(): return 1\n\
         def dormant(): return 2\n\
         table = {int: {'route': selected}, str: {'route': dormant}}\n\
         for key in (0, 1):\n\
         \x20   if key:\n\
         \x20       break\n\
         \x20   else:\n\
         \x20       continue\n\
         \x20   dormant()\n\
         table[type(1)]['route']()\n",
    )]);
    assert_eq!(code, 0, "{report}");
    assert_eq!(report["coverage"]["status"], "complete", "{report}");
    let unused = findings(&report, "unused_functions");
    assert_eq!(unused.len(), 1, "{report}");
    assert_eq!(unused[0]["full_name"], "app.dormant", "{report}");
}

#[test]
fn shared_tuple_keys_abstain_when_expansion_exceeds_the_local_proof_budget() {
    let mut source = String::from("def run():\n    table = {}\n    key = (0,)\n");
    for _ in 0..4 {
        source.push_str("    key = (key, key, key, key, key, key, key, key)\n");
    }
    source.push_str("    table[key] = 1\n    return table[key]\nrun()\n");
    assert_incomplete(
        &[("app.py", &source)],
        "unresolved_attribute_write",
        "app.py",
    );
}

#[test]
fn a_local_registry_closure_uses_its_current_captured_key() {
    let (code, report) = scan(&[(
        "app.py",
        "def before(): return 1\n\
         def after(): return 2\n\
         def run():\n\
         \x20   table = {}\n\
         \x20   table['original'] = before\n\
         \x20   key = 'original'\n\
         \x20   def register(callback):\n\
         \x20       table[key] = callback\n\
         \x20   key = 'latest'\n\
         \x20   register(after)\n\
         \x20   return table['latest']()\n\
         run()\n",
    )]);
    assert_eq!(code, 0, "{report}");
    assert_eq!(report["coverage"]["status"], "complete", "{report}");
    let unused = findings(&report, "unused_functions");
    assert_eq!(unused.len(), 1, "{report}");
    assert_eq!(unused[0]["full_name"], "app.before", "{report}");
}

#[test]
fn nested_registry_evidence_credits_the_selected_module_member() {
    let (code, report) = scan(&[
        (
            "handlers.py",
            "def selected(): return 1\ndef obsolete(): return 2\n",
        ),
        ("other.py", "TABLE = {'row': {'name': 'obsolete'}}\n"),
        (
            "app.py",
            "import handlers\nTABLE = {'row': {'name': 'selected'}}\ndef lookup():\n    name = TABLE['row'].get('name')\n    return hasattr(handlers, name)\nlookup()\n",
        ),
    ]);
    assert_eq!(code, 0, "{report}");
    assert_eq!(report["coverage"]["status"], "complete", "{report}");
    let unused = findings(&report, "unused_functions");
    assert_eq!(unused.len(), 1, "{report}");
    assert_eq!(unused[0]["full_name"], "handlers.obsolete", "{report}");
    assert!(
        findings(&report["dead_code_evidence"], "symbols")
            .iter()
            .any(|row| row["qualified_name"] == "handlers.selected"
                && findings(row, "evidence").iter().any(|event| {
                    event["kind"] == "nested_dict_getattr_registry"
                        && event["certainty"] == "certain"
                })),
        "{report}"
    );
}

#[test]
fn registry_products_do_not_supply_an_operator_for_their_parent() {
    let source = "def selected(): return 1\ndef other(): return 2\n\
                  registry = {int: {2: selected, 24: other}}\n";
    let exact = format!("{source}registry[type(1)][2 * 3 * 4]()\n");
    let (code, report) = scan(&[("app.py", &exact)]);
    assert_eq!(code, 0, "{report}");
    assert_eq!(findings(&report, "unused_functions").len(), 1, "{report}");
    assert_eq!(report["unused_functions"][0]["full_name"], "app.selected");

    let mixed = format!("{source}registry[type(1)][2 * 3 - 4]()\n");
    assert_incomplete(&[("app.py", &mixed)], "unresolved_call", "app.py");
}

#[test]
fn registry_method_defaults_use_the_class_namespace() {
    let (code, report) = scan(&[(
        "app.py",
        "def default_handler(router): return 'module'\n\
         class Router:\n\
         \x20   def default_handler(self): return 'class'\n\
         \x20   def run(self, handler=default_handler):\n\
         \x20       return handler(self)\n\
         router = Router()\n\
         registry = {int: {'run': router.run}}\n\
         registry[type(1)]['run']()\n",
    )]);
    assert_eq!(code, 0, "{report}");
    assert_eq!(report["coverage"]["status"], "complete", "{report}");
    let unused = findings(&report, "unused_functions");
    assert_eq!(unused.len(), 1, "{report}");
    assert_eq!(unused[0]["full_name"], "app.default_handler", "{report}");
    assert!(
        findings(&report["dead_code_evidence"], "symbols")
            .iter()
            .any(|row| row["qualified_name"] == "app.Router.default_handler"
                && findings(row, "evidence").iter().any(|event| {
                    event["kind"] == "closed_registry_call" && event["certainty"] == "certain"
                })),
        "{report}"
    );
}

#[test]
fn an_uninitialized_class_local_default_falls_back_to_globals() {
    let (code, report) = scan(&[(
        "app.py",
        "def default_handler(router): return 'global'\n\
         def make_router():\n\
         \x20   def default_handler(router): return 'enclosing'\n\
         \x20   class Router:\n\
         \x20       def run(self, handler=default_handler): return handler(self)\n\
         \x20       def default_handler(self): return 'class'\n\
         \x20   return Router().run\n\
         registry = {int: {'run': make_router()}}\n\
         registry[type(1)]['run']()\n",
    )]);
    assert_eq!(code, 0, "{report}");
    let unused: Vec<_> = findings(&report, "unused_functions")
        .iter()
        .map(|item| item["full_name"].as_str().unwrap())
        .collect();
    assert_eq!(
        unused,
        [
            "app.make_router.default_handler",
            "app.make_router.Router.default_handler",
        ],
        "{report}"
    );
}

#[test]
fn a_conditional_provider_member_does_not_prove_registry_presence() {
    let (code, report) = scan_with_options(
        &[
            (
                "app.py",
                "import handlers\nfrom handlers import backup\n\
                    keys = {'section': {'x': 'selected'}}\n\
                    if hasattr(handlers, keys['section']['x']):\n\
                    \x20   print('present')\n\
                    else:\n\
                    \x20   backup()\n",
            ),
            (
                "handlers.py",
                "rollout_fraction = 0.0\n\
                         if rollout_fraction:\n\
                         \x20   def selected(): return 1\n\
                         def backup(): return 2\n",
            ),
        ],
        &["--no-grep-verify"],
    );
    assert_eq!(code, 2, "{report}");
    assert_eq!(report["coverage"]["status"], "incomplete", "{report}");
    assert!(findings(&report, "unused_functions").is_empty(), "{report}");
    assert!(
        findings(&report["coverage"], "issues").iter().any(|item| {
            item["path"] == "app.py"
                && item["kind"] == "unresolved_call"
                && item["message"]
                    == "registry member presence depends on a conditional module binding"
        }),
        "{report}"
    );
    assert!(
        !findings(&report["dead_code_evidence"], "symbols")
            .iter()
            .filter(|row| row["qualified_name"] == "handlers.selected")
            .any(|row| findings(row, "evidence").iter().any(|event| {
                event["kind"] == "nested_dict_getattr_registry" && event["certainty"] == "certain"
            })),
        "{report}"
    );
}

#[test]
fn literal_string_set_membership_preserves_the_selected_branch() {
    let (code, report) = scan(&[(
        "app.py",
        "def retained(): return 1\ndef dormant(): return 2\n\
         if 'selected' in {'other', 'selected'}:\n    retained()\nelse:\n    dormant()\n",
    )]);
    assert_eq!(code, 0, "{report}");
    assert_eq!(report["coverage"]["status"], "complete", "{report}");
    let unused = findings(&report, "unused_functions");
    assert_eq!(unused.len(), 1, "{report}");
    assert_eq!(unused[0]["full_name"], "app.dormant", "{report}");

    assert_incomplete(
        &[(
            "app.py",
            "def run(value):\n    return value in {'selected'}\nrun(input())\n",
        )],
        "unresolved_membership",
        "app.py",
    );
}
