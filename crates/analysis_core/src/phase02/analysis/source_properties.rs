//! Source-owned properties and descriptors used in immediate method calls.

use super::*;

#[cfg(test)]
#[derive(Default, serde::Serialize)]
pub(super) struct PropertyProofAudit {
    pub(super) admitted: bool,
    pub(super) mutations: BTreeSet<String>,
}

#[cfg(test)]
thread_local! {
    pub(super) static PROPERTY_PROOF_AUDIT: std::cell::RefCell<Option<PropertyProofAudit>> = const { std::cell::RefCell::new(None) };
}

pub(super) struct SourcePropertyInvocation {
    caller: ScopeId,
    at: Location,
    getter: Invocation,
    method: Invocation,
    classes: [SymbolId; 2],
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum PropertyNamespace {
    FunctionLocals,
    ModuleGlobals,
}

impl<'a> Graph<'a> {
    pub(super) fn property_namespace_store(
        &mut self,
        scope: ScopeId,
        statement: &Statement,
    ) -> Option<PropertyNamespace> {
        let StatementKind::WriteModuleEntry {
            mapping,
            module,
            value: Some(value),
        } = &statement.kind
        else {
            return None;
        };
        if module != "property"
            || !matches!(
                value.kind,
                ExpressionKind::ConstantLambda | ExpressionKind::NullaryConstantLambda
            )
            || !self.scopes[scope].owner.is_some_and(|owner| {
                matches!(self.symbols[owner].binding, Binding::Definition(definition, _)
                    if definition.kind == DefinitionKind::Function)
            })
        {
            return None;
        }
        let ExpressionKind::Name(name) = &mapping.kind else {
            return None;
        };
        let [prefix @ .., declaration, write, ret] = self.scopes[scope].body else {
            return None;
        };
        if prefix.len() > 1
            || !std::ptr::eq(write, statement)
            || !matches!(
                self.lexical_binding(scope, module, ret.at, true),
                LexicalBinding::Missing
            )
            || !matches!(&ret.kind, StatementKind::Return(Some(Expression {
                kind: ExpressionKind::Call { function, arguments, keywords }, ..
            })) if keywords.is_empty()
                && matches!(arguments.as_slice(), [Expression { kind: ExpressionKind::None, .. }])
                && matches!(&function.kind, ExpressionKind::Name(callee) if callee == module))
        {
            return None;
        }
        let StatementKind::Assign {
            names,
            value:
                Some(Expression {
                    kind:
                        ExpressionKind::Call {
                            function,
                            arguments,
                            keywords,
                        },
                    ..
                }),
            annotation: None,
        } = &declaration.kind
        else {
            return None;
        };
        if !matches!(names.as_slice(), [binding] if &binding.text == name)
            || !arguments.is_empty() || !keywords.is_empty()
            || !prefix.iter().all(|alias| matches!(&alias.kind, StatementKind::Assign {
                names, value: Some(Expression { kind: ExpressionKind::Name(_), .. }), annotation: None
            } if matches!(names.as_slice(), [binding]
                if matches!(&function.kind, ExpressionKind::Name(name) if name == &binding.text))))
        {
            return None;
        }
        let Value::Provider(provider) = self.probe_identity(scope, function, declaration.at) else {
            return None;
        };
        let member = provider.strip_prefix("builtins.")?;
        if self
            .module_member_write("builtins", member, (scope, declaration.at))
            .is_some()
        {
            return None;
        }
        match member {
            "locals" | "vars" => Some(PropertyNamespace::FunctionLocals),
            "globals" => Some(PropertyNamespace::ModuleGlobals),
            _ => None,
        }
    }

    pub(super) fn inert_builtin_property_replacement(
        &mut self,
        scope: ScopeId,
        statement: &Statement,
    ) -> bool {
        matches!(&statement.kind, StatementKind::WriteAttribute { receiver, member, value: Some(value) }
            if member == "property"
                && matches!(value.kind, ExpressionKind::ConstantLambda | ExpressionKind::NullaryConstantLambda)
                && matches!(self.probe_identity(scope, receiver, statement.at), Value::Provider(provider)
                    if provider == "builtins"))
    }

