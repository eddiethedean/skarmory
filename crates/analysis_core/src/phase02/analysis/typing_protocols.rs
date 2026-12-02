//! Source order and namespace identity for native typing protocol declarations.

use super::*;

const PROTOCOL: &str = "typing_protocol";
pub(super) const FIELD: &str = "typing_protocol_field";

impl<'a> Graph<'a> {
    pub(super) fn index_typing_protocols(&mut self) {
        if !self.full_phase03_sources && self.file_native_providers.is_empty() {
            return;
        }
        for id in 0..self.symbols.len() {
            let symbol = &self.symbols[id];
            let Binding::Definition(class, body) = symbol.binding else {
                continue;
            };
            let [base] = class.bases.as_slice() else {
                continue;
            };
            let scope = symbol.scope;
            if class.kind != DefinitionKind::Class
                || class.has_class_keywords()
                || !class.decorators.is_empty()
                || self
                    .with_annotation_scope(scope, id, |graph| {
                        graph.protocol_origin(scope, base, class.name.at, 0)
                    })
                    .is_none()
            {
                continue;
            }
            self.declaration_contracts.insert(id, PROTOCOL);
            for &field in self.scopes[body].names.values().flatten() {
                if matches!(self.symbols[field].binding, Binding::Variable(..)) {
                    self.declaration_contracts.insert(field, FIELD);
                }
            }
        }
    }

