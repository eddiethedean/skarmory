//! Discarded static method calls on a class supplied to a local function.

use super::*;

mod closed;

const MAX_WRAPPER_PREFIX: usize = 16;
type StaticParameterReplayIssue = (&'static str, Option<usize>, Option<usize>);
type StaticParameterReplays =
    BTreeMap<SymbolId, BTreeMap<(ScopeId, [usize; 2]), BTreeSet<StaticParameterReplayIssue>>>;

#[derive(Clone)]
pub(super) struct StaticParameterCall {
    scope: ScopeId,
    at: Location,
    parameter: SymbolId,
    member: String,
    prefix_reads: Vec<String>,
    arguments: Vec<StaticParameterArgument>,
}

#[derive(Clone)]
enum StaticParameterArgument {
    Value(Value),
    Parameter(SymbolId),
    MethodReturn {
        member: String,
        arguments: usize,
        at: Location,
    },
}

impl Graph<'_> {
    pub(super) fn record_class_argument_consumer(
        &mut self,
        scope: ScopeId,
        callee: SymbolId,
        value: &Value,
    ) {
        match value {
            Value::Callable(invocation) if self.is_class(invocation.target) => {
                self.class_argument_consumers
                    .entry(invocation.target)
                    .or_default()
                    .insert((scope, callee));
            }
            Value::Sequence(items) | Value::Mapping(items) | Value::Alternatives(items) => {
                for item in items {
                    self.record_class_argument_consumer(scope, callee, item);
                }
            }
            _ => {}
        }
    }

    pub(super) fn defer_static_parameter_call(
        &mut self,
        function: &Expression,
        expression: &Expression,
        call: CallArguments<'_>,
    ) -> bool {
        let row_owner = self.scopes[call.scope].owner;
        let row_parent = self.scopes[call.scope].parent;
        let row_file = self.scopes[call.scope].file;
        let row_body = self.scopes[call.scope].body;
        let ExpressionKind::Member(receiver, member) = &function.kind else {
            return false;
        };
        let (Some(owner), Some(parameter)) = (
            row_owner,
            self.parameter_binding(call.scope, receiver, call.before),
        ) else {
            return false;
        };
        let Binding::Definition(wrapper, _) = self.symbols[owner].binding else {
            return false;
        };
        if row_parent != Some(row_file)
            || self.symbols[parameter].scope != call.scope
            || wrapper.kind != DefinitionKind::Function
            || wrapper.is_generator
            || !wrapper.simple_positional_parameters
            || !wrapper.decorators.is_empty()
            || member.starts_with("__")
            || !call.keywords.is_empty()
            || !call.positional.iter().all(|argument| {
                self.static_parameter_argument(call.scope, argument, call.before, parameter)
                    .is_some()
            })
        {
            return false;
        }
        let arguments: Vec<_> = call
            .positional
            .iter()
            .map(|argument| {
                self.static_parameter_argument(call.scope, argument, call.before, parameter)
                    .expect("validated static parameter argument")
            })
            .collect();

        let mut prefix_reads = Vec::new();
        for statement in row_body.iter().take(MAX_WRAPPER_PREFIX + 1) {
            match &statement.kind {
                StatementKind::Evaluate(value)
                    if expression_is_call_descendant(value, expression) =>
                {
                    let site = StaticParameterCall {
                        scope: call.scope,
                        at: call.at,
                        parameter,
                        member: member.clone(),
                        prefix_reads,
                        arguments: arguments.clone(),
                    };
                    let unbounded_argument = site.arguments.iter().any(|argument| {
                        let StaticParameterArgument::Parameter(argument) = argument else {
                            return false;
                        };
                        let owner = self.scopes[self.symbols[*argument].scope].owner;
                        owner.is_some_and(|owner| {
                            self.direct_arguments
                                .get(&owner)
                                .is_some_and(|calls| !calls.is_empty())
                        }) && self.bounded_direct_parameter_value(*argument).is_none()
                    });
                    if unbounded_argument
                        && let Some(Value::Callable(class)) =
                            self.bounded_direct_parameter_value(parameter)
                        && self.is_class(class.target)
                        && let Some(target) = self.static_parameter_target(class.target, &site)
                    {
                        self.static_parameter_incomplete_methods.insert(target);
                        self.retain_unresolved_static_parameter_unpack(target);
                    }
                    self.static_parameter_calls.push(site);
                    return true;
                }
                StatementKind::Evaluate(value)
                    if self.static_parameter_calls.iter().any(|previous| {
                        previous.scope == call.scope && position(previous.at) == position(value.at)
                    }) => {}
                StatementKind::Evaluate(value) if literal_argument(value) => {}
                StatementKind::Assign {
                    names,
                    value: Some(value),
                    annotation: None,
                } if names
                    .iter()
                    .all(|name| name.text != self.symbols[parameter].name.text) =>
                {
                    match &value.kind {
                        ExpressionKind::Member(base, name)
                            if !name.starts_with("__")
                                && self.parameter_binding(call.scope, base, statement.at)
                                    == Some(parameter) =>
                        {
                            prefix_reads.push(name.clone());
                        }
                        _ if literal_argument(value)
                            || self
                                .parameter_binding(call.scope, value, statement.at)
                                .is_some() => {}
                        _ => return false,
                    }
                }
                _ => return false,
            }
        }
        false
    }

    fn static_parameter_argument(
        &mut self,
        scope: ScopeId,
        expression: &Expression,
        before: Location,
        parameter: SymbolId,
    ) -> Option<StaticParameterArgument> {
        if let Some(parameter) = self.parameter_binding(scope, expression, before) {
            return Some(StaticParameterArgument::Parameter(parameter));
        }
        if literal_argument(expression) {
            return Some(StaticParameterArgument::Value(
                self.identity(scope, expression, before, 0),
            ));
        }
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
        (keywords.is_empty()
            && !member.starts_with("__")
            && self.parameter_binding(scope, receiver, before) == Some(parameter))
        .then(|| StaticParameterArgument::MethodReturn {
            member: member.clone(),
            arguments: arguments.len(),
            at: expression.at,
        })
    }

    pub(super) fn activate_static_parameter_calls(
        &mut self,
        reach: &mut Reachability,
        pending: &mut VecDeque<Edge>,
    ) {
        self.activate_closed_class_calls(reach, pending);
        let mut expected_replays: BTreeMap<SymbolId, BTreeSet<(ScopeId, [usize; 2])>> =
            BTreeMap::new();
        let mut replayed = StaticParameterReplays::new();
        let mut incomplete_replays = BTreeSet::new();
        for index in 0..self.static_parameter_calls.len() {
            let site = &self.static_parameter_calls[index];
            if !reach.scopes.contains(&site.scope) {
                continue;
            }
            let owner = self.scopes[site.scope].owner.expect("function scope");
            let independently_reached = reach
                .evidence
                .range((owner, "", "")..)
                .take_while(|&&(target, _, _)| target == owner)
                .any(|&(_, kind, _)| !matches!(kind, "direct_call" | "type_reference"));
            let name = &self.symbols[site.parameter].name.text;
            let candidates: BTreeSet<_> = self
                .direct_arguments
                .get(&owner)
                .into_iter()
                .flatten()
                .filter(|call| reach.scopes.contains(&call.caller))
                .map(|call| match call.values.get(name) {
                    Some(Value::Callable(class))
                        if call.arguments_bound
                            && !call.implicit_receiver
                            && !class.verified
                            && matches!(class.receiver, Receiver::Ordinary) =>
                    {
                        Some(class.target)
                    }
                    _ => None,
                })
                .collect();
            let mut complete = !independently_reached && !candidates.is_empty();
            let site = site.clone();
            for class in candidates {
                if let Some(class) = class
                    && let Some(target) = self.static_parameter_target(class, &site)
                {
                    let site_key = (site.scope, position(site.at));
                    expected_replays.entry(target).or_default().insert(site_key);
                    let shared_class =
                        self.class_argument_consumers
                            .get(&class)
                            .is_some_and(|consumers| {
                                consumers.iter().any(|(scope, callee)| {
                                    reach.scopes.contains(scope) && *callee != owner
                                })
                            });
                    if independently_reached || shared_class {
                        complete = false;
                        incomplete_replays.insert(target);
                        self.static_parameter_incomplete_methods.insert(target);
                    } else if self.record_static_parameter_arguments(class, target, &site) {
                        let issues = self.replay_static_parameter_method(target, &site);
                        if !issues.is_empty() {
                            complete = false;
                            incomplete_replays.insert(target);
                            self.static_parameter_incomplete_methods.insert(target);
                            self.retain_unresolved_static_parameter_unpack(target);
                        }
                        replayed.entry(target).or_default().insert(site_key, issues);
                    } else {
                        complete = false;
                        incomplete_replays.insert(target);
                        self.static_parameter_incomplete_methods.insert(target);
                        self.retain_unresolved_static_parameter_unpack(target);
                    }
                    if !reach.has_evidence(target, "direct_call") {
                        pending.push_back(Edge {
                            target,
                            kind: "direct_call",
                            certainty: "possible",
                        });
                    }
                } else {
                    complete = false;
                }
            }
            if complete {
                reach.resolved_static_parameter_calls.insert(index);
            } else {
                reach.resolved_static_parameter_calls.remove(&index);
            }
        }
        for (target, expected) in expected_replays {
            let Some(contexts) = replayed.get(&target) else {
                continue;
            };
            if incomplete_replays.contains(&target)
                || self
                    .unmodeled_static_parameter_method_calls
                    .contains(&target)
                || contexts.keys().copied().collect::<BTreeSet<_>>() != expected
                || self.direct_arguments.get(&target).is_some_and(|calls| {
                    calls.iter().any(|call| {
                        reach.scopes.contains(&call.caller)
                            && !expected.contains(&(call.caller, position(call.at)))
                    })
                })
            {
                self.static_parameter_incomplete_methods.insert(target);
                self.retain_unresolved_static_parameter_unpack(target);
                continue;
            }
            let resolved_issues: BTreeSet<_> = contexts
                .values()
                .flat_map(|issues| issues.iter().copied())
                .collect();
            let Binding::Definition(_, scope) = self.symbols[target].binding else {
                continue;
            };
            self.scope_issues.retain(|(issue_scope, issue)| {
                *issue_scope != scope
                    || !matches!(
                        issue.kind,
                        "unresolved_call"
                            | "unresolved_constructor"
                            | "unresolved_unpack"
                            | "unresolved_formatting"
                    )
                    || resolved_issues.contains(&(issue.kind, issue.line, issue.column))
            });
        }
    }

    pub(super) fn remove_resolved_static_parameter_diagnostics(&mut self, reach: &Reachability) {
        let incomplete_scopes: BTreeSet<_> = self
            .static_parameter_incomplete_methods
            .iter()
            .filter_map(|&method| match self.symbols[method].binding {
                Binding::Definition(_, scope) => Some(scope),
                _ => None,
            })
            .collect();
        let proved: BTreeSet<_> = reach
            .resolved_static_parameter_calls
            .iter()
            .map(|&index| {
                let site = &self.static_parameter_calls[index];
                (site.scope, Some(site.at.line), Some(site.at.column))
            })
            .collect();
        self.scope_issues.retain(|(scope, issue)| {
            let closed_reason = matches!(
                (issue.kind, issue.message.as_str()),
                (
                    "unresolved_call",
                    "call target is outside the bounded model"
                ) | (
                    "unresolved_constructor",
                    "allocation result is outside the bounded class model"
                ) | (
                    "unresolved_unpack",
                    "assignment unpacking requires a bounded list or tuple value"
                ) | (
                    "unresolved_formatting",
                    "formatted string dispatch is outside the bounded model"
                )
            );
            if closed_reason
                && !incomplete_scopes.contains(scope)
                && let (Some(line), Some(column)) = (issue.line, issue.column)
                && reach
                    .closed_class_call_sites
                    .contains(&(*scope, [line, column], issue.kind))
            {
                return false;
            }
            issue.kind != "unresolved_call"
                || issue.message != "call target is outside the bounded model"
                || !proved.contains(&(*scope, issue.line, issue.column))
        });
        for target in self.static_parameter_incomplete_methods.clone() {
            self.retain_unresolved_static_parameter_unpack(target);
        }
    }

    fn retain_unresolved_static_parameter_unpack(&mut self, target: SymbolId) {
        let Binding::Definition(_, scope) = self.symbols[target].binding else {
            return;
        };
        let body = self.scopes[scope].body;
        let unpack_sites: Vec<_> = body
            .iter()
            .filter_map(|statement| {
                let value = match &statement.kind {
                    StatementKind::AssignUnpack { value, .. }
                    | StatementKind::GuardedLazyUnpack { value, .. } => value,
                    _ => return None,
                };
                let ExpressionKind::Call { function, .. } = &value.kind else {
                    return None;
                };
                let ExpressionKind::Member(_, member) = &function.kind else {
                    return None;
                };
                (member == "split").then_some(statement.at)
            })
            .collect();
        for at in unpack_sites {
            if self.scope_issues.iter().any(|(issue_scope, issue)| {
                *issue_scope == scope
                    && issue.kind == "unresolved_unpack"
                    && issue.line == Some(at.line)
                    && issue.column == Some(at.column)
            }) {
                continue;
            }
            self.scope_issue(
                scope,
                at,
                "unresolved_unpack",
                "assignment unpacking requires a bounded list or tuple value",
            );
        }
    }

    fn static_parameter_target(
        &mut self,
        class: SymbolId,
        site: &StaticParameterCall,
    ) -> Option<SymbolId> {
        let class_scope = self.static_parameter_class(class, site.scope)?;
        let access = Some((site.scope, site.at));
        for read in &site.prefix_reads {
            if !self
                .class_member_at(class, read, 0, access)
                .is_some_and(|value| value.is_builtin_scalar())
            {
                return None;
            }
        }
        self.static_parameter_method(
            class,
            class_scope,
            &site.member,
            site.arguments.len(),
            (site.scope, site.at),
        )
    }

    fn record_static_parameter_arguments(
        &mut self,
        class: SymbolId,
        target: SymbolId,
        site: &StaticParameterCall,
    ) -> bool {
        if self.direct_arguments.get(&target).is_some_and(|calls| {
            calls
                .iter()
                .any(|call| call.caller == site.scope && position(call.at) == position(site.at))
        }) {
            return true;
        }
        let Binding::Definition(definition, method_scope) = self.symbols[target].binding else {
            return false;
        };
        if definition.parameters.len() != site.arguments.len() {
            return false;
        }
        let mut values = BTreeMap::new();
        for (parameter, argument) in definition.parameters.iter().zip(&site.arguments) {
            let value = match argument {
                StaticParameterArgument::Value(value) => value.clone(),
                StaticParameterArgument::Parameter(parameter) => {
                    let Some(value) = self.bounded_direct_parameter_value(*parameter) else {
                        return false;
                    };
                    value
                }
                StaticParameterArgument::MethodReturn {
                    member,
                    arguments,
                    at,
                } => {
                    let Some(value) = self
                        .static_parameter_method_return(class, site.scope, member, *arguments, *at)
                    else {
                        return false;
                    };
                    value
                }
            };
            if value.contains_unknown() {
                return false;
            }
            values.insert(parameter.text.clone(), value);
        }
        let invalid_unpack = self.scopes[method_scope].body.iter().find_map(|statement| {
            let StatementKind::AssignUnpack { names, value } = &statement.kind else {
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
            let ExpressionKind::Member(receiver, member) = &function.kind else {
                return None;
            };
            let ExpressionKind::Name(parameter) = &receiver.kind else {
                return None;
            };
            if member != "split"
                || !keywords.is_empty()
                || !definition
                    .parameters
                    .iter()
                    .any(|candidate| candidate.text == *parameter)
            {
                return None;
            }
            let [
                Expression {
                    kind: ExpressionKind::Text(separator),
                    ..
                },
            ] = arguments.as_slice()
            else {
                return Some(statement.at);
            };
            let Some(Value::Text(text)) = values.get(parameter) else {
                return Some(statement.at);
            };
            literal_text::split_text(text, separator)
                .filter(|parts| parts.len() == names.len())
                .is_none()
                .then_some(statement.at)
        });
        if let Some(at) = invalid_unpack {
            self.scope_issue(
                method_scope,
                at,
                "unresolved_unpack",
                "assignment unpacking requires a bounded list or tuple value",
            );
            return false;
        }
        self.direct_arguments
            .entry(target)
            .or_default()
            .push(DirectArguments {
                caller: site.scope,
                at: site.at,
                implicit_receiver: false,
                bound_class: None,
                values,
                forwarded: BTreeMap::new(),
                fresh_text_dictionaries: BTreeSet::new(),
                list_arguments: BTreeSet::new(),
                unittest_methods: BTreeMap::new(),
                fresh_provider: None,
                fresh_scalar_receiver: None,
                verified: false,
                conditional: false,
                arguments_bound: true,
            });
        true
    }

    fn static_parameter_method_return(
        &mut self,
        class: SymbolId,
        caller: ScopeId,
        member: &str,
        arguments: usize,
        at: Location,
    ) -> Option<Value> {
        let class_scope = self.static_parameter_class(class, caller)?;
        let target =
            self.static_parameter_method(class, class_scope, member, arguments, (caller, at))?;
        let Binding::Definition(_, scope) = self.symbols[target].binding else {
            return None;
        };
        let expression = single_straight_line_return(self.scopes[scope].body)?;
        let previous = self
            .direct_argument_context
            .replace((target, caller, position(at)));
        let value = self.identity(scope, expression, expression.at, 0);
        self.direct_argument_context = previous;
        (!value.contains_unknown()).then_some(value)
    }

    fn replay_static_parameter_method(
        &mut self,
        target: SymbolId,
        site: &StaticParameterCall,
    ) -> BTreeSet<(&'static str, Option<usize>, Option<usize>)> {
        let Binding::Definition(_, scope) = self.symbols[target].binding else {
            return BTreeSet::new();
        };
        let body = self.scopes[scope].body;
        let first_new_issue = self.scope_issues.len();
        let previous =
            self.direct_argument_context
                .replace((target, site.scope, position(site.at)));
        self.suite(scope, body);
        self.direct_argument_context = previous;
        let invalid_unpacks: BTreeSet<_> = self.scope_issues[first_new_issue..]
            .iter()
            .filter(|(issue_scope, issue)| *issue_scope == scope && issue.kind == "invalid_unpack")
            .filter_map(|(_, issue)| Some((issue.line?, issue.column?)))
            .collect();
        if !invalid_unpacks.is_empty() {
            self.scope_issues.retain(|(issue_scope, issue)| {
                *issue_scope != scope
                    || issue.kind != "invalid_unpack"
                    || !issue
                        .line
                        .zip(issue.column)
                        .is_some_and(|at| invalid_unpacks.contains(&at))
            });
            for (line, column) in invalid_unpacks {
                self.scope_issue(
                    scope,
                    Location { line, column },
                    "unresolved_unpack",
                    "assignment unpacking requires a bounded list or tuple value",
                );
            }
        }
        let replayed_issues: BTreeSet<_> = self.scope_issues[first_new_issue..]
            .iter()
            .filter(|(issue_scope, issue)| {
                *issue_scope == scope
                    && matches!(
                        issue.kind,
                        "unresolved_call"
                            | "unresolved_constructor"
                            | "unresolved_unpack"
                            | "unresolved_formatting"
                    )
            })
            .map(|(_, issue)| (issue.kind, issue.line, issue.column))
            .collect();
        replayed_issues
    }

    fn static_parameter_class(&mut self, class: SymbolId, caller: ScopeId) -> Option<ScopeId> {
        let symbol = &self.symbols[class];
        let Binding::Definition(definition, class_scope) = symbol.binding else {
            return None;
        };
        if definition.kind != DefinitionKind::Class
            || !definition.bases.is_empty()
            || definition.has_class_keywords()
            || !definition.decorators.is_empty()
            || !self.scopes[symbol.scope]
                .class_bodies
                .contains(&class_scope)
            || self
                .failed_terminal_modules
                .contains(&self.scopes[symbol.scope].file)
            || self.dormant_classes.contains(&class)
            || self.subclassed.contains(&class)
            || self.has_unmodeled_class_write(class)
            || !self.class_discovery_writes(class, caller).is_empty()
        {
            return None;
        }
        for statement in body_without_docstring(definition) {
            match &statement.kind {
                StatementKind::Define(method)
                    if method.kind == DefinitionKind::Function
                        && !method.name.text.starts_with("__")
                        && method.decorators.iter().all(|decorator| {
                            is_staticmethod(self, class_scope, decorator, statement.at)
                        }) => {}
                StatementKind::Assign {
                    value: Some(value),
                    annotation: None,
                    ..
                } if self
                    .probe_identity(class_scope, value, statement.at)
                    .is_builtin_scalar() => {}
                _ => return None,
            }
        }
        Some(class_scope)
    }

    fn static_parameter_method(
        &mut self,
        class: SymbolId,
        class_scope: ScopeId,
        member: &str,
        arguments: usize,
        access: (ScopeId, Location),
    ) -> Option<SymbolId> {
        let Value::Callable(invocation) = self.class_member_at(class, member, 0, Some(access))?
        else {
            return None;
        };
        let Binding::Definition(method, _) = self.symbols[invocation.target].binding else {
            return None;
        };
        let [decorator] = method.decorators.as_slice() else {
            return None;
        };
        (self.symbols[invocation.target].scope == class_scope
            && !invocation.verified
            && matches!(invocation.receiver, Receiver::Ordinary)
            && method.kind == DefinitionKind::Function
            && !method.is_generator
            && method.simple_positional_parameters
            && method.parameters.len() == arguments
            && is_staticmethod(self, class_scope, decorator, method.name.at))
        .then_some(invocation.target)
    }
}

fn literal_argument(value: &Expression) -> bool {
    matches!(
        value.kind,
        ExpressionKind::Text(_)
            | ExpressionKind::Scalar(_)
            | ExpressionKind::Bool(_)
            | ExpressionKind::None
    )
}

fn expression_is_call_descendant(root: &Expression, target: &Expression) -> bool {
    if std::ptr::eq(root, target) {
        return true;
    }
    match &root.kind {
        ExpressionKind::Member(receiver, _) => expression_is_call_descendant(receiver, target),
        ExpressionKind::Call {
            function,
            arguments,
            keywords,
        } => {
            expression_is_call_descendant(function, target)
                || arguments
                    .iter()
                    .chain(keywords.iter().map(|(_, value)| value))
                    .any(|value| expression_is_call_descendant(value, target))
        }
        _ => false,
    }
}

fn single_straight_line_return(body: &[Statement]) -> Option<&Expression> {
    let mut result = None;
    for statement in body {
        match &statement.kind {
            StatementKind::Return(Some(expression)) if result.is_none() => {
                result = Some(expression);
            }
            StatementKind::Assign { .. }
            | StatementKind::AssignUnpack { .. }
            | StatementKind::Evaluate(_) => {}
            _ => return None,
        }
    }
    result
}

fn is_staticmethod(
    graph: &mut Graph<'_>,
    scope: ScopeId,
    expression: &Expression,
    before: Location,
) -> bool {
    graph
        .module_member_write("builtins", "staticmethod", (scope, before))
        .is_none()
        && matches!(graph.probe_identity(scope, expression, before), Value::Provider(name)
            if name == "builtins.staticmethod")
}
