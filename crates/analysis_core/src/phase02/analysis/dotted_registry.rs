//! Resolve a scoped application call through a source-owned dotted class registry.

use super::*;

pub(super) const TARGET: &str = "dotted_registry_target";

pub(super) struct PackageFactory {
    function: SymbolId,
    scope: ScopeId,
    caller: ScopeId,
    at: Location,
    result: SymbolId,
    targets: BTreeSet<SymbolId>,
    reads: BTreeSet<SymbolId>,
}

impl PackageFactory {
    pub(super) fn result(
        &self,
        invocation: Invocation,
        scope: ScopeId,
        at: Location,
    ) -> Option<Value> {
        (invocation.target == self.function
            && scope == self.caller
            && position(at) == position(self.at))
        .then(|| Value::Callable(Invocation::ordinary(self.result)))
    }
}

impl<'a> Graph<'a> {
    pub(super) fn index_dotted_registry(&mut self) {
        if !self.full_phase03_sources || !self.terminal_proofs || self.files.len() > 32 {
            return;
        }
        // An application initializer is the sole consumer. Other source files
        // can only declare classes or package namespaces, and have no registry
        // rebinding, external providers, or module initialization hooks.
        self.dotted_registry =
            (0..self.files.len()).find_map(|entry| self.prove_package_factory(entry));
    }

    fn prove_package_factory(&mut self, entry: ScopeId) -> Option<PackageFactory> {
        let project = self.discovery?;
        let module = &self.files[entry].module;
        let (entry_package, "__main__") = module.rsplit_once('.')? else {
            return None;
        };
        let [import, execute] = self.scopes[entry].body else {
            return None;
        };
        let StatementKind::Import(import) = &import.kind else {
            return None;
        };
        let StatementKind::Evaluate(execute) = &execute.kind else {
            return None;
        };
        let name = import.member.as_ref()?;
        if import.level != 0 || import.wildcard_member || import.exposes_top_level {
            return None;
        }
        let factory_file = *self.modules.get(import.module.as_str())?;
        if !self.files[factory_file].is_package || self.local(entry, "print", END).is_some() {
            return None;
        }
        let (print, [produced]) = positional_call(execute)? else {
            return None;
        };
        if !named(print, "print") {
            return None;
        }
        let (method, []) = positional_call(produced)? else {
            return None;
        };
        let ExpressionKind::Member(instance, _) = &method.kind else {
            return None;
        };
        let (selection, []) = positional_call(instance)? else {
            return None;
        };
        let (factory, [argument]) = positional_call(selection)? else {
            return None;
        };
        let ExpressionKind::Text(key) = &argument.kind else {
            return None;
        };
        if !named(factory, &import.local.text) {
            return None;
        }
        let package_names: BTreeSet<_> = self
            .files
            .iter()
            .filter(|file| file.is_package)
            .map(|file| file.module.as_str())
            .collect();
        if !project.closed_registry_root(&package_names)
            || !project.top_level_module_absent("importlib")
            || !project.package_source_unambiguous(
                entry_package,
                "__main__",
                Some(&self.files[entry].path),
            )
        {
            return None;
        }
        let function = self.local(factory_file, name, END)?;
        let Binding::Definition(definition, scope) = self.symbols[function].binding else {
            return None;
        };
        let [parameter] = definition.parameters.as_slice() else {
            return None;
        };
        if definition.kind != DefinitionKind::Function
            || !definition.simple_positional_parameters
            || !closures::passive_definition(definition)
            || definition.is_generator
            || !definition.defaults.is_empty()
            || !definition.annotations.is_empty()
        {
            return None;
        }

        let [select_path, unpack, load, lookup] = body_without_docstring(definition) else {
            return None;
        };
        let (path, select) = assignment(select_path)?;
        let (get, [key_arg, default]) = positional_call(select)? else {
            return None;
        };
        let ExpressionKind::Member(table, member) = &get.kind else {
            return None;
        };
        let ExpressionKind::Name(table_name) = &table.kind else {
            return None;
        };
        if member != "get" || !named(key_arg, &parameter.text) || !named(default, &parameter.text) {
            return None;
        }
        let StatementKind::AssignUnpack { names, value } = &unpack.kind else {
            return None;
        };
        let [package, attribute] = names.as_slice() else {
            return None;
        };
        let (split, [separator, limit]) = positional_call(value)? else {
            return None;
        };
        let ExpressionKind::Member(normalized, split_method) = &split.kind else {
            return None;
        };
        let (replace, [colon, dot]) = positional_call(normalized)? else {
            return None;
        };
        let ExpressionKind::Member(receiver, replace_method) = &replace.kind else {
            return None;
        };
        if split_method != "rsplit"
            || replace_method != "replace"
            || !named(receiver, &path.text)
            || !text(separator, ".")
            || !text(colon, ":")
            || !text(dot, ".")
            || !matches!(limit.kind, ExpressionKind::Scalar(Some(1)))
        {
            return None;
        }
        let (loaded, load_call) = assignment(load)?;
        let (loader, [module_arg]) = positional_call(load_call)? else {
            return None;
        };
        let ExpressionKind::Member(library, operation) = &loader.kind else {
            return None;
        };
        let ExpressionKind::Name(loader_name) = &library.kind else {
            return None;
        };
        let StatementKind::Return(Some(lookup_call)) = &lookup.kind else {
            return None;
        };
        let (getter, [object, attr]) = positional_call(lookup_call)? else {
            return None;
        };
        if operation != "import_module"
            || !named(module_arg, &package.text)
            || !named(getter, "getattr")
            || !named(object, &loaded.text)
            || !named(attr, &attribute.text)
            || self.lexical(scope, "getattr", lookup.at).is_some()
            || self.local(factory_file, "__builtins__", END).is_some()
        {
            return None;
        }

        let binder = self.lexical(scope, table_name, select_path.at)?;
        let loader_binding = self.lexical(scope, loader_name, load.at)?;
        let Binding::Import(importlib) = self.symbols[loader_binding].binding else {
            return None;
        };
        if self.symbols[binder].scope != factory_file
            || self.symbols[loader_binding].scope != factory_file
            || importlib.module != "importlib"
            || importlib.level != 0
            || importlib.member.is_some()
            || self.scopes[factory_file]
                .names
                .values()
                .any(|bindings| bindings.len() != 1)
            || self.scopes[scope]
                .names
                .values()
                .any(|bindings| bindings.len() != 1)
            || !self.scopes[factory_file]
                .body
                .iter()
                .all(|row| match &row.kind {
                    StatementKind::Define(candidate) => std::ptr::eq(candidate, definition),
                    StatementKind::Import(candidate) => std::ptr::eq(candidate, importlib),
                    StatementKind::Assign {
                        names,
                        value: Some(value),
                        annotation: None,
                    } => {
                        !names.iter().any(|name| name.text.starts_with("__"))
                            && literal_rows(value).is_some()
                    }
                    _ => false,
                })
        {
            return None;
        }
        if self.files.iter().enumerate().any(|(file, source)| {
            if file == factory_file || file == entry {
                return false;
            }
            if source.is_package {
                return !self.scopes[file].body.is_empty();
            }
            let Some((package, leaf)) = source.module.rsplit_once('.') else {
                return true;
            };
            !project.package_source_unambiguous(package, leaf, Some(&source.path))
                || !self.scopes[file].body.iter().all(plain_class)
        }) {
            return None;
        }
        let Binding::Variable(Some(table), _) = self.symbols[binder].binding else {
            return None;
        };
        let mut targets = BTreeSet::new();
        let mut result = None;
        for (label, path) in literal_rows(table)? {
            let normalized = path.replace(':', ".");
            let (module, attribute) = normalized.rsplit_once('.')?;
            if !normalized.split('.').all(skarmory_python::simple_name)
                || attribute.starts_with("__")
            {
                return None;
            }
            let Some(&provider) = self.modules.get(module) else {
                if label == key || !project.top_level_module_absent(module.split('.').next()?) {
                    return None;
                }
                continue;
            };
            if provider == factory_file || provider == entry || self.files[provider].is_package {
                return None;
            }
            let [target] = self.scopes[provider].names.get(attribute)?.as_slice() else {
                return None;
            };
            if !self.is_class(*target) {
                return None;
            }
            targets.insert(*target);
            if label == key {
                result = Some(*target);
            }
        }
        let mut reads = BTreeSet::from([binder, loader_binding]);
        for name in [parameter, path, package, attribute, loaded] {
            reads.insert(
                *self
                    .by_location
                    .get(&(scope, name.at.line, name.at.column))?,
            );
        }
        Some(PackageFactory {
            function,
            scope,
            caller: entry,
            at: selection.at,
            result: result?,
            targets,
            reads,
        })
    }

