//! Provider-owned class slots and explicit Twisted resource registration.

use super::*;

pub(super) const RESOURCE: &str = "twisted.web.resource.Resource";
pub(super) const SITE: &str = "twisted.web.server.Site";
pub(super) const CALLBACK_METADATA: &str = "callback_metadata_read";
const HTTP_METHODS: &[&str] = &[
    "render_CONNECT",
    "render_DELETE",
    "render_GET",
    "render_HEAD",
    "render_OPTIONS",
    "render_PATCH",
    "render_POST",
    "render_PUT",
    "render_TRACE",
];

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Argument {
    List,
    Future(futures::Future),
    Instance(SymbolId),
}

struct MetadataInitializer<'a> {
    receiver: &'a Expression,
    lookup: &'a Expression,
    literal: &'a Expression,
    slot: &'a str,
    operation: Location,
    selected: &'a Expression,
    write: Location,
}

fn argument_at(call: &DirectArguments, name: &str) -> Option<Argument> {
    if !call.arguments_bound || call.verified {
        return None;
    }
    if call.list_arguments.contains(name) {
        return Some(Argument::List);
    }
    match call.values.get(name)? {
        Value::Future(future) => Some(Argument::Future(*future)),
        Value::Instance(class) => Some(Argument::Instance(*class)),
        _ => None,
    }
}

impl<'a> Graph<'a> {
    pub(super) fn protocol_argument(&self, parameter: SymbolId) -> Option<Argument> {
        if !self.full_phase03_sources || !self.terminal_proofs {
            return None;
        }
        let symbol = &self.symbols[parameter];
        let owner = self.scopes[symbol.scope].owner?;
        let calls = self.direct_arguments.get(&owner)?;
        let mut values = calls
            .iter()
            .map(|call| argument_at(call, &symbol.name.text));
        let first = values.next()??;
        values.all(|value| value == Some(first)).then_some(first)
    }

    pub(super) fn depend_on_protocol_argument(&mut self, parameter: SymbolId, argument: Argument) {
        if !self.probing_identity {
            self.protocol_parameters.insert(parameter, argument);
        }
    }

    pub(super) fn report_unbounded_protocol_arguments(
        &mut self,
        reachable: &BTreeSet<ScopeId>,
        escaped: &BTreeSet<SymbolId>,
    ) {
        for (&parameter, &expected) in &self.protocol_parameters {
            let symbol = &self.symbols[parameter];
            let owner = self.scopes[symbol.scope]
                .owner
                .expect("parameter has a definition");
            if !reachable.contains(&symbol.scope) {
                continue;
            }
            let mut callers = self.direct_arguments[&owner]
                .iter()
                .filter(|call| reachable.contains(&call.caller))
                .peekable();
            if escaped.contains(&owner)
                || callers.peek().is_none()
                || callers.any(|call| argument_at(call, &symbol.name.text) != Some(expected))
            {
                self.issues.push(Issue::new(
                    "unresolved_call",
                    &self.files[self.scopes[symbol.scope].file].path,
                    "protocol argument can arrive through an invocation outside the bounded model",
                ).at(symbol.name.at));
            }
        }
    }

    pub(super) fn protocol_method_arguments(
        &mut self,
        callee: SymbolId,
        call: CallArguments<'_>,
    ) -> bool {
        if !matches!(self.symbols[callee].binding, Binding::Definition(definition, _)
            if field_dispatch::plain_method(definition, call.positional.len() + 1))
            || !call.keywords.is_empty()
            || call.positional.is_empty()
        {
            return false;
        }
        self.scopes[self.symbols[callee].scope]
            .owner
            .is_some_and(|class| {
                self.list_initialized_class(class, (call.scope, call.before))
                    .is_some()
            })
            || call.positional.iter().any(|argument| {
                matches!(
                    self.probe_identity(call.scope, argument, call.before),
                    Value::Future(_)
                )
            })
    }

