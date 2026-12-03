//! Source-ordered callbacks on bounded concurrent.futures instances.

use super::*;

pub(super) const ATTACHMENT: &str = "future_callback_attachment";
pub(super) const DISPATCH: &str = "future_callback_dispatch";

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Future {
    pub(super) site: Object,
    completed_by_executor: bool,
    task: Option<(Object, SymbolId)>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Completion {
    Result,
    Exception,
}

pub(super) const FUTURE_MODULE: &str = "concurrent.futures";
pub(super) const FUTURE_CLASS: &str = "concurrent.futures.Future";
pub(super) const THREAD_POOL: &str = "concurrent.futures.ThreadPoolExecutor";
pub(super) const EVENT_LOOP: &str = "asyncio.base_events.BaseEventLoop";
pub(super) const ASYNC_FUTURE: &str = "asyncio.futures.Future";
pub(super) const ASYNC_TASK: &str = "asyncio.tasks.Task";

pub(super) struct DefaultExecutor<'a> {
    pub(super) default_parameter: SymbolId,
    initializer: ScopeId,
    consumer: ScopeId,
    consumer_receiver: SymbolId,
    member: &'a str,
    submission: Location,
    stores: [Location; 2],
}

impl<'a> Graph<'a> {
    pub(super) fn index_default_executor(&mut self) -> Option<DefaultExecutor<'a>> {
        if self.files.len() != 1 || !self.terminal_proofs {
            return None;
        }
        let file = self.scopes.first()?;
        let [prefix @ .., declaration, terminal] = file.body else {
            return None;
        };
        if !prefix.iter().all(|statement| {
            matches!(&statement.kind, StatementKind::Import(import)
            if import.level == 0 && import.module == FUTURE_MODULE)
        }) {
            return None;
        }
        let StatementKind::Define(class) = &declaration.kind else {
            return None;
        };
        if class.kind != DefinitionKind::Class
            || class.has_class_keywords()
            || !class.decorators.is_empty()
            || !class.bases.is_empty()
        {
            return None;
        }
        let StatementKind::Evaluate(call) = &terminal.kind else {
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
        let ExpressionKind::Member(receiver, method) = &function.kind else {
            return None;
        };
        if !arguments.is_empty()
            || !keywords.is_empty()
            || method.starts_with('_')
            || !matches!(&receiver.kind, ExpressionKind::Call { function, arguments, keywords }
                if arguments.is_empty() && keywords.is_empty()
                    && matches!(&function.kind, ExpressionKind::Name(name) if name == &class.name.text))
        {
            return None;
        }
        let class_id = self.local(0, &class.name.text, terminal.at)?;
        let Binding::Definition(_, body) = self.symbols[class_id].binding else {
            return None;
        };
        let [_, _] = body_without_docstring(class) else {
            return None;
        };
        let init = self.local(body, "__init__", END)?;
        let consumer = self.local(body, method, END)?;
        let Binding::Definition(initializer, initializer_scope) = self.symbols[init].binding else {
            return None;
        };
        let Binding::Definition(consumer, consumer_scope) = self.symbols[consumer].binding else {
            return None;
        };
        let [owner, argument] = initializer.parameters.as_slice() else {
            return None;
        };
        if initializer.kind != DefinitionKind::Function
            || initializer.is_generator
            || !initializer.decorators.is_empty()
            || !initializer.simple_positional_parameters
            || !matches!(
                initializer.defaults.as_slice(),
                [Expression {
                    kind: ExpressionKind::None,
                    ..
                }]
            )
            || !field_dispatch::plain_method(consumer, 1)
        {
            return None;
        }
        let [
            Statement {
                kind:
                    StatementKind::If {
                        test,
                        body,
                        otherwise,
                    },
                ..
            },
        ] = body_without_docstring(initializer)
        else {
            return None;
        };
        let [external] = body.as_slice() else {
            return None;
        };
        let [default] = otherwise.as_slice() else {
            return None;
        };
        let (member, external_value) = executor_field_store(external, owner)?;
        let (default_member, default_value) = executor_field_store(default, owner)?;
        if default_member != member
            || member.starts_with("__")
            || !matches!(&test.kind, ExpressionKind::Name(name) if name == &argument.text)
            || !matches!(&external_value.kind, ExpressionKind::Name(name) if name == &argument.text)
            || !matches!(&default_value.kind, ExpressionKind::Call { function, arguments, keywords }
                if arguments.is_empty() && keywords.is_empty()
                    && matches!(self.probe_identity(initializer_scope, function, default.at),
                        Value::Provider(provider) if provider == THREAD_POOL))
            || !self.unchanged_future_provider((0, terminal.at), "ThreadPoolExecutor")
            || ["__init__", "__new__", "submit"].into_iter().any(|name| {
                self.module_member_write(THREAD_POOL, name, (0, END))
                    .is_some()
            })
        {
            return None;
        }
        let parameter = &consumer.parameters[0];
        let [submission, callbacks @ ..] = body_without_docstring(consumer) else {
            return None;
        };
        let StatementKind::Assign {
            names,
            value: Some(value),
            ..
        } = &submission.kind
        else {
            return None;
        };
        let [future_binding] = names.as_slice() else {
            return None;
        };
        if !matches!(&value.kind, ExpressionKind::Call { function, .. }
            if matches!(&function.kind, ExpressionKind::Member(executor, method)
                if method == "submit" && matches!(&executor.kind, ExpressionKind::Member(receiver, field)
                    if field == member && matches!(&receiver.kind, ExpressionKind::Name(name)
                        if name == &parameter.text))))
        {
            return None;
        }
        let mut registrations = 0;
        for statement in callbacks {
            let StatementKind::Define(callback) = &statement.kind else {
                return None;
            };
            if callback.kind != DefinitionKind::Function
                || !callback.defaults.is_empty()
                || !callback.annotations.is_empty()
            {
                return None;
            }
            match callback.decorators.as_slice() {
                [] => {}
                [
                    Expression {
                        kind: ExpressionKind::Member(receiver, method),
                        ..
                    },
                ] if method == "add_done_callback"
                    && matches!(&receiver.kind,
                        ExpressionKind::Name(name) if name == &future_binding.text) =>
                {
                    registrations += 1;
                }
                _ => return None,
            }
        }
        if registrations != 1 {
            return None;
        }
        Some(DefaultExecutor {
            default_parameter: *self.by_location.get(&(
                initializer_scope,
                argument.at.line,
                argument.at.column,
            ))?,
            initializer: initializer_scope,
            consumer: consumer_scope,
            consumer_receiver: *self.by_location.get(&(
                consumer_scope,
                parameter.at.line,
                parameter.at.column,
            ))?,
            member,
            submission: submission.at,
            stores: [external.at, default.at],
        })
    }

