//! Type parameter declaration scopes and bounded metadata reads.

use super::*;

impl<'a> Graph<'a> {
    pub(super) fn native_generic_builtin(
        &mut self,
        scope: ScopeId,
        value: &Expression,
        index: &Expression,
        before: Location,
    ) -> Option<String> {
        let Value::Provider(provider) = self.probe_identity(scope, value, before) else {
            return None;
        };
        let arity = match provider.as_str() {
            "builtins.list" | "builtins.set" | "builtins.tuple" => 1,
            "builtins.dict" => 2,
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
        .then_some(provider)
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
    ) -> Value {
        let Binding::TypeParameter(parameter, owner) = self.symbols[id].binding else {
            unreachable!()
        };
        let expression = if name == "__default__" {
            parameter.default.as_ref()
        } else {
            parameter.bound.as_ref()
        };
        let Some(expression) = expression else {
            return Value::Scalar;
        };
        let declaration_scope = self.symbols[owner].scope;
        if self.with_annotation_scope(declaration_scope, owner, |graph| {
            graph.bounded_native_type_metadata(declaration_scope, expression, access.1, 0)
        }) {
            Value::Scalar
        } else {
            self.scope_issue(
                access.0,
                access.1,
                "unresolved_type_metadata",
                "lazy type parameter metadata may execute an unresolved expression",
            );
            Value::Unknown
        }
    }

    fn bounded_native_type_metadata(
        &mut self,
        scope: ScopeId,
        expression: &Expression,
        before: Location,
        depth: usize,
    ) -> bool {
        if depth >= MAX_BINDING_CHAIN {
            return false;
        }
        match &expression.kind {
            ExpressionKind::Name(_) => !self
                .probe_identity(scope, expression, before)
                .contains_unknown(),
            ExpressionKind::Text(_) | ExpressionKind::None | ExpressionKind::Scalar(_) => true,
            ExpressionKind::Operands(values) | ExpressionKind::Sequence { items: values, .. } => {
                values
                    .iter()
                    .all(|value| self.bounded_native_type_metadata(scope, value, before, depth + 1))
            }
            ExpressionKind::Subscript { value, index } => {
                let subscription = match self.probe_identity(scope, value, before) {
                    Value::Provider(name) => matches!(
                        name.as_str(),
                        "builtins.list" | "builtins.dict" | "builtins.set" | "builtins.tuple"
                    ),
                    Value::Callable(invocation) if !invocation.verified => {
                        self.passive_protocol_subscription(invocation.target, scope)
                    }
                    _ => false,
                };
                subscription && self.bounded_native_type_metadata(scope, index, before, depth + 1)
            }
            _ => false,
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
            && !matches!(self.symbols[owner].binding, Binding::TypeAlias)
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
        at: Location,
        parameters: &[TypeParameter],
    ) {
        for parameter in parameters {
            for expression in parameter.bound.iter().chain(&parameter.default) {
                self.annotation(scope, expression, at, false);
            }
        }
    }
}
