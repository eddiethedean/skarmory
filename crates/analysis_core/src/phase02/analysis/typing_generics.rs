//! Standard typing declarations that do not execute project callbacks.

use super::*;

pub(super) const TYPE_VAR: &str = "typing.TypeVar";

impl Graph<'_> {
    pub(super) fn bounded_type_variable(&self, call: CallArguments<'_>) -> bool {
        self.phase03
            && call.keywords.is_empty()
            && matches!(
                call.positional,
                [Expression {
                    kind: ExpressionKind::Text(_),
                    ..
                }]
            )
            && self.unchanged_typing_generic_providers((call.scope, call.before))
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