    pub(super) fn consume_dotted_registry(&mut self, scope: ScopeId) -> bool {
        let Some(factory) = &self.dotted_registry else {
            return false;
        };
        if scope != factory.scope {
            return false;
        }
        let targets = factory.targets.clone();
        self.read.extend(&factory.reads);
        for target in targets {
            self.edge(scope, target, TARGET, "possible");
        }
        true
    }
}

fn plain_class(statement: &Statement) -> bool {
    matches!(&statement.kind, StatementKind::Define(class) if class.kind == DefinitionKind::Class
        && class.bases.is_empty() && !class.has_class_keywords() && class.decorators.is_empty()
    && body_without_docstring(class).iter().all(|method| {
        matches!(&method.kind, StatementKind::Define(method) if method.kind == DefinitionKind::Function
            && !method.name.text.starts_with("__")
            && !method.is_generator && method.annotations.is_empty() && method.defaults.is_empty()
            && closures::passive_definition(method)
            && matches!(body_without_docstring(method), [Statement { kind: StatementKind::Return(Some(value)), .. }]
                if matches!(value.kind, ExpressionKind::Text(_) | ExpressionKind::Bool(_) | ExpressionKind::None | ExpressionKind::Scalar(Some(_)))))
    }))
}

fn assignment(row: &Statement) -> Option<(&Name, &Expression)> {
    let StatementKind::Assign {
        names,
        value: Some(value),
        annotation: None,
    } = &row.kind
    else {
        return None;
    };
    let [name] = names.as_slice() else {
        return None;
    };
    Some((name, value))
}

fn positional_call(value: &Expression) -> Option<(&Expression, &[Expression])> {
    match &value.kind {
        ExpressionKind::Call {
            function,
            arguments,
            keywords,
        } if keywords.is_empty() => Some((function, arguments)),
        _ => None,
    }
}

fn literal_rows(value: &Expression) -> Option<BTreeMap<&str, &str>> {
    let ExpressionKind::Dictionary(items) = &value.kind else {
        return None;
    };
    let (pairs, []) = items.as_chunks::<2>() else {
        return None;
    };
    if pairs.len() > 64 {
        return None;
    }
    pairs
        .iter()
        .map(|[key, value]| {
            let (ExpressionKind::Text(key), ExpressionKind::Text(value)) = (&key.kind, &value.kind)
            else {
                return None;
            };
            Some((key.as_str(), value.as_str()))
        })
        .collect()
}

fn named(value: &Expression, name: &str) -> bool {
    matches!(&value.kind, ExpressionKind::Name(actual) if actual == name)
}

fn text(value: &Expression, expected: &str) -> bool {
    matches!(&value.kind, ExpressionKind::Text(actual) if actual == expected)
}
