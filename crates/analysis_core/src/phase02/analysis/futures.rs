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

impl<'a> Graph<'a> {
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
        if scope != self.scopes[scope].file
            || future.site.0 != scope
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