    pub(super) fn default_executor_consumer(&self, scope: ScopeId) -> bool {
        self.default_executor
            .as_ref()
            .is_some_and(|plan| plan.consumer == scope)
    }

    pub(super) fn default_executor_field(
        &self,
        scope: ScopeId,
        receiver: &Expression,
        member: &str,
        at: Location,
    ) -> bool {
        self.default_executor.as_ref().is_some_and(|plan| {
            plan.consumer == scope
                && plan.member == member
                && position(plan.submission) == position(at)
                && matches!(&receiver.kind, ExpressionKind::Name(name)
                if self.lexical(scope, name, at) == Some(plan.consumer_receiver))
        })
    }

    pub(super) fn default_executor_store(&self, scope: ScopeId, at: Location) -> bool {
        self.default_executor.as_ref().is_some_and(|plan| {
            plan.initializer == scope
                && plan
                    .stores
                    .iter()
                    .any(|saved| position(*saved) == position(at))
        })
    }

    pub(super) fn native_future(&self, scope: ScopeId, at: Location, submitted: bool) -> Value {
        Value::Future(Future {
            site: (self.scopes[scope].file, at.line, at.column),
            completed_by_executor: submitted,
            task: None,
        })
    }

    pub(super) fn new_event_loop(
        &self,
        scope: ScopeId,
        before: Location,
        at: Location,
    ) -> Option<Value> {
        (self.full_phase03_sources
            && self.terminal_proofs
            && scope == self.scopes[scope].file
            && self.native_class_provider_available("asyncio")
            && self
                .imported_module_write("asyncio", (scope, before))
                .is_none()
            && ["asyncio", "asyncio.events"].into_iter().all(|module| {
                self.module_member_write(module, "new_event_loop", (scope, before))
                    .is_none()
            }))
        .then_some(Value::EventLoop((scope, at.line, at.column)))
    }

