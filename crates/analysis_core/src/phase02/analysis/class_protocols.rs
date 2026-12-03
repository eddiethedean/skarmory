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

#[derive(Clone, PartialEq, Eq)]
pub(super) enum Argument {
    List,
    Future(futures::Future),
    Instance(SymbolId, Option<String>),
}

pub(super) struct TwistedEvent {
    root: Object,
    scope: ScopeId,
    at: Location,
    before: Location,
    registration: Option<(Vec<u8>, SymbolId)>,
}

struct MetadataInitializer<'a> {
    receiver: &'a Expression,
    lookup: &'a Expression,
    literal: &'a Expression,
    slot: &'a str,
    destination: &'a str,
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
        Value::Instance(class) => Some(Argument::Instance(
            *class,
            call.unittest_methods.get(name).cloned(),
        )),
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
        values
            .all(|value| value.as_ref() == Some(&first))
            .then_some(first)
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
        for (&parameter, expected) in &self.protocol_parameters {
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
                || callers
                    .any(|call| argument_at(call, &symbol.name.text).as_ref() != Some(expected))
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
            if let Some(argument @ Argument::Instance(class, _)) =
                self.protocol_argument(call.parameter)
                && let Argument::Instance(_, Some(method)) = &argument
                && self.retain_unittest_description(class, method, call.scope, call.at)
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
            if let Some(argument @ Argument::Instance(class, _)) =
                self.protocol_argument(call.parameter)
                && self.framework_class_role(class, &mut BTreeSet::new(), 0)
                    == Some(FrameworkClassRole::Unittest)
            {
                self.depend_on_protocol_argument(call.parameter, argument);
                self.record_formatting(
                    call.scope,
                    Value::Instance(class),
                    call.at,
                    Formatting::StrCall,
                );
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

    pub(super) fn unittest_method_name(
        &mut self,
        scope: ScopeId,
        receiver: &Expression,
        before: Location,
        depth: usize,
    ) -> Option<String> {
        if depth >= MAX_BINDING_CHAIN {
            return None;
        }
        match &receiver.kind {
            ExpressionKind::Call {
                function,
                arguments,
                keywords,
            } => {
                let Value::Callable(invocation) = self.probe_identity(scope, function, before)
                else {
                    return None;
                };
                if invocation.verified || !self.is_class(invocation.target) {
                    return None;
                }
                let selected = match (arguments.as_slice(), keywords.as_slice()) {
                    ([], []) => return Some("runTest".into()),
                    ([selected], []) => selected,
                    ([], [(name, selected)]) if name == "methodName" => selected,
                    _ => return None,
                };
                match self.probe_identity(scope, selected, before) {
                    Value::Text(method) => Some(method),
                    _ => None,
                }
            }
            ExpressionKind::Name(name) => {
                let id = self.lexical(scope, name, before)?;
                if self.binding_depends_on_branch(id, before) {
                    return None;
                }
                match self.symbols[id].binding {
                    Binding::Variable(Some(value), at) => {
                        self.unittest_method_name(self.symbols[id].scope, value, at, depth + 1)
                    }
                    Binding::Parameter => match self.protocol_argument(id)? {
                        Argument::Instance(_, method) => method,
                        _ => None,
                    },
                    _ => None,
                }
            }
            _ => None,
        }
    }

    pub(super) fn retain_unittest_description(
        &mut self,
        class: SymbolId,
        method: &str,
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
            || [
                "shortDescription",
                "_testMethodName",
                "_testMethodDoc",
                method,
            ]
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
            .find_map(|&body| self.local(body, method, END))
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
                .iter()
                .copied()
                .find_map(|body| self.local(body, initializer.slot, END));
            resolved
                && !self.source_class_lineage_may_change(class, (scope, at))
                && !self.source_instance_member_may_change(class, initializer.slot, (scope, at))
                && ["__getattribute__", "__getattr__"].into_iter().all(|hook| {
                    lineage
                        .iter()
                        .all(|&body| self.local(body, hook, END).is_none())
                })
                && slot.is_some_and(|slot| self.retain_callback_metadata(slot, scope, at))
                && self.dispatch_metadata_store(class, initializer.destination, (scope, at))
        } else {
            false
        };
        if !retained {
            self.scope_issue(
                scope,
                at,
                "unresolved_descriptor",
                "initializer metadata access or assignment is outside the bounded descriptor model",
            );
        }
    }

    fn dispatch_metadata_store(
        &mut self,
        class: SymbolId,
        destination: &str,
        access: (ScopeId, Location),
    ) -> bool {
        match self.class_member_at(class, "__setattr__", 0, Some(access)) {
            None => self
                .class_member_at(class, destination, 0, Some(access))
                .is_none(),
            Some(Value::Callable(setter))
                if !setter.verified
                    && matches!(self.symbols[setter.target].binding, Binding::Definition(definition, _)
                        if field_dispatch::plain_method(definition, 3)) =>
            {
                self.invoke(
                    access.0,
                    setter.bind_receiver(Receiver::Bound(class)),
                    "attribute_store_hook",
                    "certain",
                    access.1,
                );
                true
            }
            _ => false,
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
            && &name.text != parameter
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
            destination: member.as_str(),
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

    /// Locate a statement in the bounded synchronous execution of its module.
    /// Outer call sites come first so paths sort in execution order.
    pub(super) fn module_execution_paths(
        &self,
        scope: ScopeId,
        at: Location,
        depth: usize,
    ) -> Option<Vec<Vec<[usize; 2]>>> {
        if depth >= MAX_BINDING_CHAIN {
            return None;
        }
        let file = self.scopes[scope].file;
        if scope == file {
            return Some(vec![vec![position(at)]]);
        }
        let owner = self.scopes[scope].owner?;
        let mut paths = Vec::new();
        for call in self.direct_arguments.get(&owner)? {
            if call.conditional || !call.arguments_bound || self.scopes[call.caller].file != file {
                return None;
            }
            for mut caller in self.module_execution_paths(call.caller, call.at, depth + 1)? {
                if paths.len() >= 64 {
                    return None;
                }
                caller.push(position(at));
                paths.push(caller);
            }
        }
        Some(paths)
    }

    pub(super) fn twisted_put_child(&mut self, root: Object, call: CallArguments<'_>) -> bool {
        let [path, child] = call.positional else {
            return false;
        };
        if !call.keywords.is_empty() || self.branch_depth != 0 {
            return false;
        }
        let Some(path) = self.files[self.scopes[call.scope].file]
            .facts
            .registry_syntax
            .bytes_at(path.at)
            .map(<[u8]>::to_vec)
        else {
            return false;
        };
        let Value::Instance(class) = self.probe_identity(call.scope, child, call.before) else {
            return false;
        };
        if self.framework_class_role(class, &mut BTreeSet::new(), 0)
            != Some(FrameworkClassRole::TwistedResource)
        {
            return false;
        }
        self.twisted_events.push(TwistedEvent {
            root,
            scope: call.scope,
            at: call.at,
            before: call.before,
            registration: Some((path, class)),
        });
        true
    }

    pub(super) fn twisted_site(&mut self, call: CallArguments<'_>) -> bool {
        let [resource] = call.positional else {
            return false;
        };
        let access = (call.scope, call.before);
        if !call.keywords.is_empty()
            || self.branch_depth != 0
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
        self.twisted_events.push(TwistedEvent {
            root,
            scope: call.scope,
            at: call.at,
            before: call.before,
            registration: None,
        });
        true
    }

    pub(super) fn resolve_twisted_registrations(&mut self) {
        let events = std::mem::take(&mut self.twisted_events);
        let mut by_instance = BTreeMap::<_, Vec<_>>::new();
        for event in &events {
            let (scope, line, column) = event.root;
            let ordered_calls = self
                .module_execution_paths(event.scope, event.at, 0)
                .zip(self.module_execution_paths(scope, Location { line, column }, 0))
                .filter(|_| self.scopes[scope].file == self.scopes[event.scope].file)
                .and_then(|(paths, allocations)| {
                    paths
                        .into_iter()
                        .map(|path| {
                            let allocation = allocations
                                .iter()
                                .find(|allocation| {
                                    path.starts_with(&allocation[..allocation.len() - 1])
                                        && path >= **allocation
                                })?
                                .clone();
                            Some((allocation, path))
                        })
                        .collect::<Option<Vec<_>>>()
                });
            let Some(ordered_calls) = ordered_calls else {
                // Only surfaced if this scope is reached by another mechanism.
                self.scope_issue(
                    event.scope,
                    event.at,
                    "unresolved_registration",
                    "Twisted resource registration requires a bounded call order",
                );
                continue;
            };
            for (allocation, path) in ordered_calls {
                by_instance
                    .entry((event.root, allocation))
                    .or_default()
                    .push((path, event));
            }
        }
        for ordered in by_instance.values_mut() {
            ordered.sort_by(|(left, _), (right, _)| left.cmp(right));
            let mut children = BTreeMap::new();
            let mut active_sites: Vec<&TwistedEvent> = Vec::new();
            for &mut (_, event) in ordered {
                if let Some((path, class)) = &event.registration {
                    children.insert(path, *class);
                    // Site holds the original resource, so later writes also
                    // become visible to previously constructed sites.
                    for site in &active_sites {
                        self.retain_twisted_handlers(site, [*class]);
                    }
                } else {
                    self.retain_twisted_handlers(event, children.values().copied());
                    active_sites.push(event);
                }
            }
        }
    }

    fn retain_twisted_handlers(
        &mut self,
        site: &TwistedEvent,
        children: impl IntoIterator<Item = SymbolId>,
    ) {
        let access = (site.scope, site.before);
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
                self.scope_issue(
                    site.scope,
                    site.at,
                    "unresolved_registration",
                    "Twisted child dispatch requires unchanged resource classes",
                );
                continue;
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
                    self.scope_issue(
                        site.scope,
                        site.at,
                        "unresolved_registration",
                        "Twisted HTTP handler requires a plain source method",
                    );
                    continue;
                }
                self.invoke(
                    site.scope,
                    Invocation::ordinary(target).bind_receiver(Receiver::Bound(class)),
                    "twisted_http_dispatch",
                    "possible",
                    site.at,
                );
            }
        }
    }
}
