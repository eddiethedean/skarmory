//! Method dispatch on a fresh instance supplied to a source-owned wrapper.

use super::*;

pub(super) const OPAQUE_CALLBACK_ARGUMENT: &str = "opaque_callback_argument";

pub(super) const LITERAL_TEXT_CALL: &str = "source_provider_literal_text_call";
pub(super) const SHUTDOWN_REGISTRATION: &str = "atexit_provider_registration";
const SHUTDOWN_DISPATCH: &str = "atexit_provider_call";
const MAX_PROVIDER_CALLS: usize = 32;
const MAX_PROVIDER_ASSIGNMENTS: usize = 32;

#[derive(Clone, Copy)]
enum ProviderReceiver<'a> {
    Argument,
    Factory {
        expression: &'a Expression,
        before: Location,
        selector: &'a str,
    },
}

#[derive(Clone, Copy)]
pub(super) struct SourceProviderCall<'a> {
    scope: ScopeId,
    at: Location,
    receiver: ProviderReceiver<'a>,
    member: &'a str,
    supplied: &'a [Expression],
    literal_text_argument: bool,
    bound_wrapper: bool,
}

#[derive(Clone, Copy)]
pub(super) struct FreshProviderArgument {
    class: SymbolId,
    assignment: Option<(Location, Location)>,
}

pub(super) struct ShutdownProviderCall {
    caller: ScopeId,
    at: Location,
    class: SymbolId,
}

impl<'a> Graph<'a> {
    pub(super) fn record_shutdown_provider_call(
        &mut self,
        callback: &Value,
        call: CallArguments<'_>,
    ) -> bool {
        let (scope, at) = (call.scope, call.before);
        let Value::Callable(invocation) = callback else {
            return false;
        };
        let [_, receiver] = call.positional else {
            return false;
        };
        let owner = invocation.target;
        let Binding::Definition(wrapper, _) = self.symbols[owner].binding else {
            return false;
        };
        if !self.terminal_proofs
            || scope != self.scopes[scope].file
            || self.symbols[owner].scope != scope
            || invocation.verified
            || invocation.implicit_descriptor_receiver
            || !matches!(invocation.receiver, Receiver::Ordinary)
            || !call.keywords.is_empty()
            || !field_dispatch::plain_method(wrapper, 1)
            || !wrapper.annotations.is_empty()
            || !matches!(wrapper_return(wrapper), Some((_, returned, None))
                if provider_member(returned).is_some_and(|(receiver, _, args)|
                    receiver == wrapper.parameters[0].text && args.is_empty()))
        {
            return false;
        }
        let [import, prefix @ .., last] = self.scopes[scope].body else {
            return false;
        };
        let (StatementKind::Import(import), StatementKind::Evaluate(expr)) =
            (&import.kind, &last.kind)
        else {
            return false;
        };
        if position(expr.at) != position(call.at)
            || position(last.at) != position(at)
            || !matches!(&expr.kind, ExpressionKind::Call { function, .. }
                if matches!(&function.kind, ExpressionKind::Name(name) if name == &import.local.text))
            || !self.closed_atexit_provider(scope, import, at)
            || !prefix
                .iter()
                .all(|statement| self.quiet_atexit_prefix(scope, statement, owner, wrapper))
        {
            return false;
        }
        let Some(class) = self.plain_provider_constructor(scope, receiver, at) else {
            return false;
        };
        let access = (scope, END);
        if !self.plain_default_provider(class, access, &BTreeSet::new())
            || self.source_class_lineage_may_change(class, access)
            || self
                .class_member_at(class, "__del__", 0, Some(access))
                .is_some()
        {
            return false;
        }
        self.shutdown_provider_calls.insert(
            owner,
            ShutdownProviderCall {
                caller: scope,
                at,
                class,
            },
        );
        self.invoke(scope, *invocation, SHUTDOWN_REGISTRATION, "possible", at);
        true
    }

    fn closed_atexit_provider(&self, scope: ScopeId, import: &Import, at: Location) -> bool {
        let Some(project) = self.discovery else {
            return false;
        };
        let app = &self.files[scope];
        let access = (scope, at);
        if import.level != 0
            || import.member.as_deref() != Some("register")
            || import.wildcard_member
            || !project.root_flat_module_unambiguous(&app.path, &app.module)
            || !project.top_level_module_absent("atexit")
            || self.imported_module_write("atexit", access).is_some()
            || self
                .module_member_write("atexit", "register", access)
                .is_some()
        {
            return false;
        }
        if import.module == "atexit" {
            return self.files.len() == 1;
        }
        let Some(&provider) = self.modules.get(import.module.as_str()) else {
            return false;
        };
        let file = &self.files[provider];
        self.files.len() == 2
            && provider != scope
            && !super::super::wildcards::cpython_initial_module(&file.module)
            && project.root_flat_module_unambiguous(&file.path, &file.module)
            && matches!(self.scopes[provider].body, [Statement { kind: StatementKind::Import(reexport), .. }]
                if reexport.level == 0 && reexport.module == "atexit"
                    && reexport.member.as_deref() == Some("register")
                    && reexport.local.text == "register" && !reexport.wildcard_member)
    }

