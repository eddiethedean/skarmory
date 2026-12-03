use super::*;

pub(super) enum ImportTarget {
    Binding(SymbolId, Location),
    Module { visible: ScopeId, loaded: ScopeId },
    Missing,
}

impl Graph<'_> {
    pub(super) fn stub_import_target(
        &self,
        source: ScopeId,
        import: &Import,
        module: &str,
    ) -> Option<ImportTarget> {
        if !self.files[source].is_stub() {
            return None;
        }
        let stub = self.stub_modules.get(module).copied();
        if let Some(member) = import.member.as_deref() {
            if let Some(file) = stub {
                let before = if file == source { import.local.at } else { END };
                if let Some(binding) = self.local(file, member, before)
                    && !matches!(self.symbols[binding].binding, Binding::Deleted)
                {
                    return Some(ImportTarget::Binding(binding, before));
                }
            }
            let package = stub.or_else(|| self.modules.get(module).copied());
            if package.is_some_and(|file| self.files[file].is_package)
                && let Some(&child) = self.stub_modules.get(format!("{module}.{member}").as_str())
            {
                return Some(ImportTarget::Module {
                    visible: child,
                    loaded: child,
                });
            }
            return (stub.is_some() && !self.modules.contains_key(module))
                .then_some(ImportTarget::Missing);
        }
        let loaded = stub?;
        let visible = self.visible_import_module(source, import, module);
        Some(
            self.stub_modules
                .get(visible.as_ref())
                .or_else(|| self.modules.get(visible.as_ref()))
                .map_or(ImportTarget::Missing, |&visible| ImportTarget::Module {
                    visible,
                    loaded,
                }),
        )
    }

    pub(super) fn stub_import_value(&mut self, target: ImportTarget, depth: usize) -> Value {
        match target {
            ImportTarget::Binding(id, before) => self.binding(id, before, depth + 1),
            ImportTarget::Module { visible, loaded } => Value::StubModule { visible, loaded },
            ImportTarget::Missing => Value::Unknown,
        }
    }

    pub(super) fn stub_module_member(
        &mut self,
        visible: ScopeId,
        loaded: ScopeId,
        name: &str,
        access: (ScopeId, Location),
        depth: usize,
    ) -> Value {
        let module = &self.files[visible].module;
        if visible != loaded && self.files[visible].is_package {
            let child = format!("{module}.{name}");
            let loaded_module = &self.files[loaded].module;
            if within_package(loaded_module, &child)
                && let Some(&visible) = self
                    .stub_modules
                    .get(child.as_str())
                    .or_else(|| self.modules.get(child.as_str()))
            {
                return Value::StubModule { visible, loaded };
            }
        }
        let before = if visible == self.scopes[access.0].file {
            access.1
        } else {
            END
        };
        if let Some(binding) = self.local(visible, name, before)
            && !matches!(self.symbols[binding].binding, Binding::Deleted)
        {
            return self.binding(binding, before, depth + 1);
        }
        self.scope_issue(
            access.0,
            access.1,
            "unresolved_attribute",
            format!("stub module {module:?} has no selected declaration for {name:?}"),
        );
        Value::Unknown
    }

    pub(super) fn read_stub_references(
        &mut self,
        scope: ScopeId,
        expression: &Expression,
        before: Location,
    ) {
        let mut pending = vec![expression];
        while let Some(expression) = pending.pop() {
            if matches!(
                expression.kind,
                ExpressionKind::Name(_) | ExpressionKind::Member(..)
            ) {
                self.walk_annotation(scope, expression, before, false);
            }
            push_expression_children(expression, &mut pending);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use skarmory_python::phase02::{extract_stub, extract_with_project_wildcards};

    fn source(path: &str, module: &str, text: &str) -> AnalyzedFile {
        let facts = if path.ends_with(".pyi") {
            extract_stub(text)
        } else {
            extract_with_project_wildcards(text)
        };
        AnalyzedFile {
            path: path.into(),
            module: module.into(),
            is_package: path.ends_with("__init__.py") || path.ends_with("__init__.pyi"),
            fastapi_router_mode: FastapiRouterMode::Auto,
            facts: facts.unwrap(),
        }
    }

    #[test]
    fn stub_and_runtime_siblings_keep_their_own_candidates_in_both_orders() {
        let mut files = [
            source(
                "api.pyi",
                "api",
                "_value: int\ndef _function() -> int: ...\nclass _Class: ...\n",
            ),
            source(
                "api.py",
                "api",
                "_value = 7\ndef _function(): return 1\nclass _Class: pass\n",
            ),
        ];
        let stub_first = analyze_phase03(&files, &[]);
        files.swap(0, 1);
        let runtime_first = analyze_phase03(&files, &[]);

        for result in [&stub_first, &runtime_first] {
            assert!(result.issues.is_empty(), "{:?}", result.issues);
            let findings: BTreeSet<_> = result
                .findings
                .iter()
                .map(|row| (row.file.as_str(), row.full_name.as_str(), row.line))
                .collect();
            assert_eq!(
                findings,
                BTreeSet::from([
                    ("api.py", "api._value", 1),
                    ("api.py", "api._function", 2),
                    ("api.py", "api._Class", 3),
                ])
            );
            assert_eq!(result.definitions.len(), 6);
        }
        assert_eq!(
            serde_json::to_value(stub_first.definitions).unwrap(),
            serde_json::to_value(runtime_first.definitions).unwrap()
        );
    }

    #[test]
    fn stub_guards_retain_static_references_through_calls_and_subscripts() {
        let files = [source(
            "api.pyi",
            "api",
            "import sys\nfrom pathlib import Path\ndef _predicate(item): return bool(item)\nif _predicate(Path):\n    _field: int\nclass _Platform:\n    if sys.version_info[:2] >= (3, 11):\n        _version: int\n",
        )];
        let result = analyze_phase03(&files, &[]);
        assert!(result.issues.is_empty(), "{:?}", result.issues);
        assert_eq!(
            result.read_imports,
            BTreeSet::from(["pathlib.Path".into(), "sys".into()])
        );
        assert!(
            result
                .evidence
                .iter()
                .any(|row| { row.full_name == "api._predicate" && row.kind == "type_reference" })
        );
        assert!(
            !result
                .findings
                .iter()
                .any(|row| row.full_name == "api._predicate")
        );
    }

    #[test]
    fn selected_stubs_resolve_type_imports_without_becoming_runtime_providers() {
        let mut files = vec![
            source("pkg/__init__.pyi", "pkg", ""),
            source("pkg/models.pyi", "pkg.models", "class Result: ...\n"),
            source(
                "pkg/api.pyi",
                "pkg.api",
                "from .models import Result\nfrom . import models as model_types\nimport pkg.models\ndef build() -> Result: ...\ndef load() -> model_types.Result: ...\ndef create() -> pkg.models.Result: ...\n",
            ),
        ];
        let result = analyze_phase03(&files, &[]);
        assert!(result.issues.is_empty(), "{:?}", result.issues);
        assert!(
            !result
                .findings
                .iter()
                .any(|row| row.category == Category::Import),
            "{:?}",
            result.read_imports
        );
        assert!(
            result.evidence.iter().any(|row| {
                row.file == "pkg/models.pyi" && row.full_name == "pkg.models.Result"
            })
        );

        files.push(source("pkg/__init__.py", "pkg", ""));
        files.push(source(
            "pkg/models.py",
            "pkg.models",
            "class Implementation: pass\n",
        ));
        files.push(source(
            "script.py",
            "script",
            "from pkg.models import Result\n",
        ));
        let result = analyze_phase03(&files, &[]);
        assert_eq!(result.issues.len(), 1, "{:?}", result.issues);
        assert_eq!(result.issues[0].path, "script.py");
        assert_eq!(result.issues[0].kind, "unresolved_import");
    }

    #[test]
    fn windowed_exports_and_runtime_annotations_use_their_own_bindings() {
        let files = [
            source("app.py", "app", "def run(): return 1\n"),
            source(
                "app.pyw",
                "app",
                "__all__ = ['run']\ndef run(): return 2\nvalue = 1\nvalue: int\nprint(value)\n_unbound: int\n",
            ),
        ];
        let result = analyze_phase03(&files, &[]);
        assert!(result.issues.is_empty(), "{:?}", result.issues);
        let findings: BTreeSet<_> = result
            .findings
            .iter()
            .map(|row| (row.file.as_str(), row.full_name.as_str(), row.line))
            .collect();
        assert_eq!(
            findings,
            BTreeSet::from([("app.py", "app.run", 1), ("app.pyw", "app._unbound", 6)])
        );
        assert!(result.evidence.iter().any(|row| row.file == "app.pyw"
            && row.full_name == "app.run"
            && row.kind == "public_export"));
        assert!(
            result
                .definitions
                .values()
                .any(|row| row.file == "app.pyw" && row.name == "app.value" && row.line == 4)
        );
    }
}