    pub(super) fn property_descriptor_slot(&mut self, owner: SymbolId, name: &str) -> bool {
        let Binding::Definition(class, body) = self.symbols[owner].binding else {
            return false;
        };
        let Some(binding) = self.local(body, name, END) else {
            return false;
        };
        let Binding::Variable(Some(value), at) = self.symbols[binding].binding else {
            return false;
        };
        !name.starts_with("__")
            && class.bases.is_empty()
            && class.decorators.is_empty()
            && !class.has_class_keywords()
            && !self.binding_depends_on_branch(binding, END)
            && self.property_initializer(body, value, at).is_some()
    }

    pub(super) fn declare_property_method(
        &mut self,
        scope: ScopeId,
        decorator: &Expression,
        target: SymbolId,
        before: Location,
    ) -> bool {
        let Some(owner) = self.scopes[scope].owner else {
            return false;
        };
        let Binding::Definition(class, _) = self.symbols[owner].binding else {
            return false;
        };
        let Binding::Definition(method, _) = self.symbols[target].binding else {
            return false;
        };
        if class.kind != DefinitionKind::Class
            || !class.bases.is_empty()
            || !class.decorators.is_empty()
            || class.has_class_keywords()
            || method.decorators.len() != 1
            || !method.annotations.is_empty()
            || self.source_class_may_change(owner, (self.scopes[scope].file, END))
        {
            return false;
        }
        let access = (scope, before);
        let declared = if field_dispatch::method_parameters(method, 1) {
            match self.probe_identity(scope, decorator, before) {
                Value::Provider(provider)
                    if provider == "builtins.property"
                        && self
                            .module_member_write("builtins", "property", access)
                            .is_none()
                        && !self.has_module_binding_write(self.scopes[scope].file, "property") =>
                {
                    self.walk(scope, decorator, before);
                    Some("property_getter_declaration")
                }
                Value::Provider(provider)
                    if provider == "functools.cached_property"
                        && self.native_class_provider_available("functools")
                        && self.imported_module_write("functools", access).is_none()
                        && self
                            .module_member_write("functools", "cached_property", access)
                            .is_none() =>
                {
                    self.walk(scope, decorator, before);
                    Some("cached_property_declaration")
                }
                _ => None,
            }
        } else if field_dispatch::method_parameters(method, 2)
            && let ExpressionKind::Member(receiver, attribute) = &decorator.kind
            && attribute == "setter"
            && matches!(&receiver.kind, ExpressionKind::Name(name) if name == &method.name.text)
            && let Some(getter) = self.local(scope, &method.name.text, before)
            && self.declaration_contracts.get(&getter) == Some(&"property_getter_declaration")
            && !self.binding_depends_on_branch(getter, before)
        {
            self.walk(scope, receiver, before);
            Some("property_setter_declaration")
        } else {
            None
        };
        let Some(contract) = declared else {
            return false;
        };
        self.declaration_contracts.insert(target, contract);
        self.edge(
            scope,
            target,
            frameworks::CLASS_ATTRIBUTE_DECLARATION,
            "certain",
        );
        true
    }

    pub(super) fn index_property_declarations(&mut self) {
        if !self.full_phase03_sources {
            return;
        }
        let has_classes = (0..self.symbols.len()).any(|id| self.is_class(id));
        #[cfg(test)]
        PROPERTY_PROOF_AUDIT.with_borrow_mut(|audit| {
            if let Some(audit) = audit {
                audit.admitted = has_classes;
                audit.mutations = self.property_mutation_audit();
            }
        });
        if !has_classes {
            return;
        }
        for id in 0..self.symbols.len() {
            let symbol = &self.symbols[id];
            let Binding::Variable(Some(value), at) = symbol.binding else {
                continue;
            };
            let scope = symbol.scope;
            let Some(owner) = self.scopes[scope].owner else {
                continue;
            };
            let Binding::Definition(class, _) = self.symbols[owner].binding else {
                continue;
            };
            if class.kind != DefinitionKind::Class
                || !class.bases.is_empty()
                || class.has_class_keywords()
                || !class.decorators.is_empty()
                || self.binding_depends_on_branch(id, END)
                || self.local(scope, &symbol.name.text, END) != Some(id)
                || self
                    .class_discovery_write(owner, &symbol.name.text, self.scopes[scope].file)
                    .is_some()
                || self.source_class_may_change(owner, (self.scopes[scope].file, END))
            {
                continue;
            }
            if let Some(getter) = self.property_initializer(scope, value, at) {
                self.declaration_contracts.insert(id, "property_descriptor");
                self.assigned_property_getters.insert(id, getter);
            }
        }
    }

