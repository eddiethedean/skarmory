//! Immediate dispatch through a standard-library proxy with owned referents.

use super::*;

const WEAKREF_IMPORTS: &[&str] = &[
    "_abc",
    "_collections_abc",
    "_weakref",
    "_weakrefset",
    "abc",
    "itertools",
    "sitecustomize",
    "sys",
    "types",
    "usercustomize",
    "weakref",
];

impl<'a> Graph<'a> {
    pub(super) fn walk_weakref_proxy_call(
        &mut self,
        scope: ScopeId,
        expression: &Expression,
        before: Location,
    ) -> bool {
        if !self.full_phase03_sources
            || !self.terminal_proofs
            || scope != self.scopes[scope].file
            || self.files.len() != 2
        {
            return false;
        }
        let [prefix @ .., make, consume] = self.scopes[scope].body else {
            return false;
        };
        let Some((proxy, initializer)) = simple_assignment(make) else {
            return false;
        };
        let use_expression = match &consume.kind {
            StatementKind::Evaluate(value) => value,
            _ => match simple_assignment(consume) {
                Some((_, value)) => value,
                None => return false,
            },
        };
        let constructing = position(expression.at) == position(initializer.at);
        if !constructing && position(expression.at) != position(use_expression.at) {
            return false;
        }

        let ExpressionKind::Call {
            function,
            arguments,
            keywords,
        } = &initializer.kind
        else {
            return false;
        };
        let (ExpressionKind::Name(factory), [referent]) = (&function.kind, arguments.as_slice())
        else {
            return false;
        };
        let Some(proxy_import) = self.local(scope, factory, make.at) else {
            return false;
        };
        if !keywords.is_empty()
            || !matches!(self.symbols[proxy_import].binding,
                Binding::Import(import) if is_weakref_proxy_import(import))
        {
            return false;
        }
        let ExpressionKind::Call {
            function: member,
            arguments,
            keywords,
        } = &use_expression.kind
        else {
            return false;
        };
        let ExpressionKind::Member(receiver, name) = &member.kind else {
            return false;
        };
        if !matches!(&receiver.kind, ExpressionKind::Name(receiver) if *receiver == proxy.text)
            || name.starts_with('_')
            || !arguments.is_empty()
            || !keywords.is_empty()
            || !self.weakref_proxy_named_choice(scope, referent, make.at)
            || !self.closed_weakref_proxy_project(scope, prefix)
        {
            return false;
        }
        let Some(methods) = self.weakref_proxy_methods(scope, make.at, consume.at, referent, name)
        else {
            return false;
        };
        if constructing {
            self.walk_expression(scope, function, before, true);
            self.walk(scope, referent, before);
        } else {
            self.walk(scope, receiver, before);
            if methods.len() == 1 {
                self.call_invocation(
                    methods[0],
                    CallArguments {
                        scope,
                        before,
                        at: expression.at,
                        positional: &[],
                        keywords: &[],
                    },
                    "certain",
                );
            } else {
                for method in methods {
                    self.direct.insert(method.target);
                    self.invoke(
                        scope,
                        method,
                        SOURCE_PROXY_METHOD,
                        "possible",
                        expression.at,
                    );
                }
            }
        }
        true
    }

    fn weakref_proxy_named_choice(
        &self,
        scope: ScopeId,
        expression: &Expression,
        at: Location,
    ) -> bool {
        match &expression.kind {
            ExpressionKind::Name(_) => true,
            ExpressionKind::Conditional {
                test,
                body,
                otherwise,
            } => {
                (matches!(test.kind, ExpressionKind::Bool(_))
                    || matches!(&test.kind, ExpressionKind::Name(name) if name == "__debug__"
                        && matches!(self.lexical_binding(scope, name, at, true), LexicalBinding::Missing)))
                    && matches!(body.kind, ExpressionKind::Name(_))
                    && matches!(otherwise.kind, ExpressionKind::Name(_))
            }
            _ => false,
        }
    }