    fn quiet_atexit_prefix(
        &mut self,
        scope: ScopeId,
        statement: &Statement,
        owner: SymbolId,
        wrapper: &Definition,
    ) -> bool {
        match &statement.kind {
            StatementKind::Define(definition) => {
                std::ptr::eq(definition, wrapper) || quiet_atexit_class(definition)
            }
            StatementKind::Evaluate(Expression {
                kind:
                    ExpressionKind::Call {
                        function,
                        arguments,
                        keywords,
                    },
                ..
            }) if keywords.is_empty()
                && matches!(&function.kind, ExpressionKind::Name(name)
                    if self.local(scope, name, statement.at) == Some(owner)) =>
            {
                matches!(arguments.as_slice(), [argument]
                    if self.plain_provider_constructor(scope, argument, statement.at).is_some())
            }
            _ => false,
        }
    }

    pub(super) fn invoke_unpacked_source_provider(
        &mut self,
        callee: Value,
        call: CallArguments<'_>,
    ) -> bool {
        let Value::Callable(invocation) = callee else {
            return false;
        };
        let Binding::Definition(wrapper, scope) = self.symbols[invocation.target].binding else {
            return false;
        };
        if invocation.verified
            || !matches!(invocation.receiver, Receiver::Ordinary)
            || invocation.implicit_descriptor_receiver
            || self.scopes[scope].parent != Some(self.scopes[scope].file)
            || !field_dispatch::plain_method(wrapper, 1)
            || !matches!(wrapper_return(wrapper), Some((_, returned, None))
                if provider_member(returned).is_some_and(|(receiver, _, _)|
                    receiver == wrapper.parameters[0].text))
        {
            return false;
        }
        let argument = match (call.positional, call.keywords) {
            ([argument], []) => argument,
            ([], [(name, argument)]) if *name == wrapper.parameters[0].text => argument,
            _ => return false,
        };
        let Some(class) = self.plain_provider_constructor(call.scope, argument, call.before) else {
            return false;
        };
        let access = (call.scope, call.before);
        // The temporary receiver can release its last reference when the
        // call returns, so a finalizer would make this proof incomplete.
        if !self.plain_default_provider(class, access, &BTreeSet::new())
            || self
                .class_member_at(class, "__del__", 0, Some(access))
                .is_some()
        {
            return false;
        }
        self.unpacked_source_provider_calls
            .insert((call.scope, position(call.at)));
        self.call_invocation(invocation, call, "certain");
        true
    }

    pub(super) fn defer_source_provider_call(&mut self, scope: ScopeId, call: &Expression) -> bool {
        let row = &self.scopes[scope];
        let Some(owner) = row.owner else {
            return false;
        };
        let Binding::Definition(wrapper, _) = self.symbols[owner].binding else {
            return false;
        };
        let Some((returned_at, returned, initializer)) = wrapper_return(wrapper) else {
            return false;
        };
        let bound_wrapper = row.parent != Some(row.file);
        if !std::ptr::eq(returned, call)
            || bound_wrapper && !self.is_bound_source_provider_wrapper(owner)
        {
            return false;
        }
        let Some((receiver, member, supplied)) = provider_member_call(returned) else {
            return false;
        };
        if member.starts_with("__")
            || !supplied.iter().all(|argument| {
                matches!(
                    argument.kind,
                    ExpressionKind::Text(_)
                        | ExpressionKind::Scalar(_)
                        | ExpressionKind::Bool(_)
                        | ExpressionKind::None
                ) || self
                    .parameter_binding(scope, argument, returned_at)
                    .is_some()
            })
        {
            return false;
        }
        let receiver = match (initializer, &receiver.kind) {
            (Some(initializer), ExpressionKind::Name(name)) => {
                let StatementKind::Assign {
                    names,
                    value: Some(expression),
                    annotation: None,
                } = &initializer.kind
                else {
                    return false;
                };
                if !matches!(names.as_slice(), [assigned] if assigned.text == *name) {
                    return false;
                }
                self.factory_provider_receiver(scope, expression, initializer.at)
            }
            (None, ExpressionKind::Name(name))
                if wrapper
                    .parameters
                    .iter()
                    .any(|parameter| parameter.text == *name) =>
            {
                Some(ProviderReceiver::Argument)
            }
            (None, ExpressionKind::Call { .. }) if !bound_wrapper => {
                self.factory_provider_receiver(scope, receiver, returned_at)
            }
            _ => None,
        };
        let Some(receiver) = receiver else {
            return false;
        };
        self.source_provider_calls.insert(
            owner,
            SourceProviderCall {
                scope,
                at: returned.at,
                receiver,
                member,
                supplied,
                bound_wrapper,
                literal_text_argument: matches!(
                    supplied,
                    [Expression {
                        kind: ExpressionKind::Text(_),
                        ..
                    }]
                ),
            },
        );
        true
    }