    fn property_initializer(
        &mut self,
        scope: ScopeId,
        value: &'a Expression,
        at: Location,
    ) -> Option<Option<Invocation>> {
        let ExpressionKind::Call {
            function,
            arguments,
            keywords,
        } = &value.kind
        else {
            return None;
        };
        if !keywords.is_empty() {
            return None;
        }
        match self.probe_identity(scope, function, at) {
            Value::Provider(provider) if provider == "builtins.property" => {
                self.property_getter(scope, at, arguments)
            }
            Value::Callable(call)
                if !call.verified && matches!(call.receiver, Receiver::Ordinary) =>
            {
                if self.source_function_may_change(call.target, (scope, at)) {
                    return None;
                }
                let Binding::Definition(factory, body) = self.symbols[call.target].binding else {
                    return None;
                };
                if !(factory.required_positional_parameter_count
                    ..=factory.positional_parameter_count)
                    .contains(&arguments.len())
                {
                    return None;
                }
                self.returned_property(
                    factory,
                    body,
                    Some(CallArguments {
                        scope,
                        before: at,
                        at: value.at,
                        positional: arguments,
                        keywords,
                    }),
                )
            }
            _ => None,
        }
    }

    pub(super) fn property_factory_slot(&mut self, file: ScopeId, name: &str) -> bool {
        let Some(binding) = self.local(file, name, END) else {
            return false;
        };
        if self.binding_depends_on_branch(binding, END) {
            return false;
        }
        self.property_factory_definition(binding)
    }

    pub(super) fn property_factory_definition(&mut self, binding: SymbolId) -> bool {
        let Binding::Definition(factory, body) = self.symbols[binding].binding else {
            return false;
        };
        self.returned_property(factory, body, None).is_some()
    }

    fn returned_property(
        &mut self,
        factory: &'a Definition,
        body: ScopeId,
        call: Option<CallArguments<'_>>,
    ) -> Option<Option<Invocation>> {
        let (result, preceding) = body_without_docstring(factory).split_last()?;
        if factory.kind != DefinitionKind::Function
            || factory.is_generator
            || !factory.decorators.is_empty()
            || !factory.simple_positional_parameters
        {
            return None;
        }
        for entry in preceding {
            match &entry.kind {
                StatementKind::Define(definition)
                    if definition.kind == DefinitionKind::Function
                        && closures::passive_definition(definition) => {}
                StatementKind::Assign {
                    names,
                    annotation: None,
                    value:
                        Some(Expression {
                            kind:
                                ExpressionKind::Call {
                                    function,
                                    arguments,
                                    keywords,
                                },
                            at,
                        }),
                } if let (Some(call), [destination]) = (call, names.as_slice())
                    && let Some(parameter) = self.text_lower_parameter(
                        function,
                        CallArguments {
                            scope: body,
                            before: entry.at,
                            at: *at,
                            positional: arguments,
                            keywords,
                        },
                    )
                    && let Some(index) = factory
                        .parameters
                        .iter()
                        .position(|name| name.text == self.symbols[parameter].name.text)
                    && let Some(argument) = call.positional.get(index)
                    && destination.text == self.symbols[parameter].name.text
                    && matches!(
                        self.probe_identity(call.scope, argument, call.before),
                        Value::Text(_)
                    ) => {}
                _ => return None,
            }
        }
        let StatementKind::Return(Some(Expression {
            kind:
                ExpressionKind::Call {
                    function,
                    arguments,
                    keywords,
                },
            ..
        })) = &result.kind
        else {
            return None;
        };
        if !keywords.is_empty()
            || !matches!(self.probe_identity(body, function, result.at),
                Value::Provider(provider) if provider == "builtins.property")
        {
            return None;
        }
        self.property_getter(body, result.at, arguments)
    }

    fn property_getter(
        &mut self,
        scope: ScopeId,
        at: Location,
        arguments: &'a [Expression],
    ) -> Option<Option<Invocation>> {
        if !self.literal_property_arguments(scope, at, arguments) {
            return None;
        }
        Some(arguments.first().and_then(|getter| {
            let Value::Callable(invocation) = self.probe_identity(scope, getter, at) else {
                return None;
            };
            matches!(self.symbols[invocation.target].binding, Binding::Definition(definition, _)
                if field_dispatch::plain_method(definition, 1))
            .then_some(invocation)
        }))
    }

