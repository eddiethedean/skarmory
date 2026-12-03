//! Resolve string names read from closed, source-owned mapping literals.

use super::*;

pub(super) const MEMBER_READ: &str = "nested_dict_getattr_registry";
const MAX_NODES: usize = 4_096;

impl<'a> Graph<'a> {
    pub(super) fn closed_read_only_registries(&self) -> bool {
        if !self.full_phase03_sources || !self.terminal_proofs || self.files.len() > 64 {
            return false;
        }
        let Some(project) = self.discovery else {
            return false;
        };
        let mut remaining = MAX_NODES;
        let mut has_registry = false;
        for (file, source) in self.files.iter().enumerate() {
            if source.is_package
                || super::super::wildcards::cpython_initial_module(&source.module)
                || source.path != format!("{}.py", source.module)
                || !project.root_flat_module_unambiguous(&source.path, &source.module)
                || self.scopes[file].names.iter().any(|(name, ids)| {
                    ids.len() != 1
                        || name.starts_with("__")
                        || self.has_module_binding_write(file, name)
                })
            {
                return false;
            }
            for statement in self.scopes[file].body {
                if let StatementKind::Assign {
                    value: Some(value), ..
                } = &statement.kind
                    && let ExpressionKind::Dictionary(items) = &value.kind
                    && items
                        .iter()
                        .any(|item| matches!(item.kind, ExpressionKind::Dictionary(_)))
                {
                    has_registry = true;
                }
                if !self.read_only_statement(file, statement, &mut remaining) {
                    return false;
                }
            }
        }
        has_registry
    }

    fn read_only_statement(
        &self,
        scope: ScopeId,
        statement: &Statement,
        remaining: &mut usize,
    ) -> bool {
        if !charge(remaining) {
            return false;
        }
        let at = statement.at;
        let value = |expr: &Expression, remaining: &mut usize| {
            self.read_only_expression(scope, expr, at, remaining)
        };
        match &statement.kind {
            StatementKind::Assign {
                names,
                value: Some(expr),
                annotation: None,
            } => {
                matches!(names.as_slice(), [name] if !name.text.starts_with("__"))
                    && value(expr, remaining)
            }
            StatementKind::Define(definition)
                if definition.kind == DefinitionKind::Function
                    && !definition.name.text.starts_with("__")
                    && definition.decorators.is_empty()
                    && definition.annotations.is_empty()
                    && definition.defaults.is_empty()
                    && !definition.is_generator =>
            {
                let Some(&id) = self.by_location.get(&(
                    scope,
                    definition.name.at.line,
                    definition.name.at.column,
                )) else {
                    return false;
                };
                let Binding::Definition(_, child) = self.symbols[id].binding else {
                    return false;
                };
                definition
                    .body
                    .iter()
                    .all(|stmt| self.read_only_statement(child, stmt, remaining))
            }
            StatementKind::Import(import) => {
                scope == self.scopes[scope].file
                    && !import.wildcard_member
                    && !import.exposes_top_level
                    && import.level == 0
                    && self.modules.contains_key(import.module.as_str())
            }
            StatementKind::Return(expr) => expr.as_ref().is_none_or(|expr| value(expr, remaining)),
            StatementKind::Evaluate(expr) => value(expr, remaining),
            StatementKind::If {
                test,
                body,
                otherwise,
            } => {
                value(test, remaining)
                    && body
                        .iter()
                        .chain(otherwise)
                        .all(|stmt| self.read_only_statement(scope, stmt, remaining))
            }
            _ => false,
        }
    }

