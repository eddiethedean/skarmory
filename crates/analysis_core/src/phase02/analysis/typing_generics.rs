//! Standard typing declarations that do not execute project callbacks.

use super::*;

pub(super) const TYPE_VAR: &str = "typing.TypeVar";

impl Graph<'_> {
    pub(super) fn bounded_type_variable(&self, call: CallArguments<'_>) -> bool {
        let access = (call.scope, call.before);
        self.phase03
            && (call.keywords.is_empty()
                || matches!(call.keywords, [(name, value)] if name == "bound"
                    && literal_forward_name(value)
                    && self.unchanged_forward_references(access)))
            && matches!(
                call.positional,
                [Expression {
                    kind: ExpressionKind::Text(_),
                    ..
                }]
            )
            && self.unchanged_typing_generic_providers(access)
            // CPython's TypeVar records the caller's module through typing._caller.
            && self.module_member_write("typing", "_caller", access).is_none()
            && self.module_member_write("typing", "sys", access).is_none()
            && self.imported_module_write("sys", access).is_none()
            && ["sys", "typing.sys"].into_iter().all(|module| {
                self.module_member_write(module, "_getframe", access).is_none()
            })
    }

    fn unchanged_forward_references(&self, access: (ScopeId, Location)) -> bool {
        self.native_class_provider_available("typing")
            && ["ForwardRef", "_type_check", "_type_convert"]
                .into_iter()
                .all(|name| self.module_member_write("typing", name, access).is_none())
    }

    pub(super) fn bounded_forward_union(
        &mut self,
        mapping: &Value,
        index: &Expression,
        scope: ScopeId,
        before: Location,
    ) -> bool {
        let Some(items) = self.forward_union_items(mapping, index, scope, before) else {
            return false;
        };
        for item in items {
            self.quoted_annotation_reads(scope, item, before, false, 0);
        }
        true
    }

    fn forward_union_items<'b>(
        &self,
        mapping: &Value,
        index: &'b Expression,
        scope: ScopeId,
        before: Location,
    ) -> Option<&'b [Expression]> {
        let access = (scope, before);
        if !self.phase03
            || !matches!(mapping, Value::Provider(provider) if provider == "typing.Union")
            || !self.unchanged_forward_references(access)
            || self.imported_module_write("typing", access).is_some()
            || self
                .module_member_write("typing", "Union", access)
                .is_some()
            || self
                .module_member_write("typing", "_UnionGenericAlias", access)
                .is_some()
        {
            return None;
        }
        let ExpressionKind::Sequence { items, list: false } = &index.kind else {
            return None;
        };
        ((2..=32).contains(&items.len()) && items.iter().all(literal_forward_name)).then_some(items)
    }

    pub(super) fn declare_typed_dictionary(&mut self, scope: ScopeId, class: &Definition) -> bool {
        let access = (scope, class.name.at);
        if !self.unchanged_typed_dictionary(class, access) {
            return false;
        }
        let Some(&id) = self
            .by_location
            .get(&(scope, class.name.at.line, class.name.at.column))
        else {
            return false;
        };
        let Binding::Definition(_, class_scope) = self.symbols[id].binding else {
            return false;
        };
        let body = body_without_docstring(class);
        if !body.iter().all(|statement| {
            matches!(&statement.kind, StatementKind::Assign { names, value: None, annotation: Some(_) }
                if names.len() == 1 && !names[0].text.starts_with('_'))
        }) {
            return false;
        }
        for &field in self.scopes[class_scope].names.values().flatten() {
            self.declaration_contracts
                .insert(field, "typed_dictionary_field");
        }
        self.declaration_contracts.insert(id, "typed_dictionary");
        true
    }

    fn unchanged_typed_dictionary(&self, class: &Definition, access: (ScopeId, Location)) -> bool {
        class.table_keyword.is_none()
            && class.metaclass.is_none()
            && class.decorators.is_empty()
            && self.unchanged_forward_references(access)
            && self.imported_module_write("typing", access).is_none()
            && ["TypedDict", "_TypedDictMeta", "_is_dunder", "_type_check"]
                .into_iter()
                .all(|name| self.module_member_write("typing", name, access).is_none())
    }

    pub(super) fn read_forward_type_declaration(&mut self, scope: ScopeId, name: &str) {
        let file = self.scopes[scope].file;
        let LexicalBinding::Found(binding) = self.lexical_binding(scope, name, END, true) else {
            return;
        };
        let symbol = &self.symbols[binding];
        if symbol.scope != file
            || self.scopes[file].open_wildcard
            || self.binding_depends_on_branch(binding, END)
            || self.has_module_binding_write(file, name)
        {
            return;
        }
        match symbol.binding {
            Binding::Definition(class, _) if class.kind == DefinitionKind::Class => {
                if self.unchanged_typed_dictionary(class, (file, class.name.at))
                    && matches!(class.bases.as_slice(), [base] if matches!(self.probe_identity(file, base, class.name.at),
                        Value::Provider(provider) if provider == "typing.TypedDict"))
                {
                    self.edge(file, binding, "type_reference", "certain");
                }
            }
            Binding::Variable(
                Some(Expression {
                    kind: ExpressionKind::Subscript { value, index },
                    ..
                }),
                at,
            ) => {
                let provider = self.probe_identity(file, value, at);
                if self
                    .forward_union_items(&provider, index, file, at)
                    .is_some()
                {
                    self.read.insert(binding);
                }
            }
            _ => {}
        }
    }

    pub(super) fn bounded_generic_alias(
        &self,
        base: &Value,
        index: &Value,
        access: (ScopeId, Location),
    ) -> bool {
        self.phase03
            && matches!(base, Value::Provider(name) if name == "typing.Generic")
            && matches!(index, Value::TypingTypeVariable)
            && self.unchanged_typing_generic_providers(access)
    }

    pub(super) fn bounded_generic_annotation(
        &mut self,
        invocation: Invocation,
        access: (ScopeId, Location),
        eager_argument: Option<&Expression>,
    ) -> bool {
        let source = &self.symbols[invocation.target];
        let Binding::Definition(definition, _) = source.binding else {
            return false;
        };
        let [base] = definition.bases.as_slice() else {
            return false;
        };
        if invocation.verified
            || definition.kind != DefinitionKind::Class
            || !passive_generic_declaration(definition)
            || !matches!(
                self.probe_identity(source.scope, base, definition.name.at),
                Value::TypingGenericAlias
            )
        {
            return false;
        }
        if !self.unchanged_typing_generic_providers(access)
            || self.source_class_may_change(invocation.target, access)
            || self.has_unmodeled_class_write(invocation.target)
            || !self
                .class_discovery_writes(invocation.target, access.0)
                .is_empty()
        {
            if eager_argument.is_some() {
                self.scope_issue(
                    access.0,
                    access.1,
                    "unresolved_subscript",
                    "generic annotation can depend on a changed class subscript",
                );
            }
            return false;
        }
        // This declaration has exactly one TypeVar. A quoted argument reaches
        // typing's cache as a builtin string and compiles as a forward reference.
        if let Some(argument) = eager_argument
            && !matches!(&argument.kind, ExpressionKind::Text(source)
                if source == source.trim() && !source.contains('\0')
                    && skarmory_python::phase02::quoted_annotation(source, argument.at).is_some())
        {
            self.scope_issue(
                access.0,
                argument.at,
                "unresolved_subscript",
                "generic annotation requires one supported quoted type argument",
            );
            return false;
        }
        true
    }

    pub(super) fn unchanged_typing_generic_providers(&self, access: (ScopeId, Location)) -> bool {
        !self.modules.contains_key("typing")
            && self.imported_module_write("typing", access).is_none()
            && ["TypeVar", "Generic", "_GenericAlias", "_collect_parameters"]
                .iter()
                .all(|name| self.module_member_write("typing", name, access).is_none())
            && ["__class_getitem__", "__init_subclass__"]
                .iter()
                .all(|name| {
                    self.module_member_write("typing.Generic", name, access)
                        .is_none()
                })
    }
}

fn literal_forward_name(value: &Expression) -> bool {
    matches!(&value.kind, ExpressionKind::Text(name) if skarmory_python::simple_name(name))
}

pub(super) fn passive_generic_declaration(definition: &Definition) -> bool {
    !definition.has_class_keywords()
        && definition.decorators.is_empty()
        && body_without_docstring(definition).is_empty()
}
