//! Type parameter declaration scopes and bounded metadata reads.

use super::*;

impl<'a> Graph<'a> {
    pub(super) fn native_generic_base(
        &mut self,
        scope: ScopeId,
        value: &Expression,
        index: &Expression,
        before: Location,
    ) -> Option<Value> {
        let base = self.probe_identity(scope, value, before);
        let arity = match &base {
            Value::Provider(provider) => match provider.as_str() {
                "builtins.list" | "builtins.set" | "builtins.tuple" => 1,
                "builtins.dict" => 2,
                _ => return None,
            },
            Value::Callable(invocation)
                if !invocation.verified
                    && matches!(invocation.receiver, Receiver::Ordinary)
                    && self.passive_source_generic(invocation.target, (scope, before)) =>
            {
                self.type_parameters[&invocation.target].len()
            }
            _ => return None,
        };
        let arguments = match &index.kind {
            ExpressionKind::Sequence { items, .. } | ExpressionKind::Operands(items) => {
                items.as_slice()
            }
            _ => std::slice::from_ref(index),
        };
        (arguments.len() == arity
            && arguments.iter().all(|argument| {
                matches!(
                    self.probe_identity(scope, argument, before),
                    Value::NativeTypeParameter(_)
                )
            }))
        .then_some(base)
    }

    fn passive_source_generic(&self, class: SymbolId, access: (ScopeId, Location)) -> bool {
        matches!(self.symbols[class].binding, Binding::Definition(definition, _)
            if definition.kind == DefinitionKind::Class
                && !definition.type_parameters.is_empty()
                && definition.bases.is_empty()
                && typing_generics::passive_generic_declaration(definition))
            && self.scopes[self.symbols[class].scope].file == self.scopes[access.0].file
            && !self.has_unmodeled_class_write(class)
            && !self.source_class_may_change(class, access)
            && self.class_discovery_writes(class, access.0).is_empty()
            && self
                .discovery
                .is_none_or(|project| project.top_level_module_absent("typing"))
            && self.unchanged_typing_generic_providers(access)
    }

    pub(super) fn native_type_parameter_at(&self, owner: SymbolId, index: i64) -> Option<SymbolId> {
        let parameters = self.type_parameters.get(&owner)?;
        let index = if index < 0 {
            usize::try_from(index.unsigned_abs())
                .ok()
                .and_then(|offset| parameters.len().checked_sub(offset))?
        } else {
            usize::try_from(index).ok()?
        };
        parameters.get(index).copied()
    }

    pub(super) fn native_type_metadata(
        &mut self,
        id: SymbolId,
        name: &str,
        access: (ScopeId, Location),
        execute: bool,
    ) -> Value {
        let Binding::TypeParameter(parameter, owner) = self.symbols[id].binding else {
            unreachable!()
        };
        let expression = match name {
            "__default__" => parameter.default.as_ref(),
            "__bound__" if !parameter.has_constraints => parameter.bound.as_ref(),
            "__constraints__" if parameter.has_constraints => parameter.bound.as_ref(),
            _ => None,
        };
        expression.map_or(Value::Scalar, |expression| {
            self.native_type_value(owner, expression, access, execute)
        })
    }

    pub(super) fn native_type_alias_value(
        &mut self,
        id: SymbolId,
        access: (ScopeId, Location),
        execute: bool,
    ) -> Value {
        let Binding::TypeAlias(expression) = self.symbols[id].binding else {
            unreachable!()
        };
        self.native_type_value(id, expression, access, execute)
    }

