//! Evaluate the portions of bounded comprehensions that run immediately.

use super::*;

const MAX_COMPREHENSION_STEPS: usize = 128;

struct Evaluation<'a> {
    scope: ScopeId,
    before: Location,
    at: Location,
    form: ComprehensionForm,
    elements: &'a [Expression],
    remaining: usize,
}

impl<'a> Graph<'a> {
    pub(super) fn scalar_comprehension_assignment_value(
        &self,
        scope: ScopeId,
        name: &str,
        binding: SymbolId,
        before: Location,
    ) -> Option<Value> {
        let symbol = self.symbols.get(binding)?;
        if symbol.scope != scope || symbol.name.text != name {
            return None;
        }
        let Binding::Variable(Some(stored), _) = symbol.binding else {
            return None;
        };
        let ExpressionKind::IterationVariable(stored_target) = stored.kind else {
            return None;
        };
        let target_at = position(symbol.name.at);
        self.scopes[scope]
            .body
            .iter()
            .filter(|statement| position(statement.at) < position(before))
            .find_map(|statement| {
                let StatementKind::Assign {
                    names,
                    value: Some(value),
                    annotation: None,
                } = &statement.kind
                else {
                    return None;
                };
                if names.len() != 1 {
                    return None;
                }
                let ExpressionKind::Comprehension {
                    form: ComprehensionForm::List,
                    iterators,
                    elements,
                } = &value.kind
                else {
                    return None;
                };
                let [iterator] = iterators.as_slice() else {
                    return None;
                };
                let [element] = elements.as_slice() else {
                    return None;
                };
                let ExpressionKind::NamedAssignment {
                    name: assigned,
                    value: assigned_value,
                } = &element.kind
                else {
                    return None;
                };
                let ExpressionKind::IterationVariable(element_target) = assigned_value.kind else {
                    return None;
                };
                if assigned.text != name
                    || position(assigned.at) != target_at
                    || !std::ptr::eq(assigned_value.as_ref(), stored)
                    || position(stored_target) != position(iterator.target)
                    || position(element_target) != position(iterator.target)
                    || !iterator.unpacked_targets.is_empty()
                    || !iterator.filters.is_empty()
                {
                    return None;
                }
                let ExpressionKind::Sequence { items, .. } = &iterator.iterable.kind else {
                    return None;
                };
                if items.is_empty()
                    || items.len() > MAX_COMPREHENSION_STEPS
                    || !items.iter().all(|item| {
                        matches!(
                            item.kind,
                            ExpressionKind::None
                                | ExpressionKind::Bool(_)
                                | ExpressionKind::Scalar(_)
                                | ExpressionKind::Text(_)
                        )
                    })
                {
                    return None;
                }
                match &items.last()?.kind {
                    ExpressionKind::None => Some(Value::None),
                    ExpressionKind::Bool(value) => Some(Value::Bool(*value)),
                    ExpressionKind::Scalar(_) => Some(Value::Scalar),
                    ExpressionKind::Text(value) => Some(Value::Text(value.clone())),
                    _ => None,
                }
            })
    }

    pub(super) fn fresh_instance_comprehension(
        &mut self,
        scope: ScopeId,
        expression: &Expression,
        before: Location,
    ) -> Option<Vec<Value>> {
        let ExpressionKind::Comprehension {
            form: ComprehensionForm::List,
            iterators,
            elements,
        } = &expression.kind
        else {
            return None;
        };
        let [iterator] = iterators.as_slice() else {
            return None;
        };
        let ExpressionKind::Sequence { items, .. } = &iterator.iterable.kind else {
            return None;
        };
        let [element] = elements.as_slice() else {
            return None;
        };
        if !iterator.filters.is_empty()
            || items.len() > MAX_COMPREHENSION_STEPS
            || !items.iter().all(|item| {
                matches!(
                    item.kind,
                    ExpressionKind::None
                        | ExpressionKind::Bool(_)
                        | ExpressionKind::Scalar(_)
                        | ExpressionKind::Text(_)
                )
            })
            || self.scopes[scope]
                .owner
                .is_some_and(|owner| self.is_class(owner))
        {
            return None;
        }
        if items.is_empty() {
            return Some(Vec::new());
        }
        let class = self.plain_provider_constructor(scope, element, before)?;
        let access = (scope, before);
        if !self.plain_default_provider(class, access, &BTreeSet::new()) {
            return None;
        }
        let (lineage, resolved) = self.class_lineage(class);
        let file = self.scopes[scope].file;
        // A consumer of the list can invoke an element's special methods.
        // The generic sequence and export models do not track that dispatch.
        (resolved
            && lineage.iter().all(|&body| {
                let row = &self.scopes[body];
                let owner = row.owner.expect("class body has an owner");
                // A write after the allocation can still affect a later consumer.
                !self.source_class_may_change(owner, (file, END))
                    && row
                        .names
                        .keys()
                        .all(|name| !(name.starts_with("__") && name.ends_with("__")))
            })
            && self
                .class_member_at(class, "__del__", 0, Some(access))
                .is_none())
        .then(|| vec![Value::Instance(class); items.len()])
    }

