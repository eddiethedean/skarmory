//! Source-owned callbacks invoked by recognized external APIs.

use super::*;

pub(super) const CALL: &str = "external_protocol";

impl Graph<'_> {
    pub(super) fn record_m3u8_client(
        &mut self,
        function: &Expression,
        call: CallArguments<'_>,
    ) -> bool {
        let Some(callback) = self.m3u8_client_target(function, call) else {
            return false;
        };
        if let Some(callback) = callback {
            self.invoke(call.scope, callback, CALL, "possible", call.at);
        }
        true
    }

    pub(super) fn m3u8_client_target(
        &mut self,
        function: &Expression,
        call: CallArguments<'_>,
    ) -> Option<Option<Invocation>> {
        let access = (call.scope, call.before);
        if !self.full_phase03_sources
            || !self
                .discovery
                .is_some_and(|project| project.top_level_module_absent("m3u8"))
            || self.module_member_write("m3u8", "load", access).is_some()
            || !matches!(self.identity_with_dormant_declarations(call.scope, function, call.before, 0),
                Value::Provider(name) if name == "m3u8.load")
        {
            return None;
        }

        // m3u8.load(uri, timeout, headers, custom_tags_parser, http_client, verify_ssl).
        let [Some(uri), _, _, custom_parser, client, _] = load_arguments(call)? else {
            return None;
        };
        if custom_parser.is_some_and(|value| !matches!(value.kind, ExpressionKind::None)) {
            return None;
        }
        let Some(client) = client else {
            return Some(None);
        };
        let class = self
            .plain_provider_constructor(call.scope, client, call.before)
            .or_else(|| self.late_m3u8_client(call, client))?;
        if !self.plain_default_provider(class, access, &BTreeSet::new())
            || self.source_instance_member_may_change(class, "download", access)
        {
            return None;
        }
        // The upstream load function only calls download for a URL with
        // both a scheme and a network location. A local path cannot select it.
        if matches!(self.probe_identity(call.scope, uri, call.before), Value::Text(uri) if !uri.contains(':'))
        {
            return Some(None);
        }
        let Value::Callable(callback) = self.member(Value::Instance(class), "download", access, 0)
        else {
            return None;
        };
        let Binding::Definition(definition, _) = self.symbols[callback.target].binding else {
            return None;
        };
        let supplied = 4 + usize::from(matches!(callback.receiver, Receiver::Bound(_)));
        if callback.verified
            || definition.kind != DefinitionKind::Function
            || definition.is_generator
            || definition.required_positional_parameter_count > supplied
            || (definition.positional_parameter_count < supplied
                && !definition.has_variadic_positional_parameter)
            || !definition.required_keyword_only_parameters.is_empty()
        {
            return None;
        }
        Some(Some(callback))
    }

    fn late_m3u8_client(
        &mut self,
        call: CallArguments<'_>,
        client: &Expression,
    ) -> Option<SymbolId> {
        if self.files.len() != 1
            || call.scope == 0
            || !matches!(&client.kind, ExpressionKind::Call { function, .. }
                if matches!(function.kind, ExpressionKind::Name(_)))
        {
            return None;
        }
        let class = self.provider_constructor((call.scope, call.before), client)?;
        if self.symbols[class].scope != 0 || !self.is_class(class) {
            return None;
        }
        let binding = self.symbols[class].name.at;
        // A callback can name a client defined later when nothing before the
        // client definition can enter a source function. The sole module's
        // initializer is the only possible entry point before that binding.
        for statement in self.scopes[0].body {
            let pure = match &statement.kind {
                StatementKind::Import(import) => import.level == 0 && import.module == "m3u8",
                StatementKind::Evaluate(value) => matches!(value.kind, ExpressionKind::Text(_)),
                StatementKind::Define(definition) if definition.kind == DefinitionKind::Class => {
                    let declaration =
                        self.by_location[&(0, definition.name.at.line, definition.name.at.column)];
                    let Binding::Definition(_, body) = self.symbols[declaration].binding else {
                        return None;
                    };
                    self.m3u8_initializer_class(definition, body)
                }
                StatementKind::Define(definition) => closures::passive_definition(definition),
                _ => false,
            };
            if !pure {
                return None;
            }
            if matches!(&statement.kind, StatementKind::Define(definition) if position(definition.name.at) == position(binding))
            {
                return Some(class);
            }
        }
        None
    }

    fn m3u8_initializer_class(&mut self, definition: &Definition, body: ScopeId) -> bool {
        definition.decorators.is_empty()
            && definition.bases.is_empty()
            && !definition.has_class_keywords()
            && body_without_docstring(definition).iter().all(|statement| {
                let StatementKind::Define(method) = &statement.kind else {
                    return false;
                };
                method.kind == DefinitionKind::Function
                    && !method.name.text.starts_with("__")
                    && method.defaults.is_empty()
                    && method.annotations.is_empty()
                    && match method.decorators.as_slice() {
                        [] => true,
                        [decorator] => matches!(
                            self.identity_with_dormant_declarations(body, decorator, method.name.at, 0),
                            Value::Provider(name) if name == "builtins.staticmethod"
                        ) && self.module_member_write("builtins", "staticmethod", (body, method.name.at)).is_none(),
                        _ => false,
                    }
            })
    }
}

fn load_arguments<'a>(call: CallArguments<'a>) -> Option<[Option<&'a Expression>; 6]> {
    let mut arguments = [None; 6];
    if call.positional.len() > arguments.len() {
        return None;
    }
    for (slot, expression) in arguments.iter_mut().zip(call.positional) {
        *slot = Some(expression);
    }
    for (name, expression) in call.keywords {
        let slot = match name.as_str() {
            "uri" => 0,
            "timeout" => 1,
            "headers" => 2,
            "custom_tags_parser" => 3,
            "http_client" => 4,
            "verify_ssl" => 5,
            _ => return None,
        };
        if arguments[slot].replace(expression).is_some() {
            return None;
        }
    }
    Some(arguments)
}