    fn read_only_expression(
        &self,
        scope: ScopeId,
        expr: &Expression,
        at: Location,
        remaining: &mut usize,
    ) -> bool {
        if !charge(remaining) {
            return false;
        }
        let value = |expr: &Expression, remaining: &mut usize| {
            self.read_only_expression(scope, expr, at, remaining)
        };
        match &expr.kind {
            ExpressionKind::None
            | ExpressionKind::Bool(_)
            | ExpressionKind::Scalar(_)
            | ExpressionKind::Text(_)
            | ExpressionKind::Name(_) => true,
            ExpressionKind::Dictionary(items) => items.iter().all(|item| value(item, remaining)),
            ExpressionKind::Subscript {
                value: table,
                index,
            } => value(table, remaining) && value(index, remaining),
            ExpressionKind::Call {
                function,
                arguments,
                keywords,
            } if keywords.is_empty() => {
                let admitted = match &function.kind {
                    ExpressionKind::Name(name) => match self.lexical(scope, name, at) {
                        Some(id) => matches!(
                            self.symbols[id].binding,
                            Binding::Definition(..) | Binding::Import(_)
                        ),
                        None => matches!(name.as_str(), "getattr" | "hasattr" | "print"),
                    },
                    ExpressionKind::Member(receiver, method) => {
                        method == "get" && value(receiver, remaining)
                    }
                    ExpressionKind::Call {
                        function,
                        arguments,
                        keywords,
                    } => {
                        keywords.is_empty()
                            && matches!(&function.kind, ExpressionKind::Name(name) if name == "getattr")
                            && matches!(arguments.as_slice(), [Expression { kind: ExpressionKind::Name(receiver), .. }, _]
                                if self.lexical(scope, receiver, at).is_some_and(|id|
                                    matches!(self.symbols[id].binding, Binding::Import(import)
                                        if import.member.is_none() && self.modules.contains_key(import.module.as_str()))))
                            && arguments.iter().all(|arg| value(arg, remaining))
                    }
                    _ => false,
                };
                admitted && arguments.iter().all(|argument| value(argument, remaining))
            }
            _ => false,
        }
    }

    pub(super) fn read_only_dictionary_get(
        &mut self,
        scope: ScopeId,
        function: &Expression,
        arguments: &[Expression],
        keywords: &[(String, Expression)],
        at: Location,
        depth: usize,
    ) -> Option<Value> {
        if !self.read_only_registries || !keywords.is_empty() || depth >= MAX_BINDING_CHAIN {
            return None;
        }
        let ExpressionKind::Member(receiver, method) = &function.kind else {
            return None;
        };
        if method != "get" {
            return None;
        }
        let (key, fallback) = match arguments {
            [key] => (key, None),
            [key, fallback] => (key, Some(fallback)),
            _ => return None,
        };
        let Value::Mapping(entries) = self.identity(scope, receiver, at, depth + 1) else {
            return None;
        };
        let Value::Text(key) = self.identity(scope, key, at, depth + 1) else {
            return None;
        };
        let (pairs, []) = entries.as_chunks::<2>() else {
            return None;
        };
        if !pairs.iter().all(|[key, _]| matches!(key, Value::Text(_))) {
            return None;
        }
        let found = pairs.iter().rev().find_map(|[candidate, value]| {
            matches!(candidate, Value::Text(candidate) if candidate == &key).then(|| value.clone())
        });
        Some(found.unwrap_or_else(|| {
            fallback.map_or(Value::None, |fallback| {
                self.identity(scope, fallback, at, depth + 1)
            })
        }))
    }