    fn factory_provider_receiver(
        &self,
        scope: ScopeId,
        expression: &'a Expression,
        before: Location,
    ) -> Option<ProviderReceiver<'a>> {
        let ExpressionKind::Call {
            arguments,
            keywords,
            ..
        } = &expression.kind
        else {
            return None;
        };
        let [argument] = arguments.as_slice() else {
            return None;
        };
        let ExpressionKind::Name(selector) = &argument.kind else {
            return None;
        };
        (keywords.is_empty() && self.parameter_binding(scope, argument, before).is_some())
            .then_some(ProviderReceiver::Factory {
                expression,
                before,
                selector,
            })
    }

    pub(super) fn is_bound_source_provider_wrapper(&self, owner: SymbolId) -> bool {
        let scope = self.symbols[owner].scope;
        let Some(class) = self.scopes[scope].owner else {
            return false;
        };
        let Binding::Definition(wrapper, _) = self.symbols[owner].binding else {
            return false;
        };
        let Binding::Definition(class, _) = self.symbols[class].binding else {
            return false;
        };
        let [_, provider] = wrapper.parameters.as_slice() else {
            return false;
        };
        class.kind == DefinitionKind::Class
            && class.bases.is_empty()
            && !class.has_class_keywords()
            && class.decorators.is_empty()
            && body_without_docstring(class).iter().all(|statement| {
                matches!(&statement.kind, StatementKind::Define(method)
                    if method.kind == DefinitionKind::Function
                        && method.decorators.is_empty()
                        && !method.name.text.starts_with("__"))
            })
            && field_dispatch::plain_method(wrapper, 2)
            && matches!(wrapper_return(wrapper), Some((_, returned, None))
                if provider_member(returned).is_some_and(|(receiver, _, arguments)|
                    receiver == provider.text && arguments.iter().all(|argument|
                        matches!(argument.kind, ExpressionKind::Text(_) | ExpressionKind::Scalar(_) |
                            ExpressionKind::Bool(_) | ExpressionKind::None))))
    }

    pub(super) fn fresh_provider_argument(
        &mut self,
        wrapper: &Definition,
        call: CallArguments<'_>,
        values: &BTreeMap<String, Value>,
        receiver_offset: usize,
    ) -> Option<FreshProviderArgument> {
        let (_, returned, None) = wrapper_return(wrapper)? else {
            return None;
        };
        let (receiver, _, _) = provider_member(returned)?;
        let parameter = wrapper
            .parameters
            .iter()
            .skip(receiver_offset)
            .position(|parameter| parameter.text == receiver)?;
        let argument = call.positional.get(parameter).or_else(|| {
            call.keywords
                .iter()
                .find(|(name, _)| name == receiver)
                .map(|(_, value)| value)
        })?;
        let Some(Value::Instance(class)) = values.get(receiver) else {
            return None;
        };
        if let ExpressionKind::Name(name) = &argument.kind {
            let scope = call.scope;
            let row = &self.scopes[scope];
            // A standalone, single-argument module call has no other
            // operands that could execute after loading the named instance.
            if row.owner.is_some() || call.positional.len() + call.keywords.len() != 1 {
                return None;
            }
            let call_statement = row.body.get(
                row.body
                    .partition_point(|statement| position(statement.at) < position(call.before)),
            )?;
            let expression = match &call_statement.kind {
                StatementKind::Evaluate(expression) => expression,
                _ if receiver_offset == 1 => fresh_assignment(call_statement)?.1,
                _ => return None,
            };
            let ExpressionKind::Call { function, .. } = &expression.kind else {
                return None;
            };
            let plain_callee = match &function.kind {
                ExpressionKind::Name(_) => true,
                ExpressionKind::Member(receiver, _) if receiver_offset == 1 => {
                    matches!(receiver.kind, ExpressionKind::Name(_))
                }
                _ => false,
            };
            if position(call_statement.at) != position(call.before)
                || position(expression.at) != position(call.at)
                || !plain_callee
            {
                return None;
            }
            let binding = self.local(scope, name, call.before)?;
            let Binding::Variable(Some(initializer), assigned) = self.symbols[binding].binding
            else {
                return None;
            };
            let statement =
                row.body
                    .get(row.body.partition_point(|statement| {
                        position(statement.at) < position(assigned)
                    }))?;
            if position(statement.at) != position(assigned)
                || !matches!(fresh_assignment(statement), Some((target, value))
                    if target.text == *name && std::ptr::eq(value, initializer))
                || self.local(scope, name, assigned).is_some()
                || self.plain_provider_constructor(scope, initializer, assigned)? != *class
            {
                return None;
            }
            return Some(FreshProviderArgument {
                class: *class,
                assignment: Some((assigned, call.before)),
            });
        }
        (self.provider_constructor((call.scope, call.before), argument)? == *class).then_some(
            FreshProviderArgument {
                class: *class,
                assignment: None,
            },
        )
    }

    pub(super) fn provider_constructor(
        &mut self,
        (scope, before): (ScopeId, Location),
        expression: &Expression,
    ) -> Option<SymbolId> {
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
        let Value::Callable(constructor) = self.probe_identity(scope, function, before) else {
            return None;
        };
        (!constructor.verified).then_some(constructor.target)
    }

    pub(super) fn plain_provider_constructor(
        &mut self,
        scope: ScopeId,
        expression: &Expression,
        before: Location,
    ) -> Option<SymbolId> {
        if !matches!(&expression.kind, ExpressionKind::Call { function, .. }
            if matches!(function.kind, ExpressionKind::Name(_)))
        {
            return None;
        }
        let class = self.provider_constructor((scope, before), expression)?;
        (self.is_class(class) && self.source_provider_definition_precedes(class, (scope, before)))
            .then_some(class)
    }

    fn named_provider_stays_fresh(
        &mut self,
        scope: ScopeId,
        class: SymbolId,
        assigned: Location,
        called: Location,
        invalidated: &BTreeSet<SymbolId>,
    ) -> bool {
        // The receiver can outlive the call. Its finalizer can run when a
        // later assignment drops the last reference.
        if self
            .class_member_at(class, "__del__", 0, Some((scope, assigned)))
            .is_some()
        {
            return false;
        }

        let body = self.scopes[scope].body;
        let start = body.partition_point(|statement| position(statement.at) <= position(assigned));
        let end = body.partition_point(|statement| position(statement.at) < position(called));
        // Each intervening assignment has a new destination and an inert
        // initializer. This rules out escapes, reflection and releasing a
        // previous object. A new instance may also have a finalizer that
        // runs after the call.
        end.saturating_sub(start) <= MAX_PROVIDER_ASSIGNMENTS
            && body.get(start..end).is_some_and(|statements| {
                statements.iter().all(|statement| {
                    let Some((target, value)) = fresh_assignment(statement) else {
                        return false;
                    };
                    self.local(scope, &target.text, statement.at).is_none()
                        && (matches!(
                            value.kind,
                            ExpressionKind::Text(_)
                                | ExpressionKind::Scalar(_)
                                | ExpressionKind::Bool(_)
                                | ExpressionKind::None
                        ) || self
                            .plain_provider_constructor(scope, value, statement.at)
                            .is_some_and(|class| {
                                let access = (scope, statement.at);
                                self.plain_default_provider(class, access, invalidated)
                                    && self
                                        .class_member_at(class, "__del__", 0, Some(access))
                                        .is_none()
                            }))
                })
            })
    }

    pub(super) fn record_opaque_source_provider_arguments(&mut self, call: CallArguments<'_>) {
        let mut targets = BTreeSet::new();
        for expression in call
            .positional
            .iter()
            .chain(call.keywords.iter().map(|(_, value)| value))
        {
            if matches!(
                expression.kind,
                ExpressionKind::Name(_)
                    | ExpressionKind::Member(..)
                    | ExpressionKind::Call { .. }
                    | ExpressionKind::Sequence { .. }
                    | ExpressionKind::Dictionary(_)
            ) {
                let identity = self.probe_identity(call.scope, expression, call.before);
                collect_opaque_provider_arguments(&identity, &mut targets);
            }
        }
        let before = self.source_provider_opaque_arguments.len();
        self.source_provider_opaque_arguments.extend(targets);
        if before != self.source_provider_opaque_arguments.len() {
            self.source_provider_invalidated = None;
        }
    }

    pub(super) fn record_opaque_callback_argument(
        &mut self,
        function: &Expression,
        call: CallArguments<'_>,
    ) {
        let ExpressionKind::Name(name) = &function.kind else {
            return;
        };
        let LexicalBinding::Found(binding) =
            self.lexical_binding(call.scope, name, call.before, true)
        else {
            return;
        };
        let Binding::Import(import) = self.symbols[binding].binding else {
            return;
        };
        if import.level != 0
            || import.member.is_none()
            || self.modules.contains_key(import.module.as_str())
        {
            return;
        }
        for argument in call
            .positional
            .iter()
            .chain(call.keywords.iter().map(|(_, value)| value))
        {
            if matches!(
                argument.kind,
                ExpressionKind::Name(_) | ExpressionKind::Member(..)
            ) && let Value::Callable(actual) =
                self.probe_identity(call.scope, argument, call.before)
                && !actual.verified
                && matches!(self.symbols[actual.target].binding,
                    Binding::Definition(definition, _) if definition.kind == DefinitionKind::Function)
            {
                self.edge(
                    call.scope,
                    actual.target,
                    OPAQUE_CALLBACK_ARGUMENT,
                    "possible",
                );
            }
        }
    }

    pub(super) fn activate_source_provider_calls(
        &mut self,
        reach: &mut Reachability,
        pending: &mut VecDeque<Edge>,
        possible: bool,
    ) {
        let sites: Vec<_> = self
            .source_provider_calls
            .iter()
            .filter(|(_, site)| reach.scopes.contains(&site.scope))
            .map(|(&owner, &site)| (owner, site))
            .collect();
        if sites.is_empty() && self.source_factory_method_calls.is_empty() {
            return;
        }
        let invalidated = self.source_provider_invalidated.take().unwrap_or_else(|| {
            let mut invalidated = self.field_callback_replacements();
            invalidated.extend(self.escaped_field_callbacks());
            invalidated.extend(&self.source_provider_opaque_arguments);
            invalidated
        });
        self.activate_factory_method_calls(reach, pending, possible, &invalidated);
        for (owner, site) in sites {
            if invalidated.contains(&owner) {
                continue;
            }
            let factory = matches!(site.receiver, ProviderReceiver::Factory { .. });
            let mut calls: Vec<_> = self
                .direct_arguments
                .get(&owner)
                .into_iter()
                .flatten()
                .filter(|call| reach.scopes.contains(&call.caller))
                .take(MAX_PROVIDER_CALLS + 1)
                .map(|call| {
                    let bound = call.arguments_bound
                        && call.implicit_receiver == site.bound_wrapper
                        && !call.verified;
                    let receivers = bound
                        .then(|| match site.receiver {
                            ProviderReceiver::Argument => call
                                .fresh_provider
                                .map(|argument| vec![ProviderInput::Class(argument)]),
                            ProviderReceiver::Factory { selector, .. } => {
                                provider_choices(call.values.get(selector)?)
                            }
                        })
                        .flatten();
                    let scalar_arguments = factory.then(|| {
                        site.supplied
                            .iter()
                            .map(|argument| {
                                closures::inert_default(argument)
                                    || matches!(&argument.kind, ExpressionKind::Name(name)
                                        if call.values.get(name).is_some_and(factory_argument_is_scalar))
                            })
                            .collect::<Vec<_>>()
                    });
                    (
                        call.caller,
                        call.at,
                        call.conditional,
                        receivers,
                        call.bound_class,
                        false,
                        scalar_arguments,
                    )
                })
                .collect();
            if possible
                && let Some(call) = self.shutdown_provider_calls.get(&owner)
                && reach.scopes.contains(&call.caller)
            {
                calls.push((
                    call.caller,
                    call.at,
                    true,
                    Some(vec![ProviderInput::Class(FreshProviderArgument {
                        class: call.class,
                        assignment: None,
                    })]),
                    None,
                    true,
                    None,
                ));
            }
            if calls.is_empty() || calls.len() > MAX_PROVIDER_CALLS {
                reach.resolved_source_provider_calls.remove(&owner);
                continue;
            }
            let mut complete = !reach
                .evidence
                .range((owner, "", "")..)
                .take_while(|&&(target, _, _)| target == owner)
                .any(|&(_, kind, _)| {
                    !matches!(
                        kind,
                        "direct_call" | "type_reference" | SHUTDOWN_REGISTRATION
                    )
                });
            for (caller, at, conditional, input, bound_class, shutdown, scalar_arguments) in calls {
                let access = (caller, if shutdown { END } else { at });
                if site.bound_wrapper
                    && !bound_class.is_some_and(|class| {
                        self.plain_default_provider(class, access, &invalidated)
                            && !self.source_class_lineage_may_change(class, access)
                            && self
                                .class_member_at(class, "__del__", 0, Some(access))
                                .is_none()
                    })
                {
                    complete = false;
                    continue;
                }
                let Some(inputs) = input else {
                    complete = false;
                    continue;
                };
                let certainty = if possible || conditional || inputs.len() > 1 {
                    "possible"
                } else {
                    "certain"
                };
                for input in inputs {
                    let Some((target, receiver)) =
                        self.source_provider_target(site, input, access, &invalidated)
                    else {
                        complete = false;
                        continue;
                    };
                    let literal_text_dispatch = site.literal_text_argument
                        && matches!(self.symbols[target].binding, Binding::Definition(method, _)
                            if literal_text_method_parameter(method).is_some());
                    let unpacked = self
                        .unpacked_source_provider_calls
                        .contains(&(caller, position(at)));
                    if (shutdown
                        || unpacked
                        || factory
                        || site.bound_wrapper && !literal_text_dispatch)
                        && !self.source_provider_returns_scalar(target, &invalidated, 0)
                        && !scalar_arguments.as_deref().is_some_and(|arguments| {
                            self.factory_returns_inert_value(target, receiver.is_some(), arguments)
                        })
                    {
                        self.scope_issue(
                            caller,
                            at,
                            "unresolved_finalizer",
                            if shutdown {
                                "the shutdown provider call may return a value with an unmodeled finalizer"
                            } else if unpacked {
                                "the unpacked provider call may return a value with an unmodeled finalizer"
                            } else if factory {
                                "the factory provider call may return a value with an unmodeled finalizer"
                            } else {
                                "the bound provider call may return a value with an unmodeled finalizer"
                            },
                        );
                    }
                    if !shutdown {
                        self.direct.insert(target);
                    }
                    if let Some(class) = receiver {
                        reach
                            .deferred_method_receivers
                            .entry(target)
                            .or_default()
                            .insert(class);
                    }
                    let kind = if shutdown {
                        SHUTDOWN_DISPATCH
                    } else if literal_text_dispatch {
                        LITERAL_TEXT_CALL
                    } else {
                        "direct_call"
                    };
                    let finite_dispatch = !factory && !shutdown && receiver.is_none();
                    if finite_dispatch {
                        reach.source_dispatch_callers.insert((site.scope, target));
                    }
                    for kind in [
                        Some(kind),
                        factory.then_some(SOURCE_FACTORY_METHOD),
                        finite_dispatch.then_some(closed_type_registry::REFLECTED_CALL),
                    ]
                    .into_iter()
                    .flatten()
                    {
                        if !reach.evidence.contains(&(target, kind, certainty)) {
                            pending.push_back(Edge {
                                target,
                                kind,
                                certainty,
                            });
                        }
                    }
                }
            }
            if complete {
                reach.resolved_source_provider_calls.insert(owner);
            } else {
                reach.resolved_source_provider_calls.remove(&owner);
            }
        }
        self.source_provider_invalidated = Some(invalidated);
    }

    fn factory_returns_inert_value(
        &self,
        target: SymbolId,
        bound_receiver: bool,
        scalar_arguments: &[bool],
    ) -> bool {
        let Binding::Definition(method, _) = self.symbols[target].binding else {
            return false;
        };
        let [
            Statement {
                kind: StatementKind::Return(Some(returned)),
                ..
            },
        ] = body_without_docstring(method)
        else {
            return false;
        };
        let scalar_parameters: BTreeSet<_> = method
            .parameters
            .iter()
            .skip(usize::from(bound_receiver))
            .zip(scalar_arguments)
            .filter_map(|(parameter, &is_scalar)| is_scalar.then_some(parameter.text.as_str()))
            .collect();
        inert_factory_return(returned, &scalar_parameters, true, 0)
    }

    pub(super) fn source_provider_returns_scalar(
        &mut self,
        target: SymbolId,
        invalidated: &BTreeSet<SymbolId>,
        depth: usize,
    ) -> bool {
        if depth >= MAX_BINDING_CHAIN || invalidated.contains(&target) {
            return false;
        }
        let Binding::Definition(definition, scope) = self.symbols[target].binding else {
            return false;
        };
        let body = body_without_docstring(definition);
        if body.is_empty() {
            return true;
        }
        let [
            Statement {
                kind: StatementKind::Return(value),
                at,
            },
        ] = body
        else {
            return false;
        };
        let Some(value) = value else {
            return true;
        };
        match &value.kind {
            ExpressionKind::Text(_)
            | ExpressionKind::Scalar(_)
            | ExpressionKind::Bool(_)
            | ExpressionKind::None => true,
            ExpressionKind::Call {
                function,
                arguments,
                keywords,
            } if arguments.is_empty() && keywords.is_empty() => {
                let Value::Callable(callee) = self.probe_identity(scope, function, *at) else {
                    return false;
                };
                let Binding::Definition(helper, _) = self.symbols[callee.target].binding else {
                    return false;
                };
                !callee.verified
                    && matches!(callee.receiver, Receiver::Ordinary)
                    && !callee.implicit_descriptor_receiver
                    && field_dispatch::plain_method(helper, 0)
                    && self.source_provider_returns_scalar(callee.target, invalidated, depth + 1)
            }
            _ => false,
        }
    }

    fn source_provider_target(
        &mut self,
        site: SourceProviderCall<'a>,
        input: ProviderInput,
        access: (ScopeId, Location),
        invalidated: &BTreeSet<SymbolId>,
    ) -> Option<(SymbolId, Option<SymbolId>)> {
        let from_factory = matches!(site.receiver, ProviderReceiver::Factory { .. });
        let class = match (site.receiver, input) {
            (ProviderReceiver::Argument, ProviderInput::Class(argument)) => {
                if let Some((assigned, called)) = argument.assignment
                    && !self.named_provider_stays_fresh(
                        access.0,
                        argument.class,
                        assigned,
                        called,
                        invalidated,
                    )
                {
                    return None;
                }
                argument.class
            }
            (
                ProviderReceiver::Factory {
                    expression,
                    before,
                    selector,
                },
                ProviderInput::Text(text),
            ) => {
                let (class, factory) = self.literal_factory_instance(
                    site.scope,
                    expression,
                    before,
                    Some((selector, &text)),
                )?;
                if invalidated.contains(&factory)
                    || !self.source_provider_definition_precedes(factory, access)
                {
                    return None;
                }
                class
            }
            _ => return None,
        };
        if !self.source_provider_definition_precedes(class, access)
            || !self.plain_default_provider(class, access, invalidated)
            || (site.bound_wrapper || site.literal_text_argument || from_factory)
                && self
                    .class_member_at(class, "__del__", 0, Some(access))
                    .is_some()
        {
            return None;
        }
        let Some(Value::Callable(invocation)) =
            self.class_member_at(class, site.member, 0, Some(access))
        else {
            return None;
        };
        let Binding::Definition(method, _) = self.symbols[invocation.target].binding else {
            return None;
        };
        if invocation.verified
            || !matches!(invocation.receiver, Receiver::Ordinary)
            || invalidated.contains(&invocation.target)
        {
            return None;
        }
        if field_dispatch::plain_method(method, site.supplied.len() + 1)
            && !self.receiver_conflicts(invocation.bind_receiver(Receiver::Bound(class)))
        {
            return Some((invocation.target, Some(class)));
        }
        let direct_static = !from_factory
            && !site.bound_wrapper
            && !site.literal_text_argument
            && !self.source_instance_member_may_change(class, site.member, access)
            && self
                .class_member_at(class, "__del__", 0, Some(access))
                .is_none();
        if (from_factory || direct_static)
            && method.kind == DefinitionKind::Function
            && !method.is_generator
            && method.defaults.is_empty()
            && method.required_keyword_only_parameters.is_empty()
            && method.required_positional_parameter_count <= site.supplied.len()
            && (from_factory
                && method.simple_positional_parameters
                && method.parameters.len() == site.supplied.len()
                || !from_factory
                    && (method.has_variadic_positional_parameter
                        || method.positional_parameter_count == site.supplied.len()))
            && let [decorator] = method.decorators.as_slice()
            && let method_scope = self.symbols[invocation.target].scope
            && self.scopes[method_scope].owner == Some(class)
            && matches!(self.identity_with_dormant_declarations(method_scope, decorator, method.name.at, 0),
                Value::Provider(name) if name == "builtins.staticmethod")
            && self
                .module_member_write("builtins", "staticmethod", (method_scope, method.name.at))
                .is_none()
        {
            return Some((invocation.target, None));
        }
        None
    }

    pub(super) fn source_provider_definition_precedes(
        &self,
        target: SymbolId,
        (mut caller, mut at): (ScopeId, Location),
    ) -> bool {
        let binding = &self.symbols[target];
        if self.scopes[binding.scope].file != self.scopes[caller].file {
            // Imports from another module use the initialization graph's
            // existing check for cycles and unresolved imported bindings.
            return true;
        }
        // A nested caller can execute as soon as its outermost definition
        // becomes available. Check the earliest possible module location.
        while let Some(owner) = self.scopes[caller].owner {
            at = self.symbols[owner].name.at;
            caller = self.symbols[owner].scope;
        }
        position(binding.name.at) < position(at)
    }

    pub(super) fn report_source_provider_calls(&mut self, reach: &Reachability) {
        for (&owner, site) in &self.source_provider_calls {
            if reach.scopes.contains(&site.scope)
                && !reach.resolved_source_provider_calls.contains(&owner)
            {
                self.issues.push(
                    Issue::new(
                        "unresolved_call",
                        &self.files[self.scopes[site.scope].file].path,
                        "provider dispatch requires a bounded fresh instance",
                    )
                    .at(site.at),
                );
                if !site.bound_wrapper
                    && matches!(site.receiver, ProviderReceiver::Argument)
                    && reach.has_evidence(owner, "public_export")
                {
                    // A public caller can supply a module as the receiver. Name
                    // matches explain an abstention without creating call edges.
                    let candidates: Vec<_> = (0..self.files.len())
                        .filter_map(|file| {
                            let target = self.local(file, site.member, END)?;
                            (!reach.symbols.contains(&target)
                                && matches!(self.symbols[target].binding, Binding::Definition(definition, _)
                                    if matches!(definition.kind, DefinitionKind::Function | DefinitionKind::Coroutine)))
                            .then_some((file, target))
                        })
                        .take(MAX_PROVIDER_CALLS)
                        .collect();
                    for (file, target) in candidates {
                        let symbol = &self.symbols[target];
                        self.uncertainties.push(
                            Issue::new(
                                "unresolved_receiver_candidate",
                                &self.files[file].path,
                                "an unresolved public receiver can dispatch to this module member",
                            )
                            .at(symbol.name.at)
                            .with_symbol(symbol.name.text.clone(), self.full_name(target)),
                        );
                    }
                }
            }
        }
    }
}

