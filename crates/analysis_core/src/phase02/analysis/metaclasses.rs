//! Selected class creation effects from closed source metaclasses.

use super::*;

#[derive(Clone)]
pub(super) enum ClassCreation {
    Redirect {
        constructor: SymbolId,
        replacement: SymbolId,
    },
    Rewrite {
        metaclass: SymbolId,
        constructor: SymbolId,
        member: String,
        replacement: SymbolId,
    },
    ScalarRewrite {
        metaclass: SymbolId,
        constructor: SymbolId,
        member: String,
        replacement: Value,
    },
    PassiveSubclassLookup {
        metaclass: SymbolId,
        method: SymbolId,
    },
    PublishNamespace {
        metaclass: SymbolId,
        constructor: SymbolId,
        writer: SymbolId,
    },
    Unknown,
}

impl Graph<'_> {
    pub(super) fn index_metaclasses(&mut self) {
        let classes: Vec<_> = (0..self.symbols.len())
            .filter(|&id| self.is_class(id))
            .collect();
        if !classes.iter().any(|&id| {
            matches!(self.symbols[id].binding,
                Binding::Definition(definition, _) if definition.metaclass.is_some())
        }) {
            return;
        }
        let mut resolved = BTreeSet::new();
        for id in classes {
            self.index_class_creation(id, &mut resolved, 0);
        }
    }

    fn index_class_creation(
        &mut self,
        id: SymbolId,
        resolved: &mut BTreeSet<SymbolId>,
        depth: usize,
    ) {
        if depth >= MAX_BINDING_CHAIN || !resolved.insert(id) {
            return;
        }
        let symbol = &self.symbols[id];
        let Binding::Definition(definition, _) = symbol.binding else {
            return;
        };
        let scope = symbol.scope;
        let at = definition.name.at;
        let ancestors: Vec<_> = definition
            .bases
            .iter()
            .filter_map(|base| {
                let Value::Callable(invocation) =
                    self.pytest_expression(scope, base, at, &mut Vec::new(), 0)?
                else {
                    return None;
                };
                self.is_class(invocation.target)
                    .then_some(invocation.target)
            })
            .collect();
        for &ancestor in &ancestors {
            self.index_class_creation(ancestor, resolved, depth + 1);
        }
        let select_inherited = ancestors
            .iter()
            .find_map(|id| match self.metaclasses.get(id) {
                Some(ClassCreation::Redirect { .. }) | None => None,
                Some(creation) => Some(creation.clone()),
            });
        let explicit = definition.metaclass.as_ref();
        if explicit.is_none() && select_inherited.is_none() {
            return;
        }

        if let Some(creation @ ClassCreation::PassiveSubclassLookup { .. }) = &select_inherited
            && explicit.is_none()
            && let [base] = definition.bases.as_slice()
            && let ExpressionKind::Name(name) = &base.kind
            && let Some(local) = self.local(scope, name, at)
            && let Binding::Import(import) = self.symbols[local].binding
            && let Some(member) = &import.member
            && let Some(module) = self.import_module(scope, import)
            && self
                .initialized_subclass_base_position(scope, &module, member, import)
                .is_some()
        {
            self.metaclasses.insert(id, creation.clone());
            return;
        }

        let creation =
            if scope == self.scopes[scope].file && !self.binding_depends_on_branch(id, END) {
                self.source_class_creation(scope, definition, &ancestors, select_inherited)
                    .filter(|creation| {
                        if let ClassCreation::ScalarRewrite { member, .. } = creation {
                            closed_namespace_with_overwrite(definition, Some(member))
                                && self.closed_class_prefix(scope, at, true)
                        } else {
                            closed_namespace(definition)
                                && (matches!(creation, ClassCreation::PublishNamespace { .. })
                                    || self.closed_class_prefix(scope, at, false))
                        }
                    })
                    .unwrap_or(ClassCreation::Unknown)
            } else {
                ClassCreation::Unknown
            };
        self.metaclasses.insert(id, creation);
    }

    fn source_class_creation(
        &self,
        scope: ScopeId,
        definition: &Definition,
        ancestors: &[SymbolId],
        inherited: Option<ClassCreation>,
    ) -> Option<ClassCreation> {
        let at = definition.name.at;
        let metaclass = if let Some(explicit) = &definition.metaclass {
            if !definition.bases.is_empty() {
                return None;
            }
            let ExpressionKind::Name(name) = &explicit.kind else {
                return None;
            };
            self.local(scope, name, at)?
        } else {
            let [ancestor] = ancestors else {
                return None;
            };
            let [base] = definition.bases.as_slice() else {
                return None;
            };
            let ExpressionKind::Name(name) = &base.kind else {
                return None;
            };
            if self.local(scope, name, at) != Some(*ancestor)
                || !matches!(self.symbols[*ancestor].binding, Binding::Definition(_, body)
                    if self.local(body, "__init_subclass__", END).is_none())
            {
                return None;
            }
            match inherited? {
                ClassCreation::Rewrite { metaclass, .. }
                | ClassCreation::ScalarRewrite { metaclass, .. } => metaclass,
                passive @ ClassCreation::PassiveSubclassLookup { .. } => return Some(passive),
                _ => return None,
            }
        };
        let Binding::Definition(meta, body) = self.symbols[metaclass].binding else {
            return None;
        };
        let [base] = meta.bases.as_slice() else {
            return None;
        };
        if !self.is_class(metaclass)
            || self.symbols[metaclass].scope != scope
            || meta.metaclass.is_some()
            || !closed_namespace(meta)
            || !self.genuine_type_name(scope, meta.name.at, base)
        {
            return None;
        }
        if let Some(method) = subclass_discovery::passive_subclass_method(meta) {
            return Some(ClassCreation::PassiveSubclassLookup {
                metaclass,
                method: self.local(body, &method.name.text, END)?,
            });
        }
        let [
            Statement {
                kind: StatementKind::Define(method),
                ..
            },
        ] = body_without_docstring(meta)
        else {
            return None;
        };
        let [class, name, bases, namespace] = method.parameters.as_slice() else {
            return None;
        };
        if method.name.text != "__new__"
            || method.is_generator
            || !method.simple_positional_parameters
        {
            return None;
        }
        let constructor = self.local(body, "__new__", END)?;
        match body_without_docstring(method) {
            [
                Statement {
                    kind: StatementKind::Return(Some(value)),
                    ..
                },
            ] if definition.bases.is_empty()
                && !namespace_free_names(
                    definition,
                    self.files[scope].facts.postponed_annotations,
                )
                .iter()
                .any(|name| matches!(*name, "__class__" | "super")) =>
            {
                let ExpressionKind::Name(value) = &value.kind else {
                    return None;
                };
                if method.parameters.iter().any(|param| param.text == *value) {
                    return None;
                }
                let replacement = self.local(scope, value, at)?;
                matches!(self.symbols[replacement].binding,
                    Binding::Definition(replacement, _)
                        if replacement.kind == DefinitionKind::Class
                            && replacement.bases.is_empty()
                            && replacement.metaclass.is_none()
                            && closed_namespace(replacement))
                .then_some(ClassCreation::Redirect {
                    constructor,
                    replacement,
                })
            }
            [
                Statement {
                    kind:
                        StatementKind::WriteModuleEntry {
                            mapping,
                            module: member,
                            value: Some(value),
                        },
                    ..
                },
                Statement {
                    kind: StatementKind::Return(Some(result)),
                    ..
                },
            ] if named(mapping, namespace)
                && !member.starts_with("__")
                && forwards_type_new(result, [class, name, bases, namespace])
                && matches!(
                    self.lexical_binding(scope, "super", at, true),
                    LexicalBinding::Missing
                )
                && method.parameters.iter().all(|param| param.text != "super") =>
            {
                let scalar = match &value.kind {
                    ExpressionKind::None => Some(Value::None),
                    ExpressionKind::Bool(value) => Some(Value::Bool(*value)),
                    ExpressionKind::Text(value) => Some(Value::Text(value.clone())),
                    ExpressionKind::Scalar(_) => Some(Value::Scalar),
                    _ => None,
                };
                if let Some(replacement) = scalar {
                    return Some(ClassCreation::ScalarRewrite {
                        metaclass,
                        constructor,
                        member: member.clone(),
                        replacement,
                    });
                }
                let ExpressionKind::Name(value) = &value.kind else {
                    return None;
                };
                if method.parameters.iter().any(|param| param.text == *value) {
                    return None;
                }
                let replacement = self.local(scope, value, at)?;
                matches!(self.symbols[replacement].binding,
                    Binding::Definition(replacement, _) if closed_function(replacement))
                .then_some(ClassCreation::Rewrite {
                    metaclass,
                    constructor,
                    member: member.clone(),
                    replacement,
                })
            }
            [
                Statement {
                    kind: StatementKind::Evaluate(registration),
                    ..
                },
                Statement {
                    kind: StatementKind::Return(Some(result)),
                    ..
                },
            ] if definition.metaclass.is_some()
                && forwards_type_new(result, [class, name, bases, namespace])
                && matches!(
                    self.lexical_binding(scope, "super", at, true),
                    LexicalBinding::Missing
                )
                && method
                    .parameters
                    .iter()
                    .all(|parameter| parameter.text != "super") =>
            {
                let writer = self.metaclass_namespace_writer(
                    scope,
                    meta,
                    definition,
                    registration,
                    [class, name, bases, namespace],
                )?;
                Some(ClassCreation::PublishNamespace {
                    metaclass,
                    constructor,
                    writer,
                })
            }
            _ => None,
        }
    }

    fn metaclass_namespace_writer(
        &self,
        scope: ScopeId,
        meta: &Definition,
        definition: &Definition,
        registration: &Expression,
        parameters: [&Name; 4],
    ) -> Option<SymbolId> {
        let [load_writer, define_meta, define_class, allocate] = self.scopes[scope].body else {
            return None;
        };
        let StatementKind::Import(import) = &load_writer.kind else {
            return None;
        };
        let [_, _, _, namespace] = parameters;
        if !matches!(&define_meta.kind, StatementKind::Define(candidate) if std::ptr::eq(candidate, meta))
            || !matches!(&define_class.kind, StatementKind::Define(candidate) if std::ptr::eq(candidate, definition))
            || !matches!(&allocate.kind, StatementKind::Assign { names, value: Some(value), annotation: None }
                if matches!(names.as_slice(), [name] if !name.text.starts_with("__"))
                    && matches!(&value.kind, ExpressionKind::Call { function, arguments, keywords }
                        if named(function, &definition.name) && arguments.is_empty() && keywords.is_empty()))
            || !matches!(&registration.kind, ExpressionKind::Call { function, arguments, keywords }
                if named(function, &import.local) && keywords.is_empty()
                    && matches!(arguments.as_slice(), [argument] if named(argument, namespace)))
            || parameters
                .iter()
                .any(|parameter| parameter.text == import.local.text)
            || meta.name.text == import.local.text
            || definition.name.text == import.local.text
            || !body_without_docstring(definition).iter().all(|statement| {
                matches!(&statement.kind, StatementKind::Define(method)
                    if closed_function(method) && !method.name.text.starts_with('_'))
            })
        {
            return None;
        }
        self.namespace_registry_writer(scope, import)
    }

    fn closed_class_prefix(
        &self,
        scope: ScopeId,
        before: Location,
        allow_literal_defaults: bool,
    ) -> bool {
        // A preceding declaration must be unable to mutate the module
        // namespace or replace the built-in metaclass machinery.
        !self.scopes[scope].open_wildcard
            && self.scopes[scope]
                .body
                .iter()
                .take_while(|stmt| stmt.at.line < before.line)
                .all(|stmt| match &stmt.kind {
                    StatementKind::Evaluate(value) => {
                        matches!(value.kind, ExpressionKind::Text(_))
                    }
                    StatementKind::Define(definition)
                        if definition.kind == DefinitionKind::Class =>
                    {
                        let plain_bases = match definition.bases.as_slice() {
                            [] => true,
                            [base] => self.genuine_type_name(scope, definition.name.at, base),
                            _ => false,
                        };
                        closed_namespace(definition)
                            && (definition.metaclass.is_none() && plain_bases
                                || self
                                    .by_location
                                    .get(&(
                                        scope,
                                        definition.name.at.line,
                                        definition.name.at.column,
                                    ))
                                    .and_then(|id| self.metaclasses.get(id))
                                    .is_some_and(|creation| {
                                        !matches!(creation, ClassCreation::Unknown)
                                    }))
                    }
                    StatementKind::Define(definition) => {
                        closed_function(definition)
                            || allow_literal_defaults
                                && definition.kind == DefinitionKind::Function
                                && definition.decorators.is_empty()
                                && definition.annotations.is_empty()
                                && definition.default_binding.is_none()
                                && definition.defaults.iter().all(closures::inert_default)
                    }
                    _ => false,
                })
    }

    pub(super) fn genuine_type_name(
        &self,
        scope: ScopeId,
        at: Location,
        expression: &Expression,
    ) -> bool {
        matches!(&expression.kind, ExpressionKind::Name(name) if name == "type")
            && matches!(
                self.lexical_binding(scope, "type", at, true),
                LexicalBinding::Missing
            )
    }

    pub(super) fn metaclass_creation(&self, id: SymbolId) -> Option<ClassCreation> {
        let creation = self.metaclasses.get(&id)?;
        let site = (self.symbols[id].scope, self.symbols[id].name.at);
        if self.module_member_write("builtins", "type", site).is_some()
            || matches!(
                creation,
                ClassCreation::Rewrite { .. }
                    | ClassCreation::ScalarRewrite { .. }
                    | ClassCreation::PublishNamespace { .. }
            ) && self
                .module_member_write("builtins", "super", site)
                .is_some()
            || matches!(creation, ClassCreation::PassiveSubclassLookup { metaclass, .. }
                | ClassCreation::ScalarRewrite { metaclass, .. }
                | ClassCreation::PublishNamespace { metaclass, .. }
                if self.source_class_may_change(*metaclass, site)
                    || self.has_unmodeled_class_write(*metaclass))
        {
            return Some(ClassCreation::Unknown);
        }
        Some(creation.clone())
    }

    pub(super) fn metaclass_scalar_member(&self, class: SymbolId, name: &str) -> Option<Value> {
        let ClassCreation::ScalarRewrite {
            member,
            replacement,
            ..
        } = self.metaclass_creation(class)?
        else {
            return None;
        };
        (member == name).then_some(replacement)
    }

    pub(super) fn metaclass_member(&self, class: SymbolId, name: &str) -> Option<SymbolId> {
        let ClassCreation::Rewrite {
            member,
            replacement,
            ..
        } = self.metaclass_creation(class)?
        else {
            return None;
        };
        (member == name).then_some(replacement)
    }

    pub(super) fn metaclass_subclass_lookup(
        &mut self,
        class: SymbolId,
        access: (ScopeId, Location),
        depth: usize,
    ) -> Value {
        let Some(ClassCreation::PassiveSubclassLookup { metaclass, method }) =
            self.metaclass_creation(class)
        else {
            return Value::Unknown;
        };
        if self.source_class_may_change(metaclass, access)
            || self.has_unmodeled_class_write(metaclass)
        {
            return Value::Unknown;
        }
        match self.binding(method, END, depth + 1) {
            Value::Callable(invocation) => {
                Value::Callable(invocation.bind_receiver(Receiver::Bound(class)))
            }
            _ => Value::Unknown,
        }
    }

    pub(super) fn is_bound_metaclass_subclass_lookup(&self, invocation: Invocation) -> bool {
        matches!(invocation.receiver, Receiver::Bound(class)
            if matches!(self.metaclasses.get(&class),
                Some(ClassCreation::PassiveSubclassLookup { method, .. })
                    if *method == invocation.target))
    }

    pub(super) fn apply_metaclass(&mut self, scope: ScopeId, class: SymbolId, at: Location) {
        match self.metaclass_creation(class) {
            Some(ClassCreation::PublishNamespace {
                constructor,
                writer,
                ..
            }) => {
                self.edge(scope, constructor, "metaclass_creation", "certain");
                self.record_registry_store(scope, writer, at);
                let Binding::Definition(_, namespace) = self.symbols[class].binding else {
                    unreachable!("a metaclass creates a class");
                };
                let members: Vec<_> = self.scopes[namespace]
                    .names
                    .values()
                    .filter_map(|ids| ids.last().copied())
                    .filter(|&id| {
                        matches!(self.symbols[id].binding, Binding::Definition(method, _)
                        if method.kind == DefinitionKind::Function)
                    })
                    .collect();
                for member in members {
                    self.invoke(
                        scope,
                        Invocation::ordinary(member).bind_receiver(Receiver::Bound(class)),
                        source_registry::NAMESPACE_BINDING,
                        "possible",
                        at,
                    );
                }
                self.uncertain(
                    scope,
                    at,
                    "a registered class namespace exposes methods to external callers",
                );
            }
            Some(ClassCreation::Rewrite {
                constructor,
                replacement,
                ..
            })
            | Some(ClassCreation::Redirect {
                constructor,
                replacement,
            }) => {
                // This particular call is evaluated at class creation. A separate
                // ordinary call to __new__ still checks its generic body.
                self.edge(scope, constructor, "metaclass_creation", "certain");
                self.read.insert(replacement);
                if self.is_class(replacement) {
                    self.edge(scope, replacement, "metaclass_result", "certain");
                }
            }
            Some(ClassCreation::Unknown) => self.scope_issue(
                scope,
                at,
                "unresolved_metaclass",
                "class creation depends on a metaclass outside the bounded model",
            ),
            Some(ClassCreation::ScalarRewrite { constructor, .. }) => {
                self.edge(scope, constructor, "metaclass_creation", "certain");
            }
            Some(ClassCreation::PassiveSubclassLookup { .. }) | None => {}
        }
    }
}

