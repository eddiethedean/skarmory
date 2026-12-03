//! Bounded publication of source-owned receivers to an external module list.

use super::*;

const STORE: &str = "registry_store";
pub(super) const PUBLICATION: &str = "registry_publication";
pub(super) const NAMESPACE_BINDING: &str = "registry_namespace_binding";

// CPython 3.11 imports used when loading functools.partial. Pin the
// accelerator as well as the fallback module's import roots.
const PARTIAL_IMPORT_NAMES: &str = "_collections _collections_abc _functools _operator _thread \
    abc collections functools itertools keyword operator reprlib types";

#[derive(Clone, Copy, PartialEq, Eq)]
enum ListOperation {
    Append,
    Extend,
}

struct Writer<'a> {
    target: SymbolId,
    scope: ScopeId,
    partial: Option<&'a Expression>,
    receiver: &'a Expression,
    argument: &'a Expression,
    at: Location,
    operation: ListOperation,
    explicit_export: bool,
}

struct InstalledWriter<'a> {
    writer: SymbolId,
    class: SymbolId,
    receiver: &'a Expression,
    store_at: Location,
    call_at: Location,
}

impl<'a> Graph<'a> {
    pub(super) fn record_stdlib_module_publication(
        &mut self,
        scope: ScopeId,
        statement: &Statement,
    ) -> bool {
        let StatementKind::WriteAttribute {
            receiver,
            member,
            value: Some(value),
        } = &statement.kind
        else {
            return false;
        };
        let access = (scope, statement.at);
        if !self.full_phase03_sources
            || member.starts_with('_')
            || !self.discovery.is_some_and(|project| {
                ["json", "_json", "re", "enum", "codecs"]
                    .iter()
                    .all(|module| project.top_level_module_absent(module))
            })
            || self.imported_module_write("json", access).is_some()
            || self
                .module_member_write("json", "__class__", access)
                .is_some()
            || !matches!(self.identity_with_dormant_declarations(scope, receiver, statement.at, 0),
                Value::Provider(provider) if provider == "json")
        {
            return false;
        }
        let Some(class) = self.plain_provider_constructor(scope, value, statement.at) else {
            return false;
        };
        if !self.plain_default_provider(class, access, &BTreeSet::new()) {
            return false;
        }
        self.uncertain(
            scope,
            statement.at,
            "a receiver stored on an imported module can escape through that module",
        );
        self.namespace_exports
            .entry(scope)
            .or_default()
            .push(Export {
                scope,
                at: statement.at,
                kind: PUBLICATION,
                value: Value::Instance(class),
            });
        true
    }

