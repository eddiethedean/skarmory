//! Lexical unittest.mock patches over existing module imports.

use super::*;

impl Graph<'_> {
    pub(super) fn walk_stdlib_import_patch(
        &mut self,
        scope: ScopeId,
        items: &[(Expression, Option<Name>)],
        body: &[Statement],
        at: Location,
    ) -> bool {
        let [(expression, None)] = items else {
            return false;
        };
        let ExpressionKind::Call {
            function,
            arguments,
            keywords,
        } = &expression.kind
        else {
            return false;
        };
        let [
            Expression {
                kind: ExpressionKind::Text(target),
                ..
            },
        ] = arguments.as_slice()
        else {
            return false;
        };
        let Some((module, member)) = target.rsplit_once('.') else {
            return false;
        };
        let Some(&file) = self.modules.get(module) else {
            return false;
        };
        let before = if file == scope { at } else { END };
        let Some(imported) = self.local(file, member, before) else {
            return false;
        };
        let access = (scope, at);
        if !self.terminal_proofs
            || !keywords.is_empty()
            || !matches!(self.probe_identity(scope, function, at),
                Value::Provider(provider) if provider == "unittest.mock.patch")
            || self.imported_module_write("unittest", access).is_some()
            || self
                .imported_module_write("unittest.mock", access)
                .is_some()
            || ["patch", "MagicMock", "_patch", "_get_target"]
                .iter()
                .any(|name| {
                    self.module_member_write("unittest.mock", name, access)
                        .is_some()
                })
            || self.has_module_binding_write(file, member)
            || !matches!(self.symbols[imported].binding,
                Binding::Import(import) if import.level == 0 && import.member.is_none()
                    && passive_module(&import.module))
            || !self.source_provider_definition_precedes(imported, access)
            || self.binding_depends_on_branch(imported, before)
            || !matches!(self.binding(imported, before, 0), Value::Provider(name) if passive_module(&name))
        {
            return false;
        }
        // The suite may read already bound modules. Calls, dynamic lookups,
        // assignments, and escapes could observe or change the replacement.
        if !body.iter().all(|statement| {
            matches!(&statement.kind, StatementKind::Assert(test)
                if matches!(test.kind, ExpressionKind::Name(_))
                    && matches!(self.probe_identity(scope, test, statement.at),
                        Value::Provider(name) if passive_module(&name)))
        }) {
            return false;
        }
        self.walk(scope, function, at);
        self.read.insert(imported);
        if file != self.scopes[scope].file {
            self.scopes[scope].imports.push(file);
        }
        true
    }
}

fn passive_module(name: &str) -> bool {
    matches!(name, "json" | "os" | "time")
}