    pub(super) fn fresh_scalar_comprehension(
        &mut self,
        scope: ScopeId,
        expression: &Expression,
        before: Location,
    ) -> Option<Vec<Value>> {
        let ExpressionKind::Comprehension {
            form: ComprehensionForm::List,
            iterators,
            elements,
        } = &expression.kind
        else {
            return None;
        };
        let [iterator] = iterators.as_slice() else {
            return None;
        };
        let ExpressionKind::Sequence { items, .. } = &iterator.iterable.kind else {
            return None;
        };
        let [element] = elements.as_slice() else {
            return None;
        };
        match &element.kind {
            ExpressionKind::IterationVariable(binding)
                if position(*binding) == position(iterator.target) => {}
            ExpressionKind::NamedAssignment { name, value }
                if matches!(value.kind, ExpressionKind::IterationVariable(binding)
                    if position(binding) == position(iterator.target)) =>
            {
                let target = self.scopes[scope]
                    .names
                    .get(name.text.as_str())?
                    .iter()
                    .copied()
                    .find(|&id| position(self.symbols[id].name.at) == position(name.at))?;
                let symbol = &self.symbols[target];
                let stores_iteration_value = match symbol.binding {
                    Binding::Variable(None, _) => true,
                    Binding::Variable(Some(stored), _) => std::ptr::eq(stored, value.as_ref()),
                    _ => false,
                };
                if symbol.scope != scope || !stores_iteration_value {
                    return None;
                }
            }
            _ => return None,
        }
        if !iterator.unpacked_targets.is_empty()
            || !iterator.filters.is_empty()
            || items.len() > MAX_COMPREHENSION_STEPS
            || !items.iter().all(|item| {
                matches!(
                    item.kind,
                    ExpressionKind::None
                        | ExpressionKind::Bool(_)
                        | ExpressionKind::Scalar(_)
                        | ExpressionKind::Text(_)
                )
            })
        {
            return None;
        }
        let mut values = Vec::with_capacity(items.len());
        for item in items {
            let value = match &item.kind {
                ExpressionKind::None => Value::None,
                ExpressionKind::Bool(value) => Value::Bool(*value),
                ExpressionKind::Scalar(_) => Value::Scalar,
                ExpressionKind::Text(value) => Value::Text(value.clone()),
                _ => return None,
            };
            self.iteration_locals
                .push((position(iterator.target), value));
            let element = self.identity(scope, element, before, 0);
            self.iteration_locals.pop();
            if !element.is_builtin_scalar() {
                return None;
            }
            values.push(element);
        }
        Some(values)
    }

    pub(super) fn fresh_text_strip_comprehension(
        &mut self,
        scope: ScopeId,
        expression: &Expression,
        before: Location,
    ) -> Option<Vec<Value>> {
        let ExpressionKind::Comprehension {
            form: ComprehensionForm::List,
            iterators,
            elements,
        } = &expression.kind
        else {
            return None;
        };
        let [iterator] = iterators.as_slice() else {
            return None;
        };
        if !iterator.unpacked_targets.is_empty()
            || iterator.filters.iter().any(|filter| {
                !matches!(filter.kind, ExpressionKind::IterationVariable(binding)
                    if position(binding) == position(iterator.target))
            })
            || !matches!(
                self.identity(scope, &iterator.iterable, before, 0),
                Value::TextLines
            )
        {
            return None;
        }
        let [element] = elements.as_slice() else {
            return None;
        };
        let ExpressionKind::Call {
            function,
            arguments,
            keywords,
        } = &element.kind
        else {
            return None;
        };
        if !arguments.is_empty() || !keywords.is_empty() {
            return None;
        }
        let ExpressionKind::Member(receiver, method) = &function.kind else {
            return None;
        };
        if method != "strip"
            || !matches!(receiver.kind, ExpressionKind::IterationVariable(binding)
                if position(binding) == position(iterator.target))
        {
            return None;
        }
        self.iteration_locals
            .push((position(iterator.target), Value::UnknownText));
        let value = self.identity(scope, element, before, 0);
        self.iteration_locals.pop();
        value.is_builtin_scalar().then(|| vec![value])
    }

