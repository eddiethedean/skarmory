//! Source-owned dispatch through a field of a freshly constructed receiver.

use super::*;

pub(super) const DIRECT: &str = "fresh_field_call";
const MAX_INITIALIZER_FIELDS: usize = 32;

pub(super) struct FreshFieldInvocation {
    caller: ScopeId,
    at: Location,
    pub(super) method: Invocation,
    provider_method: Invocation,
    dependencies: [SymbolId; 3],
}

pub(super) struct ConstructorHookStore {
    scope: ScopeId,
    initializer: SymbolId,
    at: Location,
    field: String,
    factory: String,
}

enum ConstructorField<'a> {
    FromArgument(&'a str),
    Literal,
}

struct AliasedMethodStore<'a> {
    initializer: ScopeId,
    statement: &'a Statement,
    field: &'a str,
    provider: &'a Expression,
    method: &'a str,
}

#[derive(Default)]
pub(super) struct SubclassStores {
    fields: BTreeMap<SymbolId, (String, Value)>,
    hooks: BTreeMap<SymbolId, Location>,
    unresolved: Vec<(ScopeId, SymbolId, Location)>,
}

impl SubclassStores {
    pub(super) fn member(&self, class: SymbolId, name: &str) -> Option<Value> {
        let (member, value) = self.fields.get(&class)?;
        (member == name).then(|| value.clone())
    }
}

impl<'a> Graph<'a> {
    pub(super) fn record_subclass_store(
        &mut self,
        scope: ScopeId,
        class: &Definition,
        hook: SymbolId,
        at: Location,
    ) {
        let Binding::Definition(method, method_scope) = self.symbols[hook].binding else {
            return;
        };
        let [
            Statement {
                kind:
                    StatementKind::WriteAttribute {
                        receiver,
                        member,
                        value: Some(value),
                    },
                at: store,
            },
        ] = body_without_docstring(method)
        else {
            return;
        };
        if !plain_method(method, 1)
            || member.starts_with('_')
            || !matches!(&receiver.kind, ExpressionKind::Name(receiver) if receiver == &method.parameters[0].text)
            || !matches!(
                value.kind,
                ExpressionKind::None
                    | ExpressionKind::Bool(_)
                    | ExpressionKind::Text(_)
                    | ExpressionKind::Scalar(_)
            )
        {
            return;
        }
        let Some(&class) = self
            .by_location
            .get(&(scope, class.name.at.line, class.name.at.column))
        else {
            return;
        };
        let (owners, closed) = self.class_lineage(class);
        if !closed
            || owners.iter().any(|&body| {
                self.scopes[body].owner.is_none_or(|owner| {
                    self.metaclass_creation(owner).is_some()
                        || !matches!(self.symbols[owner].binding, Binding::Definition(definition, _)
                        if definition.decorators.is_empty() && !definition.has_class_keywords())
                })
            })
        {
            self.subclass_stores.unresolved.push((scope, hook, at));
            return;
        }
        let value = self.probe_identity(method_scope, value, *store);
        self.subclass_stores.hooks.insert(hook, *store);
        self.subclass_stores
            .fields
            .insert(class, (member.clone(), value));
    }

    pub(super) fn modeled_subclass_store(&self, scope: ScopeId) -> bool {
        self.scopes[scope]
            .owner
            .is_some_and(|hook| self.subclass_stores.hooks.contains_key(&hook))
    }

    pub(super) fn report_unmodeled_subclass_stores(&mut self, reach: &Reachability) {
        let unresolved = std::mem::take(&mut self.subclass_stores.unresolved);
        for (scope, hook, at) in unresolved {
            if reach.scopes.contains(&scope) && self.subclass_stores.hooks.contains_key(&hook) {
                self.scope_issue(
                    scope,
                    at,
                    "unresolved_attribute_write",
                    "subclass hook writes through an unresolved class receiver",
                );
            }
        }
        let hooks = std::mem::take(&mut self.subclass_stores.hooks);
        for (hook, at) in hooks {
            if reach
                .evidence
                .range((hook, "", "")..)
                .take_while(|(id, _, _)| *id == hook)
                .any(|(_, kind, _)| !matches!(*kind, "subclass_hook" | "type_reference"))
                && let Binding::Definition(_, scope) = self.symbols[hook].binding
            {
                self.scope_issue(
                    scope,
                    at,
                    "unresolved_attribute_write",
                    "a direct subclass hook call can write through a different receiver",
                );
            }
        }
    }