    pub(super) fn execute_native_type_member(
        &mut self,
        base: &Value,
        name: &str,
        access: (ScopeId, Location),
    ) -> Option<Value> {
        if !matches!(
            name,
            "__value__" | "__bound__" | "__constraints__" | "__default__"
        ) {
            return None;
        }
        match base {
            Value::NativeTypeParameter(id)
                if matches!(name, "__bound__" | "__constraints__" | "__default__") =>
            {
                Some(self.native_type_metadata(*id, name, access, true))
            }
            Value::NativeTypeAlias(id) if name == "__value__" => {
                Some(self.native_type_alias_value(*id, access, true))
            }
            Value::Alternatives(values) => {
                let mut executed = false;
                let mut unresolved_receiver = false;
                let choices = values
                    .iter()
                    .map(|value| {
                        if let Some(value) = self.execute_native_type_member(value, name, access) {
                            executed = true;
                            value
                        } else {
                            unresolved_receiver = true;
                            Value::Unknown
                        }
                    })
                    .collect();
                if executed {
                    let value = Value::alternatives(choices);
                    if unresolved_receiver {
                        self.scope_issue(
                            access.0,
                            access.1,
                            "unresolved_type_metadata",
                            "lazy type metadata depends on an unresolved receiver",
                        );
                    }
                    Some(value)
                } else {
                    None
                }
            }
            _ => None,
        }
    }

    fn native_type_value(
        &mut self,
        owner: SymbolId,
        expression: &Expression,
        access: (ScopeId, Location),
        execute: bool,
    ) -> Value {
        let declaration = self.symbols[owner].scope;
        let file = self.scopes[declaration].file;
        let execute = execute && !self.probing_identity;
        let mut stable_since = None;
        let before = if declaration == access.0
            || declaration == file && self.immediately_encloses_class_body(access.0, declaration)
        {
            Some(access.1)
        } else if declaration == file {
            // A consumer in another module sees the completed initializer.
            // Cyclic module initialization is rejected by the graph.
            if self.scopes[access.0].file == file {
                // A function in the same file may run during initialization.
                // Require its module lookup to be stable after declaration.
                stable_since = Some(self.symbols[owner].name.at);
            }
            Some(END)
        } else {
            None
        };
        let result = before.and_then(|before| {
            self.with_annotation_scope(declaration, owner, |graph| {
                graph.evaluate_native_type_expression(
                    declaration,
                    expression,
                    before,
                    stable_since,
                    execute.then_some(access),
                    0,
                )
            })
        });
        if let Some(value) = result {
            return value;
        }
        if execute {
            self.scope_issue(
                access.0,
                access.1,
                "unresolved_type_metadata",
                "lazy type metadata may execute an unresolved expression",
            );
        }
        Value::Unknown
    }

    fn evaluate_native_type_expression(
        &mut self,
        scope: ScopeId,
        expression: &Expression,
        before: Location,
        stable_since: Option<Location>,
        execution: Option<(ScopeId, Location)>,
        depth: usize,
    ) -> Option<Value> {
        if depth >= MAX_BINDING_CHAIN {
            return None;
        }
        let recurse = |graph: &mut Self, expression| {
            graph.evaluate_native_type_expression(
                scope,
                expression,
                before,
                stable_since,
                execution,
                depth + 1,
            )
        };
        match &expression.kind {
            ExpressionKind::Name(name) => {
                let file = self.scopes[scope].file;
                if scope == file && self.has_module_binding_write(file, name) {
                    return None;
                }
                if let Some(since) = stable_since
                    && self.lexical(scope, name, since) != self.lexical(scope, name, before)
                {
                    return None;
                }
                let value = self.probe_identity(scope, expression, before);
                (!value.contains_unknown() && !matches!(value, Value::DeletedModuleBinding))
                    .then_some(value)
            }
            ExpressionKind::Text(_)
            | ExpressionKind::None
            | ExpressionKind::Scalar(_)
            | ExpressionKind::Bool(_) => Some(self.probe_identity(scope, expression, before)),
            ExpressionKind::Operands(values) | ExpressionKind::Sequence { items: values, .. } => {
                for value in values {
                    recurse(self, value)?;
                }
                Some(Value::Scalar)
            }
            ExpressionKind::Subscript { value, index } => {
                let subscription = match recurse(self, value)? {
                    Value::Provider(name) => matches!(
                        name.as_str(),
                        "builtins.list" | "builtins.dict" | "builtins.set" | "builtins.tuple"
                    ),
                    Value::Callable(invocation) if !invocation.verified => {
                        self.passive_protocol_subscription(invocation.target, scope)
                    }
                    _ => false,
                };
                if !subscription {
                    return None;
                }
                recurse(self, index)?;
                Some(Value::Scalar)
            }
            ExpressionKind::Call {
                function,
                arguments,
                keywords,
            } if arguments.is_empty() && keywords.is_empty() => {
                let Value::Callable(invocation) = recurse(self, function)? else {
                    return None;
                };
                let Binding::Definition(definition, _) = self.symbols[invocation.target].binding
                else {
                    return None;
                };
                if invocation.verified
                    || !matches!(invocation.receiver, Receiver::Ordinary)
                    || definition.kind != DefinitionKind::Function
                    || definition.is_generator
                    || !definition.parameters.is_empty()
                    || !definition.decorators.is_empty()
                    || self.source_function_may_change(
                        invocation.target,
                        execution.unwrap_or((scope, before)),
                    )
                {
                    return None;
                }
                if let Some((caller, at)) = execution {
                    self.direct.insert(invocation.target);
                    self.invoke(caller, invocation, "direct_call", "certain", at);
                }
                Some(Value::Unknown)
            }
            _ => None,
        }
    }

