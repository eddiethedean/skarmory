//! Reachable `type.__subclasses__` lookups with explicit initialization order.

use super::*;

use super::super::wildcards::cpython_initial_module;

pub(super) const INSPECT_IMPORTS: &str = "abc ast builtins collections contextlib copyreg dis enum functools \
    genericpath importlib inspect io itertools keyword linecache ntpath opcode operator os \
    posixpath re reprlib stat token tokenize types warnings";

#[derive(Clone, Copy)]
pub(super) struct Lookup {
    scope: ScopeId,
    before: Location,
    at: Location,
    base: SymbolId,
}

#[derive(Default)]
struct Discovery {
    targets: BTreeSet<SymbolId>,
    imports: BTreeSet<SymbolId>,
}

impl Graph<'_> {
    pub(super) fn walk_module_subclass_discovery(&mut self, scope: ScopeId) -> Option<()> {
        let owner = self.scopes[scope].owner?;
        let file = self.scopes[scope].file;
        let Binding::Definition(definition, _) = self.symbols[owner].binding else {
            return None;
        };
        if !self.terminal_proofs
            || self.symbols[owner].scope != file
            || self.is_pytest_file(file)
            || pytest_conftest_prefix(&self.files[file].path).is_some()
            || definition.name.text.starts_with("__")
            || !field_dispatch::plain_method(definition, 0)
            || !definition.annotations.is_empty()
        {
            return None;
        }
        let [load, initialize, scan, returned] = self.scopes[scope].body else {
            return None;
        };
        let StatementKind::ModuleSubclassLoop {
            target,
            module,
            class_test,
            subclass_test,
            base,
            result,
        } = &scan.kind
        else {
            return None;
        };
        let (module_name, load_value) = discovery_assignment(load)?;
        let (result_name, initial_value) = discovery_assignment(initialize)?;
        if !named(module, &module_name.text)
            || !named(result, &result_name.text)
            || !matches!(&returned.kind, StatementKind::Return(Some(value)) if named(value, &result_name.text))
            || !matches!(&initial_value.kind, ExpressionKind::Sequence { items, list: true } if items.is_empty())
            || module_name.text == result_name.text
            || target.text == module_name.text
            || target.text == result_name.text
        {
            return None;
        }
        let ExpressionKind::Call {
            function: loader,
            arguments,
            keywords,
        } = &load_value.kind
        else {
            return None;
        };
        let [
            Expression {
                kind: ExpressionKind::Text(module_path),
                ..
            },
        ] = arguments.as_slice()
        else {
            return None;
        };
        let &provider = self.modules.get(module_path.as_str())?;
        let project = self.discovery?;
        if provider == file
            || !keywords.is_empty()
            || project.files.len() != self.files.len()
            || project
                .exclusions
                .iter()
                .any(|exclusion| exclusion.reason != "default_exclusion")
            || !INSPECT_IMPORTS
                .split_ascii_whitespace()
                .all(|module| project.top_level_module_absent(module))
            || !self.files.iter().all(|source| {
                !source.is_package
                    && !cpython_initial_module(&source.module)
                    && project.root_flat_module_unambiguous(&source.path, &source.module)
            })
            || !matches!(self.probe_identity(scope, loader, load.at), Value::Provider(name)
                if name == "importlib.import_module")
            || !matches!(self.probe_identity(scope, class_test, scan.at), Value::Provider(name)
                if name == "inspect.isclass")
            || !named(subclass_test, "issubclass")
            || !matches!(
                self.lexical_binding(scope, "issubclass", scan.at, true),
                LexicalBinding::Missing
            )
        {
            return None;
        }
        let Value::Callable(base_class) = self.probe_identity(scope, base, scan.at) else {
            return None;
        };
        let base_class_id = base_class.target;
        if base_class.verified
            || !self.plain_subclass_base(base_class_id)
            || !self.closed_module_discovery_caller(file, definition, base_class_id)
            || !(0..self.files.len())
                .filter(|&other| other != file)
                .all(|other| self.passive_module_discovery_namespace(other, base_class_id))
        {
            return None;
        }

        // The only caller discards the fresh list. Its contents are class
        // references, with no construction or execution of their methods.
        let mut discovered = Discovery::default();
        for &id in self.scopes[provider]
            .names
            .values()
            .filter_map(|bindings| bindings.last())
        {
            match self.symbols[id].binding {
                Binding::Import(_) => {
                    discovered.imports.insert(id);
                    discovered.targets.insert(base_class_id);
                }
                Binding::Definition(class, _)
                    if self.is_class(id) && (id == base_class_id || !class.bases.is_empty()) =>
                {
                    discovered.targets.insert(id);
                }
                _ => {}
            }
        }
        self.read.extend(discovered.imports);
        for class in discovered.targets {
            self.edge(scope, class, "subclass_discovery", "possible");
        }
        self.scopes[scope].imports.push(provider);
        self.walk(scope, loader, load.at);
        self.walk(scope, module, scan.at);
        self.walk(scope, class_test, scan.at);
        self.walk(scope, base, scan.at);
        self.walk(scope, result, returned.at);
        self.read
            .insert(self.by_location[&(scope, target.at.line, target.at.column)]);
        Some(())
    }

    fn closed_module_discovery_caller(
        &self,
        file: ScopeId,
        definition: &Definition,
        base: SymbolId,
    ) -> bool {
        let [imports @ .., declaration, call] = self.scopes[file].body else {
            return false;
        };
        imports.len() == 3
            && imports.iter().all(|statement| {
                matches!(&statement.kind, StatementKind::Import(import)
                    if import.level == 0 && !import.wildcard_member && !import.declares_export
                        && import.local.text != "__builtins__"
                        && (import.member.is_none() && matches!(import.module.as_str(), "importlib" | "inspect")
                            || self.discovery_base_import(import, base)))
            })
            && matches!(&declaration.kind, StatementKind::Define(value) if std::ptr::eq(value, definition))
            && matches!(&call.kind, StatementKind::Evaluate(Expression {
                kind: ExpressionKind::Call { function, arguments, keywords }, ..
            }) if arguments.is_empty() && keywords.is_empty() && named(function, &definition.name.text))
    }

    fn discovery_base_import(&self, import: &Import, base: SymbolId) -> bool {
        let symbol = &self.symbols[base];
        import.level == 0
            && !import.wildcard_member
            && !import.declares_export
            && import.module == self.files[symbol.scope].module
            && import.member.as_deref() == Some(symbol.name.text.as_str())
            && !import.local.text.starts_with("__")
    }

    fn passive_module_discovery_namespace(&mut self, file: ScopeId, base: SymbolId) -> bool {
        self.scopes[file].body.iter().all(|statement| match &statement.kind {
            StatementKind::Import(import) => {
                file != self.symbols[base].scope && self.discovery_base_import(import, base)
            }
            StatementKind::Define(class) if class.kind == DefinitionKind::Class && !class.bases.is_empty() => {
                let [parent] = class.bases.as_slice() else {
                    return false;
                };
                !class.name.text.starts_with("__")
                    && class.decorators.is_empty()
                    && !class.has_class_keywords()
                    && class.body.is_empty()
                    && matches!(self.probe_identity(file, parent, class.name.at), Value::Callable(invocation)
                        if !invocation.verified && invocation.target == base)
            }
            StatementKind::Define(definition) => {
                !definition.name.text.starts_with("__")
                    && closures::passive_definition(definition)
                    && (definition.kind == DefinitionKind::Class
                        || module_import_timing::quiet_initializer_return(definition))
            }
            StatementKind::Assign { names, value: Some(value), annotation: None } => {
                names.iter().all(|name| !name.text.starts_with("__")) && closures::inert_default(value)
            }
            _ => module_import_timing::passive_module_statement(statement),
        })
    }

    pub(super) fn initialized_subclass_base_position(
        &self,
        extension: ScopeId,
        module: &str,
        member: &str,
        import: &Import,
    ) -> Option<Location> {
        let &base = self.modules.get(module)?;
        let extension_module = &self.files[extension].module;
        let project = self.discovery?;
        if import.level != 0
            || base == extension
            || !project.root_flat_module_unambiguous(&self.files[base].path, module)
            || !project.root_flat_module_unambiguous(&self.files[extension].path, extension_module)
        {
            return None;
        }
        let [
            Statement {
                kind: StatementKind::Import(early),
                ..
            },
            Statement {
                kind: StatementKind::Define(child),
                ..
            },
        ] = self.scopes[extension].body
        else {
            return None;
        };
        let [parent] = child.bases.as_slice() else {
            return None;
        };
        if !std::ptr::eq(import, early)
            || self
                .module_member_write("builtins", "__import__", (extension, import.local.at))
                .is_some()
            || !plain_class_header(child)
            || child.metaclass.is_some()
            || !child.body.is_empty()
            || !named(parent, &import.local.text)
        {
            return None;
        }
        let (metaclass, initializer) = match self.scopes[base].body {
            [
                Statement {
                    kind: StatementKind::Define(meta),
                    ..
                },
                Statement {
                    kind: StatementKind::Define(class),
                    ..
                },
                ..,
            ] if class
                .metaclass
                .as_ref()
                .is_some_and(|name| named(name, &meta.name.text)) =>
            {
                let [base_type] = meta.bases.as_slice() else {
                    return None;
                };
                if passive_subclass_method(meta).is_none()
                    || !plain_class_header(meta)
                    || meta.metaclass.is_some()
                    || !self.genuine_type_name(base, meta.name.at, base_type)
                {
                    return None;
                }
                (true, &self.scopes[base].body[1..])
            }
            body => (false, body),
        };
        let [
            Statement {
                kind: StatementKind::Define(class),
                ..
            },
            Statement {
                kind: StatementKind::Import(load),
                ..
            },
            tail @ ..,
        ] = initializer
        else {
            return None;
        };
        if class.name.text != member
            || !plain_class_header(class)
            || class.metaclass.is_some() != metaclass
            || !class.bases.is_empty()
            || load.level != 0
            || self
                .module_member_write("builtins", "__import__", (base, load.local.at))
                .is_some()
            || self
                .module_member_write("builtins", "classmethod", (base, class.name.at))
                .is_some()
            || self
                .module_member_write("builtins", "setattr", (base, END))
                .is_some()
            || self
                .module_member_write("builtins", "type", (base, END))
                .is_some()
            || load.member.is_some()
            || load.local.text == member
            || self.import_module(base, load).as_deref() != Some(extension_module)
            || !closed_subclass_lookup(class, tail, metaclass)
        {
            return None;
        }
        if cpython_initial_module(module) || cpython_initial_module(extension_module) {
            return None;
        }
        // The extension reads a class already published by the base module.
        // Entering through the extension also works because the remainder of
        // the base initializer does not inspect the unfinished extension.
        Some(load.local.at)
    }

    pub(super) fn record_subclass_lookup(
        &mut self,
        function: &Expression,
        call: CallArguments<'_>,
    ) -> bool {
        if !self.phase03
            || !self.terminal_proofs
            || !call.positional.is_empty()
            || !call.keywords.is_empty()
        {
            return false;
        }
        let ExpressionKind::Member(receiver, name) = &function.kind else {
            return false;
        };
        if name != "__subclasses__" {
            return false;
        }
        let ExpressionKind::Name(receiver_name) = &receiver.kind else {
            return false;
        };
        let LexicalBinding::Found(id) =
            self.lexical_binding(call.scope, receiver_name, call.before, true)
        else {
            return false;
        };
        if !self.stable_subclass_binding(id) {
            return false;
        }
        let Value::Callable(invocation) = self.probe_identity(call.scope, receiver, call.before)
        else {
            return false;
        };
        let base = invocation.target;
        if invocation.verified
            || !self.stable_subclass_binding(base)
            || !self.source_provider_definition_precedes(base, (call.scope, call.before))
            || !self.plain_subclass_base(base)
            || self
                .class_member_at(base, name, 0, Some((call.scope, call.before)))
                .is_some()
        {
            return false;
        }
        self.subclass_lookups.push(Lookup {
            scope: call.scope,
            before: call.before,
            at: call.at,
            base,
        });
        true
    }

    fn stable_subclass_binding(&self, id: SymbolId) -> bool {
        let binding = &self.symbols[id];
        let name = binding.name.text.as_str();
        let owner = &self.scopes[binding.scope];
        owner
            .names
            .get(name)
            .is_some_and(|names| names.as_slice() == [id])
            && !self.conditional.contains_key(&id)
            && (binding.scope != owner.file || !self.has_module_binding_write(owner.file, name))
    }

    pub(super) fn plain_subclass_base(&self, id: SymbolId) -> bool {
        matches!(self.symbols[id].binding, Binding::Definition(definition, _)
            if definition.kind == DefinitionKind::Class
                && closures::passive_definition(definition))
            && !self.has_unmodeled_class_write(id)
    }

    pub(super) fn retain_discovered_subclasses(&mut self, reach: &mut Reachability) {
        for lookup in std::mem::take(&mut self.subclass_lookups) {
            if !reach.scopes.contains(&lookup.scope) {
                continue;
            }
            let discovery = self.subclasses_at_lookup(lookup, reach);
            if let Some(discovery) = discovery {
                self.read.extend(discovery.imports);
                for target in discovery.targets {
                    reach.symbols.insert(target);
                    reach
                        .evidence
                        .insert((target, "subclass_discovery", "possible"));
                }
            } else {
                self.issues.push(
                    Issue::new(
                        "unresolved_call",
                        &self.files[self.scopes[lookup.scope].file].path,
                        "subclass lookup requires a known receiver and module initialization order",
                    )
                    .at(lookup.at),
                );
                self.record_unresolved_subclass_candidates(lookup.base, reach);
            }
        }
    }

    fn record_unresolved_subclass_candidates(&mut self, base: SymbolId, reach: &Reachability) {
        // An unresolved load cannot prove that a source subclass exists at
        // the lookup. Record only declarations with a known direct base.
        let mut retained = 0;
        for id in 0..self.symbols.len() {
            let symbol = &self.symbols[id];
            let Binding::Definition(definition, _) = symbol.binding else {
                continue;
            };
            let scope = symbol.scope;
            if scope != self.scopes[scope].file
                || definition.kind != DefinitionKind::Class
                || reach.symbols.contains(&id)
                || !definition.bases.iter().any(|expression| {
                    matches!(self.probe_identity(scope, expression, definition.name.at),
                        Value::Callable(invocation)
                            if !invocation.verified && invocation.target == base)
                })
            {
                continue;
            }
            self.uncertainties.push(
                Issue::new(
                    "unresolved_subclass_candidate",
                    &self.files[scope].path,
                    "unresolved module initialization may expose this subclass",
                )
                .at(definition.name.at)
                .with_symbol(definition.name.text.clone(), self.full_name(id)),
            );
            retained += 1;
            if retained == MAX_BINDING_CHAIN {
                break;
            }
        }
    }

    fn subclasses_at_lookup(&mut self, lookup: Lookup, reach: &Reachability) -> Option<Discovery> {
        let file = self.scopes[lookup.scope].file;
        if !self.plain_subclass_base(lookup.base)
            || !self
                .class_discovery_writes(lookup.base, lookup.scope)
                .is_empty()
            || self.scopes.iter().enumerate().any(|(scope, row)| {
                self.scopes[scope].file != file
                    && reach.scopes.contains(&scope)
                    && row.imports.contains(&file)
            })
        {
            return None;
        }

        self.subclass_call_boundary(lookup.scope, lookup.at)?;
        let caller_positions = if lookup.scope == file {
            vec![lookup.at]
        } else {
            let owner = self.scopes[lookup.scope].owner?;
            let Binding::Definition(definition, _) = self.symbols[owner].binding else {
                return None;
            };
            if self.symbols[owner].scope != file
                || !field_dispatch::plain_method(definition, 0)
                || reach
                    .evidence
                    .iter()
                    .any(|&(target, kind, _)| target == owner && kind != "direct_call")
            {
                return None;
            }
            let calls = self.direct_arguments.get(&owner)?;
            let callers: Vec<_> = calls
                .iter()
                .filter(|call| reach.scopes.contains(&call.caller))
                .collect();
            if callers.is_empty()
                || callers.iter().any(|call| {
                    call.caller != file
                        || call.verified
                        || call.implicit_receiver
                        || !call.arguments_bound
                })
            {
                return None;
            }
            callers.into_iter().map(|call| call.at).collect()
        };

        let mut discovery = Discovery::default();
        for before in caller_positions {
            let boundary = self.subclass_call_boundary(file, before)?;
            let mut pending = Vec::new();
            if !self.subclass_prefix_imports(file, self.scopes[file].body, boundary, &mut pending)
                || (lookup.scope != file
                    && !self.subclass_prefix_imports(
                        lookup.scope,
                        self.scopes[lookup.scope].body,
                        lookup.before,
                        &mut pending,
                    ))
            {
                return None;
            }
            let mut loaded = BTreeMap::from([(file, (boundary, None))]);
            pending.reverse();
            while let Some((scope, import, module)) = pending.pop() {
                if let std::collections::btree_map::Entry::Vacant(entry) = loaded.entry(module) {
                    entry.insert((END, Some((self.scopes[scope].file, import))));
                    let mut initializer_imports = Vec::new();
                    if !self.subclass_prefix_imports(
                        module,
                        self.scopes[module].body,
                        END,
                        &mut initializer_imports,
                    ) {
                        return None;
                    }
                    pending.extend(initializer_imports.into_iter().rev());
                }
            }

            for (&module, &(before, _)) in &loaded {
                let declarations: Vec<_> = self.scopes[module]
                    .names
                    .values()
                    .flatten()
                    .copied()
                    .filter(|&id| self.is_class(id))
                    .collect();
                for id in declarations {
                    let symbol = &self.symbols[id];
                    if position(symbol.name.at) >= position(before)
                        || self.conditional.contains_key(&id)
                    {
                        continue;
                    }
                    let Binding::Definition(definition, body) = symbol.binding else {
                        continue;
                    };
                    if definition.kind != DefinitionKind::Class || !reach.scopes.contains(&body) {
                        continue;
                    }
                    let scope = symbol.scope;
                    let inherits_base = definition.bases.iter().any(|base| {
                        matches!(self.probe_identity(scope, base, definition.name.at),
                            Value::Callable(invocation)
                                if !invocation.verified && invocation.target == lookup.base)
                    });
                    if inherits_base {
                        discovery.targets.insert(id);
                        // Removing any import on this path could change the
                        // subclass list, even if its local alias is unread.
                        let mut file = module;
                        while let Some((_, Some((caller, import)))) = loaded.get(&file) {
                            discovery.imports.insert(*import);
                            file = *caller;
                        }
                    }
                }
            }
        }
        Some(discovery)
    }

    fn subclass_call_boundary(&self, scope: ScopeId, at: Location) -> Option<Location> {
        let statement = self.scopes[scope]
            .body
            .iter()
            .rev()
            .find(|statement| position(statement.at) <= position(at))?;
        let value = match &statement.kind {
            StatementKind::Evaluate(value)
            | StatementKind::Return(Some(value))
            | StatementKind::Assign {
                value: Some(value),
                annotation: None,
                ..
            } => value,
            _ => return None,
        };
        let ExpressionKind::Call {
            function,
            arguments,
            keywords,
        } = &value.kind
        else {
            return None;
        };
        (position(value.at) == position(at)
            // A bare callable lookup cannot run before its only argument.
            || keywords.is_empty()
                && matches!(function.kind, ExpressionKind::Name(_))
                && matches!(arguments.as_slice(), [argument]
                    if matches!(argument.kind, ExpressionKind::Call { .. })
                        && position(argument.at) == position(at)))
        .then_some(statement.at)
    }

    fn subclass_prefix_imports(
        &mut self,
        scope: ScopeId,
        body: &[Statement],
        before: Location,
        pending: &mut Vec<(ScopeId, SymbolId, ScopeId)>,
    ) -> bool {
        body.iter()
            .take_while(|statement| position(statement.at) < position(before))
            .all(|statement| match &statement.kind {
                StatementKind::Import(import) => {
                    let Some(&id) = self.by_location.get(&(
                        scope,
                        import.local.at.line,
                        import.local.at.column,
                    )) else {
                        return false;
                    };
                    let mut imports = self.scopes[scope]
                        .initializer_imports
                        .iter()
                        .filter(|&&(binding, _)| binding == id)
                        .map(|&(_, target)| target)
                        .peekable();
                    if imports.peek().is_none() {
                        return false;
                    }
                    pending.extend(imports.map(|target| (scope, id, target)));
                    true
                }
                StatementKind::Define(definition) => {
                    closures::passive_definition(definition)
                        || definition.kind == DefinitionKind::Class
                            && definition.bases.iter().all(|base| {
                                matches!(base.kind, ExpressionKind::Name(_))
                                    && matches!(self.probe_identity(scope, base, definition.name.at),
                                        Value::Callable(invocation)
                                            if !invocation.verified && self.plain_subclass_base(invocation.target)
                                                && self.class_discovery_writes(invocation.target, scope).is_empty())
                            })
                            && definition.decorators.is_empty()
                            && !definition.has_class_keywords()
                            && body_without_docstring(definition).is_empty()
                }
                StatementKind::Evaluate(value) => closures::inert_default(value),
                StatementKind::If {
                    test,
                    body,
                    otherwise,
                } => {
                    let ExpressionKind::Bool(value) = test.kind else {
                        return false;
                    };
                    self.subclass_prefix_imports(
                        scope,
                        if value { body } else { otherwise },
                        before,
                        pending,
                    )
                }
                _ => false,
            })
    }
}

