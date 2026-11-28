//! Optional calls from Cog's injected output module to source-owned leaf helpers.

use super::*;

pub(super) const OUTPUT: &str = "grep_cog_output";

impl Graph<'_> {
    pub(super) fn collect_cog_roots(
        &mut self,
        snapshot: &grep_verification::Snapshot,
        verification: &mut Verification,
    ) -> bool {
        for call in snapshot.cog_calls() {
            let reference = &call.reference;
            let Some(target) = self.cog_output_target(call) else {
                self.issues.push(
                    Issue::new(
                        "unresolved_cog_call",
                        &reference.path,
                        "Cog call requires a stable local helper that writes literal text",
                    )
                    .at(reference.at),
                );
                continue;
            };
            if verification.evidence.len() + self.dynamic_references.len()
                >= grep_verification::MAX_EVIDENCE
            {
                return false;
            }
            verification.cog_roots.insert(target);
            verification.evidence.push(self.verification_evidence(
                target,
                &reference.path,
                reference.at,
                reference.kind,
            ));
        }
        true
    }

    fn cog_output_target(&self, call: &grep_verification::CogCall) -> Option<SymbolId> {
        let file = self
            .files
            .iter()
            .position(|source| source.path == call.source)?;
        let target = self.local(file, &call.member, END)?;
        let Binding::Definition(definition, _) = self.symbols[target].binding else {
            return None;
        };
        if !self.terminal_proofs
            || self.binding_depends_on_branch(target, END)
            || self.has_module_binding_write(file, &call.member)
            || self
                .imported_module_write(&call.module, (file, END))
                .is_some()
            || !self.scopes[file].body.iter().all(passive_cog_initializer)
            || !field_dispatch::plain_method(definition, 1)
        {
            return None;
        }
        let [
            Statement {
                kind:
                    StatementKind::Evaluate(Expression {
                        kind:
                            ExpressionKind::Call {
                                function,
                                arguments,
                                keywords,
                            },
                        ..
                    }),
                ..
            },
        ] = body_without_docstring(definition)
        else {
            return None;
        };
        let ExpressionKind::Member(receiver, method) = &function.kind else {
            return None;
        };
        (matches!(&receiver.kind, ExpressionKind::Name(name) if name == &definition.parameters[0].text)
            && matches!(method.as_str(), "out" | "outl")
            && matches!(arguments.as_slice(), [Expression { kind: ExpressionKind::Text(_), .. }])
            && keywords.is_empty())
        .then_some(target)
    }
}

fn passive_cog_initializer(statement: &Statement) -> bool {
    matches!(&statement.kind, StatementKind::Define(definition)
        if definition.kind == DefinitionKind::Function && closures::passive_definition(definition))
        || matches!(
            statement.kind,
            StatementKind::Evaluate(Expression {
                kind: ExpressionKind::Text(_),
                ..
            })
        )
}
