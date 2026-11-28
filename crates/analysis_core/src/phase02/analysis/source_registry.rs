//! Bounded publication of source-owned receivers to an external module list.

use super::*;

const STORE: &str = "registry_store";
pub(super) const PUBLICATION: &str = "registry_publication";

#[derive(Clone, Copy, PartialEq, Eq)]
enum ListOperation {
    Append,
    Extend,
}

struct Writer<'a> {
    target: SymbolId,
    scope: ScopeId,
    receiver: &'a Expression,
    argument: &'a Expression,
    at: Location,
    operation: ListOperation,
}

impl<'a> Graph<'a> {
    fn source_registry_writer(&self, target: SymbolId) -> Option<Writer<'a>> {
        let symbol = &self.symbols[target];
        let Binding::Definition(definition, scope) = symbol.binding else {
            return None;
        };
        let file = self.scopes[scope].file;
        if !self.terminal_proofs
            || self.files.len() != 2
            || symbol.scope != file
            || !field_dispatch::plain_method(definition, 1)
            || !definition.annotations.is_empty()
        {
            return None;
        }
        let [
            Statement {
                kind:
                    StatementKind::Assign {
                        names,
                        value:
                            Some(Expression {
                                kind: ExpressionKind::Sequence { items, list: true },
                                ..
                            }),
                        annotation: None,
                    },
                ..
            },
            declarations @ ..,
        ] = self.scopes[file].body
        else {
            return None;
        };
        let [storage] = names.as_slice() else {
            return None;
        };
        if !items.is_empty()
            || storage.text.starts_with('_')
            || storage.text == definition.parameters[0].text
            || !declarations.iter().all(|statement| {
                matches!(&statement.kind, StatementKind::Define(other)
                    if std::ptr::eq(other, definition) || passive_registry_helper(other))
            })
            || self.has_module_binding_write(file, &storage.text)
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
                at,
            },
        ] = body_without_docstring(definition)
        else {
            return None;
        };
        let (ExpressionKind::Member(receiver, method), [argument]) =
            (&function.kind, arguments.as_slice())
        else {
            return None;
        };
        let operation = match method.as_str() {
            "append" => ListOperation::Append,
            "extend" => ListOperation::Extend,
            _ => return None,
        };
        if !keywords.is_empty()
            || !matches!(&receiver.kind, ExpressionKind::Name(name) if name == &storage.text)
            || !matches!(&argument.kind, ExpressionKind::Name(name) if name == &definition.parameters[0].text)
            || !self.scopes[file]
                .names
                .get(storage.text.as_str())
                .is_some_and(|ids| ids.len() == 1)
        {
            return None;
        }
        Some(Writer {
            target,
            scope,
            receiver,
            argument,
            at: *at,
            operation,
        })
    }

    pub(super) fn defer_source_registry_writer(&mut self, scope: ScopeId) -> bool {
        let Some(writer) = self.scopes[scope]
            .owner
            .and_then(|owner| self.source_registry_writer(owner))
        else {
            return false;
        };
        self.walk(scope, writer.receiver, writer.at);
        self.walk(scope, writer.argument, writer.at);
        self.source_registry_writers
            .insert(writer.target, (writer.scope, writer.at));
        true
    }

    pub(super) fn walk_source_registry_call(
        &mut self,
        function: &Expression,
        call: CallArguments<'_>,
    ) -> bool {
        let scope = call.scope;
        let [argument] = call.positional else {
            return false;
        };
        if scope != self.scopes[scope].file
            || !call.keywords.is_empty()
            || !matches!(function.kind, ExpressionKind::Name(_))
        {
            return false;
        }
        let Value::Callable(invocation) = self.probe_identity(scope, function, call.before) else {
            return false;
        };
        if invocation.verified
            || invocation.implicit_descriptor_receiver
            || !matches!(invocation.receiver, Receiver::Ordinary)
        {
            return false;
        }
        let Some(writer) = self.source_registry_writer(invocation.target) else {
            return false;
        };
        if !self.closed_registry_caller(&writer, call) {
            return false;
        }
        let Some(value) = self.registry_argument(argument, writer.operation, call) else {
            return false;
        };
        self.walk_expression(scope, function, call.before, true);
        self.direct.insert(writer.target);
        self.invoke(scope, invocation, STORE, "certain", call.at);
        self.uncertain(
            scope,
            call.at,
            "a receiver published to a module registry can be used by an external consumer",
        );
        self.namespace_exports
            .entry(scope)
            .or_default()
            .push(Export {
                scope,
                at: call.at,
                kind: PUBLICATION,
                value,
            });
        true
    }

    fn closed_registry_caller(&mut self, writer: &Writer<'_>, call: CallArguments<'_>) -> bool {
        let scope = call.scope;
        let provider = self.scopes[writer.scope].file;
        let Some(project) = self.discovery else {
            return false;
        };
        if provider == scope
            || !self.files.iter().all(|file| {
                !super::super::wildcards::cpython_initial_module(&file.module)
                    && project.root_flat_module_unambiguous(&file.path, &file.module)
            })
        {
            return false;
        }
        let [prefix @ .., last] = self.scopes[scope].body else {
            return false;
        };
        position(last.at) == position(call.before)
            && matches!(&last.kind, StatementKind::Evaluate(value)
                if position(value.at) == position(call.at))
            && prefix.iter().all(|statement| match &statement.kind {
                StatementKind::Import(import) => import.level == 0
                    && import.member.is_some()
                    && !import.wildcard_member
                    && !import.local.text.starts_with("__")
                    && import.module == self.files[provider].module,
                StatementKind::Define(class) => passive_registry_class(class),
                StatementKind::Assign { names, value: Some(value), annotation: None } => {
                    matches!(names.as_slice(), [name]
                        if !name.text.starts_with("__")
                            && self.scopes[scope].names.get(name.text.as_str()).is_some_and(|ids| ids.len() == 1))
                        && self.plain_provider_constructor(scope, value, statement.at).is_some()
                }
                _ => false,
            })
    }

    fn registry_argument(
        &mut self,
        argument: &Expression,
        operation: ListOperation,
        call: CallArguments<'_>,
    ) -> Option<Value> {
        let access = (call.scope, call.before);
        if let ExpressionKind::Comprehension {
            form,
            iterators,
            elements,
        } = &argument.kind
        {
            let [iterator] = iterators.as_slice() else {
                return None;
            };
            let [element] = elements.as_slice() else {
                return None;
            };
            if !matches!(
                (form, operation),
                (ComprehensionForm::List, ListOperation::Append)
                    | (ComprehensionForm::Generator, ListOperation::Extend)
            ) || !iterator.filters.is_empty()
                || !matches!(&iterator.iterable.kind,
                    ExpressionKind::Sequence { items, .. }
                        if matches!(items.as_slice(), [item] if closures::inert_default(item)))
            {
                return None;
            }
            // The only iteration constructs one fresh receiver. The writer
            // either retains the eager list or consumes the generator itself.
            let class = self.plain_provider_constructor(call.scope, element, call.before)?;
            if !self.registry_receiver_class(class, access) {
                return None;
            }
            self.walk(call.scope, &iterator.iterable, call.before);
            self.walk(call.scope, element, call.before);
            return Some(Value::Sequence(vec![Value::Instance(class)]));
        }
        if operation != ListOperation::Append {
            return None;
        }
        if let ExpressionKind::Member(receiver, name) = &argument.kind
            && name == "__class__"
            && let Value::Instance(class) = self.probe_identity(call.scope, receiver, call.before)
            && self.registry_receiver_class(class, access)
            && !self.source_instance_member_may_change(class, "__class__", access)
        {
            self.walk(call.scope, receiver, call.before);
            return Some(Value::Callable(Invocation::ordinary(class)));
        }
        if let ExpressionKind::Boolean { and: false, values } = &argument.kind
            && let [primary, fallback] = values.as_slice()
            && matches!(fallback.kind, ExpressionKind::None)
            && let Value::Instance(class) = self.probe_identity(call.scope, primary, call.before)
            && self.registry_receiver_class(class, access)
            && ["__bool__", "__len__"]
                .into_iter()
                .all(|name| self.class_member_at(class, name, 0, Some(access)).is_none())
        {
            self.walk(call.scope, primary, call.before);
            return Some(Value::Instance(class));
        }
        let value = self.probe_identity(call.scope, argument, call.before);
        if !self.bounded_registry_value(&value, access) {
            return None;
        }
        self.walk(call.scope, argument, call.before);
        Some(value)
    }

    fn bounded_registry_value(&mut self, value: &Value, access: (ScopeId, Location)) -> bool {
        match value {
            Value::Instance(class) => self.registry_receiver_class(*class, access),
            Value::Callable(invocation) if !invocation.verified => match invocation.receiver {
                Receiver::Ordinary if self.is_class(invocation.target) => {
                    self.registry_receiver_class(invocation.target, access)
                }
                Receiver::Bound(class) => self.registry_receiver_class(class, access),
                _ => false,
            },
            Value::Alternatives(values) => values
                .iter()
                .all(|value| self.bounded_registry_value(value, access)),
            Value::None => true,
            _ => false,
        }
    }

    fn registry_receiver_class(&mut self, class: SymbolId, access: (ScopeId, Location)) -> bool {
        self.symbols[class].scope == access.0
            && self.plain_default_provider(class, access, &BTreeSet::new())
            && !self.source_class_lineage_may_change(class, access)
    }

    pub(super) fn report_unproved_registry_writers(&mut self, reach: &Reachability) {
        for (target, (scope, at)) in std::mem::take(&mut self.source_registry_writers) {
            if reach.scopes.contains(&scope)
                && (!reach.has_evidence(target, STORE)
                    || reach
                        .evidence
                        .range((target, "", "")..)
                        .take_while(|&&(id, _, _)| id == target)
                        .any(|&(_, kind, _)| kind != STORE))
            {
                self.scope_issue(
                    scope,
                    at,
                    "unresolved_call",
                    "module list publication requires a bounded caller and value",
                );
            }
        }
    }
}

fn passive_registry_class(class: &Definition) -> bool {
    class.kind == DefinitionKind::Class
        && !class.name.text.starts_with("__")
        && class.decorators.is_empty()
        && class.bases.is_empty()
        && !class.has_class_keywords()
        && body_without_docstring(class).iter().all(|statement| {
            matches!(&statement.kind, StatementKind::Define(method)
                if method.kind == DefinitionKind::Function
                    && !method.name.text.starts_with("__")
                    && closures::passive_definition(method))
        })
}

fn passive_registry_helper(definition: &Definition) -> bool {
    definition.kind == DefinitionKind::Function
        && !definition.name.text.starts_with("__")
        && field_dispatch::plain_method(definition, 0)
        && definition.annotations.is_empty()
        && matches!(body_without_docstring(definition),
            [Statement {kind: StatementKind::Return(Some(value)), ..}]
                if matches!(&value.kind, ExpressionKind::Name(name) if name == "__debug__"))
}
