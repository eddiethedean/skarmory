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

#[derive(Clone)]
struct FileLoaderContract {
    executes_module: bool,
    returns_module: bool,
}

#[derive(Clone)]
struct ProjectLoaderCall {
    import: SymbolId,
    function: SymbolId,
    target: Option<ScopeId>,
    executes_module: bool,
}

struct ProjectEntryPipeline {
    populate_scope: ScopeId,
    discover_scope: ScopeId,
    populate_at: Location,
    discover_at: Location,
    entries: SymbolId,
    entry_class: SymbolId,
    populate_target: SymbolId,
    discover_target: SymbolId,
    loader_import: SymbolId,
    loader_function: SymbolId,
    loader_call_at: Location,
    entry_call_at: Location,
    provider_proven: bool,
    files: Vec<ScopeId>,
}

fn module_initialization_can_fail(body: &[Statement]) -> bool {
    body.iter().any(|statement| match &statement.kind {
        StatementKind::Raise(_) => true,
        StatementKind::If {
            test,
            body,
            otherwise,
        } => {
            expression_may_raise_import_error(test)
                || match static_bool(test) {
                    Some(true) => module_initialization_can_fail(body),
                    Some(false) => module_initialization_can_fail(otherwise),
                    None => {
                        module_initialization_can_fail(body)
                            || module_initialization_can_fail(otherwise)
                    }
                }
        }
        StatementKind::TryImportError {
            body,
            handler,
            otherwise,
            ..
        } => {
            module_initialization_can_fail(body)
                || module_initialization_can_fail(handler)
                || module_initialization_can_fail(otherwise)
        }
        StatementKind::Define(definition) => {
            definition
                .decorators
                .iter()
                .chain(&definition.defaults)
                .chain(&definition.annotations)
                .chain(&definition.bases)
                .chain(&definition.metaclass)
                .any(expression_may_raise_import_error)
                || definition.kind == DefinitionKind::Class
                    && module_initialization_can_fail(&definition.body)
        }
        StatementKind::Assign {
            value, annotation, ..
        } => value
            .iter()
            .chain(annotation.iter())
            .any(expression_may_raise_import_error),
        StatementKind::AssignUnpack { value, .. }
        | StatementKind::GuardedLazyUnpack { value, .. }
        | StatementKind::DjangoSettingsGlobalCall(value)
        | StatementKind::DiscardedComprehension(value)
        | StatementKind::Evaluate(value)
        | StatementKind::Assert(value)
        | StatementKind::SetGlobalName { value, .. }
        | StatementKind::SetClassGlobal { value, .. }
        | StatementKind::SetNonlocalName { value, .. } => expression_may_raise_import_error(value),
        StatementKind::AssignDjangoSettings { environment, value } => {
            expression_may_raise_import_error(environment)
                || expression_may_raise_import_error(value)
        }
        StatementKind::With { items, body } => {
            items
                .iter()
                .any(|(value, _)| expression_may_raise_import_error(value))
                || module_initialization_can_fail(body)
        }
        StatementKind::Import(_)
        | StatementKind::ProviderWildcardImport(_)
        | StatementKind::ProjectWildcardImport { .. }
        | StatementKind::DeleteName(_)
        | StatementKind::RegistryBreak
        | StatementKind::RegistryContinue => false,
        _ => true,
    })
}