    pub(super) fn resolve_protocol_metadata(&mut self) {
        for call in std::mem::take(&mut self.deferred_metadata_reads) {
            if let Some(argument @ Argument::Instance(class)) =
                self.protocol_argument(call.parameter)
                && self.retain_unittest_description(class, call.scope, call.at)
            {
                self.depend_on_protocol_argument(call.parameter, argument);
            } else {
                self.scope_issue(
                    call.scope,
                    call.at,
                    "unresolved_call",
                    "shortDescription requires a proven unittest receiver",
                );
            }
        }
        for call in std::mem::take(&mut self.deferred_text_formatting) {
            if let Some(argument @ Argument::Instance(class)) =
                self.protocol_argument(call.parameter)
                && self.framework_class_role(class, &mut BTreeSet::new(), 0)
                    == Some(FrameworkClassRole::Unittest)
            {
                self.depend_on_protocol_argument(call.parameter, argument);
                self.record_formatting(call.scope, Value::Instance(class), call.at, false);
            }
        }
    }

    pub(super) fn exact_list_expression(
        &self,
        scope: ScopeId,
        expression: &Expression,
        before: Location,
        depth: usize,
    ) -> bool {
        if depth >= MAX_BINDING_CHAIN {
            return false;
        }
        match &expression.kind {
            ExpressionKind::Sequence { list, .. } => *list,
            ExpressionKind::Name(name)
                if let Some(id) = self.lexical(scope, name, before)
                    && self.symbols[id].scope == scope
                    && !self.binding_depends_on_branch(id, before)
                    && let Binding::Variable(Some(value), at) = self.symbols[id].binding =>
            {
                self.exact_list_expression(scope, value, at, depth + 1)
            }
            _ => false,
        }
    }

    pub(super) fn walk_protocol_append(
        &mut self,
        function: &Expression,
        call: CallArguments<'_>,
    ) -> bool {
        let ExpressionKind::Member(receiver, member) = &function.kind else {
            return false;
        };
        let [value] = call.positional else {
            return false;
        };
        if member != "append" || !call.keywords.is_empty() {
            return false;
        }
        let exact = if let Some(parameter) =
            self.parameter_binding(call.scope, receiver, call.before)
            && self.protocol_argument(parameter) == Some(Argument::List)
        {
            self.depend_on_protocol_argument(parameter, Argument::List);
            true
        } else {
            self.initialized_list_member(call.scope, receiver, call.before)
        };
        if !exact {
            return false;
        }
        self.walk(call.scope, receiver, call.before);
        self.walk(call.scope, value, call.before);
        let stored = self.identity(call.scope, value, call.before, 0);
        self.expose(call.scope, stored, "stored_list_value", call.at);
        true
    }

    pub(super) fn retain_unittest_description(
        &mut self,
        class: SymbolId,
        scope: ScopeId,
        at: Location,
    ) -> bool {
        let roles = ["unittest.TestCase", "unittest.case.TestCase"];
        let Some((lineage, provider)) = roles.into_iter().find_map(|provider| {
            let (lineage, resolved) = self.class_lineage_to_provider(class, provider);
            resolved.then_some((lineage, provider))
        }) else {
            return false;
        };
        if !["__init__", "__new__", "shortDescription"]
            .into_iter()
            .all(|member| self.unchanged_class_provider(provider, member, (scope, at)))
            || ["shortDescription", "_testMethodName", "runTest"]
                .into_iter()
                .any(|member| self.source_instance_member_may_change(class, member, (scope, at)))
            || lineage.iter().any(|&body| {
                self.scopes[body]
                    .owner
                    .is_none_or(|owner| self.source_class_may_change(owner, (scope, at)))
                    || [
                        "shortDescription",
                        "__init__",
                        "__new__",
                        "_testMethodName",
                        "__getattribute__",
                        "__getattr__",
                    ]
                    .into_iter()
                    .any(|member| self.local(body, member, END).is_some())
            })
        {
            return false;
        }
        let Some(slot) = lineage
            .iter()
            .find_map(|&body| self.local(body, "runTest", END))
        else {
            return false;
        };
        self.retain_callback_metadata(slot, scope, at)
    }