    pub(super) fn scalar_callback_comprehension(
        &mut self,
        scope: ScopeId,
        expression: &Expression,
        before: Location,
        depth: usize,
    ) -> Option<Vec<Invocation>> {
        let ExpressionKind::Comprehension {
            form: ComprehensionForm::List | ComprehensionForm::Generator,
            iterators,
            elements,
        } = &expression.kind
        else {
            return None;
        };
        if self.scopes[scope]
            .owner
            .is_some_and(|owner| self.is_class(owner))
        {
            return None;
        }
        let [iterator] = iterators.as_slice() else {
            return None;
        };
        let ExpressionKind::Sequence { items, .. } = &iterator.iterable.kind else {
            return None;
        };
        let [
            Expression {
                kind:
                    ExpressionKind::Call {
                        function,
                        arguments,
                        keywords,
                    },
                ..
            },
        ] = elements.as_slice()
        else {
            return None;
        };
        if items.len() > MAX_COMPREHENSION_STEPS
            || !iterator.filters.is_empty()
            || !arguments.is_empty()
            || !keywords.is_empty()
            || !matches!(function.kind, ExpressionKind::IterationVariable(binding)
                if position(binding) == position(iterator.target))
        {
            return None;
        }
        items
            .iter()
            .map(|item| {
                if !matches!(item.kind, ExpressionKind::Name(_)) {
                    return None;
                }
                let Value::Callable(invocation) = self.identity(scope, item, before, depth + 1)
                else {
                    return None;
                };
                let Binding::Definition(definition, _) = self.symbols[invocation.target].binding
                else {
                    return None;
                };
                (matches!(invocation.receiver, Receiver::Ordinary)
                    && definition.kind == DefinitionKind::Function
                    && !definition.is_generator
                    && definition.parameters.is_empty()
                    && definition.decorators.is_empty()
                    && matches!(
                        body_without_docstring(definition),
                        [Statement {
                            kind: StatementKind::Return(
                                None | Some(Expression {
                                    kind: ExpressionKind::None
                                        | ExpressionKind::Bool(_)
                                        | ExpressionKind::Scalar(_)
                                        | ExpressionKind::Text(_),
                                    ..
                                })
                            ),
                            ..
                        }]
                    ))
                .then_some(invocation)
            })
            .collect()
    }

    pub(super) fn callback_generator_return(
        &mut self,
        invocation: Invocation,
        depth: usize,
    ) -> Option<Vec<Invocation>> {
        let Binding::Definition(factory, body) = self.symbols[invocation.target].binding else {
            return None;
        };
        if !matches!(invocation.receiver, Receiver::Ordinary)
            || factory.kind != DefinitionKind::Function
            || factory.is_generator
            || !factory.parameters.is_empty()
            || !factory.decorators.is_empty()
        {
            return None;
        }
        let [
            prefix @ ..,
            Statement {
                at,
                kind: StatementKind::Return(Some(expression)),
            },
        ] = body_without_docstring(factory)
        else {
            return None;
        };
        if !matches!(
            expression.kind,
            ExpressionKind::Comprehension {
                form: ComprehensionForm::Generator,
                ..
            }
        ) || !prefix.iter().all(|statement| {
            matches!(&statement.kind,
                StatementKind::Define(definition)
                    if definition.kind == DefinitionKind::Function
                        && definition.decorators.is_empty()
                        && definition.defaults.is_empty()
                        && definition.annotations.is_empty()
            )
        }) {
            return None;
        }
        self.scalar_callback_comprehension(body, expression, *at, depth)
    }