    pub(super) fn event_loop_method(
        &self,
        site: Object,
        method: &str,
        access: (ScopeId, Location),
    ) -> Value {
        if matches!(method, "create_task" | "run_until_complete" | "close")
            && self.unchanged_class_provider(EVENT_LOOP, method, access)
        {
            Value::EventLoopMethod(site, method.into())
        } else {
            Value::Unknown
        }
    }

    pub(super) fn event_loop_task(
        &mut self,
        event_loop: Object,
        call: CallArguments<'_>,
    ) -> Option<Future> {
        let [coroutine] = call.positional else {
            return None;
        };
        if call.scope != self.scopes[call.scope].file
            || event_loop.0 != call.scope
            || !call.keywords.is_empty()
            || self.event_loop_closed_before(event_loop, call.before)
            || !self.unchanged_class_provider(ASYNC_TASK, "__init__", (call.scope, call.before))
        {
            return None;
        }
        let Value::Coroutine(invocation) = self.probe_identity(call.scope, coroutine, call.before)
        else {
            return None;
        };
        let Binding::Definition(definition, _) = self.symbols[invocation.target].binding else {
            return None;
        };
        if invocation.verified
            || !definition.parameters.is_empty()
            || !definition.decorators.is_empty()
            || !matches!(&coroutine.kind, ExpressionKind::Call { arguments, keywords, .. }
                if arguments.is_empty() && keywords.is_empty())
        {
            return None;
        }
        Some(Future {
            site: (call.scope, call.at.line, call.at.column),
            completed_by_executor: false,
            task: Some((event_loop, invocation.target)),
        })
    }

    pub(super) fn guarded_event_loop_run(
        &mut self,
        scope: ScopeId,
        run: &Expression,
        handler: &Expression,
        before: Location,
    ) -> bool {
        let ExpressionKind::Call {
            function,
            arguments,
            keywords,
        } = &run.kind
        else {
            return false;
        };
        let [argument] = arguments.as_slice() else {
            return false;
        };
        let Value::EventLoopMethod(event_loop, method) =
            self.probe_identity(scope, function, before)
        else {
            return false;
        };
        if method != "run_until_complete"
            || !keywords.is_empty()
            || scope != self.scopes[scope].file
            || self.branch_depth != 0
        {
            return false;
        }
        let Value::Future(future) = self.probe_identity(scope, argument, before) else {
            return false;
        };
        let Some((owner, coroutine)) = future.task else {
            return false;
        };
        let Binding::Definition(definition, body) = self.symbols[coroutine].binding else {
            return false;
        };
        let [
            Statement {
                kind: StatementKind::Raise(Some(exception)),
                at: raised,
            },
        ] = body_without_docstring(definition)
        else {
            return false;
        };
        let ExpressionKind::Call {
            function: exception_type,
            ..
        } = &exception.kind
        else {
            return false;
        };
        if event_loop != owner
            || self.event_loop_closed_before(event_loop, before)
            || !self.known_exception_value(
                CallArguments {
                    scope: body,
                    before: *raised,
                    at: exception.at,
                    positional: &[],
                    keywords: &[],
                },
                exception,
            )
            || !matches!(self.probe_identity(scope, handler, before), Value::Provider(caught)
                if matches!(self.probe_identity(body, exception_type, *raised),
                    Value::Provider(raised) if raised == caught))
        {
            return false;
        }
        self.walk_expression(scope, function, before, true);
        self.walk(scope, argument, before);
        self.walk(scope, handler, before);
        self.invoke(
            scope,
            Invocation::ordinary(coroutine),
            "asyncio_event_loop_task",
            "certain",
            run.at,
        );
        self.event_loop_turns
            .entry(event_loop)
            .or_default()
            .push(run.at);
        if !self.completed_futures.contains_key(&future) {
            self.complete_native_future(scope, future, Completion::Exception, run.at);
        }
        true
    }