fn factory_argument_is_scalar(value: &Value) -> bool {
    let scalar = |value: &Value| value.is_builtin_scalar() || matches!(value, Value::Integer(_));
    match value {
        Value::Alternatives(values) => {
            !values.is_empty() && values.len() <= MAX_PROVIDER_CALLS && values.iter().all(scalar)
        }
        _ => scalar(value),
    }
}

fn inert_factory_return(
    expression: &Expression,
    scalar_parameters: &BTreeSet<&str>,
    allow_containers: bool,
    depth: usize,
) -> bool {
    if depth >= MAX_BINDING_CHAIN {
        return false;
    }
    let scalar =
        |value: &Expression| inert_factory_return(value, scalar_parameters, false, depth + 1);
    let inert =
        |value: &Expression| inert_factory_return(value, scalar_parameters, true, depth + 1);
    match &expression.kind {
        ExpressionKind::Name(name) => scalar_parameters.contains(name.as_str()),
        // Lowering accepts only the default conversion and format specifier.
        ExpressionKind::FormattedString(parts) => parts.iter().all(scalar),
        ExpressionKind::Sequence { items, .. } if allow_containers => items.iter().all(inert),
        ExpressionKind::Dictionary(items) if allow_containers => {
            let (pairs, remainder) = items.as_chunks::<2>();
            remainder.is_empty() && pairs.iter().all(|[key, value]| scalar(key) && inert(value))
        }
        _ => closures::inert_default(expression),
    }
}