    fn source_registry_writer(&self, target: SymbolId) -> Option<Writer<'a>> {
        let symbol = &self.symbols[target];
        let Binding::Definition(definition, scope) = symbol.binding else {
            return None;
        };
        let file = self.scopes[scope].file;
        if !self.full_phase03_sources
            || !self.terminal_proofs
            || self.files.len() != 2
            || symbol.scope != file
            || !field_dispatch::plain_method(definition, 1)
            || !definition.annotations.is_empty()
        {
            return None;
        }
        let [
            Statement {
                kind:
                    StatementKind::Assign {
                        names,
                        value:
                            Some(Expression {
                                kind: ExpressionKind::Sequence { items, list: true },
                                ..
                            }),
                        annotation: None,
                    },
                ..
            },
            declarations @ ..,
        ] = self.scopes[file].body
        else {
            return None;
        };
        let [storage] = names.as_slice() else {
            return None;
        };
        if !items.is_empty()
            || storage.text.starts_with('_')
            || storage.text == definition.parameters[0].text
            || !declarations.iter().enumerate().all(|(index, statement)| {
                matches!(&statement.kind, StatementKind::Define(other)
                    if std::ptr::eq(other, definition) || passive_registry_helper(other))
                    || index + 1 == declarations.len()
                        && super::super::wildcards::literal_export_names(statement)
                            .is_some_and(|names| names == [definition.name.text.as_str()])
            })
            || self.has_module_binding_write(file, &storage.text)
        {
            return None;
        }
        let [
            Statement {
                kind:
                    StatementKind::Evaluate(Expression {
                        kind:
                            ExpressionKind::Call {
                                function,
                                arguments,
                                keywords,
                            },
                        ..
                    }),
                at,
            },
        ] = body_without_docstring(definition)
        else {
            return None;
        };
        let (ExpressionKind::Member(receiver, method), [argument]) =
            (&function.kind, arguments.as_slice())
        else {
            return None;
        };
        let operation = match method.as_str() {
            "append" => ListOperation::Append,
            "extend" => ListOperation::Extend,
            _ => return None,
        };
        if !keywords.is_empty()
            || !matches!(&receiver.kind, ExpressionKind::Name(name) if name == &storage.text)
            || !matches!(&argument.kind, ExpressionKind::Name(name) if name == &definition.parameters[0].text)
            || !self.scopes[file]
                .names
                .get(storage.text.as_str())
                .is_some_and(|ids| ids.len() == 1)
        {
            return None;
        }
        Some(Writer {
            target,
            scope,
            partial: None,
            receiver,
            argument,
            at: *at,
            operation,
            explicit_export: declarations.last().is_some_and(|statement| {
                super::super::wildcards::literal_export_names(statement).is_some()
            }),
        })
    }

    pub(super) fn defer_source_registry_writer(&mut self, scope: ScopeId) -> bool {
        let Some(writer) = self.scopes[scope].owner.and_then(|owner| {
            self.source_registry_writer(owner)
                .or_else(|| self.source_registry_descriptor(owner))
        }) else {
            return false;
        };
        if let Some(partial) = writer.partial {
            self.walk(scope, partial, writer.at);
        }
        self.walk(scope, writer.receiver, writer.at);
        self.walk(scope, writer.argument, writer.at);
        self.source_registry_writers
            .insert(writer.target, (writer.scope, writer.at));
        true
    }

    pub(super) fn walk_source_registry_call(
        &mut self,
        function: &Expression,
        call: CallArguments<'_>,
    ) -> bool {
        let scope = call.scope;
        if !call.keywords.is_empty() {
            return false;
        }
        if scope != self.scopes[scope].file {
            return self.walk_nested_registry_call(function, call);
        }
        if matches!(function.kind, ExpressionKind::Member(..))
            && call.positional.is_empty()
            && let Some(installed) = self.terminal_registry_member(scope)
            && position(installed.call_at) == position(call.at)
        {
            self.walk(scope, installed.receiver, call.before);
            self.record_registry_publication(
                scope,
                installed.writer,
                call.at,
                Value::Instance(installed.class),
            );
            return true;
        }
        let [argument] = call.positional else {
            return false;
        };
        if !matches!(function.kind, ExpressionKind::Name(_)) {
            return false;
        }
        let Some(writer) = self.imported_registry_writer(scope, function, call.before) else {
            return false;
        };
        if !self.closed_registry_caller(&writer, call) {
            return false;
        }
        let Some(value) = self.registry_argument(argument, writer.operation, call) else {
            return false;
        };
        self.walk_expression(scope, function, call.before, true);
        self.record_registry_publication(scope, writer.target, call.at, value);
        true
    }

    fn walk_nested_registry_call(
        &mut self,
        function: &Expression,
        call: CallArguments<'_>,
    ) -> bool {
        let [argument] = call.positional else {
            return false;
        };
        let scope = call.scope;
        let Some(method) = self.scopes[scope].owner else {
            return false;
        };
        let file = self.scopes[scope].file;
        let Some(class) = self.scopes[self.symbols[method].scope].owner else {
            return false;
        };
        let Binding::Definition(definition, _) = self.symbols[method].binding else {
            return false;
        };
        if self.symbols[class].scope != file
            || !matches!(function.kind, ExpressionKind::Name(_))
            || !field_dispatch::plain_method(definition, 1)
            || !matches!(&argument.kind, ExpressionKind::Name(name) if *name == definition.parameters[0].text)
            || !matches!(body_without_docstring(definition), [Statement { kind: StatementKind::Evaluate(value), .. }]
                if position(value.at) == position(call.at))
        {
            return false;
        }
        let Some(writer) = self.imported_registry_writer(scope, function, call.before) else {
            return false;
        };
        if writer.operation != ListOperation::Append {
            return false;
        }
        let Some(sites) = self.closed_registry_method_calls(file, &writer, method) else {
            return false;
        };
        self.walk_expression(scope, function, call.before, true);
        self.walk(scope, argument, call.before);
        self.record_registry_publication(scope, writer.target, call.at, Value::Instance(class));
        for (caller, target) in sites {
            let kind = if caller == file {
                "top_level_execution"
            } else {
                "reachable_from_root"
            };
            self.edge(caller, target, kind, "certain");
        }
        true
    }

    // A bounded initializer can invoke plain methods on fresh local objects
    // directly, or through a plain no-argument source helper. The only effect
    // in this initializer is the checked list publication. In particular a
    // computed receiver, an indirect caller or an earlier failure cannot give
    // the registry or a later invocation definite execution evidence.
    fn closed_registry_method_calls(
        &mut self,
        file: ScopeId,
        writer: &Writer<'_>,
        publication: SymbolId,
    ) -> Option<Vec<(ScopeId, SymbolId)>> {
        let provider = self.scopes[writer.scope].file;
        if !self.closed_registry_files(file, provider)
            || self.scopes[file].names.values().any(|ids| ids.len() != 1)
        {
            return None;
        }
        let mut sites = Vec::new();
        let mut imported = false;
        for statement in self.scopes[file].body {
            match &statement.kind {
                StatementKind::Import(import)
                    if import.level == 0
                        && import.module == self.files[provider].module
                        && !import.local.text.starts_with("__")
                        && import.member.as_deref()
                            == Some(self.symbols[writer.target].name.text.as_str()) =>
                {
                    imported = true;
                }
                StatementKind::Define(definition)
                    if passive_registry_class(definition)
                        || !definition.name.text.starts_with("__")
                            && field_dispatch::plain_method(definition, 0)
                            && definition.annotations.is_empty() => {}
                StatementKind::Evaluate(value) if imported => {
                    if let Some(target) =
                        self.registry_fresh_method(file, value, statement.at, publication)
                    {
                        sites.push((file, target));
                    } else {
                        let function = empty_registry_call(value)?;
                        let ExpressionKind::Name(name) = &function.kind else {
                            return None;
                        };
                        let helper = self.local(file, name, statement.at)?;
                        let Binding::Definition(helper, helper_scope) =
                            self.symbols[helper].binding
                        else {
                            return None;
                        };
                        if !field_dispatch::plain_method(helper, 0)
                            || !helper.annotations.is_empty()
                        {
                            return None;
                        }
                        let [
                            Statement {
                                kind: StatementKind::Evaluate(value),
                                at,
                            },
                        ] = body_without_docstring(helper)
                        else {
                            return None;
                        };
                        let target =
                            self.registry_fresh_method(helper_scope, value, *at, publication)?;
                        sites.push((helper_scope, target));
                    }
                }
                _ => return None,
            }
        }
        sites
            .iter()
            .any(|&(_, target)| target == publication)
            .then_some(sites)
    }

    fn registry_fresh_method(
        &mut self,
        scope: ScopeId,
        value: &Expression,
        at: Location,
        publication: SymbolId,
    ) -> Option<SymbolId> {
        let function = empty_registry_call(value)?;
        let ExpressionKind::Member(receiver, name) = &function.kind else {
            return None;
        };
        let class = self.plain_provider_constructor(scope, receiver, at)?;
        let Binding::Definition(definition, body) = self.symbols[class].binding else {
            return None;
        };
        if self.symbols[class].scope != self.scopes[scope].file
            || !passive_registry_class(definition)
        {
            return None;
        }
        let target = self.local(body, name, END)?;
        let Binding::Definition(method, _) = self.symbols[target].binding else {
            return None;
        };
        (field_dispatch::plain_method(method, 1)
            && (target == publication || registry_inert_method(method)))
        .then_some(target)
    }

    fn imported_registry_writer(
        &mut self,
        scope: ScopeId,
        expression: &Expression,
        at: Location,
    ) -> Option<Writer<'a>> {
        let Value::Callable(invocation) = self.probe_identity(scope, expression, at) else {
            return None;
        };
        if invocation.verified
            || invocation.implicit_descriptor_receiver
            || !matches!(invocation.receiver, Receiver::Ordinary)
        {
            return None;
        }
        self.source_registry_writer(invocation.target)
    }

    fn record_registry_publication(
        &mut self,
        scope: ScopeId,
        writer: SymbolId,
        at: Location,
        value: Value,
    ) {
        self.record_registry_store(scope, writer, at);
        self.uncertain(
            scope,
            at,
            "a receiver published to a module registry can be used by an external consumer",
        );
        self.namespace_exports
            .entry(scope)
            .or_default()
            .push(Export {
                scope,
                at,
                kind: PUBLICATION,
                value,
            });
    }

    pub(super) fn record_registry_store(&mut self, scope: ScopeId, writer: SymbolId, at: Location) {
        self.direct.insert(writer);
        self.invoke(scope, Invocation::ordinary(writer), STORE, "certain", at);
    }

    pub(super) fn namespace_registry_writer(
        &self,
        scope: ScopeId,
        import: &Import,
    ) -> Option<SymbolId> {
        let project = self.discovery?;
        if !self.full_phase03_sources
            || import.level != 0
            || import.wildcard_member
            || import.local.text.starts_with("__")
            || !self.files.iter().all(|file| {
                !super::super::wildcards::cpython_initial_module(&file.module)
                    && project.root_flat_module_unambiguous(&file.path, &file.module)
            })
        {
            return None;
        }
        let &provider = self.modules.get(import.module.as_str())?;
        if provider == scope {
            return None;
        }
        let target = self.local(provider, import.member.as_deref()?, END)?;
        let writer = self.source_registry_writer(target)?;
        (writer.operation == ListOperation::Append).then_some(target)
    }

    fn closed_registry_caller(&mut self, writer: &Writer<'_>, call: CallArguments<'_>) -> bool {
        let scope = call.scope;
        let [prefix @ .., last] = self.scopes[scope].body else {
            return false;
        };
        position(last.at) == position(call.before)
            && matches!(&last.kind, StatementKind::Evaluate(value)
                if position(value.at) == position(call.at))
            && self.closed_registry_prefix(scope, writer, prefix, false)
    }

    fn closed_registry_prefix(
        &mut self,
        scope: ScopeId,
        writer: &Writer<'_>,
        prefix: &[Statement],
        class_aliases: bool,
    ) -> bool {
        let provider = self.scopes[writer.scope].file;
        if !self.closed_registry_files(scope, provider) {
            return false;
        }
        prefix.iter().all(|statement| match &statement.kind {
                StatementKind::Import(import) => import.level == 0
                    && !import.wildcard_member
                    && !import.local.text.starts_with("__")
                    && import.module == self.files[provider].module
                    && import.member.as_deref().is_some_and(|name| {
                        self.local(provider, name, END).is_some_and(|id| matches!(self.symbols[id].binding, Binding::Definition(..)))
                    }),
                StatementKind::Define(class) => passive_registry_class(class),
                StatementKind::Assign { names, value: Some(value), annotation: None } => {
                    matches!(names.as_slice(), [name]
                        if !name.text.starts_with("__")
                            && self.scopes[scope].names.get(name.text.as_str()).is_some_and(|ids| ids.len() == 1))
                        && (self.plain_provider_constructor(scope, value, statement.at).is_some()
                            || class_aliases && matches!(value.kind, ExpressionKind::Name(_))
                                && matches!(self.probe_identity(scope, value, statement.at), Value::Callable(invocation)
                                    if !invocation.verified && self.symbols[invocation.target].scope == scope
                                        && self.is_class(invocation.target)))
                }
                _ => false,
            })
    }

    fn closed_registry_files(&self, scope: ScopeId, provider: ScopeId) -> bool {
        let Some(project) = self.discovery else {
            return false;
        };
        provider != scope
            && self.files.iter().all(|file| {
                !super::super::wildcards::cpython_initial_module(&file.module)
                    && project.root_flat_module_unambiguous(&file.path, &file.module)
            })
    }

    pub(super) fn source_registry_member_store(
        &mut self,
        scope: ScopeId,
        statement: &Statement,
    ) -> bool {
        self.terminal_registry_member(scope)
            .is_some_and(|installed| position(installed.store_at) == position(statement.at))
    }

    fn terminal_registry_member(&mut self, scope: ScopeId) -> Option<InstalledWriter<'a>> {
        if !self.terminal_proofs || self.files.len() != 2 || scope != self.scopes[scope].file {
            return None;
        }
        let [prefix @ .., store, last] = self.scopes[scope].body else {
            return None;
        };
        let StatementKind::WriteAttribute {
            receiver: alias,
            member,
            value: Some(callback),
        } = &store.kind
        else {
            return None;
        };
        let StatementKind::Evaluate(call) = &last.kind else {
            return None;
        };
        let ExpressionKind::Call {
            function,
            arguments,
            keywords,
        } = &call.kind
        else {
            return None;
        };
        let ExpressionKind::Member(receiver, called) = &function.kind else {
            return None;
        };
        if member != called
            || member.starts_with("__")
            || !arguments.is_empty()
            || !keywords.is_empty()
            || !matches!(alias.kind, ExpressionKind::Name(_))
        {
            return None;
        }
        let writer = match callback.kind {
            ExpressionKind::Name(_) => self.imported_registry_writer(scope, callback, store.at)?,
            ExpressionKind::Call { .. } => {
                let descriptor = self.plain_provider_constructor(scope, callback, store.at)?;
                let Binding::Definition(_, body) = self.symbols[descriptor].binding else {
                    return None;
                };
                let getter = self.local(body, "__get__", END)?;
                self.source_registry_descriptor(getter)?
            }
            _ => return None,
        };
        let class = self.plain_provider_constructor(scope, receiver, last.at)?;
        let symbol = &self.symbols[class];
        let Binding::Definition(definition, class_scope) = symbol.binding else {
            return None;
        };
        // A passive root class has no inherited descriptors or custom slot
        // handling. The only class mutation adds this previously empty slot.
        if symbol.scope != scope
            || !passive_registry_class(definition)
            || self.scopes[class_scope].names.contains_key(member.as_str())
            || !matches!(self.probe_identity(scope, alias, store.at), Value::Callable(invocation)
                if !invocation.verified && invocation.target == class)
            || writer.operation != ListOperation::Append
            || !self.closed_registry_prefix(scope, &writer, prefix, true)
        {
            return None;
        }
        Some(InstalledWriter {
            writer: writer.target,
            class,
            receiver,
            store_at: store.at,
            call_at: call.at,
        })
    }

    fn source_registry_descriptor(&self, target: SymbolId) -> Option<Writer<'a>> {
        let symbol = &self.symbols[target];
        let Binding::Definition(getter, scope) = symbol.binding else {
            return None;
        };
        if !self.full_phase03_sources
            || !self.terminal_proofs
            || self.files.len() != 2
            || getter.name.text != "__get__"
            || !field_dispatch::plain_method(getter, 3)
            || !getter.annotations.is_empty()
        {
            return None;
        }
        let file = self.scopes[scope].file;
        let [
            Statement {
                kind:
                    StatementKind::Assign {
                        names,
                        value:
                            Some(Expression {
                                kind: ExpressionKind::Sequence { items, list: true },
                                ..
                            }),
                        annotation: None,
                    },
                ..
            },
            Statement {
                kind: StatementKind::Import(import),
                ..
            },
            Statement {
                kind: StatementKind::Define(descriptor),
                ..
            },
        ] = self.scopes[file].body
        else {
            return None;
        };
        let [storage] = names.as_slice() else {
            return None;
        };
        if !items.is_empty()
            || storage.text.starts_with('_')
            || import.level != 0
            || import.module != "functools"
            || import.member.as_deref() != Some("partial")
            || import.wildcard_member
            || import.local.text.starts_with("__")
            || descriptor.kind != DefinitionKind::Class
            || descriptor.name.text.starts_with("__")
            || !descriptor.decorators.is_empty()
            || !descriptor.bases.is_empty()
            || descriptor.has_class_keywords()
            || !matches!(body_without_docstring(descriptor), [Statement { kind: StatementKind::Define(method), .. }]
                if std::ptr::eq(method, getter))
            || [storage, &import.local, &descriptor.name]
                .iter()
                .any(|name| {
                    !self.scopes[file]
                        .names
                        .get(name.text.as_str())
                        .is_some_and(|ids| ids.len() == 1)
                        || getter
                            .parameters
                            .iter()
                            .any(|parameter| parameter.text == name.text)
                })
            || !self.discovery.is_some_and(|project| {
                PARTIAL_IMPORT_NAMES
                    .split_ascii_whitespace()
                    .all(|name| project.top_level_module_absent(name))
            })
        {
            return None;
        }
        let [
            Statement {
                kind:
                    StatementKind::Return(Some(Expression {
                        kind:
                            ExpressionKind::Call {
                                function,
                                arguments,
                                keywords,
                            },
                        ..
                    })),
                at,
            },
        ] = body_without_docstring(getter)
        else {
            return None;
        };
        let [destination, argument] = arguments.as_slice() else {
            return None;
        };
        let ExpressionKind::Member(receiver, member) = &destination.kind else {
            return None;
        };
        // Descriptor binding supplies the fresh receiver as the second
        // parameter. partial immediately captures that instance and the
        // bound builtin list method. The terminal zero-argument call then
        // uses those exact objects, with no further lookup of either name.
        if !keywords.is_empty()
            || member != "append"
            || !matches!(&function.kind, ExpressionKind::Name(name) if *name == import.local.text)
            || !matches!(&receiver.kind, ExpressionKind::Name(name) if *name == storage.text)
            || !matches!(&argument.kind, ExpressionKind::Name(name) if *name == getter.parameters[1].text)
        {
            return None;
        }
        Some(Writer {
            target,
            scope,
            partial: Some(function),
            receiver,
            argument,
            at: *at,
            operation: ListOperation::Append,
            explicit_export: false,
        })
    }

    fn registry_argument(
        &mut self,
        argument: &Expression,
        operation: ListOperation,
        call: CallArguments<'_>,
    ) -> Option<Value> {
        let access = (call.scope, call.before);
        if let ExpressionKind::Comprehension {
            form,
            iterators,
            elements,
        } = &argument.kind
        {
            let [iterator] = iterators.as_slice() else {
                return None;
            };
            let [element] = elements.as_slice() else {
                return None;
            };
            if !matches!(
                (form, operation),
                (ComprehensionForm::List, ListOperation::Append)
                    | (ComprehensionForm::Generator, ListOperation::Extend)
            ) || !iterator.filters.is_empty()
                || !matches!(&iterator.iterable.kind,
                    ExpressionKind::Sequence { items, .. }
                        if matches!(items.as_slice(), [item] if closures::inert_default(item)))
            {
                return None;
            }
            // The only iteration constructs one fresh receiver. The writer
            // either retains the eager list or consumes the generator itself.
            let class = self.plain_provider_constructor(call.scope, element, call.before)?;
            if !self.registry_receiver_class(class, access) {
                return None;
            }
            self.walk(call.scope, &iterator.iterable, call.before);
            self.walk(call.scope, element, call.before);
            return Some(Value::Sequence(vec![Value::Instance(class)]));
        }
        if operation != ListOperation::Append {
            return None;
        }
        if let ExpressionKind::Member(receiver, name) = &argument.kind
            && name == "__class__"
            && let Value::Instance(class) = self.probe_identity(call.scope, receiver, call.before)
            && self.registry_receiver_class(class, access)
            && !self.source_instance_member_may_change(class, "__class__", access)
        {
            self.walk(call.scope, receiver, call.before);
            return Some(Value::Callable(Invocation::ordinary(class)));
        }
        if let ExpressionKind::Boolean { and: false, values } = &argument.kind
            && let [primary, fallback] = values.as_slice()
            && matches!(fallback.kind, ExpressionKind::None)
            && let Value::Instance(class) = self.probe_identity(call.scope, primary, call.before)
            && self.registry_receiver_class(class, access)
            && ["__bool__", "__len__"]
                .into_iter()
                .all(|name| self.class_member_at(class, name, 0, Some(access)).is_none())
        {
            self.walk(call.scope, primary, call.before);
            return Some(Value::Instance(class));
        }
        let value = self.probe_identity(call.scope, argument, call.before);
        if !self.bounded_registry_value(&value, access) {
            return None;
        }
        self.walk(call.scope, argument, call.before);
        Some(value)
    }

    fn bounded_registry_value(&mut self, value: &Value, access: (ScopeId, Location)) -> bool {
        match value {
            Value::Instance(class) => self.registry_receiver_class(*class, access),
            Value::Callable(invocation) if !invocation.verified => match invocation.receiver {
                Receiver::Ordinary if self.is_class(invocation.target) => {
                    self.registry_receiver_class(invocation.target, access)
                }
                Receiver::Bound(class) => self.registry_receiver_class(class, access),
                _ => false,
            },
            Value::Alternatives(values) => values
                .iter()
                .all(|value| self.bounded_registry_value(value, access)),
            Value::None => true,
            _ => false,
        }
    }

    fn registry_receiver_class(&mut self, class: SymbolId, access: (ScopeId, Location)) -> bool {
        self.symbols[class].scope == access.0
            && self.plain_default_provider(class, access, &BTreeSet::new())
            && !self.source_class_lineage_may_change(class, access)
    }

    pub(super) fn report_unproved_registry_writers(&mut self, reach: &Reachability) {
        for (target, (scope, at)) in std::mem::take(&mut self.source_registry_writers) {
            // Declaring a pure append function in __all__ cannot introduce
            // a second source call or run methods on its argument. Unknown
            // actual source calls and missing bounded stores still abstain.
            let exported_append = self.source_registry_writer(target).is_some_and(|writer| {
                writer.explicit_export && writer.operation == ListOperation::Append
            });
            if reach.scopes.contains(&scope)
                && (!reach.has_evidence(target, STORE)
                    || reach
                        .evidence
                        .range((target, "", "")..)
                        .take_while(|&&(id, _, _)| id == target)
                        .any(|&(_, kind, _)| {
                            kind != STORE && !(exported_append && kind == "public_export")
                        }))
            {
                self.scope_issue(
                    scope,
                    at,
                    "unresolved_call",
                    "module list publication requires a bounded caller and value",
                );
            }
        }
    }
}