    fn event_loop_closed_before(&self, event_loop: Object, before: Location) -> bool {
        self.closed_event_loops
            .get(&event_loop)
            .is_some_and(|&closed| position(closed) < position(before))
    }

    pub(super) fn unchanged_future_provider(
        &self,
        access: (ScopeId, Location),
        member: &str,
    ) -> bool {
        self.full_phase03_sources
            && self
                .discovery
                .is_some_and(|discovery| discovery.top_level_module_absent("concurrent"))
            && self.imported_module_write(FUTURE_MODULE, access).is_none()
            && self
                .module_member_write(FUTURE_MODULE, member, access)
                .is_none()
    }

    pub(super) fn future_member(
        &self,
        future: Future,
        member: &str,
        access: (ScopeId, Location),
    ) -> Value {
        if !matches!(
            member,
            "add_done_callback"
                | "set_result"
                | "set_exception"
                | "result"
                | "exception"
                | "cancelled"
        ) {
            return Value::Unknown;
        }
        match self.future_instance_write(future.site, member, access) {
            Some(mutations::MemberWriteValue::Replacement(value)) => return value,
            Some(_) => return Value::Unknown,
            None => {}
        }
        if if future.task.is_some() {
            [ASYNC_FUTURE, ASYNC_TASK]
                .into_iter()
                .any(|provider| self.module_member_write(provider, member, access).is_some())
        } else {
            self.module_member_write(FUTURE_CLASS, member, access)
                .is_some()
        } {
            return Value::Unknown;
        }
        Value::FutureMethod(future, member.into())
    }

    pub(super) fn future_callback(
        &mut self,
        scope: ScopeId,
        future: Future,
        target: SymbolId,
        at: Location,
    ) -> bool {
        let Binding::Definition(definition, body) = self.symbols[target].binding else {
            return false;
        };
        let [parameter] = definition.parameters.as_slice() else {
            return false;
        };
        let forwarded = self
            .protocol_parameters
            .iter()
            .any(|(&parameter, argument)| {
                self.symbols[parameter].scope == scope
                    && *argument == class_protocols::Argument::Future(future)
            });
        if (scope != self.scopes[scope].file
            && !self.default_executor_consumer(scope)
            && !forwarded)
            || future.site.0 != self.scopes[scope].file
            || self.branch_depth != 0
            || definition.kind != DefinitionKind::Function
            || definition.is_generator
            || !definition.simple_positional_parameters
            || !self.scopes[scope].body.iter().any(|statement| {
                matches!(&statement.kind, StatementKind::Define(candidate)
                    if position(candidate.name.at) == position(definition.name.at))
            })
        {
            return false;
        }
        self.edge(scope, target, ATTACHMENT, "certain");
        self.declaration_contracts.insert(target, ATTACHMENT);
        let argument = self.by_location[&(body, parameter.at.line, parameter.at.column)];
        self.future_callback_parameters
            .entry(argument)
            .and_modify(|current| {
                if *current != Some(future) {
                    *current = None;
                }
            })
            .or_insert(Some(future));
        if future.task.is_some() {
            self.asyncio_callbacks.push((scope, at, target, future));
            return true;
        }
        self.future_callbacks
            .entry(future)
            .or_default()
            .push(target);
        if future.completed_by_executor {
            self.invoke(
                scope,
                Invocation::ordinary(target),
                DISPATCH,
                "possible",
                at,
            );
        } else if self.completed_futures.contains_key(&future) {
            self.invoke(scope, Invocation::ordinary(target), DISPATCH, "certain", at);
        }
        true
    }