    pub(super) fn plain_first_instance_field_store(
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
        if scope != self.scopes[scope].file
            || member.starts_with('_')
            || !matches!(
                value.kind,
                ExpressionKind::None
                    | ExpressionKind::Bool(_)
                    | ExpressionKind::Text(_)
                    | ExpressionKind::Scalar(_)
            )
        {
            return false;
        }
        let ExpressionKind::Name(receiver) = &receiver.kind else {
            return false;
        };
        let Some(binding) = self.local(scope, receiver, statement.at) else {
            return false;
        };
        let Binding::Variable(Some(initializer), before) = self.symbols[binding].binding else {
            return false;
        };
        if self.binding_depends_on_branch(binding, statement.at) {
            return false;
        }
        let Some(class) = self.plain_provider_constructor(scope, initializer, before) else {
            return false;
        };
        let access = (
            scope,
            Location {
                line: statement.at.line,
                column: statement.at.column.saturating_sub(1),
            },
        );
        matches!(self.symbols[class].binding, Binding::Definition(definition, _)
            if body_without_docstring(definition).is_empty() && definition.bases.is_empty())
            && !self.source_class_may_change(class, access)
            && !self.source_instance_member_may_change(class, member, access)
    }

    /// An attribute assignment to a method's own first parameter is an
    /// ordinary instance field write. Its receiver is intentionally supplied
    /// by the caller, so it cannot be folded into a fresh-object initializer,
    /// but the write itself is still a bounded Python operation.
    pub(super) fn plain_method_receiver_field_store(
        &self,
        scope: ScopeId,
        statement: &Statement,
    ) -> bool {
        let StatementKind::WriteAttribute {
            receiver, member, ..
        } = &statement.kind
        else {
            return false;
        };
        let ExpressionKind::Name(receiver) = &receiver.kind else {
            return false;
        };
        let Some(owner) = self.scopes[scope].owner else {
            return false;
        };
        let Binding::Definition(definition, _) = self.symbols[owner].binding else {
            return false;
        };
        if definition.kind != DefinitionKind::Function
            || definition.is_generator
            || definition
                .parameters
                .first()
                .is_none_or(|first| first.text != *receiver)
        {
            return false;
        }
        let Some(class) = self.scopes[self.symbols[owner].scope].owner else {
            return false;
        };
        let Binding::Definition(class_definition, _) = self.symbols[class].binding else {
            return false;
        };
        self.fresh_field_class(class).is_some()
            && !body_without_docstring(class_definition)
                .iter()
                .any(|statement| match &statement.kind {
                    StatementKind::Define(method) if method.name.text == "__setattr__" => true,
                    StatementKind::Define(method) if method.name.text == *member => {
                        !method.decorators.is_empty()
                    }
                    StatementKind::Assign { names, .. } => {
                        names.iter().any(|name| name.text == *member)
                    }
                    _ => false,
                })
    }