fn quiet_atexit_class(definition: &Definition) -> bool {
    definition.kind == DefinitionKind::Class
        && !definition.name.text.starts_with("__")
        && definition.decorators.is_empty()
        && definition.bases.is_empty()
        && !definition.has_class_keywords()
        && body_without_docstring(definition).iter().all(|statement| {
            matches!(&statement.kind, StatementKind::Define(method)
                if method.kind == DefinitionKind::Function && !method.name.text.starts_with("__")
                    && closures::passive_definition(method)
                    && module_import_timing::quiet_initializer_return(method))
        })
}

fn collect_opaque_provider_arguments(value: &Value, targets: &mut BTreeSet<SymbolId>) {
    match value {
        Value::Callable(invocation) if !invocation.verified => {
            targets.insert(invocation.target);
        }
        Value::Instance(class) => {
            targets.insert(*class);
        }
        Value::Mapping(values) | Value::Sequence(values) | Value::Alternatives(values) => {
            for value in values {
                collect_opaque_provider_arguments(value, targets);
            }
        }
        _ => {}
    }
}

enum ProviderInput {
    Class(FreshProviderArgument),
    Text(String),
}

fn provider_choices(value: &Value) -> Option<Vec<ProviderInput>> {
    fn text_input(value: &Value) -> Option<ProviderInput> {
        match value {
            Value::Text(text) => Some(ProviderInput::Text(text.clone())),
            _ => None,
        }
    }
    match value {
        Value::Alternatives(values) if !values.is_empty() && values.len() <= MAX_PROVIDER_CALLS => {
            values.iter().map(text_input).collect()
        }
        _ => Some(vec![text_input(value)?]),
    }
}

