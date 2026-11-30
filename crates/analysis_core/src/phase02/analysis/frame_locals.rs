//! Literal reads from the frame of a synchronous source caller.

use super::*;

pub(super) struct Read {
    scope: ScopeId,
    owner: SymbolId,
    at: Location,
    name: String,
}

impl<'a> Graph<'a> {
    /// A read through `f_locals` on the frame of the current function is a
    /// namespace read just like `locals()`. Keep the provider check tied to
    /// the selected binding so a project lookalike does not suppress findings.
    pub(super) fn current_frame_local_namespace(
        &mut self,
        scope: ScopeId,
        frame: &Expression,
        before: Location,
    ) -> bool {
        if !self.phase03 || !self.in_function(scope) {
            return false;
        }
        let ExpressionKind::Call {
            function,
            arguments,
            keywords,
        } = &frame.kind
        else {
            return false;
        };
        if !keywords.is_empty() {
            return false;
        }
        let provider = self.probe_identity(scope, function, before);
        let mut conditional_imports = None;
        let provider = if possible_frame_provider(&provider) {
            provider
        } else if let Some((provider, bindings)) =
            self.conditional_frame_imports(scope, frame, before)
        {
            conditional_imports = Some(bindings);
            self.conditional_frame_calls
                .insert((scope, position(function.at)));
            provider
        } else if let ExpressionKind::Name(name) = &function.kind
            && let LexicalBinding::Found(binding) = self.lexical_binding(scope, name, before, false)
            && self.symbols[binding].scope == self.scopes[scope].file
            && self.binding_depends_on_branch(binding, before)
        {
            self.finite_conditional_value(binding, before, 0)
                .unwrap_or(provider)
        } else {
            provider
        };
        if !possible_frame_provider(&provider) || !current_frame_arguments(&provider, arguments) {
            return false;
        }
        if let Some(bindings) = conditional_imports {
            for binding in bindings {
                self.mark_binding_read(binding);
            }
        }
        // A comprehension or generator expression runs in its own implicit
        // frame. Its locals do not include the containing function's locals.
        if self.comprehension_depth == 0 {
            self.read_local_namespace(scope, before, frame.at);
        }
        true
    }

    /// Preserve local values when a bounded conditional selects between a
    /// stdlib frame reader and `types.SimpleNamespace`. The latter is not a
    /// frame, but it cannot make the frame-reading branch impossible.
    pub(super) fn conditional_frame_imports(
        &self,
        scope: ScopeId,
        frame: &Expression,
        before: Location,
    ) -> Option<(Value, Vec<SymbolId>)> {
        let ExpressionKind::Call {
            function,
            arguments,
            keywords,
        } = &frame.kind
        else {
            return None;
        };
        let ExpressionKind::Name(name) = &function.kind else {
            return None;
        };
        if !keywords.is_empty() {
            return None;
        }
        let LexicalBinding::Found(binding) = self.lexical_binding(scope, name, before, false)
        else {
            return None;
        };
        let file = self.scopes[scope].file;
        if self.symbols[binding].scope != file || !self.binding_depends_on_branch(binding, before) {
            return None;
        }
        let candidates = self.finite_conditional_bindings(binding, before)?;
        if candidates.has_unbound_path {
            return None;
        }
        let mut bindings = Vec::with_capacity(candidates.selected.len());
        let mut providers = Vec::new();
        for candidate in candidates.selected {
            let Binding::Import(import) = self.symbols[candidate].binding else {
                return None;
            };
            if self.stdlib_import_member(file, import, "inspect", "currentframe") {
                providers.push(Value::Provider("inspect.currentframe".into()));
            } else if self.stdlib_import_member(file, import, "sys", "_getframe") {
                providers.push(Value::Provider("sys._getframe".into()));
            } else if !self.stdlib_import_member(file, import, "types", "SimpleNamespace") {
                return None;
            }
            // Keep the exact imports live because each is selected on a
            // reachable initialization path.
            bindings.push(candidate);
        }
        let provider = Value::alternatives(providers);
        (possible_frame_provider(&provider) && current_frame_arguments(&provider, arguments))
            .then_some((provider, bindings))
    }