    fn retain_callback_metadata(&mut self, slot: SymbolId, scope: ScopeId, at: Location) -> bool {
        let declaration = self.symbols[slot].scope;
        if self.binding_depends_on_branch(slot, END) {
            return false;
        }
        let callback = match self.symbols[slot].binding {
            Binding::Variable(Some(value), before) => {
                let stored = if let ExpressionKind::Call {
                    function,
                    arguments,
                    keywords,
                } = &value.kind
                    && let [argument] = arguments.as_slice()
                    && keywords.is_empty()
                    && matches!(self.probe_identity(declaration, function, before),
                        Value::Provider(provider) if provider == "builtins.staticmethod")
                    && self
                        .module_member_write("builtins", "staticmethod", (declaration, before))
                        .is_none()
                {
                    argument
                } else {
                    value
                };
                match self.probe_identity(declaration, stored, before) {
                    Value::Callable(invocation)
                        if !invocation.verified
                            && !self.is_class(invocation.target)
                            && !self.source_function_may_change(invocation.target, (scope, at)) =>
                    {
                        Some(invocation.target)
                    }
                    Value::ConstantFunction | Value::NullaryConstantFunction => None,
                    _ => return false,
                }
            }
            Binding::Definition(definition, _)
                if definition.kind == DefinitionKind::Function
                    && definition.decorators.is_empty()
                    && !self.source_function_may_change(slot, (scope, at)) =>
            {
                Some(slot)
            }
            _ => return false,
        };
        self.edge(scope, slot, CALLBACK_METADATA, "certain");
        if let Some(function) = callback.filter(|&function| function != slot) {
            self.edge(scope, function, CALLBACK_METADATA, "certain");
        }
        true
    }

    pub(super) fn walk_metadata_initializer(&mut self, scope: ScopeId) -> bool {
        let Some(initializer) = self.callback_metadata_initializer(scope) else {
            return false;
        };
        // The constructor's bound receiver is checked at each allocation.
        self.walk_expression(scope, initializer.lookup, initializer.operation, true);
        self.walk(scope, initializer.receiver, initializer.operation);
        self.walk(scope, initializer.literal, initializer.operation);
        self.walk(scope, initializer.selected, initializer.write);
        if let Some(parameter) =
            self.parameter_binding(scope, initializer.receiver, initializer.operation)
        {
            self.read.insert(parameter);
        }
        true
    }

    pub(super) fn check_metadata_initializer(
        &mut self,
        invocation: Invocation,
        scope: ScopeId,
        at: Location,
    ) {
        if self.symbols[invocation.target].name.text != "__init__" {
            return;
        }
        let Binding::Definition(_, body) = self.symbols[invocation.target].binding else {
            return;
        };
        let Some(initializer) = self.callback_metadata_initializer(body) else {
            return;
        };
        let retained = if let Some(class) = invocation.receiver.supplied() {
            let (lineage, resolved) = self.class_lineage(class);
            let slot = lineage
                .into_iter()
                .find_map(|body| self.local(body, initializer.slot, END));
            resolved
                && !self.source_class_lineage_may_change(class, (scope, at))
                && !self.source_instance_member_may_change(class, initializer.slot, (scope, at))
                && slot.is_some_and(|slot| self.retain_callback_metadata(slot, scope, at))
        } else {
            false
        };
        if !retained {
            self.scope_issue(
                scope,
                at,
                "unresolved_descriptor",
                "initializer metadata access requires an unchanged source callback slot",
            );
        }
    }