    pub(super) fn registry_module_lookup(
        &mut self,
        scope: ScopeId,
        function: &Expression,
        arguments: &[Expression],
        keywords: &[(String, Expression)],
        at: Location,
        depth: usize,
    ) -> Option<(Value, Option<(SymbolId, bool)>)> {
        if !self.read_only_registries || !keywords.is_empty() || depth >= MAX_BINDING_CHAIN {
            return None;
        }
        let ExpressionKind::Name(builtin) = &function.kind else {
            return None;
        };
        if !matches!(builtin.as_str(), "getattr" | "hasattr")
            || !matches!(
                self.lexical_binding(scope, builtin, at, true),
                LexicalBinding::Missing
            )
        {
            return None;
        }
        let (receiver, selector, default) = match (builtin.as_str(), arguments) {
            (_, [receiver, selector]) => (receiver, selector, None),
            ("getattr", [receiver, selector, default]) => (receiver, selector, Some(default)),
            _ => return None,
        };
        let source = if let ExpressionKind::Name(name) = &selector.kind {
            let id = self.lexical(scope, name, at)?;
            let Binding::Variable(Some(source), _) = self.symbols[id].binding else {
                return None;
            };
            source
        } else {
            selector
        };
        let from_registry = match &source.kind {
            ExpressionKind::Subscript { .. } => true,
            ExpressionKind::Call { function, .. } => {
                matches!(&function.kind, ExpressionKind::Member(_, name) if name == "get")
            }
            _ => false,
        };
        let Value::Text(name) = self.identity(scope, selector, at, depth + 1) else {
            return None;
        };
        let Value::Module(file) = self.identity(scope, receiver, at, depth + 1) else {
            return None;
        };
        if name.starts_with("__") {
            return None;
        }
        let member = self.local(file, &name, END);
        if member.is_some_and(|id| self.binding_depends_on_branch(id, END)) {
            self.scope_issue(
                scope,
                function.at,
                "unresolved_call",
                "registry member presence depends on a conditional module binding",
            );
            return Some((Value::Unknown, None));
        }
        let evidence = member.map(|member| (member, from_registry));
        if builtin == "hasattr" {
            return Some((Value::Bool(member.is_some()), evidence));
        }
        let value = match (member, default) {
            (Some(id), _) => self.binding(id, END, depth + 1),
            (None, Some(default)) => self.identity(scope, default, at, depth + 1),
            _ => return None,
        };
        Some((value, evidence))
    }
}

fn charge(remaining: &mut usize) -> bool {
    let Some(next) = remaining.checked_sub(1) else {
        return false;
    };
    *remaining = next;
    true
}

#[cfg(test)]
#[test]
#[ignore = "requires a pinned nested registry fixture"]
fn pinned_nested_registry_targets() {
    use crate::phase02::{EvidenceInput, Options, Profile, scan};
    use std::{fs, path::PathBuf};

    let fixture = PathBuf::from(std::env::var_os("SKARMORY_PHASE03_REGISTRY_FIXTURE").unwrap());
    let limit = std::env::var("SKARMORY_PHASE03_REGISTRY_STEPS")
        .ok()
        .map(|value| value.parse().unwrap());
    let options = Options {
        profile: Profile::SkylosPhase03,
        grep_verify: Some(false),
        trace_file: EvidenceInput::Disabled,
        coverage_file: EvidenceInput::Disabled,
        confidence: Some(0),
        workers: 1,
        ..Options::default()
    };
    let audited_scan = |options: &Options| {
        let (report, audit) =
            closed_type_registry::audit_execution(limit, || scan(&fixture, options));
        let mut report: serde_json::Value =
            serde_json::from_str(&report.unwrap().to_json().unwrap()).unwrap();
        report["registry_execution"] = serde_json::to_value(audit).unwrap();
        report
    };
    let expected = audited_scan(&options);
    let files = expected["selected_paths"].as_array().unwrap().len();
    let extracted = expected["coverage"]["extracted_files"].as_u64().unwrap() as usize;
    let cache = tempfile::tempdir().unwrap();
    for (workers, hits) in [(1, 0), (4, extracted)] {
        let mut cached = audited_scan(&Options {
            cache_dir: Some(cache.path().into()),
            workers,
            ..options.clone()
        });
        let stats = cached.as_object_mut().unwrap().remove("cache").unwrap();
        assert_eq!(stats["hits"], hits);
        assert_eq!(stats["misses"], files - hits);
        assert_eq!(cached, expected);
    }
    fs::write(
        fixture.join("native-registry.json"),
        serde_json::to_vec(&expected).unwrap(),
    )
    .unwrap();
}