fn fresh_assignment(statement: &Statement) -> Option<(&Name, &Expression)> {
    let StatementKind::Assign {
        names,
        value: Some(value),
        annotation: None,
    } = &statement.kind
    else {
        return None;
    };
    let [target] = names.as_slice() else {
        return None;
    };
    Some((target, value))
}

fn wrapper_return(definition: &Definition) -> Option<(Location, &Expression, Option<&Statement>)> {
    if !field_dispatch::plain_method(definition, definition.parameters.len()) {
        return None;
    }
    let (returned, assignment) = match body_without_docstring(definition) {
        [returned] => (returned, None),
        [assignment, returned] => (returned, Some(assignment)),
        _ => return None,
    };
    let StatementKind::Return(Some(expression)) = &returned.kind else {
        return None;
    };
    Some((returned.at, expression, assignment))
}

pub(super) fn literal_text_method_parameter(method: &Definition) -> Option<&Name> {
    let [_, parameter] = method.parameters.as_slice() else {
        return None;
    };
    let (_, returned, None) = wrapper_return(method)? else {
        return None;
    };
    let (receiver, member, []) = provider_member(returned)? else {
        return None;
    };
    (receiver == parameter.text && matches!(member, "upper" | "lower")).then_some(parameter)
}

fn provider_member(expression: &Expression) -> Option<(&str, &str, &[Expression])> {
    let (receiver, member, arguments) = provider_member_call(expression)?;
    let ExpressionKind::Name(receiver) = &receiver.kind else {
        return None;
    };
    Some((receiver, member, arguments))
}

fn provider_member_call(expression: &Expression) -> Option<(&Expression, &str, &[Expression])> {
    let ExpressionKind::Call {
        function,
        arguments,
        keywords,
    } = &expression.kind
    else {
        return None;
    };
    let ExpressionKind::Member(receiver, member) = &function.kind else {
        return None;
    };
    keywords.is_empty().then_some((receiver, member, arguments))
}