    fn generator_return(&self, owner: SymbolId) -> Option<(ScopeId, Location, &'a Expression)> {
        let Binding::Definition(definition, scope) = self.symbols[owner].binding else {
            return None;
        };
        if definition.kind != DefinitionKind::Function
            || definition.is_generator
            || !definition.parameters.is_empty()
            || !definition.defaults.is_empty()
            || !definition.decorators.is_empty()
            || !definition.annotations.is_empty()
        {
            return None;
        }
        let (
            Statement {
                at,
                kind: StatementKind::Return(Some(expression)),
            },
            prefix,
        ) = body_without_docstring(definition).split_last()?
        else {
            return None;
        };
        let quiet_prefix = prefix.iter().all(|statement| match &statement.kind {
            StatementKind::Assign {
                names,
                value: Some(value),
                annotation: None,
            } if names.len() == 1 => {
                closures::inert_default(value)
                    || matches!(&value.kind,
                        ExpressionKind::Call { function, arguments, keywords }
                            if arguments.is_empty() && keywords.is_empty()
                                && matches!(&function.kind, ExpressionKind::Name(name)
                                    if name == "object"
                                        && self.local(scope, "object", statement.at).is_none()
                                        && self.module_member_write("builtins", "object", (scope, statement.at)).is_none()))
            }
            _ => false,
        });
        (quiet_prefix
            && matches!(
                expression.kind,
                ExpressionKind::Comprehension {
                    form: ComprehensionForm::Generator,
                    ..
                }
            ))
        .then_some((scope, *at, expression))
    }

    fn bounded_consumed_generator(
        &mut self,
        scope: ScopeId,
        expression: &Expression,
        before: Location,
    ) -> bool {
        let ExpressionKind::Comprehension {
            form: ComprehensionForm::Generator,
            iterators,
            elements,
        } = &expression.kind
        else {
            return false;
        };
        let [iterator] = iterators.as_slice() else {
            return false;
        };
        if !iterator.unpacked_targets.is_empty()
            || !iterator.filters.is_empty()
            || elements.len() != 1
        {
            return false;
        }
        match &iterator.iterable.kind {
            ExpressionKind::Sequence { items, .. } => {
                items.len() <= MAX_COMPREHENSION_STEPS
                    && items.iter().all(|item| {
                        matches!(
                            item.kind,
                            ExpressionKind::None
                                | ExpressionKind::Bool(_)
                                | ExpressionKind::Scalar(_)
                                | ExpressionKind::Text(_)
                        )
                    })
            }
            ExpressionKind::Call {
                function,
                arguments,
                keywords,
            } if matches!(
                arguments.as_slice(),
                [Expression {
                    kind: ExpressionKind::Scalar(Some(1)),
                    ..
                }]
            ) && keywords.is_empty()
                && matches!(self.call_target_identity(scope, function, before, 0),
                    Value::Provider(provider) if provider == "builtins.range")
                && self
                    .module_member_write("builtins", "range", (scope, before))
                    .is_none() =>
            {
                true
            }
            _ => false,
        }
    }

    fn consumed_generator_call(
        &mut self,
        scope: ScopeId,
        expression: &Expression,
        before: Location,
        expected: Option<SymbolId>,
    ) -> Option<(SymbolId, ScopeId, Location, &'a Expression)> {
        let ExpressionKind::Call {
            function,
            arguments,
            keywords,
        } = &expression.kind
        else {
            return None;
        };
        if !keywords.is_empty() || arguments.len() != 1 {
            return None;
        }
        let Value::Provider(consumer) = self.call_target_identity(scope, function, before, 0)
        else {
            return None;
        };
        if !matches!(consumer.as_str(), "builtins.list" | "builtins.tuple")
            || self
                .module_member_write("builtins", consumer.rsplit('.').next()?, (scope, before))
                .is_some()
        {
            return None;
        }
        let ExpressionKind::Call {
            function: generator,
            arguments: generator_arguments,
            keywords: generator_keywords,
        } = &arguments[0].kind
        else {
            return None;
        };
        if !generator_arguments.is_empty() || !generator_keywords.is_empty() {
            return None;
        }
        let Value::Callable(invocation) = self.call_target_identity(scope, generator, before, 0)
        else {
            return None;
        };
        if !matches!(invocation.receiver, Receiver::Ordinary)
            || expected.is_some_and(|owner| owner != invocation.target)
        {
            return None;
        }
        let (generator_scope, return_at, returned) = self.generator_return(invocation.target)?;
        self.bounded_consumed_generator(generator_scope, returned, return_at)
            .then_some((invocation.target, generator_scope, return_at, returned))
    }

