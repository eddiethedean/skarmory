//! Fresh source instances that forward a literal field into a passive module.

use super::*;

const BOUNDED_PROXY: &str = "bounded_module_proxy";

impl<'a> Graph<'a> {
    pub(super) fn literal_module_proxy_getter(
        &self,
        class: SymbolId,
    ) -> Option<(SymbolId, &'a Expression)> {
        let Binding::Definition(definition, namespace) = self.symbols[class].binding else {
            return None;
        };
        if !self.full_phase03_sources
            || !self.terminal_proofs
            || !definition.bases.is_empty()
            || !definition.decorators.is_empty()
            || definition.has_class_keywords()
            || !body_without_docstring(definition).iter().all(|statement| {
                matches!(&statement.kind, StatementKind::Define(method)
                    if method.kind == DefinitionKind::Function
                        && (method.name.text == "__getattr__" || !method.name.text.starts_with("__"))
                        && closures::passive_definition(method))
            })
            || !self.scopes[namespace].names.values().all(|bindings| bindings.len() == 1)
        {
            return None;
        }
        let getter = self.local(namespace, "__getattr__", END)?;
        let Binding::Definition(method, body) = self.symbols[getter].binding else {
            return None;
        };
        let expression = returned_value(method)?;
        let ExpressionKind::Call {
            function,
            arguments,
            keywords,
        } = &expression.kind
        else {
            return None;
        };
        let [module, attribute] = arguments.as_slice() else {
            return None;
        };
        let ExpressionKind::Name(module_name) = &module.kind else {
            return None;
        };
        if !field_dispatch::plain_method(method, 2)
            || !keywords.is_empty()
            || !matches!(&function.kind, ExpressionKind::Name(name) if name == "getattr")
            || !matches!(
                self.lexical_binding(body, "getattr", END, true),
                LexicalBinding::Missing
            )
            || self.has_module_binding_write(self.scopes[body].file, "getattr")
            || method
                .parameters
                .iter()
                .any(|parameter| parameter.text == *module_name)
            || !matches!(&attribute.kind, ExpressionKind::Name(name) if *name == method.parameters[1].text)
        {
            return None;
        }
        Some((getter, expression))
    }

    pub(super) fn walk_module_proxy_getter(
        &mut self,
        scope: ScopeId,
        expression: &Expression,
        before: Location,
    ) -> bool {
        let Some(getter) = self.scopes[scope].owner else {
            return false;
        };
        if self.symbols[getter].name.text != "__getattr__" {
            return false;
        }
        let Some(class) = self.scopes[self.symbols[getter].scope].owner else {
            return false;
        };
        if !self.is_class(class)
            || !self
                .literal_module_proxy_getter(class)
                .is_some_and(|(target, body)| target == getter && std::ptr::eq(body, expression))
        {
            return false;
        }
        let ExpressionKind::Call {
            function,
            arguments,
            ..
        } = &expression.kind
        else {
            unreachable!("a module proxy has a single forwarding call")
        };
        self.walk_expression(scope, function, before, true);
        for argument in arguments {
            self.walk(scope, argument, before);
        }
        // The class's scoped proof supplies the field at its only supported
        // call sites. The declaration remains a coverage issue if it escapes.
        true
    }

    pub(super) fn walk_module_proxy_field_call(
        &mut self,
        scope: ScopeId,
        expression: &Expression,
        before: Location,
    ) -> bool {
        let ExpressionKind::Call {
            function,
            arguments,
            keywords,
        } = &expression.kind
        else {
            return false;
        };
        let ExpressionKind::Member(receiver, name) = &function.kind else {
            return false;
        };
        if scope != self.scopes[scope].file || !arguments.is_empty() || !keywords.is_empty() {
            return false;
        }
        let Some(class) = self.plain_provider_constructor(scope, receiver, before) else {
            return false;
        };
        if self.symbols[class].scope != scope {
            return false;
        }
        let Some((getter, forwarding)) = self.literal_module_proxy_getter(class) else {
            return false;
        };
        let access = (scope, before);
        let Some(Value::Callable(method)) = self.class_member_at(class, name, 0, Some(access))
        else {
            return false;
        };
        let Binding::Definition(definition, body) = self.symbols[method.target].binding else {
            return false;
        };
        let Some(Expression {
            kind: ExpressionKind::Member(instance, member),
            ..
        }) = returned_value(definition)
        else {
            return false;
        };
        if !field_dispatch::plain_method(definition, 1)
            || method.verified
            || member.starts_with('_')
            || !matches!(&instance.kind, ExpressionKind::Name(name) if *name == definition.parameters[0].text)
            || self
                .class_member_at(class, member, 0, Some(access))
                .is_some()
            || self.source_class_lineage_may_change(class, access)
            || self
                .module_member_write("builtins", "getattr", access)
                .is_some()
        {
            return false;
        }
        let ExpressionKind::Call { arguments, .. } = &forwarding.kind else {
            unreachable!("a module proxy has a single forwarding call")
        };
        let Value::Module(file) = self.probe_identity(scope, &arguments[0], before) else {
            return false;
        };
        let Some(field) = self.literal_module_field(file, member) else {
            return false;
        };
        self.edge(scope, class, BOUNDED_PROXY, "certain");
        self.invoke(
            scope,
            method.bind_receiver(Receiver::Bound(class)),
            "direct_call",
            "certain",
            expression.at,
        );
        self.invoke(
            body,
            Invocation::ordinary(getter).bind_receiver(Receiver::Bound(class)),
            "source_module_proxy",
            "certain",
            expression.at,
        );
        self.direct.extend([method.target, getter]);
        self.class_field_uses.record_module_read(scope, body, field);
        true
    }

    pub(super) fn report_unproved_module_proxies(&mut self, reach: &Reachability) {
        for (class, (scope, at)) in std::mem::take(&mut self.module_proxy_getters) {
            let bounded = reach.has_evidence(class, BOUNDED_PROXY)
                && reach
                    .evidence
                    .range((class, "", "")..)
                    .take_while(|&&(id, _, _)| id == class)
                    .all(|&(_, kind, _)| kind == BOUNDED_PROXY);
            if reach.scopes.contains(&scope) && !bounded {
                self.scope_issue(
                    scope,
                    at,
                    "unresolved_descriptor",
                    "source module forwarding requires a bounded fresh receiver and literal field",
                );
            }
        }
    }
}

fn returned_value(definition: &Definition) -> Option<&Expression> {
    match body_without_docstring(definition) {
        [
            Statement {
                kind: StatementKind::Return(Some(value)),
                ..
            },
        ] => Some(value),
        _ => None,
    }
}
