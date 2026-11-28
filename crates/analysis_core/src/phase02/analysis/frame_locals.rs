//! Literal reads from the frame of a synchronous source caller.

use super::*;

pub(super) struct Read {
    scope: ScopeId,
    owner: SymbolId,
    at: Location,
    name: String,
}

impl<'a> Graph<'a> {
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