    fn callback_metadata_initializer(&mut self, scope: ScopeId) -> Option<MetadataInitializer<'a>> {
        let initializer = self.scopes[scope].owner?;
        let Binding::Definition(definition, _) = self.symbols[initializer].binding else {
            return None;
        };
        if definition.name.text != "__init__" || !field_dispatch::plain_method(definition, 1) {
            return None;
        }
        let [assignment, write] = body_without_docstring(definition) else {
            return None;
        };
        let StatementKind::Assign {
            names,
            value:
                Some(Expression {
                    kind:
                        ExpressionKind::Call {
                            function: lookup,
                            arguments,
                            keywords,
                        },
                    ..
                }),
            annotation: None,
        } = &assignment.kind
        else {
            return None;
        };
        let ([name], [receiver, literal]) = (names.as_slice(), arguments.as_slice()) else {
            return None;
        };
        let ExpressionKind::Text(field) = &literal.kind else {
            return None;
        };
        let StatementKind::WriteAttribute {
            receiver: samereceiver,
            member,
            value:
                Some(Expression {
                    kind: ExpressionKind::Member(selected, metadata),
                    ..
                }),
        } = &write.kind
        else {
            return None;
        };
        let parameter = &definition.parameters[0].text;
        (keywords.is_empty()
            && metadata == "__doc__"
            && !field.starts_with("__")
            && !member.starts_with("__")
            && matches!(&receiver.kind, ExpressionKind::Name(name) if name == parameter)
            && matches!(&samereceiver.kind, ExpressionKind::Name(name) if name == parameter)
            && matches!(&selected.kind, ExpressionKind::Name(selected) if selected == &name.text)
            && matches!(self.probe_identity(scope, lookup, assignment.at),
                Value::Provider(provider) if provider == "builtins.getattr")
            && self
                .module_member_write("builtins", "getattr", (scope, assignment.at))
                .is_none())
        .then_some(MetadataInitializer {
            receiver,
            lookup,
            literal,
            selected,
            slot: field.as_str(),
            operation: assignment.at,
            write: write.at,
        })
    }

    pub(super) fn list_initializer_field(
        &self,
        scope: ScopeId,
        statement: &Statement,
    ) -> Option<&'a str> {
        let initializer = self.scopes[scope].owner?;
        let owner = self.scopes[self.symbols[initializer].scope].owner?;
        let Binding::Definition(class, _) = self.symbols[owner].binding else {
            return None;
        };
        let Binding::Definition(definition, _) = self.symbols[initializer].binding else {
            return None;
        };
        let [candidate] = body_without_docstring(definition) else {
            return None;
        };
        let StatementKind::WriteAttribute {
            receiver,
            member,
            value: Some(value),
        } = &candidate.kind
        else {
            return None;
        };
        (class.bases.is_empty() && class.decorators.is_empty() && !class.has_class_keywords()
            && definition.name.text == "__init__" && field_dispatch::plain_method(definition, 1)
            && std::ptr::eq(candidate, statement) && !member.starts_with("__")
            && matches!(&receiver.kind, ExpressionKind::Name(receiver) if receiver == &definition.parameters[0].text)
            && matches!(&value.kind, ExpressionKind::Sequence { items, list: true } if items.is_empty()))
            .then_some(member.as_str())
    }

    fn initialized_list_member(
        &mut self,
        scope: ScopeId,
        expression: &Expression,
        at: Location,
    ) -> bool {
        let ExpressionKind::Member(receiver, name) = &expression.kind else {
            return false;
        };
        let Some(parameter) = self.parameter_binding(scope, receiver, at) else {
            return false;
        };
        let Some(&class) = self.instance_receivers.get(&parameter) else {
            return false;
        };
        self.list_initialized_class(class, (scope, at)) == Some(name.as_str())
            && !self.source_instance_member_may_change(class, name, (scope, at))
    }

    pub(super) fn list_initialized_class(
        &mut self,
        class: SymbolId,
        access: (ScopeId, Location),
    ) -> Option<&'a str> {
        let Binding::Definition(definition, class_scope) = self.symbols[class].binding else {
            return None;
        };
        if !definition.bases.is_empty()
            || !definition.decorators.is_empty()
            || definition.has_class_keywords()
            || self.source_class_may_change(class, access)
        {
            return None;
        }
        let initializer = self.local(class_scope, "__init__", END)?;
        let Binding::Definition(_, body) = self.symbols[initializer].binding else {
            return None;
        };
        let [statement] = self.scopes[body].body else {
            return None;
        };
        self.list_initializer_field(body, statement)
    }
    pub(super) fn unchanged_class_provider(
        &self,
        provider: &str,
        member: &str,
        access: (ScopeId, Location),
    ) -> bool {
        let Some((module, class)) = provider.rsplit_once('.') else {
            return false;
        };
        let root = module.split('.').next().unwrap_or(module);
        self.full_phase03_sources
            && self.native_class_provider_available(root)
            && self.imported_module_write(module, access).is_none()
            && self.module_member_write(module, class, access).is_none()
            && self.module_member_write(provider, member, access).is_none()
    }

    pub(super) fn collect_pydantic_config_class(&mut self, class: SymbolId, body: ScopeId) {
        let symbol = &self.symbols[class];
        let Binding::Definition(definition, _) = symbol.binding else {
            return;
        };
        let access = (symbol.scope, definition.name.at);
        let [base] = definition.bases.as_slice() else {
            return;
        };
        let Value::Provider(provider) = self.probe_identity(access.0, base, access.1) else {
            return;
        };
        if framework_class_provider(&provider) != Some(FrameworkClassRole::PydanticModel)
            || !self.unchanged_class_provider(&provider, "__init_subclass__", access)
            || !definition.decorators.is_empty()
            || definition.has_class_keywords()
            || self.has_unmodeled_class_write(class)
            || self.local(body, "model_config", END).is_some()
        {
            return;
        }
        let Some(config) = self.local(body, "Config", END) else {
            return;
        };
        if !self.is_class(config)
            || self.binding_depends_on_branch(config, END)
            || self
                .class_discovery_write(class, "Config", access.0)
                .is_some()
        {
            return;
        }
        self.edge(
            body,
            config,
            frameworks::CLASS_ATTRIBUTE_DECLARATION,
            "certain",
        );
    }

    pub(super) fn twisted_put_child(&mut self, root: Object, call: CallArguments<'_>) -> bool {
        let [path, child] = call.positional else {
            return false;
        };
        if !call.keywords.is_empty()
            || !self.files[self.scopes[call.scope].file]
                .facts
                .registry_syntax
                .bytes
                .contains(&position(path.at))
        {
            return false;
        }
        let Value::Instance(class) = self.probe_identity(call.scope, child, call.before) else {
            return false;
        };
        if self.framework_class_role(class, &mut BTreeSet::new(), 0)
            != Some(FrameworkClassRole::TwistedResource)
        {
            return false;
        }
        self.twisted_children.entry(root).or_default().insert(class);
        true
    }

    pub(super) fn twisted_site(&mut self, call: CallArguments<'_>) -> bool {
        let [resource] = call.positional else {
            return false;
        };
        let access = (call.scope, call.before);
        if !call.keywords.is_empty()
            || !self.unchanged_class_provider(SITE, "__init__", access)
            || !self.unchanged_class_provider(RESOURCE, "render", access)
            || !self.unchanged_class_provider(RESOURCE, "getChildWithDefault", access)
        {
            return false;
        }
        let Value::TwistedResource(root) = self.probe_identity(call.scope, resource, call.before)
        else {
            return false;
        };
        let children = self
            .twisted_children
            .get(&root)
            .cloned()
            .unwrap_or_default();
        for class in children {
            let (lineage, resolved) = self.class_lineage_to_provider(class, RESOURCE);
            if !resolved
                || lineage.iter().any(|&body| {
                    self.scopes[body]
                        .owner
                        .is_none_or(|class| self.source_class_may_change(class, access))
                        || ["render", "__getattr__", "__getattribute__"]
                            .into_iter()
                            .any(|member| self.local(body, member, END).is_some())
                })
            {
                return false;
            }
            for &member in HTTP_METHODS {
                let Some(target) = lineage
                    .iter()
                    .find_map(|&body| self.local(body, member, END))
                else {
                    continue;
                };
                if !matches!(self.symbols[target].binding, Binding::Definition(definition, _)
                    if field_dispatch::plain_method(definition, 2))
                {
                    return false;
                }
                self.invoke(
                    call.scope,
                    Invocation::ordinary(target).bind_receiver(Receiver::Bound(class)),
                    "twisted_http_dispatch",
                    "possible",
                    call.at,
                );
            }
        }
        true
    }
}