    pub(super) fn read_assigned_property(
        &mut self,
        accessor: SymbolId,
        class: SymbolId,
        scope: ScopeId,
        at: Location,
    ) {
        let (lineage, resolved) = self.class_lineage(class);
        if let Some(getter) = self.assigned_property_getters[&accessor]
            && resolved
            && lineage.iter().all(|&body| {
                self.scopes[body]
                    .owner
                    .is_some_and(|owner| !self.source_class_may_change(owner, (scope, at)))
                    && ["__getattribute__", "__getattr__"]
                        .iter()
                        .all(|name| self.local(body, name, END).is_none())
            })
            && !self.source_function_may_change(getter.target, (scope, at))
        {
            self.invoke(
                scope,
                getter.bind_receiver(Receiver::Bound(class)),
                "property_getter_call",
                "certain",
                at,
            );
        } else {
            self.scope_issue(
                scope,
                at,
                "unresolved_descriptor",
                "assigned property read requires a proven source getter and receiver",
            );
        }
    }

    fn literal_property_arguments(
        &mut self,
        scope: ScopeId,
        at: Location,
        arguments: &'a [Expression],
    ) -> bool {
        let file = self.scopes[scope].file;
        !self.has_module_binding_write(file, "property")
            && self.local(file, "__builtins__", END).is_none()
            && !self.has_module_binding_write(file, "__builtins__")
            && self
                .module_member_write("builtins", "property", (scope, at))
                .is_none()
            && self
                .module_member_write("builtins", "property", (self.scopes[scope].file, END))
                .is_none()
            && self.passive_property_arguments(scope, at, arguments)
    }

    pub(super) fn normalizes_property_parameter(
        &mut self,
        scope: ScopeId,
        at: Location,
        parameter: SymbolId,
    ) -> bool {
        let [normalization, declarations @ .., result] = self.scopes[scope].body else {
            return false;
        };
        position(normalization.at) == position(at)
            && matches!(&normalization.kind, StatementKind::Assign { names, annotation: None, .. }
                if matches!(names.as_slice(), [name] if name.text == self.symbols[parameter].name.text))
            && declarations.iter().all(|statement| {
                matches!(&statement.kind,
                StatementKind::Define(definition) if definition.kind == DefinitionKind::Function
                    && closures::passive_definition(definition))
            })
            && matches!(&result.kind, StatementKind::Return(Some(Expression {
                kind: ExpressionKind::Call { function, arguments, keywords }, ..
            })) if keywords.is_empty()
                && matches!(self.probe_identity(scope, function, result.at),
                    Value::Provider(provider) if provider == "builtins.property")
                && self.passive_property_arguments(scope, result.at, arguments))
    }

    pub(super) fn passive_property_arguments(
        &mut self,
        scope: ScopeId,
        at: Location,
        arguments: &[Expression],
    ) -> bool {
        arguments.len() <= 3 && arguments.iter().all(|argument| {
                matches!(argument.kind, ExpressionKind::None | ExpressionKind::ConstantLambda | ExpressionKind::NullaryConstantLambda)
                    || matches!(self.probe_identity(scope, argument, at), Value::Callable(call)
                        if !call.verified && matches!(call.receiver, Receiver::Ordinary)
                            && matches!(self.symbols[call.target].binding, Binding::Definition(definition, _)
                                if definition.kind == DefinitionKind::Function))
            })
    }