fn discovery_assignment(statement: &Statement) -> Option<(&Name, &Expression)> {
    let StatementKind::Assign {
        names,
        value: Some(value),
        annotation: None,
    } = &statement.kind
    else {
        return None;
    };
    let [name] = names.as_slice() else {
        return None;
    };
    Some((name, value))
}

fn plain_class_header(definition: &Definition) -> bool {
    definition.kind == DefinitionKind::Class
        && definition.decorators.is_empty()
        && definition.table_keyword.is_none()
}

fn named(expression: &Expression, name: &str) -> bool {
    matches!(&expression.kind, ExpressionKind::Name(actual) if actual == name)
}

fn closed_subclass_lookup(class: &Definition, tail: &[Statement], metaclass: bool) -> bool {
    let member = "__subclasses__";
    let Some((call, changes)) = tail.split_last() else {
        return false;
    };
    if !matches!(&call.kind, StatementKind::Evaluate(Expression {
        kind: ExpressionKind::Call { function, arguments, keywords }, ..
    }) if arguments.is_empty() && keywords.is_empty()
        && matches!(&function.kind, ExpressionKind::Member(receiver, name)
            if name == member && named(receiver, &class.name.text)))
    {
        return false;
    }
    if metaclass {
        return class.body.is_empty() && changes.is_empty();
    }
    if class.body.is_empty() {
        let [change] = changes else {
            return false;
        };
        return match &change.kind {
            StatementKind::WriteAttribute {
                receiver,
                member: name,
                value: Some(value),
            } => name == member && named(receiver, &class.name.text) && empty_list_lambda(value),
            StatementKind::Evaluate(Expression {
                kind:
                    ExpressionKind::Call {
                        function,
                        arguments,
                        keywords,
                    },
                ..
            }) if named(function, "setattr") && keywords.is_empty() => {
                matches!(arguments.as_slice(), [receiver, name, value]
                    if named(receiver, &class.name.text)
                        && matches!(&name.kind, ExpressionKind::Text(name) if name == member)
                        && empty_list_lambda(value))
            }
            _ => false,
        };
    }
    let [
        Statement {
            kind: StatementKind::Define(method),
            ..
        },
    ] = class.body.as_slice()
    else {
        return false;
    };
    changes.is_empty()
        && matches!(method.decorators.as_slice(), [decorator] if named(decorator, "classmethod"))
        && empty_subclass_method(method)
}

pub(super) fn passive_subclass_method(meta: &Definition) -> Option<&Definition> {
    let [
        Statement {
            kind: StatementKind::Define(method),
            ..
        },
    ] = meta.body.as_slice()
    else {
        return None;
    };
    (method.decorators.is_empty() && empty_subclass_method(method)).then_some(method)
}

fn empty_subclass_method(method: &Definition) -> bool {
    method.kind == DefinitionKind::Function
        && method.name.text == "__subclasses__"
        && !method.is_generator
        && method.simple_positional_parameters
        && method.parameters.len() == 1
        && method.defaults.is_empty()
        && method.annotations.is_empty()
        && matches!(method.body.as_slice(), [Statement {
            kind: StatementKind::Return(Some(value)), ..
        }] if matches!(&value.kind, ExpressionKind::Sequence { items, list: true } if items.is_empty()))
}

pub(super) fn empty_list_lambda(value: &Expression) -> bool {
    matches!(&value.kind, ExpressionKind::DeferredLambda(result)
        if matches!(&result.kind, ExpressionKind::Sequence { items, list: true } if items.is_empty()))
}