impl Graph<'_> {
    pub(super) fn walk_module_subclass_discovery(&mut self, scope: ScopeId) -> Option<()> {
        let owner = self.scopes[scope].owner?;
        let file = self.scopes[scope].file;
        let Binding::Definition(definition, _) = self.symbols[owner].binding else {
            return None;
        };
        if self
            .walk_loaded_module_registration(scope, owner, definition)
            .is_some()
        {
            return Some(());
        }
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

    fn walk_loaded_module_registration(
        &mut self,
        scope: ScopeId,
        owner: SymbolId,
        definition: &Definition,
    ) -> Option<()> {
        let [
            Statement {
                kind:
                    StatementKind::ModuleSubclassLoop {
                        target,
                        module,
                        class_test,
                        subclass_test,
                        base,
                        result,
                    },
                ..
            },
        ] = self.scopes[scope].body
        else {
            return None;
        };
        if definition.kind != DefinitionKind::Function
            || definition.parameters.len() != 1
            || !matches!(&module.kind, ExpressionKind::Name(name)
                if name == &definition.parameters[0].text)
        {
            return None;
        }
        if !matches!(self.probe_identity(scope, class_test, class_test.at),
                Value::Provider(provider) if provider == "inspect.isclass")
        {
            return None;
        }
        if !named(subclass_test, "issubclass")
            || !matches!(
                self.lexical_binding(scope, "issubclass", subclass_test.at, true),
                LexicalBinding::Missing
            )
        {
            return None;
        }
        let Value::Callable(base_class) = self.probe_identity(scope, base, subclass_test.at) else {
            return None;
        };
        let ExpressionKind::Call {
            function: result_function,
            arguments: result_arguments,
            keywords: result_keywords,
        } = &result.kind
        else {
            return None;
        };
        if base_class.verified
            || !self.plain_subclass_base(base_class.target)
            || !self
                .class_discovery_writes(base_class.target, scope)
                .is_empty()
            || !matches!(self.probe_identity(scope, result_function, result.at),
                Value::Provider(provider) if provider == "builtins.print")
            || !matches!(result_arguments.as_slice(), [Expression {
                    kind: ExpressionKind::Name(name), ..
                }] if name == &target.text)
            || !result_keywords.is_empty()
        {
            return None;
        }
        let module_name = definition.parameters[0].text.as_str();
        let Some(calls) = self.direct_arguments.get(&owner) else {
            // Nested callbacks can be analyzed before their enclosing call
            // supplies arguments. finish() revisits these source shapes once
            // all direct call bindings have been recorded.
            return Some(());
        };
        if calls.is_empty()
            || calls.iter().any(|call| {
                call.verified
                    || call.implicit_receiver
                    || call.conditional
                    || !call.arguments_bound
                    || !matches!(
                        call.values.get(module_name),
                        Some(Value::Module(_) | Value::None)
                    )
            })
        {
            return None;
        }
        let modules = calls
            .iter()
            .filter_map(|call| match call.values.get(module_name) {
                Some(Value::Module(file)) => Some(*file),
                _ => None,
            })
            .collect::<BTreeSet<_>>();
        let file = self.scopes[scope].file;
        if let Some(id) = self.local(file, "inspect", class_test.at)
            && matches!(self.symbols[id].binding, Binding::Import(_))
        {
            self.read.insert(id);
        }
        if let ExpressionKind::Name(name) = &base.kind
            && let Some(id) = self.local(scope, name, base.at)
            && matches!(self.symbols[id].binding, Binding::Import(_))
        {
            self.read.insert(id);
        }
        if let Some(id) = self.local(scope, module_name, module.at) {
            self.read.insert(id);
        }
        if let Some(id) = self
            .by_location
            .get(&(scope, target.at.line, target.at.column))
        {
            self.read.insert(*id);
        }
        for module_file in modules {
            if module_initialization_can_fail(self.scopes[module_file].body) {
                return None;
            }
            let mut declarations = Vec::new();
            for (name, bindings) in &self.scopes[module_file].names {
                let Some(active) = bindings
                    .iter()
                    .rev()
                    .copied()
                    .find(|&id| !self.type_only_imports.contains(&id))
                else {
                    continue;
                };
                let candidates = if self.conditional_groups.contains_key(&active) {
                    let possible = self.finite_conditional_bindings(active, END)?;
                    if possible.has_unbound_path {
                        // The module namespace may contain this class on a
                        // successful initialization path, but this model does
                        // not know which declarations are present together.
                        return None;
                    }
                    possible.selected
                } else {
                    BTreeSet::from([active])
                };
                let active_at_end = self.local(module_file, name, END);
                if active_at_end != Some(active) {
                    return None;
                }
                declarations.extend(
                    candidates
                        .into_iter()
                        .filter(|&id| self.is_class(id) && !self.dormant_classes.contains(&id)),
                );
            }
            declarations.sort_unstable();
            declarations.dedup();
            for class in declarations {
                let class_scope = self.symbols[class].scope;
                let class_at = self.symbols[class].name.at;
                let Binding::Definition(class_definition, _) = &self.symbols[class].binding else {
                    continue;
                };
                let base_names = class_definition
                    .bases
                    .iter()
                    .filter_map(|candidate| match &candidate.kind {
                        ExpressionKind::Name(name) => Some(name.clone()),
                        _ => None,
                    })
                    .collect::<Vec<_>>();
                let matching_base = base_names.iter().any(|name| {
                    self.local(class_scope, name, class_at)
                        .is_some_and(|binding| {
                            matches!(self.binding_value(binding, 0),
                            Value::Callable(invocation)
                                if !invocation.verified && invocation.target == base_class.target)
                        })
                });
                if !matching_base {
                    continue;
                }
                for name in &base_names {
                    if let Some(import) = self.local(class_scope, name, class_at)
                        && matches!(self.symbols[import].binding, Binding::Import(_))
                    {
                        self.read.insert(import);
                    }
                }
                self.edge(scope, class, "subclass_discovery", "possible");
            }
            self.scopes[scope].imports.push(module_file);
        }
        Some(())
    }

    pub(super) fn walk_loaded_module_registration_at(&mut self, scope: ScopeId) -> bool {
        let Some(owner) = self.scopes[scope].owner else {
            return false;
        };
        let Binding::Definition(definition, _) = self.symbols[owner].binding else {
            return false;
        };
        self.walk_loaded_module_registration(scope, owner, definition)
            .is_some()
    }

    pub(super) fn resolve_loaded_module_registrations(&mut self) {
        for scope in 0..self.scopes.len() {
            let Some(owner) = self.scopes[scope].owner else {
                continue;
            };
            let Binding::Definition(definition, _) = self.symbols[owner].binding else {
                continue;
            };
            let Some(Statement {
                at,
                kind:
                    StatementKind::ModuleSubclassLoop {
                        result:
                            Expression {
                                kind: ExpressionKind::Call { .. },
                                ..
                            },
                        ..
                    },
            }) = self.scopes[scope].body.first()
            else {
                continue;
            };
            if self.direct_arguments.contains_key(&owner)
                && self
                    .walk_loaded_module_registration(scope, owner, definition)
                    .is_none()
            {
                self.scope_issue(
                    scope,
                    *at,
                    "unresolved_call",
                    "module namespace discovery requires a verified source module argument",
                );
            }
        }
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

        let project_loader_targets = self.project_loader_targets.get(&lookup.scope).cloned();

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
            let mut dynamically_loaded = BTreeSet::new();
            if let Some(targets) = &project_loader_targets {
                for (&module, &import) in targets {
                    if module == file {
                        return None;
                    }
                    loaded.insert(module, (END, Some((file, import))));
                    dynamically_loaded.insert(module);
                }
            }
            pending.reverse();
            while let Some((scope, import, module, dynamic)) = pending.pop() {
                if let std::collections::btree_map::Entry::Vacant(entry) = loaded.entry(module) {
                    entry.insert((END, Some((self.scopes[scope].file, import))));
                    if dynamic {
                        dynamically_loaded.insert(module);
                    }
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
                    if definition.kind != DefinitionKind::Class
                        || !reach.scopes.contains(&body) && !dynamically_loaded.contains(&module)
                    {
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

    fn file_loader_contract(
        &mut self,
        function_scope: ScopeId,
        definition: &Definition,
    ) -> Option<FileLoaderContract> {
        if definition.kind != DefinitionKind::Function
            || !definition.decorators.is_empty()
            || !definition.simple_positional_parameters
            || definition.parameters.len() != 1
            || definition.required_positional_parameter_count != 1
            || definition.has_variadic_positional_parameter
            || definition.has_variadic_keyword_parameter
            || !definition.required_keyword_only_parameters.is_empty()
        {
            return None;
        }
        let [
            Statement {
                kind:
                    StatementKind::Assign {
                        names: spec_names,
                        value: Some(spec_value),
                        annotation: None,
                    },
                ..
            },
            Statement {
                kind:
                    StatementKind::Assign {
                        names: module_names,
                        value: Some(module_value),
                        annotation: None,
                    },
                ..
            },
            Statement {
                kind: StatementKind::Evaluate(execution),
                ..
            },
            Statement {
                kind: StatementKind::Return(returned),
                ..
            },
            ..,
        ] = body_without_docstring(definition)
        else {
            return None;
        };
        let ([spec], [module]) = (spec_names.as_slice(), module_names.as_slice()) else {
            return None;
        };
        if spec.text == module.text
            || spec.text == definition.parameters[0].text
            || module.text == definition.parameters[0].text
        {
            return None;
        }
        let ExpressionKind::Call {
            function: spec_factory,
            arguments: spec_arguments,
            keywords: spec_keywords,
        } = &spec_value.kind
        else {
            return None;
        };
        if !matches!(spec_arguments.as_slice(), [
            Expression { kind: ExpressionKind::Text(_), .. },
            Expression { kind: ExpressionKind::Name(path), .. },
        ] if path == &definition.parameters[0].text)
            || !spec_keywords.is_empty()
            || !matches!(
                self.probe_identity(function_scope, spec_factory, spec_value.at),
                Value::Provider(provider) if provider == "importlib.util.spec_from_file_location"
            )
        {
            return None;
        }
        let ExpressionKind::Call {
            function: module_factory,
            arguments: module_arguments,
            keywords: module_keywords,
        } = &module_value.kind
        else {
            return None;
        };
        if !matches!(module_arguments.as_slice(), [Expression {
            kind: ExpressionKind::Name(name), ..
        }] if name == &spec.text)
            || !module_keywords.is_empty()
            || !matches!(
                self.probe_identity(function_scope, module_factory, module_value.at),
                Value::Provider(provider) if provider == "importlib.util.module_from_spec"
            )
        {
            return None;
        }
        let ExpressionKind::Call {
            function: execute,
            arguments: execute_arguments,
            keywords: execute_keywords,
        } = &execution.kind
        else {
            return None;
        };
        let ExpressionKind::Member(loader, method) = &execute.kind else {
            return None;
        };
        let ExpressionKind::Member(receiver, loader_member) = &loader.kind else {
            return None;
        };
        if method != "exec_module"
            || loader_member != "loader"
            || !matches!(&receiver.kind, ExpressionKind::Name(name) if name == &spec.text)
            || !matches!(execute_arguments.as_slice(), [Expression {
                kind: ExpressionKind::Name(name), ..
            }] if name == &module.text)
            || !execute_keywords.is_empty()
        {
            return None;
        }
        let returns_module = match returned {
            Some(Expression {
                kind: ExpressionKind::Name(name),
                ..
            }) if name == &module.text => true,
            Some(Expression {
                kind: ExpressionKind::None,
                ..
            })
            | None => false,
            _ => return None,
        };
        let file = self.scopes[function_scope].file;
        let module_scope = self.scopes[file].file;
        let imported = self.local(module_scope, "importlib", definition.name.at)?;
        let Binding::Import(_) = self.symbols[imported].binding else {
            return None;
        };
        if !self.file_loader_imports_are_stable(function_scope, definition) {
            return None;
        }
        Some(FileLoaderContract {
            executes_module: true,
            returns_module,
        })
    }

    fn file_loader_imports_are_stable(
        &mut self,
        function_scope: ScopeId,
        definition: &Definition,
    ) -> bool {
        let file = self.scopes[function_scope].file;
        let module_scope = self.scopes[file].file;
        let Some(imported) = self.local(module_scope, "importlib", definition.name.at) else {
            return false;
        };
        let Binding::Import(import) = self.symbols[imported].binding else {
            return false;
        };
        import.level == 0
            && import.member.is_none()
            && matches!(import.module.as_str(), "importlib" | "importlib.util")
            && !self.conditional.contains_key(&imported)
            && self
                .module_member_write("importlib", "util", (function_scope, definition.name.at))
                .is_none()
            && self
                .module_member_write(
                    "importlib.util",
                    "spec_from_file_location",
                    (function_scope, definition.name.at),
                )
                .is_none()
            && self
                .module_member_write(
                    "importlib.util",
                    "module_from_spec",
                    (function_scope, definition.name.at),
                )
                .is_none()
    }

    fn metadata_only_file_loader(
        &mut self,
        function_scope: ScopeId,
        definition: &Definition,
    ) -> Option<FileLoaderContract> {
        if definition.kind != DefinitionKind::Function
            || !definition.decorators.is_empty()
            || !definition.simple_positional_parameters
            || definition.parameters.len() != 1
            || definition.required_positional_parameter_count != 1
            || definition.has_variadic_positional_parameter
            || definition.has_variadic_keyword_parameter
            || !definition.required_keyword_only_parameters.is_empty()
        {
            return None;
        }
        let [
            Statement {
                kind:
                    StatementKind::Assign {
                        names: spec_names,
                        value: Some(spec_value),
                        annotation: None,
                    },
                ..
            },
            Statement {
                kind:
                    StatementKind::Assign {
                        names: module_names,
                        value: Some(module_value),
                        annotation: None,
                    },
                ..
            },
            Statement {
                kind: StatementKind::Return(returned),
                ..
            },
        ] = body_without_docstring(definition)
        else {
            return None;
        };
        let ([spec], [module]) = (spec_names.as_slice(), module_names.as_slice()) else {
            return None;
        };
        if spec.text == module.text
            || spec.text == definition.parameters[0].text
            || module.text == definition.parameters[0].text
            || !matches!(spec_value.kind, ExpressionKind::Call { .. })
            || !matches!(module_value.kind, ExpressionKind::Call { .. })
        {
            return None;
        }
        let ExpressionKind::Call {
            function: spec_factory,
            arguments: spec_arguments,
            keywords: spec_keywords,
        } = &spec_value.kind
        else {
            return None;
        };
        if !matches!(spec_arguments.as_slice(), [
            Expression { kind: ExpressionKind::Text(_), .. },
            Expression { kind: ExpressionKind::Name(path), .. },
        ] if path == &definition.parameters[0].text)
            || !spec_keywords.is_empty()
            || !matches!(self.probe_identity(function_scope, spec_factory, spec_value.at),
                Value::Provider(provider) if provider == "importlib.util.spec_from_file_location")
        {
            return None;
        }
        let ExpressionKind::Call {
            function: module_factory,
            arguments: module_arguments,
            keywords: module_keywords,
        } = &module_value.kind
        else {
            return None;
        };
        if !matches!(module_arguments.as_slice(), [Expression {
            kind: ExpressionKind::Name(name), ..
        }] if name == &spec.text)
            || !module_keywords.is_empty()
            || !matches!(self.probe_identity(function_scope, module_factory, module_value.at),
                Value::Provider(provider) if provider == "importlib.util.module_from_spec")
        {
            return None;
        }
        let returns_module = match returned {
            Some(Expression {
                kind: ExpressionKind::Name(name),
                ..
            }) if name == &module.text => true,
            Some(Expression {
                kind: ExpressionKind::None,
                ..
            })
            | None => false,
            _ => return None,
        };
        self.file_loader_imports_are_stable(function_scope, definition)
            .then_some(FileLoaderContract {
                executes_module: false,
                returns_module,
            })
    }

    fn file_loader_behavior(
        &mut self,
        function_scope: ScopeId,
        definition: &Definition,
    ) -> Option<FileLoaderContract> {
        self.file_loader_contract(function_scope, definition)
            .or_else(|| self.metadata_only_file_loader(function_scope, definition))
    }

    pub(super) fn walk_proven_file_loader(&mut self, scope: ScopeId) -> Option<()> {
        let owner = self.scopes[scope].owner?;
        let Binding::Definition(definition, function_scope) = self.symbols[owner].binding else {
            return None;
        };
        if function_scope != scope {
            return None;
        }
        let strict_contract = self.file_loader_contract(scope, definition);
        let _contract = strict_contract
            .clone()
            .or_else(|| self.metadata_only_file_loader(scope, definition))?;
        #[cfg(test)]
        if let Some(contract) = strict_contract {
            self.module_loader_contracts.push((
                self.full_name(owner),
                contract.executes_module,
                contract.returns_module,
            ));
        }
        let [
            Statement {
                kind: StatementKind::Assign { names: spec, .. },
                ..
            },
            Statement {
                kind: StatementKind::Assign { names: module, .. },
                ..
            },
            ..,
        ] = body_without_docstring(definition)
        else {
            return None;
        };
        let ([spec], [module]) = (spec.as_slice(), module.as_slice()) else {
            return None;
        };
        let file = self.scopes[scope].file;
        let module_scope = self.scopes[file].file;
        let importlib = self.local(module_scope, "importlib", definition.name.at)?;
        self.read.insert(importlib);
        for name in [&definition.parameters[0].text, &spec.text, &module.text] {
            if let Some(id) = self.local(scope, name, END) {
                self.read.insert(id);
            }
        }
        Some(())
    }

    fn file_loader_contract_at(
        &mut self,
        scope: ScopeId,
        definition: &Definition,
    ) -> Option<FileLoaderContract> {
        let target =
            *self
                .by_location
                .get(&(scope, definition.name.at.line, definition.name.at.column))?;
        let Binding::Definition(_, function_scope) = self.symbols[target].binding else {
            return None;
        };
        self.file_loader_behavior(function_scope, definition)
    }

    pub(super) fn loaded_file_module(
        &mut self,
        invocation: Invocation,
        scope: ScopeId,
        before: Location,
        arguments: &[Expression],
        keywords: &[(String, Expression)],
    ) -> Option<Value> {
        if invocation.verified || !keywords.is_empty() {
            return None;
        }
        let Binding::Definition(definition, function_scope) =
            self.symbols[invocation.target].binding
        else {
            return None;
        };
        let contract = self.file_loader_behavior(function_scope, definition)?;
        let [argument] = arguments else {
            return None;
        };
        let value = self.identity(scope, argument, before, 1);
        let Value::ProjectPath(path) = value else {
            return None;
        };
        let target = self.project_file(&path)?;
        // An explicit file loader identifies its source by the normalized
        // selected path, so requiring a root-level import name here rejects
        // valid plugin files in nested or namespace-package directories.
        // Class/base identity is still resolved by the ordinary import graph.
        (target != self.scopes[scope].file && Path::new(&self.files[target].path) == path)
            .then_some(if contract.executes_module && contract.returns_module {
                Value::Module(target)
            } else {
                // A known loader that returns None or creates metadata without
                // execution cannot provide a class namespace to its caller.
                Value::None
            })
    }

    fn subclass_loader_loop(
        &mut self,
        scope: ScopeId,
        target: &Name,
        sequence: &Expression,
        body: &[Statement],
        at: Location,
        pending: &mut Vec<(ScopeId, SymbolId, ScopeId, bool)>,
    ) -> bool {
        let ExpressionKind::Call {
            function,
            arguments,
            keywords,
        } = &sequence.kind
        else {
            return false;
        };
        let [
            Expression {
                kind: ExpressionKind::Text(pattern),
                ..
            },
        ] = arguments.as_slice()
        else {
            return false;
        };
        let ExpressionKind::Member(directory, method) = &function.kind else {
            return false;
        };
        if method != "glob" || !keywords.is_empty() || pattern != "*.py" {
            return false;
        }
        let Value::ProjectPath(directory) = self.identity(scope, directory, at, 1) else {
            return false;
        };
        let [
            Statement {
                kind: StatementKind::Evaluate(call),
                ..
            },
        ] = body
        else {
            return false;
        };
        let Some(loader) = self.project_loader_call(scope, call, at, Some(&target.text)) else {
            return false;
        };
        self.read.insert(loader.import);
        self.invoke(
            scope,
            Invocation::ordinary(loader.function),
            "direct_call",
            "certain",
            call.at,
        );
        let files = self.project_glob_files(&directory, pattern);
        if loader.executes_module {
            // The source loader has already been checked against the exact
            // spec_from_file_location -> module_from_spec -> exec_module chain.
            for file in files {
                #[cfg(test)]
                self.record_module_loader_target(scope, file);
                pending.push((scope, loader.import, file, true));
            }
        }
        true
    }

    fn project_glob_directory(
        &mut self,
        scope: ScopeId,
        sequence: &Expression,
        at: Location,
    ) -> Option<(PathBuf, String)> {
        let ExpressionKind::Call {
            function,
            arguments,
            keywords,
        } = &sequence.kind
        else {
            return None;
        };
        let [
            Expression {
                kind: ExpressionKind::Text(pattern),
                ..
            },
        ] = arguments.as_slice()
        else {
            return None;
        };
        let ExpressionKind::Member(directory, method) = &function.kind else {
            return None;
        };
        if method != "glob" || !keywords.is_empty() || pattern != "*.py" {
            return None;
        }
        let Value::ProjectPath(directory) = self.identity(scope, directory, at, 1) else {
            return None;
        };
        Some((directory, pattern.clone()))
    }

    fn tqdm_module_attribute_reassigned(&mut self, scope: ScopeId, before: Location) -> bool {
        let file = self.scopes[scope].file;
        let body = self.scopes[file].body;
        for statement in body
            .iter()
            .take_while(|statement| position(statement.at) < position(before))
        {
            let StatementKind::WriteAttribute {
                receiver, member, ..
            } = &statement.kind
            else {
                continue;
            };
            let ExpressionKind::Name(module_name) = &receiver.kind else {
                continue;
            };
            if member == "tqdm"
                && let Some(module_binding) = self.local(file, module_name, statement.at)
                && let Binding::Import(import) = self.symbols[module_binding].binding
                && import.level == 0
                && import.member.is_none()
                && self.import_module(file, import).as_deref() == Some("tqdm")
            {
                return true;
            }
        }
        false
    }

    fn project_entry_pipeline(&mut self, scope: ScopeId) -> Option<ProjectEntryPipeline> {
        let file = self.scopes[scope].file;
        let current_owner = self.scopes[scope].owner?;
        if !matches!(
            self.symbols[current_owner].name.text.as_str(),
            "populate" | "discover"
        ) {
            return None;
        }
        let populate = self.local(file, "populate", END)?;
        let discover = self.local(file, "discover", END)?;
        let Binding::Definition(populate_definition, populate_scope) =
            self.symbols[populate].binding
        else {
            return None;
        };
        let Binding::Definition(discover_definition, discover_scope) =
            self.symbols[discover].binding
        else {
            return None;
        };
        if populate_definition.kind != DefinitionKind::Function
            || discover_definition.kind != DefinitionKind::Function
            || !populate_definition.decorators.is_empty()
            || !discover_definition.decorators.is_empty()
            || !populate_definition.parameters.is_empty()
            || !discover_definition.parameters.is_empty()
            || !populate_definition.defaults.is_empty()
            || !discover_definition.defaults.is_empty()
            || !populate_definition
                .required_keyword_only_parameters
                .is_empty()
            || !discover_definition
                .required_keyword_only_parameters
                .is_empty()
            || !populate_definition.annotations.is_empty()
            || !discover_definition.annotations.is_empty()
        {
            return None;
        }
        let module_invocation_at = |graph: &mut Graph<'_>, symbol, name: &str| {
            let mut found = None;
            for statement in graph.scopes[file].body {
                let StatementKind::Evaluate(Expression {
                    at,
                    kind:
                        ExpressionKind::Call {
                            function,
                            arguments,
                            keywords,
                        },
                }) = &statement.kind
                else {
                    continue;
                };
                if !arguments.is_empty()
                    || !keywords.is_empty()
                    || !matches!(&function.kind, ExpressionKind::Name(actual) if actual == name)
                {
                    continue;
                }
                if !matches!(graph.probe_identity(file, function, *at),
                    Value::Callable(invocation) if !invocation.verified && invocation.target == symbol)
                {
                    return None;
                }
                if found.replace(*at).is_some() {
                    return None;
                }
            }
            found
        };
        let populate_at = module_invocation_at(self, populate, "populate")?;
        let discover_at = module_invocation_at(self, discover, "discover")?;
        if position(populate_at) >= position(discover_at) {
            return None;
        }
        let entries = self.local(file, "entries", END)?;
        if !self.scopes[file]
            .names
            .get("entries")
            .is_some_and(|bindings| bindings.as_slice() == [entries])
        {
            return None;
        }
        let entries_expression = Expression {
            at: self.symbols[entries].name.at,
            kind: ExpressionKind::Name("entries".into()),
        };
        if !self.exact_list_expression(file, &entries_expression, END, 0) {
            return None;
        }
        let entry_class = self.local(file, "Entry", END)?;
        let Binding::Definition(class_definition, _) = self.symbols[entry_class].binding else {
            return None;
        };
        if class_definition.kind != DefinitionKind::Class
            || !class_definition.decorators.is_empty()
            || !class_definition.bases.is_empty()
            || class_definition.has_class_keywords()
        {
            return None;
        }
        let [
            Statement {
                kind: StatementKind::Define(initializer),
                ..
            },
        ] = body_without_docstring(class_definition)
        else {
            return None;
        };
        if initializer.kind != DefinitionKind::Function
            || !initializer.decorators.is_empty()
            || !initializer.simple_positional_parameters
            || initializer.parameters.len() != 2
            || !initializer.defaults.is_empty()
            || initializer.has_variadic_positional_parameter
            || initializer.has_variadic_keyword_parameter
            || !initializer.required_keyword_only_parameters.is_empty()
        {
            return None;
        }
        let [
            Statement {
                kind:
                    StatementKind::WriteAttribute {
                        receiver,
                        member,
                        value: Some(value),
                    },
                ..
            },
        ] = body_without_docstring(initializer)
        else {
            return None;
        };
        if member != "path"
            || !matches!(&receiver.kind, ExpressionKind::Name(name)
                if name == &initializer.parameters[0].text)
            || !matches!(&value.kind, ExpressionKind::Name(name)
                if name == &initializer.parameters[1].text)
        {
            return None;
        }
        let [
            Statement {
                kind:
                    StatementKind::RegistryLoop {
                        targets: populate_targets,
                        sequence: glob,
                        body: populate_body,
                    },
                ..
            },
        ] = body_without_docstring(populate_definition)
        else {
            return None;
        };
        let [path_target] = populate_targets.as_slice() else {
            return None;
        };
        let [
            Statement {
                kind: StatementKind::Evaluate(append),
                ..
            },
        ] = populate_body.as_slice()
        else {
            return None;
        };
        let ExpressionKind::Call {
            function: append_function,
            arguments: append_arguments,
            keywords: append_keywords,
        } = &append.kind
        else {
            return None;
        };
        let ExpressionKind::Member(receiver, member) = &append_function.kind else {
            return None;
        };
        let [
            Expression {
                kind:
                    ExpressionKind::Call {
                        function: entry_function,
                        arguments: entry_arguments,
                        keywords: entry_keywords,
                    },
                ..
            },
        ] = append_arguments.as_slice()
        else {
            return None;
        };
        let [
            Expression {
                kind: ExpressionKind::Name(path_name),
                ..
            },
        ] = entry_arguments.as_slice()
        else {
            return None;
        };
        if member != "append"
            || !matches!(&receiver.kind, ExpressionKind::Name(name) if name == "entries")
            || !append_keywords.is_empty()
            || !entry_keywords.is_empty()
            || path_name != &path_target.text
            || !matches!(&entry_function.kind, ExpressionKind::Name(name) if name == "Entry")
            || !matches!(self.probe_identity(populate_scope, entry_function, append.at),
                Value::Callable(invocation) if !invocation.verified && invocation.target == entry_class)
        {
            return None;
        }
        let (directory, pattern) = self.project_glob_directory(populate_scope, glob, glob.at)?;
        let [
            Statement {
                kind:
                    StatementKind::RegistryLoop {
                        targets: discover_targets,
                        sequence: progress_call,
                        body: discover_body,
                    },
                ..
            },
            Statement {
                kind: StatementKind::Return(Some(returned)),
                ..
            },
        ] = body_without_docstring(discover_definition)
        else {
            return None;
        };
        let [entry_target] = discover_targets.as_slice() else {
            return None;
        };
        let [
            Statement {
                kind: StatementKind::Evaluate(load),
                ..
            },
        ] = discover_body.as_slice()
        else {
            return None;
        };
        let ExpressionKind::Call {
            function: progress_function,
            arguments: progress_arguments,
            keywords: progress_keywords,
        } = &progress_call.kind
        else {
            return None;
        };
        let [
            Expression {
                kind: ExpressionKind::Name(entries_name),
                ..
            },
        ] = progress_arguments.as_slice()
        else {
            return None;
        };
        let progress_identity =
            self.probe_identity(discover_scope, progress_function, progress_call.at);
        let provider_proven = matches!(progress_identity,
            Value::Provider(provider) if matches!(provider.as_str(), "tqdm.tqdm" | "tqdm.auto.tqdm"))
            && !self.tqdm_module_attribute_reassigned(discover_scope, progress_call.at)
            && self
                .module_member_write("tqdm", "tqdm", (discover_scope, progress_call.at))
                .is_none()
            && self
                .imported_module_write("tqdm", (discover_scope, progress_call.at))
                .is_none();
        if entries_name != "entries"
            || !progress_keywords.is_empty()
            || !matches!(&progress_function.kind, ExpressionKind::Name(_))
            || !matches!(&returned.kind,
                ExpressionKind::Call { function, arguments, keywords }
                    if arguments.is_empty() && keywords.is_empty()
                        && matches!(&function.kind, ExpressionKind::Member(_, member)
                            if member == "__subclasses__"))
        {
            return None;
        }
        let (load_argument, loader_import, loader_function, loader_contract) =
            self.project_loader_binding(discover_scope, load, load.at)?;
        if !loader_contract.executes_module
            || !matches!(&load_argument.kind,
                ExpressionKind::Member(receiver, member)
                    if member == "path"
                        && matches!(&receiver.kind, ExpressionKind::Name(name)
                            if name == &entry_target.text))
        {
            return None;
        }
        let files = self.project_glob_files(&directory, &pattern);
        Some(ProjectEntryPipeline {
            populate_scope,
            discover_scope,
            populate_at,
            discover_at,
            entries,
            entry_class,
            populate_target: self.local(populate_scope, &path_target.text, END)?,
            discover_target: self.local(discover_scope, &entry_target.text, END)?,
            loader_import,
            loader_function,
            loader_call_at: load.at,
            entry_call_at: append.at,
            provider_proven,
            files,
        })
    }

    pub(super) fn bounded_tqdm_project_loader_loop(
        &mut self,
        scope: ScopeId,
        _targets: &[Name],
        _sequence: &Expression,
        _body: &[Statement],
        _at: Location,
    ) -> bool {
        let Some(pipeline) = self.project_entry_pipeline(scope) else {
            return false;
        };
        if scope != pipeline.discover_scope {
            return false;
        }
        if !pipeline.provider_proven {
            self.non_crediting_loader_files
                .insert(self.scopes[scope].file);
        }
        self.read.insert(pipeline.entries);
        self.read.insert(pipeline.entry_class);
        self.read.insert(pipeline.discover_target);
        if pipeline.provider_proven {
            self.read.insert(pipeline.loader_import);
            self.invoke(
                scope,
                Invocation::ordinary(pipeline.loader_function),
                "direct_call",
                "certain",
                pipeline.loader_call_at,
            );
        }
        self.project_loader_calls
            .entry(self.scopes[scope].file)
            .or_default()
            .insert(
                scope,
                (
                    pipeline.populate_at,
                    pipeline.discover_at,
                    pipeline.entry_class,
                    pipeline.entries,
                ),
            );
        if pipeline.provider_proven {
            #[cfg(test)]
            for &file in &pipeline.files {
                self.record_module_loader_target(scope, file);
            }
            let targets = self.project_loader_targets.entry(scope).or_default();
            for &file in &pipeline.files {
                targets.insert(file, pipeline.loader_import);
            }
            self.scopes[scope].imports.extend(pipeline.files);
        }
        pipeline.provider_proven
    }

    pub(super) fn bounded_tqdm_entry_population_loop(
        &mut self,
        scope: ScopeId,
        _targets: &[Name],
        _sequence: &Expression,
        _body: &[Statement],
        _at: Location,
    ) -> bool {
        let Some(pipeline) = self.project_entry_pipeline(scope) else {
            return false;
        };
        if scope != pipeline.populate_scope {
            return false;
        }
        self.read.insert(pipeline.entries);
        self.read.insert(pipeline.entry_class);
        self.read.insert(pipeline.populate_target);
        self.invoke(
            scope,
            Invocation::ordinary(pipeline.entry_class),
            "direct_call",
            "certain",
            pipeline.entry_call_at,
        );
        true
    }

    pub(super) fn bounded_project_loader_loop(
        &mut self,
        scope: ScopeId,
        targets: &[Name],
        sequence: &Expression,
        body: &[Statement],
        at: Location,
    ) -> bool {
        let [target] = targets else {
            return false;
        };
        self.subclass_loader_loop(scope, target, sequence, body, at, &mut Vec::new())
    }

    pub(super) fn bounded_project_loader_call(
        &mut self,
        scope: ScopeId,
        expression: &Expression,
        at: Location,
    ) -> bool {
        let Some(loader) = self.project_loader_call(scope, expression, at, None) else {
            return false;
        };
        self.read.insert(loader.import);
        self.invoke(
            scope,
            Invocation::ordinary(loader.function),
            "direct_call",
            "certain",
            at,
        );
        if loader.executes_module
            && let Some(file) = loader.target
            && file != self.scopes[scope].file
        {
            #[cfg(test)]
            self.record_module_loader_target(scope, file);
            // A direct, reachable source loader call is a file execution edge.
            // Keep the edge on its caller scope so a loader in an unrelated,
            // unimported module cannot supply another module's discovery.
            self.scopes[scope].imports.push(file);
        }
        true
    }

    fn subclass_loader_function_call(
        &mut self,
        scope: ScopeId,
        expression: &Expression,
        pending: &mut Vec<(ScopeId, SymbolId, ScopeId, bool)>,
    ) -> bool {
        if let Some(loader) = self.project_loader_call(scope, expression, expression.at, None) {
            self.read.insert(loader.import);
            self.invoke(
                scope,
                Invocation::ordinary(loader.function),
                "direct_call",
                "certain",
                expression.at,
            );
            if loader.executes_module
                && let Some(file) = loader.target
            {
                #[cfg(test)]
                self.record_module_loader_target(scope, file);
                pending.push((scope, loader.import, file, true));
            }
            return true;
        }
        let ExpressionKind::Call {
            function,
            arguments,
            keywords,
        } = &expression.kind
        else {
            return false;
        };
        if !arguments.is_empty() || !keywords.is_empty() {
            return false;
        }
        let Value::Callable(invocation) = self.probe_identity(scope, function, expression.at)
        else {
            return false;
        };
        if invocation.verified || self.symbols[invocation.target].scope != scope {
            return false;
        }
        let Binding::Definition(definition, function_scope) =
            self.symbols[invocation.target].binding
        else {
            return false;
        };
        if definition.kind != DefinitionKind::Function
            || !definition.simple_positional_parameters
            || !definition.parameters.is_empty()
        {
            return false;
        }
        let body = body_without_docstring(definition);
        if body.is_empty()
            || !body.iter().all(|statement| match &statement.kind {
                StatementKind::Evaluate(call) => self
                    .project_loader_call(function_scope, call, statement.at, None)
                    .is_some_and(|loader| {
                        if loader.executes_module
                            && let Some(file) = loader.target
                        {
                            pending.push((scope, loader.import, file, true));
                        }
                        true
                    }),
                _ => false,
            })
        {
            return false;
        }
        true
    }

    fn project_loader_call(
        &mut self,
        scope: ScopeId,
        expression: &Expression,
        at: Location,
        loop_target: Option<&str>,
    ) -> Option<ProjectLoaderCall> {
        let (argument, import, function, contract) =
            self.project_loader_binding(scope, expression, at)?;
        if loop_target.is_some_and(
            |target| !matches!(&argument.kind, ExpressionKind::Name(name) if target == name),
        ) {
            return None;
        }
        if loop_target.is_some() {
            return Some(ProjectLoaderCall {
                import,
                function,
                target: None,
                executes_module: contract.executes_module,
            });
        }
        let Value::ProjectPath(path) = self.identity(scope, argument, at, 1) else {
            return None;
        };
        let file = self.project_file(&path)?;
        // The argument is an explicit selected file path. Its owner is the
        // exact source target, independent of whether its Python import name
        // is a unique root-level module.
        (Path::new(&self.files[file].path) == path).then_some(ProjectLoaderCall {
            import,
            function,
            target: Some(file),
            executes_module: contract.executes_module,
        })
    }

    fn project_loader_binding<'b>(
        &mut self,
        scope: ScopeId,
        expression: &'b Expression,
        at: Location,
    ) -> Option<(&'b Expression, SymbolId, SymbolId, FileLoaderContract)> {
        let ExpressionKind::Call {
            function,
            arguments,
            keywords,
        } = &expression.kind
        else {
            return None;
        };
        let [argument] = arguments.as_slice() else {
            return None;
        };
        if !keywords.is_empty() {
            return None;
        }
        let Value::Callable(invocation) = self.probe_identity(scope, function, at) else {
            return None;
        };
        if invocation.verified {
            return None;
        }
        let Binding::Definition(definition, function_scope) =
            self.symbols[invocation.target].binding
        else {
            return None;
        };
        let contract = self.file_loader_behavior(function_scope, definition)?;
        let LexicalBinding::Found(import) = self.lexical_binding(
            scope,
            match &function.kind {
                ExpressionKind::Name(name) => name,
                _ => return None,
            },
            at,
            true,
        ) else {
            return None;
        };
        if !matches!(self.symbols[import].binding, Binding::Import(_)) {
            return None;
        }
        Some((argument, import, invocation.target, contract))
    }

    fn project_glob_files(&self, directory: &Path, pattern: &str) -> Vec<ScopeId> {
        if pattern != "*.py" {
            return Vec::new();
        }
        (0..self.files.len())
            .filter(|&file| {
                let path = Path::new(&self.files[file].path);
                path.parent() == Some(directory)
                    && path.extension().is_some_and(|extension| extension == "py")
            })
            .collect()
    }

    fn project_file(&self, path: &Path) -> Option<ScopeId> {
        self.files
            .iter()
            .position(|file| Path::new(&file.path) == path)
    }

    #[cfg(test)]
    fn record_module_loader_target(&mut self, scope: ScopeId, target: ScopeId) {
        self.module_loader_target_audit
            .entry(scope)
            .or_default()
            .insert(target);
    }

    fn tqdm_module_alias_for_order(
        &mut self,
        scope: ScopeId,
        names: &[Name],
        value: &Expression,
        at: Location,
    ) -> bool {
        let [_target] = names else {
            return false;
        };
        let ExpressionKind::Member(receiver, member) = &value.kind else {
            return false;
        };
        let ExpressionKind::Name(module_name) = &receiver.kind else {
            return false;
        };
        if member != "tqdm" {
            return false;
        }
        let Some(module_binding) = self.local(scope, module_name, at) else {
            return false;
        };
        let Binding::Import(import) = self.symbols[module_binding].binding else {
            return false;
        };
        if import.level != 0
            || import.member.is_some()
            || self
                .import_module(self.scopes[scope].file, import)
                .as_deref()
                != Some("tqdm")
            || matches!(self.probe_identity(scope, value, at), Value::Unknown)
        {
            return false;
        }
        self.read.insert(module_binding);
        true
    }

    fn tqdm_module_attribute_write_for_order(
        &mut self,
        scope: ScopeId,
        receiver: &Expression,
        member: &str,
        value: &Expression,
        at: Location,
    ) -> bool {
        let ExpressionKind::Name(module_name) = &receiver.kind else {
            return false;
        };
        if member != "tqdm" {
            return false;
        }
        let Some(module_binding) = self.local(scope, module_name, at) else {
            return false;
        };
        let Binding::Import(import) = self.symbols[module_binding].binding else {
            return false;
        };
        if import.level != 0
            || import.member.is_some()
            || self
                .import_module(self.scopes[scope].file, import)
                .as_deref()
                != Some("tqdm")
        {
            return false;
        }
        let Value::Callable(invocation) = self.probe_identity(scope, value, at) else {
            return false;
        };
        let Binding::Definition(definition, _) = self.symbols[invocation.target].binding else {
            return false;
        };
        if invocation.verified || !closures::passive_definition(definition) {
            return false;
        }
        self.read.insert(module_binding);
        true
    }

    fn subclass_prefix_imports(
        &mut self,
        scope: ScopeId,
        body: &[Statement],
        before: Location,
        pending: &mut Vec<(ScopeId, SymbolId, ScopeId, bool)>,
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
                        let Binding::Import(binding) = self.symbols[id].binding else {
                            return false;
                        };
                        let root = binding.module.split('.').next().unwrap_or_default();
                        if binding.level != 0
                            || self.modules.contains_key(root)
                        {
                            return false;
                        }
                        self.read.insert(id);
                        return true;
                    }
                    pending.extend(imports.map(|target| (scope, id, target, false)));
                    true
                }
                StatementKind::Define(definition) => {
                    closures::passive_definition(definition)
                        || self
                            .project_loader_calls
                            .get(&scope)
                            .is_some_and(|pipelines| {
                                pipelines.values().any(|&(_, _, entry_class, _)| {
                                    self.symbols[entry_class].scope == scope
                                        && position(self.symbols[entry_class].name.at)
                                            == position(definition.name.at)
                                        && matches!(self.symbols[entry_class].binding,
                                            Binding::Definition(entry, _)
                                                if entry.kind == DefinitionKind::Class)
                                })
                            })
                        || definition.kind == DefinitionKind::Function
                            && self.file_loader_contract_at(scope, definition).is_some()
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
                StatementKind::Evaluate(value) => {
                    closures::inert_default(value)
                        || self.project_loader_calls.get(&scope).is_some_and(|pipelines| {
                            pipelines.values().any(|&(populate_at, discover_at, _, _)| {
                                position(value.at) == position(populate_at)
                                    && position(populate_at) < position(discover_at)
                                    && position(discover_at) == position(before)
                            })
                        })
                        || self.subclass_loader_function_call(scope, value, pending)
                }
                StatementKind::Assign {
                    names,
                    value: Some(Expression {
                        kind: ExpressionKind::Sequence { items, list: true },
                        ..
                    }),
                    annotation: None,
                } if items.is_empty() => {
                    self.project_loader_calls.get(&scope).is_some_and(|pipelines| {
                        pipelines.values().any(|&(_, _, _, entries)| {
                            self.symbols[entries].scope == scope
                                && names.len() == 1
                                && names[0].text == self.symbols[entries].name.text
                                && self.by_location.get(&(
                                    scope,
                                    names[0].at.line,
                                    names[0].at.column,
                                )) == Some(&entries)
                        })
                    })
                }
                StatementKind::Assign {
                    names,
                    value: Some(value),
                    annotation: None,
                } => self.tqdm_module_alias_for_order(scope, names, value, statement.at),
                StatementKind::WriteAttribute {
                    receiver,
                    member,
                    value: Some(value),
                } => self.tqdm_module_attribute_write_for_order(
                    scope,
                    receiver,
                    member,
                    value,
                    statement.at,
                ),
                StatementKind::RegistryLoop {
                    targets,
                    sequence,
                    body,
                    ..
                } => {
                    if self
                        .project_loader_calls
                        .get(&scope)
                        .is_some_and(|pipelines| pipelines.contains_key(&scope))
                        || self.project_loader_targets.contains_key(&scope)
                    {
                        true
                    } else {
                        match targets.as_slice() {
                            [target] => self.subclass_loader_loop(
                                scope,
                                target,
                                sequence,
                                body,
                                statement.at,
                                pending,
                            ),
                            _ => false,
                        }
                    }
                }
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
