//! Bounded population and consumption of callback registries during module startup.

use super::*;

pub(super) const DECLARATION: &str = "callback_registry_declaration";

// Import roots used by SQLite Utils 4.2 and the supported standard-library
// caching wrapper. A project shadow can change import-time effects.
const SQLITE_IMPORTS: &str = "__future__ _ast _bisect _blake2 _bz2 _collections _compression _csv \
    _ctypes _datetime _decimal _functools _hashlib _json _locale _lzma _opcode _operator _random \
    _sha512 _sqlite3 _sre _string _struct _thread _typing _uuid _weakrefset _zoneinfo ast base64 binascii \
    bisect builtins bz2 calendar click collections contextlib copy copyreg csv ctypes dataclasses datetime \
    dateutil decimal dis enum errno fnmatch functools gettext hashlib hmac importlib inspect \
    ipaddress itertools json keyword linecache locale lzma math ntpath numbers opcode operator \
    pathlib pluggy random re reprlib secrets shutil sqlite3 sqlite_fts4 sqlite_utils string struct \
    sysconfig tempfile textwrap threading token tokenize traceback types typing urllib uuid warnings \
    weakref zlib zoneinfo";
const MAX_DECLARATIONS: usize = 64;

#[derive(Clone, Copy, PartialEq, Eq)]
enum ImportKind {
    Cache,
    SqliteMigrations,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RegistryKind {
    List,
    Set,
    SqliteMigrations,
}

#[derive(Clone, Copy)]
enum Decoration {
    StoreAndReplaceWithNone,
    StoreAndKeepFunction,
    CacheWrapper,
}

struct NamedRegistration {
    registry: SymbolId,
    registrar: SymbolId,
    binder: Option<SymbolId>,
    callback_name_key: bool,
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum RegistrationKey<'a> {
    Text(&'a str),
    BuiltinType(&'a str),
}

#[derive(Default)]
pub(super) struct Model {
    decorations: BTreeMap<SymbolId, Decoration>,
    named: BTreeMap<SymbolId, NamedRegistration>,
    constructors: BTreeSet<(ScopeId, [usize; 2])>,
    loops: BTreeMap<ScopeId, Vec<SymbolId>>,
}

#[derive(Default)]
struct Initializer<'a> {
    imports: BTreeMap<&'a str, ImportKind>,
    helpers: BTreeSet<ScopeId>,
    registries: BTreeMap<&'a str, (RegistryKind, Vec<SymbolId>)>,
    aliases: BTreeMap<&'a str, &'a str>,
    consumers: BTreeMap<&'a str, usize>,
    iterations: BTreeMap<ScopeId, (&'a str, usize)>,
    model: Model,
}

impl<'a> Graph<'a> {
    pub(super) fn index_callback_registries(&mut self) {
        if !self.full_phase03_sources
            || !self.terminal_proofs
            || self.files.len() > MAX_DECLARATIONS
        {
            return;
        }
        for file in 0..self.files.len() {
            if !self.scopes[file].body.iter().any(|statement| {
                matches!(&statement.kind, StatementKind::Define(definition) if !definition.decorators.is_empty())
            }) {
                continue;
            }
            if let Some(model) = self
                .callback_registry_initializer(file)
                .or_else(|| self.closed_named_registry_initializer(file))
            {
                self.callback_registries = model;
                return;
            }
        }
    }

    fn closed_named_registry_initializer(&self, file: ScopeId) -> Option<Model> {
        // The complete source executes only declarative registrations at
        // startup. Dormant functions cannot read or mutate these registries.
        let body = self.scopes[file].body;
        if self.files.len() != 1
            || self.files[file].is_package
            || body.len() > MAX_DECLARATIONS
            || !self.callback_registry_source(file)
            || self.scopes[file].names.iter().any(|(name, ids)| {
                ids.len() != 1
                    || name.starts_with("__")
                    || self.has_module_binding_write(file, name)
            })
        {
            return None;
        }
        let mut registries = BTreeMap::new();
        let mut registrars = BTreeMap::new();
        let mut keys = BTreeSet::new();
        let mut model = Model::default();
        for statement in body {
            match &statement.kind {
                StatementKind::Assign {
                    names,
                    value: Some(value),
                    annotation: None,
                } => {
                    let [name] = names.as_slice() else {
                        return None;
                    };
                    let dictionary = match &value.kind {
                        ExpressionKind::Dictionary(items) if items.is_empty() => true,
                        ExpressionKind::Sequence { items, list: true } if items.is_empty() => false,
                        _ => return None,
                    };
                    let id = *self
                        .by_location
                        .get(&(file, name.at.line, name.at.column))?;
                    registries.insert(name.text.as_str(), (id, dictionary));
                }
                StatementKind::Define(definition) => {
                    let name = &definition.name;
                    let target = *self
                        .by_location
                        .get(&(file, name.at.line, name.at.column))?;
                    if definition.kind != DefinitionKind::Function
                        || definition.is_generator
                        || !definition.defaults.is_empty()
                        || !definition.annotations.is_empty()
                    {
                        return None;
                    }
                    match definition.decorators.as_slice() {
                        [] => {
                            if let Some((registry, binder, callback_name_key)) =
                                self.named_registrar(target, definition, &registries)
                            {
                                registrars.insert(
                                    name.text.as_str(),
                                    NamedRegistration {
                                        registry,
                                        registrar: target,
                                        binder,
                                        callback_name_key,
                                    },
                                );
                            }
                        }
                        [decorator] => {
                            let (name, key) = match &decorator.kind {
                                ExpressionKind::Name(name) => (name.as_str(), None),
                                _ => {
                                    let (name, [argument]) = pos_call(decorator)? else {
                                        return None;
                                    };
                                    let key = match &argument.kind {
                                        ExpressionKind::Text(key) => RegistrationKey::Text(key),
                                        ExpressionKind::Name(key)
                                            if !self.scopes[file]
                                                .names
                                                .contains_key(key.as_str())
                                                && matches!(
                                                    key.as_str(),
                                                    "str"
                                                        | "int"
                                                        | "float"
                                                        | "bool"
                                                        | "bytes"
                                                        | "tuple"
                                                        | "list"
                                                        | "dict"
                                                        | "set"
                                                        | "type"
                                                        | "object"
                                                ) =>
                                        {
                                            RegistrationKey::BuiltinType(key)
                                        }
                                        _ => return None,
                                    };
                                    (name, Some(key))
                                }
                            };
                            let registration = registrars.get(name)?;
                            if registration.binder.is_some() != key.is_some() {
                                return None;
                            }
                            let key = key.or_else(|| {
                                registration
                                    .callback_name_key
                                    .then_some(RegistrationKey::Text(definition.name.text.as_str()))
                            });
                            if key.is_some_and(|key| !keys.insert((registration.registry, key))) {
                                return None;
                            }
                            model
                                .decorations
                                .insert(target, Decoration::StoreAndKeepFunction);
                            model
                                .named
                                .insert(target, NamedRegistration { ..*registration });
                        }
                        _ => return None,
                    }
                }
                StatementKind::Evaluate(expr) if matches!(expr.kind, ExpressionKind::Text(_)) => {}
                _ => return None,
            }
        }
        (!model.named.is_empty()).then_some(model)
    }

    fn named_registrar(
        &self,
        target: SymbolId,
        definition: &Definition,
        registries: &BTreeMap<&str, (SymbolId, bool)>,
    ) -> Option<(SymbolId, Option<SymbolId>, bool)> {
        if !definition.simple_positional_parameters {
            return None;
        }
        let [parameter] = definition.parameters.as_slice() else {
            return None;
        };
        let [first, second] = body_without_docstring(definition) else {
            return None;
        };
        let StatementKind::Return(Some(result)) = &second.kind else {
            return None;
        };
        match &first.kind {
            StatementKind::Define(binder)
                if binder.kind == DefinitionKind::Function
                    && !binder.is_generator
                    && closures::passive_definition(binder)
                    && binder.simple_positional_parameters
                    && matches!(&result.kind, ExpressionKind::Name(name) if name == &binder.name.text) =>
            {
                let [callback] = binder.parameters.as_slice() else {
                    return None;
                };
                let [write, returned] = body_without_docstring(binder) else {
                    return None;
                };
                let StatementKind::WriteDictionaryEntry {
                    mapping,
                    key,
                    value: Some(value),
                } = &write.kind
                else {
                    return None;
                };
                let ExpressionKind::Name(registry) = &mapping.kind else {
                    return None;
                };
                if registry == &parameter.text
                    || registry == &callback.text
                    || registry == &binder.name.text
                    || parameter.text == binder.name.text
                {
                    return None;
                }
                let &(registry, true) = registries.get(registry.as_str())? else {
                    return None;
                };
                if !matches!(&key.kind, ExpressionKind::Name(key) if key == &parameter.text && key != &callback.text)
                    || !matches!(&value.kind, ExpressionKind::Name(value) if value == &callback.text)
                    || !returns_parameter(returned, callback)
                {
                    return None;
                }
                let Binding::Definition(_, scope) = self.symbols[target].binding else {
                    return None;
                };
                let binder =
                    *self
                        .by_location
                        .get(&(scope, binder.name.at.line, binder.name.at.column))?;
                Some((registry, Some(binder), false))
            }
            StatementKind::WriteDictionaryEntry {
                mapping,
                key,
                value: Some(value),
            } => {
                let ExpressionKind::Name(registry) = &mapping.kind else {
                    return None;
                };
                let &(registry_binding, true) = registries.get(registry.as_str())? else {
                    return None;
                };
                (registry != &parameter.text
                    && matches!(&key.kind, ExpressionKind::Member(receiver, member)
                        if member == "__name__" && matches!(&receiver.kind, ExpressionKind::Name(name) if name == &parameter.text))
                    && matches!(&value.kind, ExpressionKind::Name(name) if name == &parameter.text)
                    && returns_parameter(second, parameter))
                .then_some((registry_binding, None, true))
            }
            StatementKind::Evaluate(Expression {
                kind:
                    ExpressionKind::Call {
                        function,
                        arguments,
                        keywords,
                    },
                ..
            }) if keywords.is_empty() => {
                let ExpressionKind::Member(receiver, method) = &function.kind else {
                    return None;
                };
                let ExpressionKind::Name(receiver) = &receiver.kind else {
                    return None;
                };
                let &(registry, false) = registries.get(receiver.as_str())? else {
                    return None;
                };
                (method == "append" && receiver != &parameter.text
                    && matches!(arguments.as_slice(), [Expression { kind: ExpressionKind::Name(name), .. }] if name == &parameter.text)
                    && returns_parameter(second, parameter))
                .then_some((registry, None, false))
            }
            _ => None,
        }
    }

    fn callback_registry_initializer(&self, file: ScopeId) -> Option<Model> {
        let project = self.discovery?;
        if self.scopes[file].body.len() > MAX_DECLARATIONS
            || !self.callback_registry_source(file)
            || self.scopes[file].names.iter().any(|(name, ids)| {
                ids.len() != 1
                    || name.starts_with("__")
                    || *name == "set"
                    || self.has_module_binding_write(file, name)
            })
        {
            return None;
        }

        let mut initializer = Initializer::default();
        for statement in self.scopes[file].body {
            match &statement.kind {
                StatementKind::Import(import) => {
                    let kind = self.callback_registry_import(import, &mut initializer.helpers)?;
                    initializer.imports.insert(&import.local.text, kind);
                }
                StatementKind::Assign {
                    names,
                    value: Some(value),
                    annotation: None,
                } => {
                    let [name] = names.as_slice() else {
                        return None;
                    };
                    initializer.assign(file, name, value)?;
                }
                StatementKind::Define(definition) => {
                    let name_at = definition.name.at;
                    let &target = self
                        .by_location
                        .get(&(file, name_at.line, name_at.column))?;
                    let Binding::Definition(_, scope) = self.symbols[target].binding else {
                        return None;
                    };
                    initializer.define(definition, target, scope)?;
                }
                StatementKind::Evaluate(expression)
                    if matches!(expression.kind, ExpressionKind::Text(_)) => {}
                _ => return None,
            }
        }

        if !initializer.model.decorations.values().any(|decoration| {
            matches!(
                decoration,
                Decoration::StoreAndReplaceWithNone | Decoration::StoreAndKeepFunction
            )
        }) {
            return None;
        }
        let mut roots = SQLITE_IMPORTS.split_ascii_whitespace();
        if !roots.all(|name| project.top_level_module_absent(name))
            || !self.files.iter().enumerate().all(|(source, facts)| {
                source == file
                    || self.scopes[source].body.is_empty() && facts.path.ends_with("/__init__.py")
                    || initializer.helpers.contains(&source)
                    || self.callback_registry_consumer(source, file, &initializer.consumers)
            })
        {
            return None;
        }

        // Consumer functions may be defined before the last registration.
        // Their calls observe the list after the whole module has initialized.
        for (scope, (registry, arity)) in initializer.iterations {
            let (RegistryKind::List, callbacks) = initializer.registries.get(registry)? else {
                return None;
            };
            if callbacks.iter().any(|&id| {
                !matches!(self.symbols[id].binding, Binding::Definition(definition, _)
                    if definition.parameters.len() == arity)
            }) {
                return None;
            }
            initializer.model.loops.insert(scope, callbacks.clone());
        }
        Some(initializer.model)
    }

    fn callback_registry_source(&self, file: ScopeId) -> bool {
        let source = &self.files[file];
        let Some(project) = self.discovery else {
            return false;
        };
        if let Some((package, module)) = source.module.rsplit_once('.') {
            project.package_source_unambiguous(package, module, Some(&source.path))
                && package
                    .match_indices('.')
                    .map(|(end, _)| &package[..end])
                    .chain([package])
                    .all(|parent| {
                        self.modules.get(parent).is_some_and(|&id| {
                            self.files[id].path.ends_with("/__init__.py")
                                && self.scopes[id].body.is_empty()
                        })
                    })
        } else {
            !super::super::wildcards::cpython_initial_module(&source.module)
                && project.root_flat_module_unambiguous(&source.path, &source.module)
        }
    }

    fn callback_registry_import(
        &self,
        import: &Import,
        helpers: &mut BTreeSet<ScopeId>,
    ) -> Option<ImportKind> {
        if import.level != 0 || import.wildcard_member {
            return None;
        }
        let imported = import.member.as_deref()?;
        match (import.module.as_str(), imported) {
            ("sqlite_utils" | "sqlite_utils.migrations", "Migrations") => {
                Some(ImportKind::SqliteMigrations)
            }
            ("functools", "cache") => Some(ImportKind::Cache),
            (module, member) => {
                let &helper = self.modules.get(module)?;
                let [
                    Statement {
                        kind: StatementKind::Import(reexport),
                        ..
                    },
                ] = self.scopes[helper].body
                else {
                    return None;
                };
                if self.callback_registry_source(helper)
                    && reexport.level == 0
                    && reexport.module == "functools"
                    && reexport.member.as_deref() == Some("cache")
                    && !reexport.wildcard_member
                    && reexport.local.text == member
                    && !self.has_module_binding_write(helper, member)
                {
                    helpers.insert(helper);
                    Some(ImportKind::Cache)
                } else {
                    None
                }
            }
        }
    }

    fn callback_registry_consumer(
        &self,
        file: ScopeId,
        provider: ScopeId,
        consumers: &BTreeMap<&str, usize>,
    ) -> bool {
        if !self.callback_registry_source(file) {
            return false;
        }
        // A consumer can import and call the completed registry's iterator.
        // Other imports, mutable operands and earlier effects are outside this proof.
        let mut imported = BTreeMap::new();
        self.scopes[file]
            .body
            .iter()
            .all(|statement| match &statement.kind {
                StatementKind::Import(import)
                    if import.level == 0
                        && !import.wildcard_member
                        && import.module == self.files[provider].module
                        && !import.local.text.starts_with("__")
                        && !self.has_module_binding_write(file, &import.local.text) =>
                {
                    import
                        .member
                        .as_deref()
                        .and_then(|member| consumers.get(member))
                        .is_some_and(|&arity| {
                            imported.insert(import.local.text.as_str(), arity).is_none()
                        })
                }
                StatementKind::Evaluate(value) => match pos_call(value) {
                    Some((name, arguments)) => imported.get(name).is_some_and(|&arity| {
                        arity == arguments.len() && arguments.iter().all(inert_literal)
                    }),
                    None => matches!(value.kind, ExpressionKind::Text(_)),
                },
                _ => false,
            })
    }

    pub(super) fn callback_registry_replacement(&self, target: SymbolId) -> Option<Value> {
        match self.callback_registries.decorations.get(&target)? {
            Decoration::StoreAndReplaceWithNone => Some(Value::None),
            Decoration::CacheWrapper => Some(Value::Unknown),
            Decoration::StoreAndKeepFunction => None,
        }
    }

    pub(super) fn apply_callback_registry_decorator(
        &mut self,
        scope: ScopeId,
        decorator: &Expression,
        target: SymbolId,
        before: Location,
    ) -> bool {
        let Some(&effect) = self.callback_registries.decorations.get(&target) else {
            return false;
        };
        if let ExpressionKind::Call { function, .. } = &decorator.kind {
            self.walk(scope, function, before);
        } else {
            self.walk(scope, decorator, before);
        }
        if !matches!(effect, Decoration::CacheWrapper) {
            self.edge(scope, target, DECLARATION, "certain");
        }
        if let Some(registration) = self.callback_registries.named.get(&target) {
            let NamedRegistration {
                registry,
                registrar,
                binder,
                ..
            } = *registration;
            self.read.insert(registry);
            self.edge(scope, registrar, DECLARATION, "certain");
            if let Some(binder) = binder {
                self.edge(scope, binder, DECLARATION, "certain");
            }
        }
        true
    }

    pub(super) fn walk_callback_registry_constructor(
        &mut self,
        scope: ScopeId,
        value: &Expression,
        at: Location,
    ) -> bool {
        if !self
            .callback_registries
            .constructors
            .contains(&(scope, position(value.at)))
        {
            return false;
        }
        let ExpressionKind::Call {
            function,
            arguments,
            ..
        } = &value.kind
        else {
            return false;
        };
        self.walk(scope, function, at);
        for argument in arguments {
            self.walk(scope, argument, at);
        }
        true
    }

    pub(super) fn walk_callback_registry_loop(
        &mut self,
        scope: ScopeId,
        target: &Name,
        registry: &Expression,
        call: &Expression,
        at: Location,
    ) {
        let Some(callbacks) = self.callback_registries.loops.get(&scope).cloned() else {
            // The frontend previously rejected these loops. A new fact
            // shape alone does not establish coverage of an opaque iterator.
            self.issue(
                self.scopes[scope].file,
                at,
                "unsupported_construct",
                "callback registry iteration requires bounded registration and consumer ordering",
            );
            return;
        };
        self.walk(scope, registry, at);
        let ExpressionKind::Call { arguments, .. } = &call.kind else {
            unreachable!("callback registry loop body is a call");
        };
        if !callbacks.is_empty() {
            // Arguments in the supported loop are inert names or scalars.
            self.read
                .insert(self.by_location[&(scope, target.at.line, target.at.column)]);
            for argument in arguments {
                self.walk(scope, argument, at);
            }
        }
        for target in callbacks {
            self.invoke(
                scope,
                Invocation::ordinary(target),
                "callback_registry_call",
                "certain",
                call.at,
            );
        }
    }
}

impl<'a> Initializer<'a> {
    fn assign(&mut self, file: ScopeId, name: &'a Name, value: &'a Expression) -> Option<()> {
        let registry = match &value.kind {
            ExpressionKind::Sequence { items, list: true } if items.is_empty() => {
                RegistryKind::List
            }
            ExpressionKind::Member(receiver, method) => {
                let receiver = self.bound_mutator(receiver, method)?;
                self.aliases.insert(&name.text, receiver);
                return Some(());
            }
            ExpressionKind::Call { .. } => {
                let (function, arguments) = pos_call(value)?;
                if function == "set" && !self.imports.contains_key(function) && arguments.is_empty()
                {
                    RegistryKind::Set
                } else if self.imports.get(function) == Some(&ImportKind::SqliteMigrations)
                    && matches!(arguments, [arg] if matches!(&arg.kind, ExpressionKind::Text(name) if !name.is_empty()))
                {
                    self.model.constructors.insert((file, position(value.at)));
                    RegistryKind::SqliteMigrations
                } else {
                    return None;
                }
            }
            _ => return None,
        };
        self.registries.insert(&name.text, (registry, Vec::new()));
        Some(())
    }

    fn define(
        &mut self,
        definition: &'a Definition,
        target: SymbolId,
        scope: ScopeId,
    ) -> Option<()> {
        if definition.kind != DefinitionKind::Function
            || definition.is_generator
            || !definition.simple_positional_parameters
            || !definition.defaults.is_empty()
            || !definition.annotations.is_empty()
        {
            return None;
        }
        let body = body_without_docstring(definition);
        match definition.decorators.as_slice() {
            [] => {
                if let [
                    Statement {
                        kind: StatementKind::CallbackRegistryLoop { registry, call, .. },
                        ..
                    },
                ] = body
                {
                    let ExpressionKind::Name(registry) = &registry.kind else {
                        return None;
                    };
                    let ExpressionKind::Call { arguments, .. } = &call.kind else {
                        return None;
                    };
                    if !arguments.iter().all(|arg| {
                        inert_literal(arg) || matches!(&arg.kind, ExpressionKind::Name(name)
                            if definition.parameters.iter().any(|parameter| &parameter.text == name))
                    }) {
                        return None;
                    }
                    self.iterations.insert(scope, (registry, arguments.len()));
                    self.consumers
                        .insert(&definition.name.text, definition.parameters.len());
                } else if !inert_callback(definition) {
                    return None;
                }
            }
            [decorator] => {
                let effect = if matches!(&decorator.kind, ExpressionKind::Name(name)
                    if self.imports.get(name.as_str()) == Some(&ImportKind::Cache))
                {
                    Decoration::CacheWrapper
                } else {
                    let registry = match &decorator.kind {
                        ExpressionKind::Name(alias) => *self.aliases.get(alias.as_str())?,
                        ExpressionKind::Member(receiver, method) => {
                            self.bound_mutator(receiver, method)?
                        }
                        ExpressionKind::Call { .. } => {
                            let (registry, arguments) = pos_call(decorator)?;
                            if !arguments.is_empty()
                                || !matches!(
                                    self.registries.get(registry),
                                    Some((RegistryKind::SqliteMigrations, _))
                                )
                            {
                                return None;
                            }
                            registry
                        }
                        _ => return None,
                    };
                    let (kind, callbacks) = self.registries.get_mut(registry)?;
                    // List iteration may invoke every callback in order. Its
                    // supported callbacks cannot themselves change the list.
                    if *kind == RegistryKind::List && !inert_callback(definition) {
                        return None;
                    }
                    callbacks.push(target);
                    match kind {
                        RegistryKind::List | RegistryKind::Set => {
                            Decoration::StoreAndReplaceWithNone
                        }
                        RegistryKind::SqliteMigrations => Decoration::StoreAndKeepFunction,
                    }
                };
                self.model.decorations.insert(target, effect);
            }
            _ => return None,
        }
        Some(())
    }

    fn bound_mutator(&self, receiver: &'a Expression, member: &str) -> Option<&'a str> {
        let ExpressionKind::Name(receiver) = &receiver.kind else {
            return None;
        };
        let (kind, _) = self.registries.get(receiver.as_str())?;
        matches!(
            (kind, member),
            (RegistryKind::List, "append") | (RegistryKind::Set, "add")
        )
        .then_some(receiver)
    }
}

fn pos_call(value: &Expression) -> Option<(&str, &[Expression])> {
    let ExpressionKind::Call {
        function,
        arguments,
        keywords,
    } = &value.kind
    else {
        return None;
    };
    let ExpressionKind::Name(name) = &function.kind else {
        return None;
    };
    keywords.is_empty().then_some((name, arguments))
}

fn inert_literal(value: &Expression) -> bool {
    matches!(
        value.kind,
        ExpressionKind::None
            | ExpressionKind::Bool(_)
            | ExpressionKind::Scalar(_)
            | ExpressionKind::Text(_)
    )
}

fn returns_parameter(statement: &Statement, parameter: &Name) -> bool {
    matches!(&statement.kind, StatementKind::Return(Some(expr))
        if matches!(&expr.kind, ExpressionKind::Name(name) if name == &parameter.text))
}

fn inert_callback(definition: &Definition) -> bool {
    match body_without_docstring(definition) {
        []
        | [
            Statement {
                kind: StatementKind::Return(None),
                ..
            },
        ] => true,
        [
            Statement {
                kind: StatementKind::Return(Some(value)),
                ..
            },
        ] => {
            inert_literal(value)
                || matches!(&value.kind, ExpressionKind::Name(name)
                if definition.parameters.iter().any(|parameter| &parameter.text == name))
        }
        _ => false,
    }
}