    pub(super) fn resolve_asyncio_callbacks(&mut self) {
        for (scope, at, target, future) in std::mem::take(&mut self.asyncio_callbacks) {
            let Some(&(_, completed_at)) = self.completed_futures.get(&future) else {
                continue;
            };
            let (event_loop, _) = future
                .task
                .expect("an asyncio callback is attached to a task");
            let Some(paths) = self.module_execution_paths(scope, at, 0) else {
                self.scope_issue(
                    scope,
                    at,
                    "unresolved_callback",
                    "asyncio callback dispatch requires a bounded event loop turn",
                );
                continue;
            };
            let dispatched = paths
                .iter()
                .filter(|path| {
                    self.event_loop_turns[&event_loop].iter().any(|&turn| {
                        path[0] < position(turn) && position(completed_at) <= position(turn)
                    })
                })
                .count();
            if dispatched != 0 {
                let certainty = if dispatched == paths.len() {
                    "certain"
                } else {
                    "possible"
                };
                self.invoke(scope, Invocation::ordinary(target), DISPATCH, certainty, at);
            }
        }
    }

    pub(super) fn future_result_raises(
        &mut self,
        scope: ScopeId,
        expression: &Expression,
        before: Location,
    ) -> bool {
        let ExpressionKind::Call {
            function,
            arguments,
            keywords,
        } = &expression.kind
        else {
            return false;
        };
        let ExpressionKind::Member(receiver, member) = &function.kind else {
            return false;
        };
        if member != "result" || !arguments.is_empty() || !keywords.is_empty() {
            return false;
        }
        let Some(parameter) = self.parameter_binding(scope, receiver, before) else {
            return false;
        };
        let Some(&Some(future)) = self.future_callback_parameters.get(&parameter) else {
            return false;
        };
        if !matches!(self.probe_identity(scope, function, before), Value::FutureMethod(receiver, _)
            if receiver == future)
            || !self
                .completed_futures
                .get(&future)
                .is_some_and(|&(completion, _)| completion == Completion::Exception)
        {
            return false;
        }

        self.future_exception_continuations
            .insert(parameter, (future, expression.at));
        true
    }

    pub(super) fn report_future_exception_continuations(&mut self, reach: &Reachability) {
        for (&parameter, &(future, at)) in &self.future_exception_continuations {
            let scope = self.symbols[parameter].scope;
            if !reach.scopes.contains(&scope) {
                continue;
            }
            let owner = self.scopes[scope]
                .owner
                .expect("a callback parameter belongs to its definition");
            if self.future_callback_parameters.get(&parameter) != Some(&Some(future))
                || reach
                    .evidence
                    .range((owner, "", "")..)
                    .take_while(|&&(target, _, _)| owner == target)
                    .any(|&(_, kind, _)| !matches!(kind, ATTACHMENT | DISPATCH))
            {
                self.issues.push(Issue::new(
                    "ambiguous_future_completion",
                    &self.files[self.scopes[scope].file].path,
                    "this callback may receive an argument outside the proven failed future dispatch",
                ).at(at));
            }
        }
    }