    pub(super) fn builtin_property_snapshot<'b>(
        &mut self,
        scope: ScopeId,
        function: &Expression,
        arguments: &[Expression],
        keywords: &'b [(String, Expression)],
        at: Location,
    ) -> Option<&'b Expression> {
        let ([(member, replacement)], [namespace]) = (keywords, arguments) else {
            return None;
        };
        let ExpressionKind::Call {
            function: vars,
            arguments: receivers,
            keywords,
        } = &namespace.kind
        else {
            return None;
        };
        let [receiver] = receivers.as_slice() else {
            return None;
        };
        if member != "property"
            || !keywords.is_empty()
            || !matches!(replacement.kind, ExpressionKind::ConstantLambda)
            || !matches!(self.probe_identity(scope, function, at), Value::Provider(name) if name == "builtins.dict")
            || !matches!(self.probe_identity(scope, vars, at), Value::Provider(name) if name == "builtins.vars")
            || !matches!(self.probe_identity(scope, receiver, at), Value::Provider(name) if name == "builtins")
            || ["dict", "vars"].iter().any(|member| {
                self.module_member_write("builtins", member, (scope, at))
                    .is_some()
            })
        {
            return None;
        }
        Some(replacement)
    }

    pub(super) fn property_builtins_read(&mut self, mut scope: ScopeId) -> Option<Value> {
        let file = self.scopes[scope].file;
        let mut definition = None;
        while scope != file {
            let owner = self.scopes[scope].owner?;
            if !self.is_class(owner) {
                definition = Some(self.symbols[owner].name.at);
            }
            scope = self.scopes[scope].parent?;
        }
        let snapshot = self.local(file, "__builtins__", definition?)?;
        let Binding::Variable(Some(value), at) = self.symbols[snapshot].binding else {
            return None;
        };
        let ExpressionKind::Call {
            function,
            arguments,
            keywords,
        } = &value.kind
        else {
            return None;
        };
        if self.binding_depends_on_branch(snapshot, END)
            || self.has_module_binding_write(file, "__builtins__")
        {
            return None;
        }
        self.builtin_property_snapshot(file, function, arguments, keywords, at)?;
        self.read.insert(snapshot);
        Some(Value::ConstantFunction)
    }

    pub(super) fn unobserved_generator_field(
        &mut self,
        scope: ScopeId,
        statement: &Statement,
        value: &Expression,
    ) -> bool {
        let file = self.scopes[scope].file;
        let Some(owner) = self.scopes[scope].owner else {
            return false;
        };
        let Binding::Definition(class, _) = self.symbols[owner].binding else {
            return false;
        };
        let [prefix @ .., declaration, terminal] = self.scopes[file].body else {
            return false;
        };
        if !self.terminal_proofs
            || self.files.len() != 1
            || class.has_class_keywords()
            || !class.decorators.is_empty()
            || !class.bases.is_empty()
            || !matches!(&declaration.kind, StatementKind::Define(definition) if std::ptr::eq(definition, class))
            || !prefix.iter().all(|statement| {
                matches!(&statement.kind,
                StatementKind::Define(definition) if definition.kind == DefinitionKind::Function
                    && closures::passive_definition(definition))
            })
            || !matches!(class.body.as_slice(), [assignment] if std::ptr::eq(assignment, statement))
            || !matches!(&statement.kind, StatementKind::Assign { names, annotation: None, .. }
                if matches!(names.as_slice(), [name] if !name.text.starts_with("__")))
            || !matches!(&value.kind, ExpressionKind::Call { arguments, .. }
                if arguments.iter().all(closures::inert_default))
        {
            return false;
        }
        let StatementKind::Evaluate(Expression {
            kind:
                ExpressionKind::Call {
                    function,
                    arguments,
                    keywords,
                },
            ..
        }) = &terminal.kind
        else {
            return false;
        };
        if !keywords.is_empty()
            || !matches!(arguments.as_slice(), [Expression { kind: ExpressionKind::Call {
                function: class_name, arguments, keywords }, .. }] if arguments.is_empty() && keywords.is_empty()
                && matches!(&class_name.kind, ExpressionKind::Name(name) if name == &class.name.text))
            || !matches!(self.probe_identity(file, function, terminal.at), Value::Provider(name) if name == "builtins.print")
            || self
                .module_member_write("builtins", "print", (file, terminal.at))
                .is_some()
        {
            return false;
        }
        self.discarded_generator_call(scope, value, statement.at)
    }
    pub(super) fn source_property_value(&self, value: Value) -> Value {
        match value {
            Value::Callable(invocation)
                if self.source_property_getter(invocation.target).is_some()
                    || matches!(
                        self.declaration_contracts.get(&invocation.target).copied(),
                        Some(
                            "property_getter_declaration"
                                | "property_setter_declaration"
                                | "cached_property_declaration"
                        )
                    ) =>
            {
                Value::SourceProperty(invocation)
            }
            Value::Alternatives(values) => Value::alternatives(
                values
                    .into_iter()
                    .map(|value| self.source_property_value(value))
                    .collect(),
            ),
            value => value,
        }
    }

    pub(super) fn source_property_getter(&self, target: SymbolId) -> Option<&'a Expression> {
        let symbol = &self.symbols[target];
        let Binding::Definition(definition, _) = symbol.binding else {
            return None;
        };
        let scope = symbol.scope;
        let [decorator] = definition.decorators.as_slice() else {
            return None;
        };
        let [parameter] = definition.parameters.as_slice() else {
            return None;
        };
        let file = self.scopes[scope].file;
        if !matches!(&decorator.kind, ExpressionKind::Name(name) if name == "property")
            || !matches!(
                self.lexical_binding(scope, "property", definition.name.at, true),
                LexicalBinding::Missing
            )
            || self.scopes[scope].names.contains_key("property")
            || self.scopes[file].open_wildcard
            || self.has_module_binding_write(file, "property")
            || self
                .module_member_write("builtins", "property", (scope, definition.name.at))
                .is_some()
            || !self.scopes[scope].owner.is_some_and(|id| self.is_class(id))
            || definition.kind != DefinitionKind::Function
            || definition.is_generator
            || !definition.simple_positional_parameters
            || !definition.defaults.is_empty()
        {
            return None;
        }
        let [
            Statement {
                kind: StatementKind::Return(Some(value)),
                ..
            },
        ] = body_without_docstring(definition)
        else {
            return None;
        };
        let ExpressionKind::Call {
            function,
            arguments,
            keywords,
        } = &value.kind
        else {
            return None;
        };
        if !arguments.is_empty()
            || !keywords.is_empty()
            || !matches!(&function.kind, ExpressionKind::Name(name) if name != &parameter.text)
        {
            return None;
        }
        Some(value)
    }

    pub(super) fn walk_source_property_call(
        &mut self,
        scope: ScopeId,
        function: &Expression,
        before: Location,
        at: Location,
    ) -> bool {
        let ExpressionKind::Member(property_access, method_name) = &function.kind else {
            return false;
        };
        let ExpressionKind::Member(receiver, property_name) = &property_access.kind else {
            return false;
        };
        // The getter's constructor name is read in its module at execution.
        // Limit the proof to top-level callers in that same module.
        if scope != self.scopes[scope].file {
            return false;
        }
        let access = (scope, before);
        let Some(owner) = self.plain_provider_constructor(scope, receiver, before) else {
            return false;
        };
        if self.symbols[owner].scope != scope {
            return false;
        }
        let Some(Value::SourceProperty(getter)) =
            self.class_member_at(owner, property_name, 0, Some(access))
        else {
            return false;
        };
        if getter.verified || self.scopes[self.symbols[getter.target].scope].owner != Some(owner) {
            return false;
        }
        let Some(result) = self.source_property_getter(getter.target) else {
            return false;
        };
        let Some(payload) = self.plain_provider_constructor(scope, result, before) else {
            return false;
        };
        if self.symbols[payload].scope != scope
            || self.plain_provider_constructor(scope, result, END) != Some(payload)
        {
            return false;
        }
        let Some(Value::Callable(method)) =
            self.class_member_at(payload, method_name, 0, Some(access))
        else {
            return false;
        };
        let Binding::Definition(definition, _) = self.symbols[method.target].binding else {
            return false;
        };
        if method.verified
            || !field_dispatch::plain_method(definition, 1)
            || self.receiver_parameter(method.target).is_none()
        {
            return false;
        }
        self.walk(scope, receiver, before);
        self.source_property_invocations
            .push(SourcePropertyInvocation {
                caller: scope,
                at,
                getter: getter.bind_receiver(Receiver::Bound(owner)),
                method: method.bind_receiver(Receiver::Bound(payload)),
                classes: [owner, payload],
            });
        true
    }

    pub(super) fn walk_source_descriptor_call(
        &mut self,
        scope: ScopeId,
        function: &Expression,
        before: Location,
        at: Location,
    ) -> bool {
        let ExpressionKind::Member(receiver, name) = &function.kind else {
            return false;
        };
        if scope != self.scopes[scope].file || name.starts_with("__") {
            return false;
        }
        let Some(owner) = self.plain_provider_constructor(scope, receiver, before) else {
            return false;
        };
        let Binding::Definition(_, body) = self.symbols[owner].binding else {
            return false;
        };
        if self.symbols[owner].scope != scope {
            return false;
        }
        let Some([slot]) = self.scopes[body]
            .names
            .get(name.as_str())
            .map(Vec::as_slice)
        else {
            return false;
        };
        let Binding::Variable(Some(value), initialized) = self.symbols[*slot].binding else {
            return false;
        };
        if self.binding_depends_on_branch(*slot, END) {
            return false;
        }
        let Some(descriptor) = self.plain_provider_constructor(body, value, initialized) else {
            return false;
        };
        let access = Some((scope, before));
        if self.symbols[descriptor].scope != scope
            || !matches!(self.class_member_at(owner, name, 0, access),
                Some(Value::Instance(class)) if class == descriptor)
            || self
                .class_member_at(descriptor, "__set_name__", 0, access)
                .is_some()
        {
            return false;
        }
        let Some(Value::Callable(getter)) = self.class_member_at(descriptor, "__get__", 0, access)
        else {
            return false;
        };
        let Some(member) = self.source_descriptor_member(getter, descriptor) else {
            return false;
        };
        let Some(Value::Callable(method)) = self.class_member_at(owner, member, 0, access) else {
            return false;
        };
        let Binding::Definition(definition, _) = self.symbols[method.target].binding else {
            return false;
        };
        if method.verified
            || !field_dispatch::plain_method(definition, 1)
            || self.scopes[self.symbols[method.target].scope].owner != Some(owner)
        {
            return false;
        }
        self.walk(scope, receiver, before);
        self.source_property_invocations
            .push(SourcePropertyInvocation {
                caller: scope,
                at,
                getter: getter.bind_receiver(Receiver::Bound(descriptor)),
                method: method.bind_receiver(Receiver::Bound(owner)),
                classes: [owner, descriptor],
            });
        true
    }

    fn source_descriptor_member(
        &self,
        getter: Invocation,
        descriptor: SymbolId,
    ) -> Option<&'a str> {
        let symbol = &self.symbols[getter.target];
        let Binding::Definition(definition, _) = symbol.binding else {
            return None;
        };
        if getter.verified
            || !field_dispatch::plain_method(definition, 3)
            || self.scopes[symbol.scope].owner != Some(descriptor)
        {
            return None;
        }
        let [
            Statement {
                kind:
                    StatementKind::Return(Some(Expression {
                        kind: ExpressionKind::Member(instance, member),
                        ..
                    })),
                ..
            },
        ] = body_without_docstring(definition)
        else {
            return None;
        };
        (matches!(&instance.kind, ExpressionKind::Name(name) if name == &definition.parameters[1].text)
            && !member.starts_with("__"))
        .then_some(member)
    }

    pub(super) fn resolve_source_property_invocations(&mut self) {
        if self.source_property_invocations.is_empty() {
            return;
        }
        let mut invalidated = self.field_callback_replacements();
        invalidated.extend(self.escaped_field_callbacks());
        invalidated.extend(&self.source_provider_opaque_arguments);
        for proof in std::mem::take(&mut self.source_property_invocations) {
            let access = (proof.caller, proof.at);
            if invalidated.contains(&proof.getter.target)
                || invalidated.contains(&proof.method.target)
                || self.receiver_conflicts(proof.method)
                || !proof.classes.into_iter().all(|class| {
                    self.plain_default_provider(class, access, &invalidated)
                        && self
                            .class_member_at(class, "__del__", 0, Some(access))
                            .is_none()
                })
            {
                self.scope_issue(
                    proof.caller,
                    proof.at,
                    "unresolved_descriptor",
                    "descriptor dispatch requires stable getters and plain receivers",
                );
                continue;
            }
            if !self.source_provider_returns_scalar(proof.method.target, &invalidated, 0) {
                self.scope_issue(
                    proof.caller,
                    proof.at,
                    "unresolved_finalizer",
                    "the descriptor result's method may return a value with an unmodeled finalizer",
                );
            }
            for invocation in [proof.getter, proof.method] {
                self.direct.insert(invocation.target);
                self.invoke(proof.caller, invocation, "direct_call", "certain", proof.at);
            }
        }
    }
}
