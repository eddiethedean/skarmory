//! A bound method copied between two fresh instances in one closed module.

use super::*;

impl<'a> Graph<'a> {
    pub(super) fn source_instance_replacement_store(
        &mut self,
        scope: ScopeId,
        statement: &Statement,
    ) -> bool {
        self.source_instance_replacement(scope, statement, true)
            .is_some()
    }

    pub(super) fn walk_source_instance_replacement(
        &mut self,
        scope: ScopeId,
        statement: &Statement,
    ) -> bool {
        let Some((receiver, invocation)) =
            self.source_instance_replacement(scope, statement, false)
        else {
            return false;
        };
        self.walk(scope, receiver, statement.at);
        self.direct.insert(invocation.target);
        self.invoke(scope, invocation, "direct_call", "certain", statement.at);
        true
    }

    fn source_instance_replacement(
        &mut self,
        scope: ScopeId,
        statement: &Statement,
        at_store: bool,
    ) -> Option<(&'a Expression, Invocation)> {
        if self.files.len() != 1 || scope != self.scopes[scope].file || !self.terminal_proofs {
            return None;
        }
        let [declarations @ .., first, second, store, call] = self.scopes[scope].body else {
            return None;
        };
        if !std::ptr::eq(statement, if at_store { store } else { call })
            || !declarations.iter().all(|statement| {
                matches!(&statement.kind, StatementKind::Define(class)
                if class.kind == DefinitionKind::Class
                && class.decorators.is_empty()
                && class.bases.is_empty()
                && !class.has_class_keywords()
                && body_without_docstring(class).iter().all(|entry| {
                    matches!(&entry.kind, StatementKind::Define(method)
                        if method.kind == DefinitionKind::Function
                        && method.decorators.is_empty()
                        && method.defaults.is_empty()
                        && method.annotations.is_empty())
                }))
            })
        {
            return None;
        }
        let StatementKind::WriteAttribute {
            receiver,
            member,
            value:
                Some(Expression {
                    kind: ExpressionKind::Member(donor, donor_member),
                    ..
                }),
        } = &store.kind
        else {
            return None;
        };
        let StatementKind::Evaluate(Expression {
            kind:
                ExpressionKind::Call {
                    function,
                    arguments,
                    keywords,
                },
            ..
        }) = &call.kind
        else {
            return None;
        };
        let ExpressionKind::Member(called_receiver, called_member) = &function.kind else {
            return None;
        };
        let (ExpressionKind::Name(receiver_name), ExpressionKind::Name(donor_name)) =
            (&receiver.kind, &donor.kind)
        else {
            return None;
        };
        if receiver_name == donor_name
            || member.starts_with("__")
            || donor_member.starts_with("__")
            || member != called_member
            || !matches!(&called_receiver.kind, ExpressionKind::Name(name) if name == receiver_name)
            || !arguments.is_empty()
            || !keywords.is_empty()
        {
            return None;
        }

        // Both allocations precede the store, and the call is the next and
        // final operation. Neither receiver can escape across this region.
        let first = self.fresh_bound_replacement_receiver(scope, first)?;
        let second = self.fresh_bound_replacement_receiver(scope, second)?;
        let (receiver_class, donor_class) = match (first, second) {
            ((first, class), (second, other)) if first == receiver_name && second == donor_name => {
                (class, other)
            }
            ((first, class), (second, other)) if first == donor_name && second == receiver_name => {
                (other, class)
            }
            _ => return None,
        };
        let access = Some((scope, store.at));
        let Value::Callable(previous) = self.class_member_at(receiver_class, member, 0, access)?
        else {
            return None;
        };
        let Value::Callable(replacement) =
            self.class_member_at(donor_class, donor_member, 0, access)?
        else {
            return None;
        };
        let Binding::Definition(old, _) = self.symbols[previous.target].binding else {
            return None;
        };
        let Binding::Definition(new, _) = self.symbols[replacement.target].binding else {
            return None;
        };
        if previous.verified
            || replacement.verified
            || self.scopes[self.symbols[previous.target].scope].owner != Some(receiver_class)
            || self.scopes[self.symbols[replacement.target].scope].owner != Some(donor_class)
            || !field_dispatch::plain_method(old, 1)
            || !field_dispatch::plain_method(new, 1)
            || !self.source_provider_returns_scalar(replacement.target, &BTreeSet::new(), 0)
        {
            return None;
        }
        Some((
            called_receiver,
            replacement.bind_receiver(Receiver::Bound(donor_class)),
        ))
    }

    fn fresh_bound_replacement_receiver<'s>(
        &mut self,
        scope: ScopeId,
        statement: &'s Statement,
    ) -> Option<(&'s str, SymbolId)> {
        let StatementKind::Assign {
            names,
            value: Some(value),
            annotation: None,
        } = &statement.kind
        else {
            return None;
        };
        let [name] = names.as_slice() else {
            return None;
        };
        let class = self.plain_provider_constructor(scope, value, statement.at)?;
        let access = (scope, statement.at);
        (name.text != "__all__"
            && self.plain_default_provider(class, access, &BTreeSet::new())
            && !self.source_class_may_change(class, (scope, END))
            && !self.source_instance_member_may_change(class, "__class__", (scope, END))
            && ["__slots__", "__setattr__", "__del__"]
                .into_iter()
                .all(|name| self.class_member_at(class, name, 0, Some(access)).is_none()))
        .then_some((name.text.as_str(), class))
    }
}