    fn passive_protocol_subscription(&mut self, target: SymbolId, scope: ScopeId) -> bool {
        let Binding::Definition(definition, _) = self.symbols[target].binding else {
            return false;
        };
        let [base] = definition.bases.as_slice() else {
            return false;
        };
        definition.kind == DefinitionKind::Class
            && !definition.type_parameters.is_empty()
            && typing_generics::passive_generic_declaration(definition)
            && !self.has_unmodeled_class_write(target)
            && self.class_discovery_writes(target, scope).is_empty()
            && matches!(self.probe_identity(self.symbols[target].scope, base, definition.name.at),
                Value::Provider(name) if name == "typing.Protocol")
    }

    pub(super) fn index_type_parameters(
        &mut self,
        owner: SymbolId,
        scope: ScopeId,
        parameters: &'a [TypeParameter],
    ) {
        if parameters.is_empty() {
            return;
        }
        let mut bindings = Vec::with_capacity(parameters.len());
        for parameter in parameters {
            bindings.push(self.symbols.len());
            self.symbols.push(Symbol {
                scope,
                name: &parameter.name,
                binding: Binding::TypeParameter(parameter, owner),
                stub_declaration: self.symbols[owner].stub_declaration,
                runtime_annotation_only: false,
            });
        }
        self.type_parameters.insert(owner, bindings);
    }

    pub(super) fn find_type_parameter(
        &self,
        owner: SymbolId,
        key: &str,
        name: &str,
    ) -> Option<SymbolId> {
        self.type_parameters
            .get(&owner)?
            .iter()
            .copied()
            .find(|&id| {
                let parameter = &self.symbols[id];
                self.lexical_binding_key(parameter.scope, &parameter.name.text) == key
                    || parameter.name.text == name && name == key
            })
    }

    pub(super) fn with_annotation_scope<T>(
        &mut self,
        scope: ScopeId,
        owner: SymbolId,
        visit: impl FnOnce(&mut Self) -> T,
    ) -> T {
        if !self.type_parameters.contains_key(&owner)
            && !matches!(self.symbols[owner].binding, Binding::TypeAlias(_))
        {
            return visit(self);
        }
        let previous = self.annotation_scope.replace((scope, owner));
        let result = visit(self);
        self.annotation_scope = previous;
        result
    }

    pub(super) fn in_binding_scope<T>(&mut self, visit: impl FnOnce(&mut Self) -> T) -> T {
        // Resolving a captured outer value evaluates its initializer in the
        // scope where it was bound, independent of the reader's type parameters.
        let previous = self.annotation_scope.take();
        let result = visit(self);
        self.annotation_scope = previous;
        result
    }

    pub(super) fn read_type_parameter_annotations(
        &mut self,
        scope: ScopeId,
        parameters: &[TypeParameter],
    ) {
        for parameter in parameters {
            for expression in parameter.bound.iter().chain(&parameter.default) {
                self.annotation(scope, expression, END, false);
            }
        }
    }
}
