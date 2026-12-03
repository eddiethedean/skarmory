//! Bounded uses of a module's own global dictionary and of fresh local dictionaries.

use super::*;

pub(super) const GLOBAL_NAMESPACE_REFERENCE: &str = "global_namespace_reference";

pub(super) struct GlobalRead {
    scope: ScopeId,
    owner: SymbolId,
    at: Location,
    key: GlobalKey,
}

enum GlobalKey {
    Literal(String),
    Parameter(String),
}

impl<'a> Graph<'a> {
    pub(super) fn record_literal_global_read(
        &mut self,
        scope: ScopeId,
        expr: &Expression,
        before: Location,
    ) -> bool {
        let (ExpressionKind::Subscript { value, index }, Some(owner)) =
            (&expr.kind, self.scopes[scope].owner)
        else {
            return false;
        };
        let file = self.scopes[scope].file;
        let Binding::Definition(definition, _) = self.symbols[owner].binding else {
            return false;
        };
        let ExpressionKind::Call {
            function,
            arguments,
            keywords,
        } = &value.kind
        else {
            return false;
        };
        if self.symbols[owner].scope != file
            || !matches!(body_without_docstring(definition), [Statement {
                kind: StatementKind::Return(Some(result)), ..
            }] if std::ptr::eq(expr, result))
            || !arguments.is_empty()
            || !keywords.is_empty()
            || self.scopes[file].open_wildcard
            || self
                .local(file, "__builtins__", definition.name.at)
                .is_some()
            || self.has_module_binding_write(file, "__builtins__")
            || self.has_module_binding_write(file, "globals")
            || self
                .module_member_write("builtins", "globals", (scope, before))
                .is_some()
            || !matches!(self.probe_identity(scope, function, before),
                Value::Provider(provider) if provider == "builtins.globals")
        {
            return false;
        }
        let key = match &index.kind {
            ExpressionKind::Text(text) if field_dispatch::plain_method(definition, 0) => {
                GlobalKey::Literal(text.clone())
            }
            ExpressionKind::Name(name)
                if field_dispatch::plain_method(definition, 1)
                    && name == &definition.parameters[0].text =>
            {
                GlobalKey::Parameter(name.clone())
            }
            _ => return false,
        };
        self.walk_expression(scope, function, before, true);
        self.walk(scope, index, before);
        self.literal_global_reads.push(GlobalRead {
            scope,
            owner,
            at: expr.at,
            key,
        });
        true
    }

    pub(super) fn retain_literal_global_reads(&mut self, reach: &mut Reachability) {
        for read in std::mem::take(&mut self.literal_global_reads) {
            if !reach.scopes.contains(&read.scope) {
                continue;
            }
            if let Some(bindings) = self.literal_global_bindings(&read, reach) {
                for binding in bindings {
                    self.read.insert(binding);
                    if matches!(self.symbols[binding].binding, Binding::Definition(..)) {
                        // Looking up a declaration needs its binding without
                        // executing its body or exposing the returned object.
                        reach.symbols.insert(binding);
                        reach
                            .evidence
                            .insert((binding, GLOBAL_NAMESPACE_REFERENCE, "certain"));
                    }
                }
            } else {
                self.scope_issue(
                    read.scope,
                    read.at,
                    "unresolved_subscript",
                    "global dictionary lookup requires a literal key and a direct module caller",
                );
            }
        }
    }

    fn literal_global_bindings(
        &self,
        read: &GlobalRead,
        reach: &Reachability,
    ) -> Option<Vec<SymbolId>> {
        let file = self.scopes[read.scope].file;
        if reach.evidence.iter().any(|&(id, kind, _)| {
            id == read.owner && !matches!(kind, "direct_call" | GLOBAL_NAMESPACE_REFERENCE)
        }) {
            return None;
        }
        let bindings = self
            .direct_arguments
            .get(&read.owner)?
            .iter()
            .filter(|call| reach.scopes.contains(&call.caller))
            .map(|call| {
                if call.caller != file
                    || call.verified
                    || call.implicit_receiver
                    || !call.arguments_bound
                    || !self.scopes[file].body.iter().any(|statement| {
                        matches!(&statement.kind, StatementKind::Evaluate(expr)
                            if position(expr.at) == position(call.at))
                    })
                {
                    return None;
                }
                let name = match &read.key {
                    GlobalKey::Literal(name) => name,
                    GlobalKey::Parameter(parameter) => match call.values.get(parameter)? {
                        Value::Text(name) => name,
                        _ => return None,
                    },
                };
                let binding = self.local(file, name, call.at)?;
                (!self.binding_depends_on_branch(binding, call.at)
                    && !matches!(
                        self.symbols[binding].binding,
                        Binding::Deleted | Binding::Variable(None, _)
                    )
                    && !self.has_module_binding_write(file, name)
                    && self
                        .module_member_write(&self.files[file].module, name, (file, END))
                        .is_none())
                .then_some(binding)
            })
            .collect::<Option<Vec<_>>>()?;
        (!bindings.is_empty()).then_some(bindings)
    }

    // No call, aliasing, or observer can intervene between creating the
    // exact dictionary, storing the literal key and reading that same slot.
    fn fresh_local_dictionary(
        &self,
        scope: ScopeId,
    ) -> Option<(&'a Statement, &'a Expression, &'a Expression)> {
        if !self.in_function(scope) {
            return None;
        }
        let [
            Statement {
                kind:
                    StatementKind::Assign {
                        names,
                        value:
                            Some(Expression {
                                kind: ExpressionKind::Dictionary(items),
                                ..
                            }),
                        annotation: None,
                    },
                ..
            },
            write @ Statement {
                kind:
                    StatementKind::WriteModuleEntry {
                        mapping,
                        module: key,
                        value: Some(stored),
                    },
                ..
            },
            Statement {
                kind: StatementKind::Return(Some(read)),
                ..
            },
        ] = self.scopes[scope].body
        else {
            return None;
        };
        let [name] = names.as_slice() else {
            return None;
        };
        let ExpressionKind::Subscript { value, index } = &read.kind else {
            return None;
        };
        (items.is_empty()
            && matches!(&mapping.kind, ExpressionKind::Name(mapping) if mapping == &name.text)
            && matches!(&value.kind, ExpressionKind::Name(value) if value == &name.text)
            && matches!(&index.kind, ExpressionKind::Text(index) if index == key)
            && closures::inert_default(stored))
        .then_some((write, read, stored))
    }

    pub(super) fn modeled_local_dictionary_write(
        &self,
        scope: ScopeId,
        statement: &Statement,
    ) -> bool {
        self.fresh_local_dictionary(scope)
            .is_some_and(|(write, _, _)| std::ptr::eq(write, statement))
    }

    pub(super) fn local_dictionary_result(
        &self,
        scope: ScopeId,
        expr: &Expression,
    ) -> Option<&'a Expression> {
        let (_, read, stored) = self.fresh_local_dictionary(scope)?;
        std::ptr::eq(read, expr).then_some(stored)
    }
}
