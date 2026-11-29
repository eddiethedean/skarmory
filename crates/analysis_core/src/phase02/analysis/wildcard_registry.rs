//! Lookup in a finite class dictionary reached through a wildcard consumer.

use super::*;

impl<'a> Graph<'a> {
    pub(super) fn walk_deleted_wildcard_method_return(
        &mut self,
        scope: ScopeId,
        call: &Expression,
        before: Location,
    ) -> bool {
        let ExpressionKind::Call {
            function,
            arguments,
            keywords,
        } = &call.kind
        else {
            return false;
        };
        let ExpressionKind::Member(receiver, name) = &function.kind else {
            return false;
        };
        if !arguments.is_empty() || !keywords.is_empty() {
            return false;
        }
        let Value::Callable(class) = self.probe_identity(scope, receiver, before) else {
            return false;
        };
        if self.wildcard_static_method(class.target, name).is_some()
            && matches!(
                self.class_member_write(class.target, name, (scope, before)),
                Some(mutations::MemberWriteValue::Deleted)
            )
        {
            self.walk(scope, receiver, before);
            true
        } else {
            false
        }
    }

    pub(super) fn wildcard_static_method(
        &mut self,
        class: SymbolId,
        name: &str,
    ) -> Option<SymbolId> {
        let symbol = &self.symbols[class];
        let Binding::Definition(definition, body) = symbol.binding else {
            return None;
        };
        if definition.kind != DefinitionKind::Class
            || definition.has_class_keywords()
            || !definition.bases.is_empty()
            || !definition.decorators.is_empty()
            || !self.is_wildcard_module(self.scopes[symbol.scope].file)
            || name.starts_with("__")
        {
            return None;
        }
        let method = self.local(body, name, END)?;
        let Binding::Definition(definition, _) = self.symbols[method].binding else {
            return None;
        };
        let [decorator] = definition.decorators.as_slice() else {
            return None;
        };
        (definition.kind == DefinitionKind::Function
            && !self.binding_depends_on_branch(method, END)
            && matches!(self.probe_identity(body, decorator, definition.name.at), Value::Provider(name) if name == "builtins.staticmethod")
            && !self.source_class_member_may_change(class, "__class__", (body, END))
            && !self.source_class_member_may_change(class, "__dict__", (body, END)))
        .then_some(method)
    }

    pub(super) fn wildcard_factory_result(
        &mut self,
        invocation: Invocation,
        call: CallArguments<'_>,
        depth: usize,
    ) -> Option<Value> {
        let target = invocation.target;
        let Binding::Definition(definition, body) = self.symbols[target].binding else {
            return None;
        };
        let scope = self.symbols[target].scope;
        if depth >= MAX_BINDING_CHAIN
            || !self.is_wildcard_module(self.scopes[scope].file)
            || invocation.verified
            || invocation.implicit_descriptor_receiver
            || !matches!(invocation.receiver, Receiver::Ordinary)
            || definition.kind != DefinitionKind::Function
            || !definition.parameters.is_empty()
        {
            return None;
        }
        let [decorator] = definition.decorators.as_slice() else {
            return None;
        };
        if !matches!(self.probe_identity(scope, decorator, definition.name.at), Value::Provider(name) if name == "builtins.staticmethod")
        {
            return None;
        }
        let lookup = match body_without_docstring(definition) {
            [
                Statement {
                    kind:
                        StatementKind::Return(Some(Expression {
                            kind:
                                ExpressionKind::Call {
                                    function,
                                    arguments,
                                    keywords,
                                },
                            ..
                        })),
                    ..
                },
            ] if arguments.is_empty() && keywords.is_empty() => function.as_ref(),
            [
                Statement {
                    kind:
                        StatementKind::Assign {
                            names,
                            value: Some(value),
                            annotation: None,
                        },
                    ..
                },
                Statement {
                    kind:
                        StatementKind::If {
                            test,
                            body: missing,
                            otherwise,
                        },
                    ..
                },
                Statement {
                    kind:
                        StatementKind::Return(Some(Expression {
                            kind:
                                ExpressionKind::Call {
                                    function,
                                    arguments,
                                    keywords,
                                },
                            ..
                        })),
                    ..
                },
            ] if matches!(names.as_slice(), [name]
                    if matches!(&function.kind, ExpressionKind::Name(read) if *read == name.text)
                        && matches!(&test.kind, ExpressionKind::Not(tested)
                            if matches!(&tested.kind, ExpressionKind::Name(read) if *read == name.text)))
                && otherwise.is_empty()
                && matches!(
                    missing.as_slice(),
                    [Statement {
                        kind: StatementKind::Raise(_),
                        ..
                    }]
                )
                && arguments.is_empty()
                && keywords.is_empty() =>
            {
                value
            }
            _ => return None,
        };
        let ExpressionKind::Call {
            function,
            arguments,
            keywords,
        } = &lookup.kind
        else {
            return None;
        };
        let (_, value) = self.wildcard_dictionary_get(
            function,
            CallArguments {
                scope: body,
                before: lookup.at,
                at: lookup.at,
                positional: arguments,
                keywords,
            },
            depth + 1,
        )?;
        if let Value::Callable(class) = value
            && self.plain_default_provider(
                class.target,
                (call.scope, call.before),
                &BTreeSet::new(),
            )
        {
            Some(Value::Instance(class.target))
        } else {
            None
        }
    }