    fn stdlib_import_member(
        &self,
        file: ScopeId,
        import: &Import,
        expected_module: &str,
        expected_member: &str,
    ) -> bool {
        import.level == 0
            && import.module == expected_module
            && import.member.as_deref() == Some(expected_member)
            && self.import_module(file, import).as_deref() == Some(expected_module)
            && !self.modules.contains_key(expected_module)
            && self
                .module_member_write(expected_module, expected_member, (file, import.local.at))
                .is_none()
    }

    pub(super) fn walk_lambda_namespace_reader(
        &mut self,
        scope: ScopeId,
        body: &Expression,
        before: Location,
    ) -> bool {
        match &body.kind {
            ExpressionKind::Call {
                function,
                arguments,
                keywords,
            } if arguments.is_empty()
                && keywords.is_empty()
                && matches!(self.probe_identity(scope, function, before),
                    Value::Provider(provider) if matches!(provider.as_str(), "builtins.locals" | "builtins.vars")) =>
            {
                // The lambda has its own frame; only the provider binding is
                // captured from the enclosing function.
                self.walk_expression(scope, function, before, true);
                true
            }
            ExpressionKind::Member(receiver, member) if member == "f_locals" => {
                let ExpressionKind::Call {
                    function,
                    arguments,
                    keywords,
                } = &receiver.kind
                else {
                    return false;
                };
                if !keywords.is_empty() {
                    return false;
                }
                let provider = self.probe_identity(scope, function, before);
                if !possible_frame_provider(&provider)
                    || !current_frame_arguments(&provider, arguments)
                {
                    return false;
                }
                self.walk_expression(scope, function, before, true);
                true
            }
            _ => false,
        }
    }

    pub(super) fn record_caller_frame_read(&mut self, scope: ScopeId) -> bool {
        let Some(owner) = self.scopes[scope].owner else {
            return false;
        };
        let Some((provider, at, read, name)) = self.caller_frame_reader(scope, owner) else {
            return false;
        };
        if !matches!(self.probe_identity(scope, provider, at), Value::Provider(provider)
            if provider == "sys._getframe")
            || self
                .module_member_write("sys", "_getframe", (scope, at))
                .is_some()
        {
            return false;
        }
        self.walk_expression(scope, provider, at, true);
        self.caller_frame_reads.push(Read {
            scope,
            owner,
            at: read.at,
            name: name.to_owned(),
        });
        // The assignment is read by the following f_locals access.
        if let ExpressionKind::Member(locals, _) = &read.kind
            && let ExpressionKind::Member(frame, _) = &locals.kind
        {
            self.walk(scope, frame, read.at);
        }
        true
    }

    fn caller_frame_reader(
        &self,
        scope: ScopeId,
        owner: SymbolId,
    ) -> Option<(&'a Expression, Location, &'a Expression, &'a str)> {
        let Binding::Definition(definition, _) = self.symbols[owner].binding else {
            return None;
        };
        if self.symbols[owner].scope != self.scopes[scope].file
            || !field_dispatch::plain_method(definition, 0)
        {
            return None;
        }
        let [
            Statement {
                at,
                kind:
                    StatementKind::Assign {
                        names,
                        value:
                            Some(Expression {
                                kind:
                                    ExpressionKind::Call {
                                        function: provider,
                                        arguments: depth,
                                        keywords,
                                    },
                                ..
                            }),
                        annotation: None,
                    },
            },
            Statement {
                kind:
                    StatementKind::Return(Some(Expression {
                        kind:
                            ExpressionKind::Call {
                                function: read,
                                arguments,
                                keywords: options,
                            },
                        ..
                    })),
                ..
            },
        ] = self.scopes[scope].body
        else {
            return None;
        };
        let [frame] = names.as_slice() else {
            return None;
        };
        let [key, default] = arguments.as_slice() else {
            return None;
        };
        let ExpressionKind::Text(name) = &key.kind else {
            return None;
        };
        (keywords.is_empty()
            && options.is_empty()
            && matches!(depth.as_slice(), [depth]
                if matches!(depth.kind, ExpressionKind::Scalar(Some(1))))
            && matches!(default.kind, ExpressionKind::Bool(_))
            && matches!(&read.kind, ExpressionKind::Member(locals, get) if get == "get"
                && matches!(&locals.kind, ExpressionKind::Member(receiver, member) if member == "f_locals"
                    && matches!(&receiver.kind, ExpressionKind::Name(binding) if binding == &frame.text))))
        .then_some((provider, *at, read, name))
    }