fn empty_registry_call(value: &Expression) -> Option<&Expression> {
    let ExpressionKind::Call {
        function,
        arguments,
        keywords,
    } = &value.kind
    else {
        return None;
    };
    (arguments.is_empty() && keywords.is_empty()).then_some(function)
}

fn registry_inert_method(method: &Definition) -> bool {
    matches!(body_without_docstring(method), [Statement { kind: StatementKind::Return(value), .. }]
        if value.as_ref().is_none_or(|value| matches!(value.kind,
            ExpressionKind::None | ExpressionKind::Bool(_) | ExpressionKind::Scalar(_) | ExpressionKind::Text(_))))
}

fn passive_registry_class(class: &Definition) -> bool {
    class.kind == DefinitionKind::Class
        && !class.name.text.starts_with("__")
        && class.decorators.is_empty()
        && class.bases.is_empty()
        && !class.has_class_keywords()
        && body_without_docstring(class).iter().all(|statement| {
            matches!(&statement.kind, StatementKind::Define(method)
                if method.kind == DefinitionKind::Function
                    && !method.name.text.starts_with("__")
                    && closures::passive_definition(method))
        })
}

fn passive_registry_helper(definition: &Definition) -> bool {
    definition.kind == DefinitionKind::Function
        && !definition.name.text.starts_with("__")
        && field_dispatch::plain_method(definition, 0)
        && definition.annotations.is_empty()
        && matches!(body_without_docstring(definition),
            [Statement {kind: StatementKind::Return(Some(value)), ..}]
                if matches!(&value.kind, ExpressionKind::Name(name) if name == "__debug__"))
}