    pub(super) fn generator_return_is_consumed(&mut self, owner: SymbolId) -> bool {
        let Some((_, _, returned)) = self.generator_return(owner) else {
            return false;
        };
        let file = self.scopes[self.symbols[owner].scope].file;
        let body = self.scopes[file].body;
        let calls: Vec<_> = body
            .iter()
            .filter_map(|statement| match &statement.kind {
                StatementKind::Evaluate(expression) => Some((expression, statement.at)),
                _ => None,
            })
            .collect();
        calls.into_iter().any(|(expression, at)| {
            self.consumed_generator_call(file, expression, at, Some(owner))
                .is_some_and(|(_, _, _, candidate)| std::ptr::eq(candidate, returned))
        })
    }

    pub(super) fn walk_bounded_generator_consumer(
        &mut self,
        scope: ScopeId,
        expression: &Expression,
        before: Location,
    ) -> bool {
        let Some((_, generator_scope, return_at, returned)) =
            self.consumed_generator_call(scope, expression, before, None)
        else {
            return false;
        };
        let ExpressionKind::Call {
            function,
            arguments,
            ..
        } = &expression.kind
        else {
            unreachable!("a bounded generator consumer is a call expression");
        };
        self.walk_expression(scope, function, before, true);
        self.walk(scope, &arguments[0], before);
        let ExpressionKind::Comprehension {
            iterators,
            elements,
            ..
        } = &returned.kind
        else {
            unreachable!("a bounded generator return is a comprehension");
        };
        self.walk_comprehension(
            generator_scope,
            return_at,
            returned.at,
            ComprehensionForm::List,
            iterators,
            elements,
        );
        true
    }

    pub(super) fn walk_comprehension(
        &mut self,
        scope: ScopeId,
        before: Location,
        at: Location,
        form: ComprehensionForm,
        iterators: &[ComprehensionIterator],
        elements: &[Expression],
    ) {
        if !self.phase03 {
            self.scope_issue(
                scope,
                at,
                "unsupported_construct",
                "comprehensions are outside this compatibility profile",
            );
            return;
        }
        let mut evaluation = Evaluation {
            scope,
            before,
            at,
            form,
            elements,
            remaining: MAX_COMPREHENSION_STEPS,
        };
        if iterators
            .iter()
            .any(|iterator| !iterator.unpacked_targets.is_empty())
        {
            if let Some(first) = iterators.first() {
                self.comprehension_iterable(&evaluation, &first.iterable);
            }
            self.scope_issue(
                scope,
                at,
                "unsupported_construct",
                "unpacked comprehension targets require bounded source values",
            );
        } else if matches!(form, ComprehensionForm::Generator) {
            // Python evaluates the first iterable and creates its iterator
            // while constructing a generator expression. Its body is deferred.
            if let Some(first) = iterators.first() {
                self.comprehension_iterable(&evaluation, &first.iterable);
            }
        } else if self.scopes[scope]
            .owner
            .is_some_and(|owner| self.is_class(owner))
        {
            if let Some(first) = iterators.first() {
                self.comprehension_iterable(&evaluation, &first.iterable);
            }
            self.scope_issue(
                scope,
                at,
                "unsupported_construct",
                "class-body comprehension scope is outside the bounded model",
            );
        } else {
            self.walk_comprehension_iterators(&mut evaluation, iterators);
        }
    }

    pub(super) fn report_unmodeled_deferred_value(
        &mut self,
        scope: ScopeId,
        at: Location,
        value: &Value,
    ) {
        let (kind, message) = match value {
            Value::DeferredComprehension | Value::CallbackGenerator(_) => (
                "unresolved_generator_execution",
                "resuming a generator expression is outside the bounded model",
            ),
            Value::ComprehensionResult => (
                "unsupported_construct",
                "use of a comprehension result is outside the bounded model",
            ),
            Value::DeferredLambda => (
                "unresolved_lambda_execution",
                "executing an anonymous callable is outside the bounded model",
            ),
            _ => return,
        };
        self.scope_issue(scope, at, kind, message);
    }