    pub(super) fn retain_caller_frame_reads(&mut self, reach: &Reachability) {
        for read in std::mem::take(&mut self.caller_frame_reads) {
            if !reach.scopes.contains(&read.scope) {
                continue;
            }
            let locals: Option<Vec<_>> = self
                .direct_arguments
                .get(&read.owner)
                .filter(|_| {
                    !reach
                        .evidence
                        .iter()
                        .any(|&(id, kind, _)| id == read.owner && kind != "direct_call")
                })
                .and_then(|calls| {
                    let mut observed = false;
                    let locals = calls
                        .iter()
                        .filter(|call| reach.scopes.contains(&call.caller))
                        .map(|call| {
                            observed = true;
                            self.caller_frame_binding(call, &read.name)
                        })
                        .collect::<Option<Vec<_>>>()?;
                    observed.then_some(locals)
                });
            if let Some(locals) = locals {
                self.read.extend(locals.into_iter().flatten());
            } else {
                self.scope_issue(
                    read.scope,
                    read.at,
                    "unresolved_call",
                    "a caller frame read requires a bounded synchronous caller and literal local",
                );
            }
        }
    }

    fn caller_frame_binding(&self, call: &DirectArguments, name: &str) -> Option<Option<SymbolId>> {
        let caller = &self.scopes[call.caller];
        let Binding::Definition(definition, _) = self.symbols[caller.owner?].binding else {
            return None;
        };
        if call.verified
            || call.implicit_receiver
            || !call.arguments_bound
            || !field_dispatch::plain_method(definition, 0)
            || self.has_namespace_reads(call.caller)
        {
            return None;
        }
        let (last, prefix) = caller.body.split_last()?;
        if !matches!(&last.kind, StatementKind::Return(Some(value))
            if position(value.at) == position(call.at))
            || !prefix.iter().all(|statement| {
                matches!(&statement.kind,
                StatementKind::Assign { names, value: Some(value), annotation: None }
                    if names.len() == 1 && matches!(value.kind, ExpressionKind::Bool(_)))
            })
        {
            return None;
        }
        Some(self.local(call.caller, name, call.at))
    }
}

fn possible_frame_provider(value: &Value) -> bool {
    match value {
        Value::Provider(provider) => {
            matches!(provider.as_str(), "inspect.currentframe" | "sys._getframe")
        }
        Value::Alternatives(values) => values.iter().any(possible_frame_provider),
        _ => false,
    }
}

fn current_frame_arguments(provider: &Value, arguments: &[Expression]) -> bool {
    match provider {
        Value::Provider(name) if name == "inspect.currentframe" => arguments.is_empty(),
        Value::Provider(name) if name == "sys._getframe" => matches!(
            arguments,
            [] | [Expression {
                kind: ExpressionKind::Scalar(Some(0)),
                ..
            }]
        ),
        Value::Alternatives(values) => values
            .iter()
            .any(|value| current_frame_arguments(value, arguments)),
        _ => false,
    }
}
