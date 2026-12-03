//! Read a required string key from a fresh literal mapping passed to a source method.

use super::*;

pub(super) const CALL: &str = "literal_mapping_method_call";

pub(super) struct MappingRead {
    scope: ScopeId,
    at: Location,
}

impl Graph<'_> {
    pub(super) fn literal_mapping_method_call(
        &mut self,
        invocation: Invocation,
        call: CallArguments<'_>,
    ) -> bool {
        let Receiver::Bound(class) = invocation.receiver else {
            return false;
        };
        let symbol = &self.symbols[invocation.target];
        let Binding::Definition(method, _) = symbol.binding else {
            return false;
        };
        let Some((_, required)) = mapping_read(method) else {
            return false;
        };
        let [argument] = call.positional else {
            return false;
        };
        let ExpressionKind::Dictionary(items) = &argument.kind else {
            return false;
        };
        let pairs = items.as_chunks::<2>().0;
        let access = (call.scope, call.before);
        self.terminal_proofs
            && !invocation.verified
            && call.keywords.is_empty()
            && call.scope == self.scopes[call.scope].file
            && self.scopes[symbol.scope].owner == Some(class)
            && !self.source_instance_member_may_change(class, &symbol.name.text, access)
            && pairs.iter().all(|[key, value]| {
                matches!(key.kind, ExpressionKind::Text(_)) && closures::inert_default(value)
            })
            && pairs
                .iter()
                .any(|[key, _]| matches!(&key.kind, ExpressionKind::Text(key) if key == required))
            && self.plain_default_provider(class, access, &BTreeSet::new())
            && !self.source_class_lineage_may_change(class, access)
            && self
                .class_member_at(class, "__del__", 0, Some(access))
                .is_none()
    }

    pub(super) fn defer_literal_mapping_read(
        &mut self,
        scope: ScopeId,
        expression: &Expression,
    ) -> bool {
        let Some(owner) = self.scopes[scope].owner else {
            return false;
        };
        if self.scopes[self.symbols[owner].scope]
            .owner
            .is_some_and(|class| self.is_class(class))
            && matches!(self.symbols[owner].binding, Binding::Definition(method, _)
                if mapping_read(method).is_some_and(|(returned, _)| std::ptr::eq(returned, expression)))
        {
            self.literal_mapping_reads.push(MappingRead {
                scope,
                at: expression.at,
            });
            return true;
        }
        false
    }

    pub(super) fn report_literal_mapping_reads(&mut self, reach: &Reachability) {
        for read in std::mem::take(&mut self.literal_mapping_reads) {
            let owner = self.scopes[read.scope]
                .owner
                .expect("a mapping read belongs to a method");
            let mut invocation_kinds = reach
                .evidence
                .range((owner, "", "")..)
                .take_while(|&&(target, _, _)| target == owner)
                .map(|&(_, kind, _)| kind);
            // Any other reachable invocation could pass a custom mapping or
            // omit the key, even when a separate literal call was proved.
            if !reach.has_evidence(owner, CALL)
                || invocation_kinds.any(|kind| !matches!(kind, CALL | "type_reference"))
            {
                self.scope_issue(
                    read.scope,
                    read.at,
                    "unresolved_subscript",
                    "subscript dispatch is outside the bounded literal mapping model",
                );
            }
        }
    }
}

fn mapping_read(method: &Definition) -> Option<(&Expression, &str)> {
    if !field_dispatch::plain_method(method, 2) {
        return None;
    }
    let [
        Statement {
            kind: StatementKind::Return(Some(expression)),
            ..
        },
    ] = body_without_docstring(method)
    else {
        return None;
    };
    let ExpressionKind::Subscript { value, index } = &expression.kind else {
        return None;
    };
    let ExpressionKind::Text(key) = &index.kind else {
        return None;
    };
    matches!(&value.kind, ExpressionKind::Name(name) if name == &method.parameters[1].text)
        .then_some((expression, key))
}