fn closed_function(definition: &Definition) -> bool {
    definition.kind == DefinitionKind::Function
        && definition.annotations.is_empty()
        && definition.decorators.is_empty()
        && definition.defaults.is_empty()
}

fn closed_namespace(definition: &Definition) -> bool {
    closed_namespace_with_overwrite(definition, None)
}

fn closed_namespace_with_overwrite(definition: &Definition, overwrite: Option<&str>) -> bool {
    definition.decorators.is_empty()
        && definition.table_keyword.is_none()
        && body_without_docstring(definition)
            .iter()
            .all(|stmt| match &stmt.kind {
                StatementKind::Define(definition) => closed_function(definition),
                StatementKind::Assign {
                    names,
                    value: Some(value),
                    annotation: None,
                } => {
                    names.iter().all(|name| !name.text.starts_with("__"))
                        && (names
                            .iter()
                            .all(|name| overwrite == Some(name.text.as_str()))
                            || matches!(
                                value.kind,
                                ExpressionKind::Text(_)
                                    | ExpressionKind::Bool(_)
                                    | ExpressionKind::None
                                    | ExpressionKind::Scalar(_)
                            ))
                }
                _ => false,
            })
}

fn named(expression: &Expression, parameter: &Name) -> bool {
    matches!(&expression.kind, ExpressionKind::Name(name) if *name == parameter.text)
}

fn forwards_type_new(result: &Expression, parameters: [&Name; 4]) -> bool {
    matches!(&result.kind, ExpressionKind::Call { function, arguments, keywords }
        if keywords.is_empty() && arguments.len() == parameters.len()
            && arguments.iter().zip(parameters).all(|(arg, parameter)| named(arg, parameter))
            && matches!(&function.kind, ExpressionKind::Member(receiver, name)
                if name == "__new__"
                    && matches!(&receiver.kind, ExpressionKind::Call { function, arguments, keywords }
                        if matches!(&function.kind, ExpressionKind::Name(name) if name == "super")
                            && arguments.is_empty()
                            && keywords.is_empty())))
}