    fn protocol_origin(
        &mut self,
        scope: ScopeId,
        expression: &'a Expression,
        at: Location,
        depth: usize,
    ) -> Option<&'static str> {
        if depth >= MAX_BINDING_CHAIN {
            return None;
        }
        let (module, access) = match &expression.kind {
            ExpressionKind::Name(name) => {
                let LexicalBinding::Found(binding) = self.lexical_binding(scope, name, at, true)
                else {
                    return None;
                };
                if self.binding_depends_on_branch(binding, at) {
                    return None;
                }
                let symbol = &self.symbols[binding];
                match symbol.binding {
                    Binding::Import(import)
                        if import.level == 0 && import.member.as_deref() == Some("Protocol") =>
                    {
                        (
                            typing_provider(&import.module)?,
                            (symbol.scope, symbol.name.at),
                        )
                    }
                    Binding::Variable(Some(value), before) => {
                        return self.protocol_origin(symbol.scope, value, before, depth + 1);
                    }
                    _ => return None,
                }
            }
            ExpressionKind::Member(receiver, member) if member == "Protocol" => {
                let Value::Provider(provider) =
                    self.identity_with_dormant_declarations(scope, receiver, at, depth + 1)
                else {
                    return None;
                };
                (typing_provider(&provider)?, (scope, at))
            }
            ExpressionKind::Subscript { value, index }
                if matches!(
                    self.probe_identity(scope, index, at),
                    Value::TypingTypeVariable
                ) =>
            {
                return self.protocol_origin(scope, value, at, depth + 1);
            }
            _ => return None,
        };
        let file = self.scopes[access.0].file;
        let end = if self.in_function(access.0) {
            END
        } else {
            access.1
        };
        if !self.native_class_provider_available(module)
            || self.imported_module_write(module, (file, end)).is_some()
            || self.foreign_module_member_write(module, "Protocol", file)
            || self.protocol_slot_exposed(file, self.scopes[file].body, end, module, 0)
        {
            return None;
        }
        Some(module)
    }

    fn protocol_slot_exposed(
        &mut self,
        scope: ScopeId,
        statements: &'a [Statement],
        end: Location,
        module: &str,
        depth: usize,
    ) -> bool {
        if depth >= MAX_BINDING_CHAIN {
            return true;
        }
        statements
            .iter()
            .take_while(|statement| position(statement.at) < position(end))
            .any(|statement| {
                let at = statement.at;
                let mut called = false;
                self.visit_statement_proof_calls(scope, statement, true, &mut |graph, call| {
                    if !called {
                        called = graph.protocol_call_exposes_slot(scope, at, call, module, depth);
                    }
                });
                if called {
                    return true;
                }
                match &statement.kind {
                    StatementKind::WriteAttribute {
                        receiver, member, ..
                    } => member == "Protocol" && self.protocol_module(scope, receiver, at, module),
                    StatementKind::WriteDictionaryEntry { mapping, key, .. } => {
                        matches!(&key.kind, ExpressionKind::Text(name) if name == "Protocol")
                            && self.protocol_namespace(scope, mapping, at, module, 0)
                    }
                    StatementKind::WriteModuleEntry {
                        mapping,
                        module: name,
                        ..
                    } => {
                        name == "Protocol" && self.protocol_namespace(scope, mapping, at, module, 0)
                    }
                    StatementKind::Define(class) if class.kind == DefinitionKind::Class => self
                        .by_location
                        .get(&(scope, class.name.at.line, class.name.at.column))
                        .copied()
                        .is_some_and(|id| {
                            let Binding::Definition(_, body) = self.symbols[id].binding else {
                                return true;
                            };
                            self.protocol_slot_exposed(body, &class.body, end, module, depth + 1)
                        }),
                    StatementKind::If {
                        test,
                        body,
                        otherwise,
                    } => {
                        let truth = self.indexed_bool(scope, test, at, 0);
                        (truth != Some(false)
                            && self.protocol_slot_exposed(scope, body, end, module, depth + 1))
                            || (truth != Some(true)
                                && self.protocol_slot_exposed(
                                    scope,
                                    otherwise,
                                    end,
                                    module,
                                    depth + 1,
                                ))
                    }
                    StatementKind::With { body, .. } => {
                        self.protocol_slot_exposed(scope, body, end, module, depth + 1)
                    }
                    _ => false,
                }
            })
    }

    fn protocol_call_exposes_slot(
        &mut self,
        scope: ScopeId,
        at: Location,
        call: &Expression,
        module: &str,
        depth: usize,
    ) -> bool {
        let ExpressionKind::Call {
            function,
            arguments,
            keywords,
        } = &call.kind
        else {
            return false;
        };
        let target = self.probe_identity(scope, function, at);
        if matches!(&target, Value::Provider(provider) if provider == "builtins.vars")
            && arguments.len() == 1
            && keywords.is_empty()
        {
            return false;
        }
        if arguments
            .iter()
            .chain(keywords.iter().map(|(_, value)| value))
            .any(|argument| {
                self.protocol_module(scope, argument, at, module)
                    || self.protocol_namespace(scope, argument, at, module, 0)
            })
            || matches!(&function.kind, ExpressionKind::Member(receiver, _)
            if self.protocol_namespace(scope, receiver, at, module, 0))
        {
            return true;
        }
        if let Value::Callable(call) = target
            && !call.verified
            && let Binding::Definition(definition, body) = self.symbols[call.target].binding
            && definition.kind == DefinitionKind::Function
            && !definition.is_generator
        {
            return self.protocol_slot_exposed(body, &definition.body, END, module, depth + 1);
        }
        false
    }

    fn protocol_module(
        &mut self,
        scope: ScopeId,
        value: &Expression,
        at: Location,
        module: &str,
    ) -> bool {
        matches!(self.identity_with_dormant_declarations(scope, value, at, 0), Value::Provider(name) if name == module)
    }

    fn protocol_namespace(
        &mut self,
        scope: ScopeId,
        value: &Expression,
        at: Location,
        module: &str,
        depth: usize,
    ) -> bool {
        if depth >= MAX_BINDING_CHAIN {
            return true;
        }
        match &value.kind {
            ExpressionKind::Member(receiver, name) if name == "__dict__" => {
                self.protocol_module(scope, receiver, at, module)
            }
            ExpressionKind::Call {
                function,
                arguments,
                keywords,
            } if keywords.is_empty()
                && matches!(self.identity_with_dormant_declarations(scope, function, at, 0),
                    Value::Provider(provider) if provider == "builtins.vars") =>
            {
                matches!(arguments.as_slice(), [argument] if self.protocol_module(scope, argument, at, module))
            }
            ExpressionKind::Name(name) => {
                if let LexicalBinding::Found(binding) = self.lexical_binding(scope, name, at, true)
                    && let Binding::Variable(Some(value), before) = self.symbols[binding].binding
                {
                    return self.protocol_namespace(
                        self.symbols[binding].scope,
                        value,
                        before,
                        module,
                        depth + 1,
                    );
                }
                false
            }
            _ => false,
        }
    }
}

fn typing_provider(module: &str) -> Option<&'static str> {
    match module {
        "typing" => Some("typing"),
        "typing_extensions" => Some("typing_extensions"),
        _ => None,
    }
}