    pub(super) fn native_future_call(
        &mut self,
        future: Future,
        member: &str,
        call: CallArguments<'_>,
    ) -> bool {
        if !call.keywords.is_empty() {
            return false;
        }
        match (member, call.positional) {
            ("add_done_callback", [callback]) => {
                matches!(self.probe_identity(call.scope, callback, call.before), Value::Callable(invocation)
                    if matches!(invocation.receiver, Receiver::Ordinary) && !invocation.verified
                        && matches!(self.symbols[invocation.target].binding, Binding::Definition(definition, _)
                            if definition.decorators.is_empty())
                        && self.future_callback(call.scope, future, invocation.target, call.at))
            }
            ("set_result" | "set_exception", [value])
                if call.scope == self.scopes[call.scope].file
                    && future.site.0 == call.scope && future.task.is_none()
                    && self.branch_depth == 0
                    && (member == "set_result" || self.known_exception_value(call, value))
                    && self.scopes[call.scope].body.iter().any(|statement| {
                        position(statement.at) == position(call.before)
                            && matches!(&statement.kind, StatementKind::Evaluate(_))
                    }) =>
            {
                if future.completed_by_executor {
                    // Both an explicit completion and an earlier executor
                    // completion dispatch the callbacks. A terminal call has
                    // no later source whose reachability depends on the race.
                    if self.scopes[call.scope]
                        .body
                        .last()
                        .is_some_and(|statement| position(statement.at) == position(call.before))
                    {
                        return true;
                    }
                    self.scope_issue(
                        call.scope,
                        call.at,
                        "ambiguous_future_completion",
                        "setting the result can raise because the executor may have completed first",
                    );
                    return true;
                }
                let completion = if member == "set_exception" {
                    Completion::Exception
                } else {
                    Completion::Result
                };
                self.complete_native_future(call.scope, future, completion, call.at)
            }
            ("result" | "exception" | "cancelled", []) => self.scopes[call.scope].owner.is_some_and(|owner| {
                matches!(self.symbols[owner].binding, Binding::Definition(definition, _)
                    if matches!(definition.parameters.as_slice(), [parameter]
                        if self.future_callback_parameters.get(&self.by_location[&(call.scope, parameter.at.line, parameter.at.column)]) == Some(&Some(future))))
                    && self.declaration_contracts.get(&owner) == Some(&ATTACHMENT)
            }),
            _ => false,
        }
    }

    fn complete_native_future(
        &mut self,
        scope: ScopeId,
        future: Future,
        completion: Completion,
        at: Location,
    ) -> bool {
        if let std::collections::btree_map::Entry::Vacant(entry) =
            self.completed_futures.entry(future)
        {
            entry.insert((completion, at));
            let callbacks = self
                .future_callbacks
                .get(&future)
                .cloned()
                .unwrap_or_default();
            for target in callbacks {
                self.invoke(scope, Invocation::ordinary(target), DISPATCH, "certain", at);
            }
        } else {
            self.scope_issue(
                scope,
                at,
                "future_already_completed",
                "the future is already completed",
            );
        }
        true
    }

    fn known_exception_value(&mut self, call: CallArguments<'_>, value: &Expression) -> bool {
        let ExpressionKind::Call {
            function,
            arguments,
            keywords,
        } = &value.kind
        else {
            return false;
        };
        keywords.is_empty()
            && arguments.iter().all(closures::inert_default)
            && matches!(self.probe_identity(call.scope, function, call.before), Value::Provider(provider)
                if provider.strip_prefix("builtins.").is_some_and(|class|
                    matches!(class, "ValueError" | "TypeError" | "RuntimeError" | "Exception")
                    && self.module_member_write("builtins", class, (call.scope, call.before)).is_none()))
    }
}

fn executor_field_store<'a>(
    statement: &'a Statement,
    owner: &Name,
) -> Option<(&'a str, &'a Expression)> {
    let StatementKind::WriteAttribute {
        receiver,
        member,
        value: Some(value),
    } = &statement.kind
    else {
        return None;
    };
    matches!(&receiver.kind, ExpressionKind::Name(name) if name == &owner.text)
        .then_some((member.as_str(), value))
}
