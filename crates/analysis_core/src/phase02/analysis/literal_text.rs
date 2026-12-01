//! Bounded literal string operations and string-enum iteration.

use super::*;

const MAX_ENUM_MEMBERS: usize = 128;
const MAX_TEXT_BYTES: usize = 65_536;
const MAX_SPLIT_ITEMS: usize = 128;

pub(super) struct TextCall<'a> {
    pub(super) value: Value,
    enum_projection: Option<EnumProjection<'a>>,
}

struct EnumProjection<'a> {
    iterable: &'a Expression,
    members: Vec<(SymbolId, &'a str)>,
}

impl<'a> Graph<'a> {
    pub(super) fn literal_string_enum(&mut self, class: SymbolId) -> bool {
        self.string_enum_members(class, 0).is_some()
    }

    pub(super) fn string_enum_value_constructor(
        &mut self,
        class: SymbolId,
        call: CallArguments<'_>,
    ) -> Option<SymbolId> {
        let [argument] = call.positional else {
            return None;
        };
        if !call.keywords.is_empty()
            || self
                .module_member_write("enum", "Enum", (call.scope, call.before))
                .is_some()
            || self.has_unmodeled_class_write(class)
            || !self.class_discovery_writes(class, call.scope).is_empty()
        {
            return None;
        }
        let Value::Text(value) = self.identity(call.scope, argument, call.before, 0) else {
            return None;
        };
        self.string_enum_members(class, 0)?
            .into_iter()
            .find_map(|(member, candidate)| (candidate == value.as_str()).then_some(member))
    }

    pub(super) fn declare_native_enum(&mut self, class: SymbolId) -> bool {
        let symbol = &self.symbols[class];
        let Binding::Definition(definition, body) = symbol.binding else {
            return false;
        };
        let [base] = definition.bases.as_slice() else {
            return false;
        };
        let scope = symbol.scope;
        let at = definition.name.at;
        if definition.kind != DefinitionKind::Class
            || definition.has_class_keywords()
            || !definition.decorators.is_empty()
            || !self.native_class_provider_available("enum")
            || self.imported_module_write("enum", (scope, at)).is_some()
            || self
                .module_member_write("enum", "Enum", (scope, at))
                .is_some()
            || self
                .module_member_write("enum", "EnumType", (scope, at))
                .is_some()
            || !matches!(self.probe_identity(scope, base, at), Value::Provider(provider) if provider == "enum.Enum")
        {
            return false;
        }
        let statements = body_without_docstring(definition);
        if statements.len() > MAX_ENUM_MEMBERS {
            return false;
        }
        let mut members = BTreeSet::new();
        for statement in statements {
            let StatementKind::Assign {
                names,
                annotation: None,
                value:
                    Some(Expression {
                        kind: ExpressionKind::Text(_) | ExpressionKind::Scalar(Some(_)),
                        ..
                    }),
            } = &statement.kind
            else {
                return false;
            };
            let [name] = names.as_slice() else {
                return false;
            };
            if !name
                .text
                .as_bytes()
                .first()
                .is_some_and(u8::is_ascii_uppercase)
                || !members.insert(name.text.as_str())
            {
                return false;
            }
        }
        for name in members {
            if let Some(target) = self.local(body, name, END) {
                self.declaration_contracts
                    .insert(target, "enum_member_declaration");
            }
        }
        true
    }

    pub(super) fn string_enum_members(
        &mut self,
        class: SymbolId,
        depth: usize,
    ) -> Option<Vec<(SymbolId, &'a str)>> {
        let symbol = &self.symbols[class];
        let declaration_scope = symbol.scope;
        let Binding::Definition(definition, class_scope) = symbol.binding else {
            return None;
        };
        let [text_base, enum_base] = definition.bases.as_slice() else {
            return None;
        };
        let body = body_without_docstring(definition);
        if definition.kind != DefinitionKind::Class
            || definition.has_class_keywords()
            || !definition.decorators.is_empty()
            || body.is_empty()
            || body.len() > MAX_ENUM_MEMBERS
        {
            return None;
        }
        let mut names = BTreeSet::new();
        let mut values = BTreeSet::new();
        let mut members = Vec::new();
        for statement in body {
            let StatementKind::Assign {
                names: targets,
                value:
                    Some(Expression {
                        kind: ExpressionKind::Text(value),
                        ..
                    }),
                annotation: None,
            } = &statement.kind
            else {
                return None;
            };
            let [name] = targets.as_slice() else {
                return None;
            };
            if !name
                .text
                .as_bytes()
                .first()
                .is_some_and(u8::is_ascii_uppercase)
                || !names.insert(name.text.as_str())
            {
                return None;
            }
            // Enum iteration omits aliases and preserves first declaration order.
            if values.insert(value.as_str()) {
                members.push((
                    *self
                        .by_location
                        .get(&(class_scope, name.at.line, name.at.column))?,
                    value.as_str(),
                ));
            }
        }
        let at = definition.name.at;
        if self.scopes[self.scopes[declaration_scope].file].open_wildcard
            || self
                .module_member_write("builtins", "str", (declaration_scope, at))
                .is_some()
            || !matches!(self.identity_with_dormant_declarations(declaration_scope, text_base, at, depth + 1),
                Value::Provider(provider) if provider == "builtins.str")
            || !matches!(self.identity_with_dormant_declarations(declaration_scope, enum_base, at, depth + 1),
                Value::Provider(provider) if provider == "enum.Enum")
        {
            return None;
        }
        Some(members)
    }