    fn comprehension_iterable(
        &mut self,
        evaluation: &Evaluation<'_>,
        iterable: &Expression,
    ) -> Value {
        self.walk(evaluation.scope, iterable, evaluation.before);
        let value = self.identity(evaluation.scope, iterable, evaluation.before, 0);
        if value.contains_callback_generator() {
            self.report_unmodeled_deferred_value(
                evaluation.scope,
                iterable.at,
                &Value::DeferredComprehension,
            );
        } else if matches!(
            value,
            Value::DeferredComprehension | Value::ComprehensionResult
        ) {
            self.report_unmodeled_deferred_value(evaluation.scope, iterable.at, &value);
        } else if !matches!(
            value,
            Value::Sequence(_)
                | Value::Text(_)
                | Value::TextLines
                | Value::Range
                | Value::BuiltinIterable
        ) && (self.has_iteration_hooks || matches!(value, Value::Instance(_)))
        {
            self.scope_issue(
                evaluation.scope,
                iterable.at,
                "unresolved_iteration",
                "comprehension iterator dispatch is outside the bounded model",
            );
        }
        value
    }

    fn walk_comprehension_iterators(
        &mut self,
        evaluation: &mut Evaluation<'_>,
        iterators: &[ComprehensionIterator],
    ) {
        let Some((iterator, rest)) = iterators.split_first() else {
            self.walk_comprehension_elements(evaluation);
            return;
        };
        let iterable = self.comprehension_iterable(evaluation, &iterator.iterable);
        let items = match iterable {
            Value::Sequence(items)
                if matches!(iterator.iterable.kind, ExpressionKind::Sequence { .. }) =>
            {
                items
            }
            Value::Text(text) => text
                .chars()
                .take(evaluation.remaining + 1)
                .map(|item| Value::Text(item.to_string()))
                .collect(),
            Value::TextLines => vec![Value::UnknownText],
            _ => {
                self.branch_depth += 1;
                self.walk_comprehension_iteration(evaluation, iterator, rest, Value::Unknown);
                self.branch_depth -= 1;
                return;
            }
        };
        for item in items {
            if evaluation.remaining == 0 {
                self.scope_issue(
                    evaluation.scope,
                    evaluation.at,
                    "analysis_limit",
                    "comprehension evaluation limit exceeded",
                );
                break;
            }
            self.walk_comprehension_iteration(evaluation, iterator, rest, item);
        }
    }

    fn walk_comprehension_iteration(
        &mut self,
        evaluation: &mut Evaluation<'_>,
        iterator: &ComprehensionIterator,
        rest: &[ComprehensionIterator],
        item: Value,
    ) {
        if evaluation.remaining == 0 {
            self.scope_issue(
                evaluation.scope,
                evaluation.at,
                "analysis_limit",
                "comprehension evaluation limit exceeded",
            );
            return;
        }
        evaluation.remaining -= 1;
        let before_filters = self.branch_depth;
        self.comprehension_depth += 1;
        self.iteration_locals
            .push((position(iterator.target), item));
        let mut reached = true;
        for filter in &iterator.filters {
            let value = self.walk_if_test(evaluation.scope, filter, evaluation.before);
            let value = value.or_else(|| {
                match self.identity(evaluation.scope, filter, evaluation.before, 0) {
                    Value::Sequence(items)
                        if matches!(filter.kind, ExpressionKind::Sequence { .. }) =>
                    {
                        Some(!items.is_empty())
                    }
                    Value::Text(text) => Some(!text.is_empty()),
                    _ => None,
                }
            });
            match value {
                Some(false) => {
                    reached = false;
                    break;
                }
                Some(true) => {}
                None => self.branch_depth += 1,
            }
        }
        if reached {
            self.walk_comprehension_iterators(evaluation, rest);
        }
        self.iteration_locals.pop();
        self.comprehension_depth -= 1;
        self.branch_depth = before_filters;
    }

    fn walk_comprehension_elements(&mut self, evaluation: &Evaluation<'_>) {
        for element in evaluation.elements {
            self.walk(evaluation.scope, element, evaluation.before);
        }
        if matches!(
            evaluation.form,
            ComprehensionForm::Set | ComprehensionForm::Dictionary
        ) && (self.has_hash_hooks || self.has_equality_hooks)
            && let Some(key) = evaluation.elements.first()
            && !self
                .identity(evaluation.scope, key, evaluation.before, 0)
                .is_builtin_scalar()
        {
            self.scope_issue(
                evaluation.scope,
                key.at,
                "unresolved_comparison",
                "comprehension key hashing or equality is outside the bounded model",
            );
        }
    }
}
