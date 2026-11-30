//! Source-ordered callbacks on bounded concurrent.futures instances.

use super::*;

pub(super) const ATTACHMENT: &str = "future_callback_attachment";
pub(super) const DISPATCH: &str = "future_callback_dispatch";

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Future {
    pub(super) site: Object,
    completed_by_executor: bool,
}

pub(super) const FUTURE_MODULE: &str = "concurrent.futures";
pub(super) const FUTURE_CLASS: &str = "concurrent.futures.Future";
pub(super) const THREAD_POOL: &str = "concurrent.futures.ThreadPoolExecutor";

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
        })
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
        if !matches!(member, "add_done_callback" | "set_result" | "result") {
            return Value::Unknown;
        }
        match self.future_instance_write(future.site, member, access) {
            Some(mutations::MemberWriteValue::Replacement(value)) => return value,
            Some(_) => return Value::Unknown,
            None => {}
        }
        if self
            .module_member_write(FUTURE_CLASS, member, access)
            .is_some()
        {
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
        if (scope != self.scopes[scope].file && !self.default_executor_consumer(scope))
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
        if definition.decorators.len() == 1 {
            let argument = self.by_location[&(body, parameter.at.line, parameter.at.column)];
            self.future_callback_parameters.insert(argument, future);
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
        } else if self.completed_futures.contains(&future) {
            self.invoke(scope, Invocation::ordinary(target), DISPATCH, "certain", at);
        }
        true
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
            ("set_result", [_])
                if call.scope == self.scopes[call.scope].file
                    && future.site.0 == call.scope
                    && self.branch_depth == 0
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
                if !self.completed_futures.insert(future) {
                    self.scope_issue(
                        call.scope,
                        call.at,
                        "future_already_completed",
                        "setting the result raises because the future is already completed",
                    );
                    return true;
                }
                let callbacks: Vec<_> = self
                    .future_callbacks
                    .get(&future)
                    .into_iter()
                    .flatten()
                    .copied()
                    .collect();
                for target in callbacks {
                    self.invoke(
                        call.scope,
                        Invocation::ordinary(target),
                        DISPATCH,
                        "certain",
                        call.at,
                    );
                }
                true
            }
            ("result", []) => self.scopes[call.scope].owner.is_some_and(|owner| {
                matches!(self.symbols[owner].binding, Binding::Definition(definition, _)
                    if definition.decorators.len() == 1)
                    && self.declaration_contracts.get(&owner) == Some(&ATTACHMENT)
            }),
            _ => false,
        }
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