    fn aliased_method_store(&self, class: SymbolId) -> Option<AliasedMethodStore<'a>> {
        let definition = self.fresh_field_class(class)?;
        let Binding::Definition(_, class_scope) = self.symbols[class].binding else {
            return None;
        };
        let initializer = self.local(class_scope, "__init__", END)?;
        let Binding::Definition(init, scope) = self.symbols[initializer].binding else {
            return None;
        };
        if !plain_method(init, 1)
            || !body_without_docstring(definition).iter().all(|statement| {
                matches!(&statement.kind, StatementKind::Define(method)
                    if method.kind == DefinitionKind::Function && method.decorators.is_empty()
                        && (std::ptr::eq(method, init) || !method.name.text.starts_with("__")))
            })
        {
            return None;
        }
        let [alias, write] = body_without_docstring(init) else {
            return None;
        };
        let StatementKind::Assign {
            names,
            value: Some(rhs),
            annotation: None,
        } = &alias.kind
        else {
            return None;
        };
        let [alias] = names.as_slice() else {
            return None;
        };
        let StatementKind::WriteAttribute {
            receiver,
            member: field,
            value: Some(value),
        } = &write.kind
        else {
            return None;
        };
        let ExpressionKind::Member(provider, method) = &value.kind else {
            return None;
        };
        let parameter = &init.parameters[0].text;
        (!field.starts_with("__")
            && !method.starts_with("__")
            && &alias.text != parameter
            && matches!(&rhs.kind, ExpressionKind::Name(name) if name == parameter)
            && matches!(&receiver.kind, ExpressionKind::Name(name) if name == &alias.text))
        .then_some(AliasedMethodStore {
            initializer: scope,
            statement: write,
            field,
            provider,
            method,
        })
    }

    fn aliased_method_value(
        &mut self,
        class: SymbolId,
        store: &AliasedMethodStore<'a>,
        access: (ScopeId, Location),
    ) -> Option<Invocation> {
        let provider_class =
            self.plain_provider_constructor(store.initializer, store.provider, store.statement.at)?;
        if provider_class == class
            || self.has_unmodeled_class_write(class)
            || self.source_class_may_change(class, access)
            || !self.class_discovery_writes(class, access.0).is_empty()
            || !self.plain_default_provider(provider_class, access, &BTreeSet::new())
            || self.source_class_lineage_may_change(provider_class, access)
            || self
                .class_member_at(provider_class, "__del__", 0, Some(access))
                .is_some()
            || !self.source_provider_definition_precedes(
                provider_class,
                (self.symbols[class].scope, self.symbols[class].name.at),
            )
        {
            return None;
        }
        let Value::Callable(method) =
            self.class_member_at(provider_class, store.method, 0, Some(access))?
        else {
            return None;
        };
        let Binding::Definition(definition, _) = self.symbols[method.target].binding else {
            return None;
        };
        (!method.verified
            && self.scopes[self.symbols[method.target].scope].owner == Some(provider_class)
            && !definition.parameters.is_empty()
            && plain_method(definition, definition.parameters.len()))
        .then(|| method.bind_receiver(Receiver::Bound(provider_class)))
    }

    pub(super) fn modeled_aliased_method_store(
        &mut self,
        scope: ScopeId,
        statement: &Statement,
    ) -> bool {
        let Some(initializer) = self.scopes[scope].owner else {
            return false;
        };
        let Some(class) = self.scopes[self.symbols[initializer].scope].owner else {
            return false;
        };
        let Some(store) = self.aliased_method_store(class) else {
            return false;
        };
        if store.initializer != scope || !std::ptr::eq(store.statement, statement) {
            return false;
        }
        self.aliased_method_value(class, &store, (scope, statement.at))
            .is_some()
    }

    pub(super) fn aliased_constructor_member(
        &mut self,
        class: SymbolId,
        field: &str,
        receiver: Option<&Expression>,
        (scope, before): (ScopeId, Location),
    ) -> Option<Value> {
        let store = self.aliased_method_store(class)?;
        if store.field != field {
            return None;
        }
        if receiver.is_some_and(|receiver| {
            self.plain_provider_constructor(scope, receiver, before) == Some(class)
        }) && let Some(callback) = self.aliased_method_value(class, &store, (scope, before))
        {
            if !self.source_provider_returns_scalar(callback.target, &BTreeSet::new(), 0) {
                self.scope_issue(
                    scope,
                    before,
                    "unresolved_finalizer",
                    "the constructor-installed method may return a value with an unmodeled finalizer",
                );
            }
            return Some(Value::Callable(callback));
        }
        self.scope_issue(
            scope,
            before,
            "unresolved_descriptor",
            "constructor method replacement requires a bounded fresh receiver",
        );
        Some(Value::Unknown)
    }

    pub(super) fn invoke_fresh_field_method(
        &mut self,
        invocation: Invocation,
        function: &Expression,
        call: CallArguments<'_>,
    ) -> bool {
        let Some(proof) = self.prove_fresh_field_method(invocation, function, call, None) else {
            return false;
        };
        self.fresh_field_invocations.push(proof);
        true
    }

    pub(super) fn prove_selected_field_call(
        &mut self,
        scope: ScopeId,
        expression: &Expression,
        before: Location,
        parameter: &str,
        text: &str,
    ) -> Option<FreshFieldInvocation> {
        let ExpressionKind::Call {
            function,
            arguments,
            keywords,
        } = &expression.kind
        else {
            return None;
        };
        let Value::Callable(invocation) = self.probe_identity(scope, function, before) else {
            return None;
        };
        self.prove_fresh_field_method(
            invocation,
            function,
            CallArguments {
                scope,
                before,
                at: expression.at,
                positional: arguments,
                keywords,
            },
            Some((parameter, text)),
        )
    }

    fn prove_fresh_field_method(
        &mut self,
        invocation: Invocation,
        function: &Expression,
        call: CallArguments<'_>,
        selector: Option<(&str, &str)>,
    ) -> Option<FreshFieldInvocation> {
        if invocation.verified || !call.positional.is_empty() || !call.keywords.is_empty() {
            return None;
        }
        let Receiver::Bound(class) = invocation.receiver else {
            return None;
        };
        let ExpressionKind::Member(receiver, _) = &function.kind else {
            return None;
        };
        let ExpressionKind::Call {
            function,
            arguments,
            keywords,
        } = &receiver.kind
        else {
            return None;
        };
        let [stored] = arguments.as_slice() else {
            return None;
        };
        if !keywords.is_empty()
            || !matches!(self.probe_identity(call.scope, function, call.before),
                Value::Callable(constructor) if constructor.target == class && !constructor.verified)
        {
            return None;
        }
        let Binding::Definition(method, _) = self.symbols[invocation.target].binding else {
            return None;
        };
        let (_, field, member, supplied) = field_method(method)?;
        if self.scopes[self.symbols[invocation.target].scope].owner != Some(class)
            || !matches!(self.fresh_constructor_field(class), Some(ConstructorField::FromArgument(member)) if member == field)
            || !self.class_discovery_writes(class, call.scope).is_empty()
        {
            return None;
        }
        let (provider, factory) =
            self.literal_factory_instance(call.scope, stored, call.before, selector)?;
        let access = Some((call.scope, call.before));
        let Some(Value::Callable(selected)) = self.class_member_at(provider, member, 0, access)
        else {
            return None;
        };
        let Binding::Definition(selected_definition, _) = self.symbols[selected.target].binding
        else {
            return None;
        };
        if selected.verified || !plain_method(selected_definition, supplied + 1) {
            return None;
        }
        Some(FreshFieldInvocation {
            caller: call.scope,
            at: call.at,
            method: invocation,
            provider_method: selected.bind_receiver(Receiver::Bound(provider)),
            dependencies: [class, provider, factory],
        })
    }

    pub(super) fn resolve_fresh_field_invocations(&mut self) {
        if self.fresh_field_invocations.is_empty() {
            return;
        }
        // The body walker also records callable escapes. Check them after
        // every module has been visited so proof does not depend on file order.
        let escaped = self.escaped_field_callbacks();
        let replaced = self.field_callback_replacements();
        for proof in std::mem::take(&mut self.fresh_field_invocations) {
            self.direct.insert(proof.method.target);
            if proof
                .dependencies
                .iter()
                .chain([&proof.method.target, &proof.provider_method.target])
                .any(|dependency| escaped.contains(dependency) || replaced.contains(dependency))
            {
                self.invoke(
                    proof.caller,
                    proof.method,
                    "direct_call",
                    "certain",
                    proof.at,
                );
                continue;
            }
            // The provider target stays attached to its specific caller.
            self.direct.insert(proof.provider_method.target);
            self.invoke(proof.caller, proof.method, DIRECT, "certain", proof.at);
            self.invoke(
                proof.caller,
                proof.provider_method,
                "direct_call",
                "certain",
                proof.at,
            );
        }
    }

    pub(super) fn escaped_field_callbacks(&self) -> BTreeSet<SymbolId> {
        self.scopes
            .iter()
            .flat_map(|scope| {
                scope.edges.iter().filter_map(|edge| {
                    matches!(edge.kind, "passed_callable" | "returned_callable")
                        .then_some(edge.target)
                })
            })
            .collect()
    }

    pub(super) fn field_callback_replacements(&mut self) -> BTreeSet<SymbolId> {
        let mut replaced = BTreeSet::new();
        let reads = std::mem::take(&mut self.read);
        for scope in 0..self.scopes.len() {
            self.collect_field_callback_replacements(scope, self.scopes[scope].body, &mut replaced);
        }
        self.read = reads;
        replaced
    }

    fn collect_field_callback_replacements(
        &mut self,
        scope: ScopeId,
        body: &[Statement],
        replaced: &mut BTreeSet<SymbolId>,
    ) {
        for statement in body {
            let at = statement.at;
            let receiver = match &statement.kind {
                StatementKind::WriteAttribute {
                    receiver, member, ..
                } if member == "__code__" => receiver,
                StatementKind::Evaluate(Expression {
                    kind:
                        ExpressionKind::Call {
                            function,
                            arguments,
                            keywords,
                        },
                    ..
                }) if keywords.is_empty() => {
                    let [receiver, name, _] = arguments.as_slice() else {
                        continue;
                    };
                    if !matches!(&name.kind, ExpressionKind::Text(name) if name == "__code__")
                        || !matches!(self.probe_identity(scope, function, at),
                            Value::Provider(name) if name == "builtins.setattr")
                    {
                        continue;
                    }
                    receiver
                }
                StatementKind::If {
                    test,
                    body,
                    otherwise,
                } => {
                    let known = self.indexed_bool(scope, test, at, 0);
                    if known != Some(false) {
                        self.collect_field_callback_replacements(scope, body, replaced);
                    }
                    if known != Some(true) {
                        self.collect_field_callback_replacements(scope, otherwise, replaced);
                    }
                    continue;
                }
                StatementKind::With { body, .. } => {
                    self.collect_field_callback_replacements(scope, body, replaced);
                    continue;
                }
                StatementKind::Return(_) | StatementKind::Raise(_) => break,
                _ => continue,
            };
            if let Value::Callable(callback) = self.probe_identity(scope, receiver, at) {
                replaced.insert(callback.target);
            }
        }
    }

    pub(super) fn is_fresh_field_initializer(&self, scope: ScopeId, statement: &Statement) -> bool {
        let Some(initializer) = self.scopes[scope].owner else {
            return false;
        };
        let Some(class) = self.scopes[self.symbols[initializer].scope].owner else {
            return false;
        };
        self.symbols[initializer].name.text == "__init__"
            && (self.fresh_constructor_field(class).is_some()
                || self.plain_argument_initializer(class, initializer))
            && self.class_discovery_writes(class, scope).is_empty()
            && self
                .receiver_parameter(initializer)
                .is_some_and(|parameter| self.instance_receivers.get(&parameter) == Some(&class))
            && self.scopes[scope]
                .body
                .iter()
                .any(|entry| std::ptr::eq(entry, statement))
    }

    pub(super) fn bounded_call_initializer_store(
        &mut self,
        scope: ScopeId,
        statement: &Statement,
    ) -> bool {
        let Some(initializer) = self.scopes[scope].owner else {
            return false;
        };
        let Some(class) = self.scopes[self.symbols[initializer].scope].owner else {
            return false;
        };
        let Some(class_definition) = self.fresh_field_class(class) else {
            return false;
        };
        let Binding::Definition(method, _) = self.symbols[initializer].binding else {
            return false;
        };
        let StatementKind::WriteAttribute {
            receiver,
            member,
            value: Some(value),
        } = &statement.kind
        else {
            return false;
        };
        if method.name.text != "__init__"
            || !plain_method(method, 1)
            || member.starts_with("__")
            || !matches!(body_without_docstring(method), [only] if std::ptr::eq(only, statement))
            || !matches!(&receiver.kind, ExpressionKind::Name(name) if name == &method.parameters[0].text)
            || !self.class_discovery_writes(class, scope).is_empty()
            || self.source_class_may_change(class, (scope, statement.at))
            || !self.receiver_parameter(initializer).is_some_and(|parameter| {
                self.instance_receivers.get(&parameter) == Some(&class)
            })
            || !body_without_docstring(class_definition).iter().all(|entry| {
                matches!(&entry.kind, StatementKind::Define(definition)
                    if std::ptr::eq(definition, method) || (definition.kind == DefinitionKind::Function
                        && definition.decorators.is_empty() && !definition.name.text.starts_with("__")
                        && &definition.name.text != member))
            })
        {
            return false;
        }
        let ExpressionKind::Call {
            function,
            arguments,
            keywords,
        } = &value.kind
        else {
            return false;
        };
        if self
            .m3u8_client_target(
                function,
                CallArguments {
                    scope,
                    at: value.at,
                    before: statement.at,
                    positional: arguments,
                    keywords,
                },
            )
            .is_some()
        {
            return true;
        }
        if !arguments.is_empty() || !keywords.is_empty() {
            return false;
        }
        let Value::Callable(invocation) = self.probe_identity(scope, function, statement.at) else {
            return false;
        };
        let Binding::Definition(callee, _) = self.symbols[invocation.target].binding else {
            return false;
        };
        !invocation.verified
            && matches!(invocation.receiver, Receiver::Ordinary)
            && !invocation.implicit_descriptor_receiver
            && plain_method(callee, 0)
            && matches!(body_without_docstring(callee),
                [Statement { kind: StatementKind::Return(Some(result)), .. }]
                    if closures::inert_default(result) || matches!(&result.kind,
                        ExpressionKind::Sequence { items, .. } if items.iter().all(closures::inert_default)))
    }

    pub(super) fn defer_constructor_hook_store(
        &mut self,
        scope: ScopeId,
        statement: &Statement,
    ) -> bool {
        let Some(initializer) = self.scopes[scope].owner else {
            return false;
        };
        let symbol = &self.symbols[initializer];
        let Binding::Definition(definition, _) = symbol.binding else {
            return false;
        };
        let [only] = body_without_docstring(definition) else {
            return false;
        };
        if symbol.name.text != "__init__"
            || !self.scopes[symbol.scope]
                .owner
                .is_some_and(|class| self.is_class(class))
            || !plain_method(definition, 1)
            || !std::ptr::eq(only, statement)
        {
            return false;
        }
        let StatementKind::WriteAttribute {
            receiver,
            member,
            value: Some(value),
        } = &statement.kind
        else {
            return false;
        };
        let ExpressionKind::Call {
            function,
            arguments,
            keywords,
        } = &value.kind
        else {
            return false;
        };
        let ExpressionKind::Member(factory_receiver, factory) = &function.kind else {
            return false;
        };
        let parameter = &definition.parameters[0].text;
        if member.starts_with("__")
            || factory.starts_with("__")
            || member == factory
            || !arguments.is_empty()
            || !keywords.is_empty()
            || !matches!(&receiver.kind, ExpressionKind::Name(name) if name == parameter)
            || !matches!(&factory_receiver.kind, ExpressionKind::Name(name) if name == parameter)
        {
            return false;
        }
        self.constructor_hook_stores.push(ConstructorHookStore {
            scope,
            initializer,
            at: statement.at,
            field: member.clone(),
            factory: factory.clone(),
        });
        true
    }

    pub(super) fn report_constructor_hook_stores(&mut self, reach: &Reachability) {
        for store in std::mem::take(&mut self.constructor_hook_stores) {
            if !reach.scopes.contains(&store.scope) {
                continue;
            }
            let receivers: BTreeSet<_> = self
                .method_receivers
                .get(&store.initializer)
                .into_iter()
                .chain(reach.deferred_method_receivers.get(&store.initializer))
                .flatten()
                .copied()
                .collect();
            if receivers.is_empty()
                || !receivers
                    .into_iter()
                    .all(|class| self.prove_constructor_hook_store(class, &store))
            {
                self.issues.push(
                    Issue::new(
                        "unresolved_attribute_write",
                        &self.files[self.scopes[store.scope].file].path,
                        "constructor hook storage requires ordinary source-owned allocation and attribute lookup",
                    )
                    .at(store.at),
                );
            }
        }
    }

    fn prove_constructor_hook_store(
        &mut self,
        class: SymbolId,
        store: &ConstructorHookStore,
    ) -> bool {
        let (lineage, complete) = self.class_lineage(class);
        if !complete
            || !lineage.into_iter().all(|body| {
                let owner = self.scopes[body].owner.expect("class body has an owner");
                let Binding::Definition(class, _) = self.symbols[owner].binding else {
                    unreachable!();
                };
                !class.has_class_keywords()
                    && class.decorators.is_empty()
                    && !self.has_unmodeled_class_write(owner)
                    && self.class_discovery_writes(owner, store.scope).is_empty()
                    && [
                        "__new__",
                        "__getattribute__",
                        "__getattr__",
                        "__setattr__",
                        "__slots__",
                        &store.field,
                    ]
                    .into_iter()
                    .all(|name| self.local(body, name, END).is_none())
            })
        {
            return false;
        }
        let Some(Value::Callable(factory)) =
            self.class_member_at(class, &store.factory, 0, Some((store.scope, store.at)))
        else {
            return false;
        };
        !factory.verified
            && matches!(factory.receiver, Receiver::Ordinary)
            && !self.has_unmodeled_class_write(factory.target)
            && self
                .class_discovery_writes(factory.target, store.scope)
                .is_empty()
            && matches!(self.symbols[factory.target].binding, Binding::Definition(definition, _)
                if definition.kind == DefinitionKind::Class
                    && definition.decorators.is_empty() && definition.bases.is_empty()
                    && !definition.has_class_keywords() && body_without_docstring(definition).is_empty())
    }

    pub(super) fn defer_fresh_field_call(&mut self, scope: ScopeId, call: &Expression) -> bool {
        let Some(owner) = self.scopes[scope].owner else {
            return false;
        };
        let Binding::Definition(method, _) = self.symbols[owner].binding else {
            return false;
        };
        let Some((returned, _, _, _)) = field_method(method) else {
            return false;
        };
        if !std::ptr::eq(returned, call) || self.receiver_parameter(owner).is_none() {
            return false;
        }
        self.fresh_field_calls.insert(owner, call.at);
        true
    }

    pub(super) fn report_fresh_field_calls(&mut self, reach: &Reachability) {
        for (&method, &at) in &self.fresh_field_calls {
            let Binding::Definition(_, scope) = self.symbols[method].binding else {
                unreachable!()
            };
            if reach.scopes.contains(&scope)
                && (!reach.has_evidence(method, DIRECT)
                    || reach
                        .evidence
                        .range((method, "", "")..)
                        .take_while(|(target, _, _)| *target == method)
                        .any(|(_, kind, _)| *kind != DIRECT))
            {
                self.issues.push(
                    Issue::new(
                        "unresolved_call",
                        &self.files[self.scopes[scope].file].path,
                        "field method dispatch requires a bounded fresh instance",
                    )
                    .at(at),
                );
            }
        }
    }

    fn fresh_field_class(&self, class: SymbolId) -> Option<&'a Definition> {
        let Binding::Definition(definition, _) = self.symbols[class].binding else {
            return None;
        };
        (definition.kind == DefinitionKind::Class
            && definition.bases.is_empty()
            && !definition.has_class_keywords()
            && definition.decorators.is_empty()
            && !self.subclassed.contains(&class))
        .then_some(definition)
    }

    pub(super) fn plain_argument_initializer(
        &self,
        class: SymbolId,
        initializer: SymbolId,
    ) -> bool {
        let Some(class) = self.fresh_field_class(class) else {
            return false;
        };
        let Binding::Definition(method, _) = self.symbols[initializer].binding else {
            return false;
        };
        let Some((receiver, parameters)) = method.parameters.split_first() else {
            return false;
        };
        let writes = body_without_docstring(method);
        if !plain_method(method, method.parameters.len())
            || parameters.len() > MAX_INITIALIZER_FIELDS
            || writes.is_empty()
            || writes.len() > MAX_INITIALIZER_FIELDS
        {
            return false;
        }
        let mut fields = BTreeSet::new();
        for statement in writes {
            let StatementKind::WriteAttribute {
                receiver: target,
                member,
                value: Some(value),
            } = &statement.kind
            else {
                return false;
            };
            if member.starts_with("__")
                || !matches!(&target.kind, ExpressionKind::Name(name) if name == &receiver.text)
                || !(closures::inert_default(value)
                    || matches!(&value.kind, ExpressionKind::Name(name)
                    if parameters.iter().any(|parameter| name == &parameter.text)))
                || !fields.insert(member.as_str())
            {
                return false;
            }
        }
        // Plain functions elsewhere in the class cannot intercept instance
        // stores. Exclude data descriptors and special attribute machinery.
        body_without_docstring(class).iter().all(|statement| {
            let StatementKind::Define(definition) = &statement.kind else {
                return false;
            };
            let name = definition.name.text.as_str();
            std::ptr::eq(definition, method)
                || (definition.kind == DefinitionKind::Function
                    && definition.decorators.is_empty()
                    && (name == "__str__" || !name.starts_with("__"))
                    && !fields.contains(name))
        })
    }

    fn fresh_constructor_field(&self, class: SymbolId) -> Option<ConstructorField<'_>> {
        let definition = self.fresh_field_class(class)?;
        let mut field = None;
        for statement in body_without_docstring(definition) {
            let StatementKind::Define(method) = &statement.kind else {
                return None;
            };
            if !method.decorators.is_empty() {
                return None;
            }
            if method.name.text == "__init__" {
                if field.is_some() {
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
                ] = body_without_docstring(method)
                else {
                    return None;
                };
                if member.starts_with("__")
                    || !matches!(&receiver.kind,
                    ExpressionKind::Name(name) if method.parameters.first().is_some_and(|parameter| parameter.text == *name))
                {
                    return None;
                }
                field = match &value.kind {
                    ExpressionKind::Name(argument)
                        if plain_method(method, 2) && argument == &method.parameters[1].text =>
                    {
                        Some(ConstructorField::FromArgument(member))
                    }
                    ExpressionKind::Sequence { items, .. }
                        if plain_method(method, 1)
                            && items.iter().all(|item| {
                                matches!(
                                    item.kind,
                                    ExpressionKind::Text(_)
                                        | ExpressionKind::Scalar(_)
                                        | ExpressionKind::Bool(_)
                                        | ExpressionKind::None
                                )
                            }) =>
                    {
                        Some(ConstructorField::Literal)
                    }
                    _ => return None,
                };
            } else if method.name.text.starts_with("__") {
                return None;
            }
        }
        field
    }

    pub(super) fn literal_factory_instance(
        &mut self,
        scope: ScopeId,
        expression: &Expression,
        before: Location,
        selector: Option<(&str, &str)>,
    ) -> Option<(SymbolId, SymbolId)> {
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
        let actual = if let Some((parameter, value)) = selector {
            if !matches!(&argument.kind, ExpressionKind::Name(argument) if argument == parameter) {
                return None;
            }
            value.to_owned()
        } else if let Value::Text(value) = self.probe_identity(scope, argument, before) {
            value
        } else {
            return None;
        };
        let Value::Callable(factory) = self.probe_identity(scope, function, before) else {
            return None;
        };
        let Binding::Definition(definition, body) = self.symbols[factory.target].binding else {
            return None;
        };
        if factory.verified
            || !matches!(factory.receiver, Receiver::Ordinary)
            || self.scopes[self.symbols[factory.target].scope]
                .parent
                .is_some()
            || !plain_method(definition, 1)
        {
            return None;
        }
        let [
            Statement {
                kind:
                    StatementKind::If {
                        test,
                        body: matched,
                        otherwise,
                    },
                ..
            },
            fallback,
        ] = body_without_docstring(definition)
        else {
            return None;
        };
        if !otherwise.is_empty() {
            return None;
        }
        let ExpressionKind::Compare {
            left,
            right,
            equal: true,
            identity: false,
        } = &test.kind
        else {
            return None;
        };
        let (ExpressionKind::Name(parameter), ExpressionKind::Text(expected)) =
            (&left.kind, &right.kind)
        else {
            return None;
        };
        if parameter != &definition.parameters[0].text {
            return None;
        }
        let [on_match] = matched.as_slice() else {
            return None;
        };
        let selected = if &actual == expected {
            on_match
        } else {
            fallback
        };
        let Statement {
            kind: StatementKind::Return(Some(expression)),
            at,
        } = selected
        else {
            return None;
        };
        let ExpressionKind::Call {
            function,
            arguments,
            keywords,
        } = &expression.kind
        else {
            return None;
        };
        if !arguments.is_empty() || !keywords.is_empty() {
            return None;
        }
        let Value::Callable(constructor) = self.probe_identity(body, function, *at) else {
            return None;
        };
        let class = constructor.target;
        (!constructor.verified
            && self.plain_default_provider(class, (scope, before), &BTreeSet::new()))
        .then_some((class, factory.target))
    }

    pub(super) fn plain_default_provider(
        &mut self,
        class: SymbolId,
        access: (ScopeId, Location),
        invalidated: &BTreeSet<SymbolId>,
    ) -> bool {
        self.plain_provider_class(class, access.0, invalidated, 0)
            && [
                "__new__",
                "__init__",
                "__init_subclass__",
                "__getattribute__",
                "__getattr__",
            ]
            .iter()
            .all(|name| self.class_member_at(class, name, 0, Some(access)).is_none())
    }

    fn plain_provider_class(
        &mut self,
        class: SymbolId,
        caller: ScopeId,
        invalidated: &BTreeSet<SymbolId>,
        depth: usize,
    ) -> bool {
        let symbol = &self.symbols[class];
        let Binding::Definition(definition, _) = symbol.binding else {
            return false;
        };
        if depth >= MAX_BINDING_CHAIN
            || definition.kind != DefinitionKind::Class
            || definition.has_class_keywords()
            || !definition.decorators.is_empty()
            || invalidated.contains(&class)
            || self.has_unmodeled_class_write(class)
            || !self.class_discovery_writes(class, caller).is_empty()
        {
            return false;
        }
        match definition.bases.as_slice() {
            [] => true,
            [base] => match self.probe_identity(symbol.scope, base, definition.name.at) {
                Value::Provider(name) => name == "builtins.object",
                Value::Callable(parent) if !parent.verified => {
                    self.plain_provider_class(parent.target, caller, invalidated, depth + 1)
                }
                _ => false,
            },
            _ => false,
        }
    }
}

