//! Source-owned callbacks invoked by recognized external APIs.

use super::*;

pub(super) const CALL: &str = "external_protocol";

impl Graph<'_> {
    pub(super) fn record_m3u8_client(
        &mut self,
        function: &Expression,
        call: CallArguments<'_>,
    ) -> bool {
        let access = (call.scope, call.before);
        if !self.full_phase03_sources
            || !self
                .discovery
                .is_some_and(|project| project.top_level_module_absent("m3u8"))
            || self.module_member_write("m3u8", "load", access).is_some()
            || !matches!(self.identity_with_dormant_declarations(call.scope, function, call.before, 0),
                Value::Provider(name) if name == "m3u8.load")
        {
            return false;
        }

        // m3u8.load(uri, timeout, headers, custom_tags_parser, http_client, verify_ssl).
        let Some([Some(uri), _, _, custom_parser, client, _]) = load_arguments(call) else {
            return false;
        };
        if custom_parser.is_some_and(|value| !matches!(value.kind, ExpressionKind::None)) {
            return false;
        }
        let Some(client) = client.filter(|value| !matches!(value.kind, ExpressionKind::None))
        else {
            return client.is_none();
        };
        let Some(class) = self.plain_provider_constructor(call.scope, client, call.before) else {
            return false;
        };
        if !self.plain_default_provider(class, access, &BTreeSet::new())
            || self.source_instance_member_may_change(class, "download", access)
        {
            return false;
        }
        // The upstream load function only calls download for a URL with
        // both a scheme and a network location. A local path cannot select it.
        if matches!(self.probe_identity(call.scope, uri, call.before), Value::Text(uri) if !uri.contains(':'))
        {
            return true;
        }
        let Value::Callable(callback) = self.member(Value::Instance(class), "download", access, 0)
        else {
            return false;
        };
        let Binding::Definition(definition, _) = self.symbols[callback.target].binding else {
            return false;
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
            return false;
        }
        self.invoke(call.scope, callback, CALL, "possible", call.at);
        true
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