    fn closed_weakref_proxy_project(&mut self, scope: ScopeId, prefix: &[Statement]) -> bool {
        let Some(project) = self.discovery else {
            return false;
        };
        // Include initializer dependencies and startup hooks in the import guard.
        if !WEAKREF_IMPORTS
            .iter()
            .all(|name| project.top_level_module_absent(name))
            || !self.files.iter().all(|file| {
                !super::super::wildcards::cpython_initial_module(&file.module)
                    && project.root_flat_module_unambiguous(&file.path, &file.module)
            })
            || !self.scopes[scope]
                .names
                .values()
                .all(|bindings| bindings.len() == 1)
        {
            return false;
        }
        let provider = 1 - scope;
        self.scopes[provider]
            .names
            .values()
            .all(|bindings| bindings.len() == 1)
            && self.scopes[provider]
                .body
                .iter()
                .all(|statement| self.passive_weakref_proxy_initializer(provider, statement))
            && prefix.iter().all(|statement| match &statement.kind {
                StatementKind::Import(import) => {
                    is_weakref_proxy_import(import)
                        || import.level == 0
                            && !import.wildcard_member
                            && import.module == self.files[provider].module
                            && import.member.as_ref().is_some_and(|member| {
                                self.local(provider, member, END).is_some_and(|id| {
                                    matches!(
                                        self.symbols[id].binding,
                                        Binding::Variable(Some(_), _)
                                    )
                                })
                            })
                }
                _ => self.passive_weakref_proxy_initializer(scope, statement),
            })
    }

    fn passive_weakref_proxy_initializer(&mut self, file: ScopeId, statement: &Statement) -> bool {
        match &statement.kind {
            StatementKind::Evaluate(Expression {
                kind: ExpressionKind::Text(_),
                ..
            }) => true,
            StatementKind::Define(definition) if definition.kind == DefinitionKind::Class => {
                self.weakref_proxy_class(file, definition)
            }
            StatementKind::Define(definition) => {
                definition.kind == DefinitionKind::Function
                    && closures::passive_definition(definition)
            }
            _ => simple_assignment(statement).is_some_and(|(_, value)| {
                self.plain_provider_constructor(file, value, statement.at)
                    .is_some_and(|class| {
                        self.symbols[class].scope == file
                            && self.plain_default_provider(
                                class,
                                (file, statement.at),
                                &BTreeSet::new(),
                            )
                    })
            }),
        }
    }

    fn weakref_proxy_class(&self, file: ScopeId, definition: &Definition) -> bool {
        if definition.has_class_keywords()
            || !definition.decorators.is_empty()
            || !definition.bases.is_empty()
        {
            return false;
        }
        let Some(class) = self.local(file, &definition.name.text, END) else {
            return false;
        };
        let Binding::Definition(_, class_scope) = self.symbols[class].binding else {
            return false;
        };
        body_without_docstring(definition)
            .iter()
            .all(|statement| match &statement.kind {
                StatementKind::Define(method) => {
                    method.kind == DefinitionKind::Function
                        && !method.name.text.starts_with('_')
                        && closures::passive_definition(method)
                }
                _ => {
                    simple_assignment(statement).is_some_and(|(member, value)| {
                        let ExpressionKind::Name(function) = &value.kind else {
                            return false;
                        };
                        !member.text.starts_with('_')
                        && !self.scopes[class_scope].names.contains_key(function.as_str())
                        && self.local(file, function, definition.name.at).is_some_and(|id| {
                            matches!(self.symbols[id].binding, Binding::Definition(method, _)
                                if method.kind == DefinitionKind::Function
                                    && closures::passive_definition(method))
                        })
                    })
                }
            })
    }

    fn weakref_proxy_methods(
        &mut self,
        scope: ScopeId,
        make: Location,
        consume: Location,
        referent: &Expression,
        name: &str,
    ) -> Option<Vec<Invocation>> {
        // The closed initializer allows instance values only from global names
        // assigned fresh instances or imports of such names. Both modules keep
        // these strong owners through the terminal access.
        let referents = match self.probe_identity(scope, referent, make) {
            Value::Alternatives(values) => values,
            value => vec![value],
        };
        let mut methods = BTreeMap::new();
        for value in referents {
            let Value::Instance(class) = value else {
                return None;
            };
            let Value::Callable(method) =
                self.member(Value::Instance(class), name, (scope, consume), 0)
            else {
                return None;
            };
            let Binding::Definition(definition, _) = self.symbols[method.target].binding else {
                return None;
            };
            // The normal member resolver also identifies module functions
            // installed on a class, which receive the instance implicitly.
            let instance_bound = match method.receiver {
                Receiver::Bound(receiver) => receiver == class,
                Receiver::Ordinary => method.implicit_descriptor_receiver,
                _ => false,
            };
            if method.verified || !instance_bound || !field_dispatch::plain_method(definition, 1) {
                return None;
            }
            methods.insert((method.target, class), method);
        }
        (!methods.is_empty()).then(|| methods.into_values().collect())
    }
}

fn simple_assignment(statement: &Statement) -> Option<(&Name, &Expression)> {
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
    (!name.text.starts_with("__")).then_some((name, value))
}

fn is_weakref_proxy_import(import: &Import) -> bool {
    import.level == 0
        && import.module == "weakref"
        && import.member.as_deref() == Some("proxy")
        && !import.wildcard_member
}