pub(super) fn plain_method(definition: &Definition, parameters: usize) -> bool {
    definition.decorators.is_empty() && method_parameters(definition, parameters)
}

pub(super) fn method_parameters(definition: &Definition, parameters: usize) -> bool {
    definition.kind == DefinitionKind::Function
        && !definition.is_generator
        && definition.simple_positional_parameters
        && definition.defaults.is_empty()
        && definition.parameters.len() == parameters
}

fn field_method(definition: &Definition) -> Option<(&Expression, &str, &str, usize)> {
    if !plain_method(definition, 1) {
        return None;
    }
    let [
        Statement {
            kind: StatementKind::Return(Some(returned)),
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
    } = &returned.kind
    else {
        return None;
    };
    if !keywords.is_empty()
        || !arguments.iter().all(|argument| {
            matches!(
                argument.kind,
                ExpressionKind::Text(_)
                    | ExpressionKind::Scalar(_)
                    | ExpressionKind::Bool(_)
                    | ExpressionKind::None
            )
        })
    {
        return None;
    }
    let ExpressionKind::Member(field, method) = &function.kind else {
        return None;
    };
    let ExpressionKind::Member(receiver, field) = &field.kind else {
        return None;
    };
    if !matches!(&receiver.kind, ExpressionKind::Name(name) if name == &definition.parameters[0].text)
    {
        return None;
    }
    Some((returned, field, method, arguments.len()))
}