    fn enum_projection<'b>(
        &mut self,
        call: CallArguments<'b>,
        argument: &'b Expression,
        depth: usize,
    ) -> Option<EnumProjection<'b>>
    where
        'a: 'b,
    {
        let ExpressionKind::Comprehension {
            form: ComprehensionForm::Generator,
            iterators,
            elements,
        } = &argument.kind
        else {
            return None;
        };
        let [iterator] = iterators.as_slice() else {
            return None;
        };
        let [
            Expression {
                kind: ExpressionKind::Member(base, member),
                ..
            },
        ] = elements.as_slice()
        else {
            return None;
        };
        if !iterator.filters.is_empty()
            || member != "value"
            || !matches!(base.kind, ExpressionKind::IterationVariable(at)
                if position(at) == position(iterator.target))
        {
            return None;
        }
        let Value::Callable(class) =
            self.identity(call.scope, &iterator.iterable, call.before, depth + 1)
        else {
            return None;
        };
        if class.verified
            || !self
                .class_discovery_writes(class.target, call.scope)
                .is_empty()
        {
            return None;
        }
        Some(EnumProjection {
            iterable: &iterator.iterable,
            members: self.string_enum_members(class.target, depth + 1)?,
        })
    }

    pub(super) fn literal_text_call<'b>(
        &mut self,
        function: &Expression,
        call: CallArguments<'b>,
        depth: usize,
    ) -> Option<TextCall<'b>>
    where
        'a: 'b,
    {
        let ExpressionKind::Member(base, method) = &function.kind else {
            return None;
        };
        if !call.keywords.is_empty()
            || !matches!(method.as_str(), "format" | "join" | "split" | "lower")
        {
            return None;
        }
        let Value::Text(receiver) = self.identity(call.scope, base, call.before, depth + 1) else {
            return None;
        };
        if method == "lower"
            && call.positional.is_empty()
            && receiver.is_ascii()
            && receiver.len() <= MAX_TEXT_BYTES
        {
            return Some(TextCall {
                value: Value::Text(receiver.to_ascii_lowercase()),
                enum_projection: None,
            });
        }
        let [argument] = call.positional else {
            return None;
        };
        if method == "join" {
            let projection = self.enum_projection(call, argument, depth + 1)?;
            let separator_count = projection.members.len().saturating_sub(1);
            let total = projection
                .members
                .iter()
                .map(|(_, value)| value.len())
                .sum::<usize>();
            if total.saturating_add(receiver.len().saturating_mul(separator_count)) > MAX_TEXT_BYTES
            {
                return None;
            }
            let members: Vec<_> = projection.members.iter().map(|(_, value)| *value).collect();
            return Some(TextCall {
                value: Value::Text(members.join(&receiver)),
                enum_projection: Some(projection),
            });
        }

        let Value::Text(argument) = self.identity(call.scope, argument, call.before, depth + 1)
        else {
            return None;
        };
        if receiver.len().saturating_add(argument.len()) > MAX_TEXT_BYTES {
            return None;
        }
        let value = if method == "split" {
            Value::Sequence(
                split_text(&receiver, &argument)?
                    .into_iter()
                    .map(Value::Text)
                    .collect(),
            )
        } else {
            let (prefix, suffix) = receiver.split_once("{}")?;
            if prefix.contains(['{', '}']) || suffix.contains(['{', '}']) {
                return None;
            }
            Value::Text([prefix, &argument, suffix].concat())
        };
        Some(TextCall {
            value,
            enum_projection: None,
        })
    }

    pub(super) fn literal_split_items(
        &mut self,
        scope: ScopeId,
        value: &Expression,
        before: Location,
        depth: usize,
    ) -> Option<Vec<Value>> {
        let ExpressionKind::Call {
            function,
            arguments,
            keywords,
        } = &value.kind
        else {
            return None;
        };
        if !matches!(&function.kind, ExpressionKind::Member(_, member) if member == "split") {
            return None;
        }
        let call = self.literal_text_call(
            function,
            CallArguments {
                scope,
                before,
                at: value.at,
                positional: arguments,
                keywords,
            },
            depth,
        )?;
        match call.value {
            Value::Sequence(items) => Some(items),
            _ => None,
        }
    }

    pub(super) fn walk_literal_local_format(
        &mut self,
        scope: ScopeId,
        function: &Expression,
        mapping: &Expression,
        before: Location,
    ) -> bool {
        let ExpressionKind::Member(receiver, method) = &function.kind else {
            return false;
        };
        let ExpressionKind::Text(template) = &receiver.kind else {
            return false;
        };
        let Some(field) = template
            .strip_prefix('{')
            .and_then(|rest| rest.strip_suffix('}'))
        else {
            return false;
        };
        let ExpressionKind::Call {
            function: locals,
            arguments,
            keywords,
        } = &mapping.kind
        else {
            return false;
        };
        if method != "format"
            || !skarmory_python::simple_name(field)
            || !self.in_function(scope)
            || !arguments.is_empty()
            || !keywords.is_empty()
            || !matches!(self.probe_identity(scope, locals, before),
                Value::Provider(provider) if provider == "builtins.locals")
        {
            return false;
        }

        // One simple field reads one keyword. Restrict the selected value to
        // built-in scalars so formatting cannot invoke a user-defined hook.
        let bindings: Vec<_> = self
            .local_namespace_bindings(scope, before)
            .into_iter()
            .filter(|&id| self.lexical_binding_key(scope, &self.symbols[id].name.text) == field)
            .collect();
        if bindings.is_empty()
            || !bindings.iter().all(|&id| {
                self.symbols[id].scope == scope && self.binding(id, before, 0).is_builtin_scalar()
            })
        {
            return false;
        }
        self.walk_expression(scope, function, before, true);
        self.walk_expression(scope, locals, before, true);
        if self.scopes[scope].namespace_reads.is_empty() {
            self.read.extend(bindings);
        } else {
            // Python 3.11 can refresh the dictionary from an earlier locals() call.
            self.read_local_namespace(scope, before, mapping.at);
        }
        true
    }

    pub(super) fn walk_literal_text_call(
        &mut self,
        function: &Expression,
        call: CallArguments<'_>,
    ) -> bool {
        let Some(result) = self.literal_text_call(function, call, 0) else {
            if let Some(parameter) = self.text_lower_parameter(function, call)
                && self.normalizes_property_parameter(call.scope, call.before, parameter)
            {
                self.walk_expression(call.scope, function, call.before, true);
                self.text_parameter_calls.push(ParameterCall {
                    scope: call.scope,
                    parameter,
                    at: call.at,
                });
                return true;
            }
            return false;
        };
        self.walk_expression(call.scope, function, call.before, true);
        if let Some(projection) = result.enum_projection {
            self.walk(call.scope, projection.iterable, call.before);
            self.read
                .extend(projection.members.into_iter().map(|(symbol, _)| symbol));
        } else {
            for argument in call.positional {
                self.walk(call.scope, argument, call.before);
            }
        }
        true
    }

    pub(super) fn text_lower_parameter(
        &self,
        function: &Expression,
        call: CallArguments<'_>,
    ) -> Option<SymbolId> {
        let ExpressionKind::Member(base, method) = &function.kind else {
            return None;
        };
        if method != "lower" || !call.positional.is_empty() || !call.keywords.is_empty() {
            return None;
        }
        self.parameter_binding(call.scope, base, call.before)
            .filter(|&parameter| self.symbols[parameter].scope == call.scope)
    }
}

pub(super) fn split_text(receiver: &str, separator: &str) -> Option<Vec<String>> {
    if separator.is_empty() || receiver.len().saturating_add(separator.len()) > MAX_TEXT_BYTES {
        return None;
    }
    let parts: Vec<_> = receiver
        .split(separator)
        .take(MAX_SPLIT_ITEMS + 1)
        .collect();
    (parts.len() <= MAX_SPLIT_ITEMS).then(|| parts.into_iter().map(str::to_owned).collect())
}