    pub(super) fn bounded_wildcard_package(&self, file: ScopeId) -> bool {
        self.is_wildcard_module(file)
            && self.scopes[file].body.iter().all(|statement| {
                matches!(&statement.kind, StatementKind::Import(_)
                    | StatementKind::Define(_)
                    | StatementKind::Evaluate(Expression { kind: ExpressionKind::Text(_), .. }))
            })
            && self.scopes[file].body.iter().any(|statement| {
                matches!(&statement.kind, StatementKind::Import(import) if import.wildcard_member)
            })
    }

    pub(super) fn wildcard_dictionary_get(
        &mut self,
        function: &Expression,
        call: CallArguments<'_>,
        depth: usize,
    ) -> Option<(SymbolId, Value)> {
        if depth >= MAX_BINDING_CHAIN
            || !call.keywords.is_empty()
            || !self.is_wildcard_module(self.scopes[call.scope].file)
        {
            return None;
        }
        let [key] = call.positional else { return None };
        let ExpressionKind::Member(receiver, method) = &function.kind else {
            return None;
        };
        let ExpressionKind::Member(class_expr, field) = &receiver.kind else {
            return None;
        };
        if method != "get" {
            return None;
        }
        let Value::Callable(class) = self.probe_identity(call.scope, class_expr, call.before)
        else {
            return None;
        };
        let Binding::Definition(definition, body) = self.symbols[class.target].binding else {
            return None;
        };
        if definition.kind != DefinitionKind::Class
            || !definition.bases.is_empty()
            || !definition.decorators.is_empty()
            || definition.has_class_keywords()
            || self.source_class_member_may_change(class.target, field, (call.scope, call.before))
        {
            return None;
        }
        let id = self.local(body, field, END)?;
        let Binding::Variable(Some(table), at) = self.symbols[id].binding else {
            return None;
        };
        let ExpressionKind::Dictionary(items) = &table.kind else {
            return None;
        };
        let (pairs, []) = items.as_chunks::<2>() else {
            return None;
        };
        if self.binding_depends_on_branch(id, END) || pairs.len() >= MAX_BINDING_CHAIN {
            return None;
        }
        let Value::Text(key) = self.probe_identity(call.scope, key, call.before) else {
            return None;
        };
        let mut seen = BTreeSet::new();
        let mut selected = None;
        for [label, value] in pairs {
            let ExpressionKind::Text(label) = &label.kind else {
                return None;
            };
            if !seen.insert(label) {
                return None;
            }
            if *label == key {
                selected = Some(value);
            }
        }
        if let Some(value) = selected {
            let value = self.identity(body, value, at, depth + 1);
            match &value {
                Value::Callable(invocation) if self.is_class(invocation.target) => {
                    Some((id, value))
                }
                Value::Provider(name) if name == "builtins.object" => Some((id, value)),
                _ => None,
            }
        } else {
            Some((id, Value::None))
        }
    }
}
