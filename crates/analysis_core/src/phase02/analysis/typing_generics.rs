//! Standard typing declarations that do not execute project callbacks.

use super::*;

pub(super) const TYPE_VAR: &str = "typing.TypeVar";

impl Graph<'_> {
    pub(super) fn bounded_type_variable(&self, call: CallArguments<'_>) -> bool {
        let access = (call.scope, call.before);
        self.phase03
            && call.keywords.is_empty()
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

    fn unchanged_typing_generic_providers(&self, access: (ScopeId, Location)) -> bool {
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

pub(super) fn passive_generic_declaration(definition: &Definition) -> bool {
    !definition.has_class_keywords()
        && definition.decorators.is_empty()
        && body_without_docstring(definition).is_empty()
}
