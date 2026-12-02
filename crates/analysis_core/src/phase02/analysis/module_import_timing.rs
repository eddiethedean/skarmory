use super::*;

struct InitializerRead<'a> {
    reader: SymbolId,
    expression: &'a Expression,
    active: Option<SymbolId>,
    reached: BTreeSet<SymbolId>,
}

impl<'a> Graph<'a> {
    pub(super) fn proven_guarded_project_import(
        &self,
        scope: ScopeId,
        at: Location,
        statement: &Statement,
        raises_import_error: bool,
    ) -> bool {
        let StatementKind::Import(import) = &statement.kind else {
            return false;
        };
        if scope != self.scopes[scope].file
            || !self.terminal_proofs
            || self.local(scope, "__builtins__", at).is_some()
            || raises_import_error
                && (import.local.text == "ImportError"
                    || self.local(scope, "ImportError", at).is_some())
        {
            return false;
        }
        let Some((module, member)) = self
            .import_module(scope, import)
            .zip(import.member.as_deref())
        else {
            return false;
        };
        let access = (scope, at);
        if self
            .module_member_write("builtins", "__import__", access)
            .is_some()
            || raises_import_error
                && self
                    .module_member_write("builtins", "ImportError", access)
                    .is_some()
            || self.imported_module_write(&module, access).is_some()
            || [member, "__class__", "__getattr__"]
                .iter()
                .any(|name| self.module_member_write(&module, name, access).is_some())
        {
            return false;
        }
        let Some((package, child)) = module.rsplit_once('.') else {
            return false;
        };
        let Some(&source) = self.modules.get(module.as_str()) else {
            return false;
        };
        let selected = &self.files[source];
        source != scope
            && !selected.is_package
            && self.discovery.is_some_and(|project| {
                project.package_source_unambiguous(package, child, Some(&selected.path))
            })
            && module.match_indices('.').all(|(end, _)| {
                let name = &module[..end];
                self.modules.get(name).is_some_and(|&parent| self.files[parent].facts.body.is_empty())
                    && self.imported_module_write(name, access).is_none()
                    && ["__path__", "__class__", "__getattr__"].iter().all(|member| {
                        self.module_member_write(name, member, access).is_none()
                    })
            })
            && selected.facts.body.iter().all(passive_module_statement)
            && selected.facts.body.iter().filter(|statement| {
                matches!(&statement.kind, StatementKind::Define(def) if def.name.text == member)
            }).count() == 1
    }

    pub(super) fn register_guarded_project_import(
        &mut self,
        scope: ScopeId,
        statement: &Statement,
        raises_import_error: bool,
    ) {
        let StatementKind::Import(import) = &statement.kind else {
            return;
        };
        self.register_project_import_members(scope, import, raises_import_error);
    }

    fn register_project_import_members(
        &mut self,
        scope: ScopeId,
        import: &Import,
        raises_import_error: bool,
    ) {
        let Some((module, member)) = self
            .import_module(scope, import)
            .zip(import.member.as_deref())
        else {
            return;
        };
        let builtins = self
            .guarded_import_members
            .entry("builtins".into())
            .or_default();
        builtins.insert("__import__".into());
        if raises_import_error {
            builtins.insert("ImportError".into());
        }
        for (end, _) in module.match_indices('.') {
            let members = self
                .guarded_import_members
                .entry(module[..end].into())
                .or_default();
            members.extend(["__path__", "__class__", "__getattr__"].map(str::to_owned));
        }
        let members = self.guarded_import_members.entry(module).or_default();
        members.extend([member, "__class__", "__getattr__"].map(str::to_owned));
    }

    pub(super) fn register_settled_import_members(&mut self) {
        for file in 0..self.files.len() {
            let mut names = BTreeSet::new();
            let mut imports = Vec::new();
            for (&name, bindings) in &self.scopes[file].names {
                if bindings.len() <= 1 {
                    continue;
                }
                for &binding in bindings {
                    if let Binding::Import(import) = self.symbols[binding].binding
                        && self.quiet_definition_import(file, import).is_some()
                    {
                        names.insert(name.to_owned());
                        imports.push(import);
                    }
                }
            }
            if !names.is_empty() {
                self.guarded_import_members
                    .entry(self.files[file].module.clone())
                    .or_default()
                    .extend(names);
                for import in imports {
                    self.register_project_import_members(file, import, false);
                }
            }
        }
    }

    pub(super) fn settled_module_import_read(
        &mut self,
        scope: ScopeId,
        expression: &Expression,
        name: &str,
        replacement: SymbolId,
        depth: usize,
    ) -> Option<Value> {
        let file = self.scopes[scope].file;
        let reader = self.scopes[scope].owner?;
        let bindings = self.scopes[file].names.get(name)?;
        if *bindings.last()? != replacement || self.scopes[file].open_wildcard {
            return None;
        }
        if let Some(value) =
            self.settled_import_error_handler_value(file, name, replacement, bindings)
        {
            self.mark_binding_read(replacement);
            return Some(value);
        }
        let Binding::Definition(reader_def, _) = self.symbols[reader].binding else {
            return None;
        };
        let body: Vec<_> = self.initializer_statements(file).collect();
        let reader_scope = self.symbols[reader].scope;
        let reader_owner = if reader_scope == file {
            reader_def
        } else {
            let class = self.scopes[reader_scope].owner?;
            let Binding::Definition(class, _) = self.symbols[class].binding else {
                return None;
            };
            if class.kind != DefinitionKind::Class {
                return None;
            }
            class
        };
        if self.conditional_groups.contains_key(&replacement) {
            let &[first, last] = bindings.as_slice() else {
                return None;
            };
            return self.settled_conditional_import_read(file, reader, [first, last], depth);
        }
        let import_binding = bindings
            .iter()
            .copied()
            .find(|&id| matches!(self.symbols[id].binding, Binding::Import(_)))?;
        let Binding::Import(import) = self.symbols[import_binding].binding else {
            unreachable!();
        };
        let known_stdlib_frame_reader = import.level == 0
            && matches!(
                (import.module.as_str(), import.member.as_deref()),
                ("inspect", Some("currentframe")) | ("sys", Some("_getframe"))
            )
            && self.import_module(file, import).as_deref() == Some(import.module.as_str())
            && !self.modules.contains_key(import.module.as_str())
            && self
                .module_member_write(
                    &import.module,
                    import.member.as_deref()?,
                    (file, import.local.at),
                )
                .is_none();
        if !known_stdlib_frame_reader {
            self.quiet_definition_import(file, import)?;
        }
        let reader_index = definition_index(body.iter().copied(), reader_owner)?;
        if let Binding::Variable(Some(value), at) = self.symbols[replacement].binding
            && let ExpressionKind::Name(target_name) = &value.kind
            && target_name != name
            && bindings.len() == 2
            && position(at) > position(reader_def.name.at)
            && let Some(write_index) = body
                .iter()
                .position(|statement| position(statement.at) == position(at))
            && write_index > reader_index
        {
            let target = self.scopes[file]
                .names
                .get(target_name.as_str())?
                .last()
                .copied()?;
            let Binding::Definition(target_definition, _) = self.symbols[target].binding else {
                return None;
            };
            let quiet_prefix = body[..write_index]
                .iter()
                .all(|statement| match &statement.kind {
                    StatementKind::Import(candidate) => {
                        known_stdlib_frame_reader && std::ptr::eq(candidate, import)
                            || self.quiet_definition_import(file, candidate).is_some()
                    }
                    StatementKind::Define(definition)
                        if std::ptr::eq(definition, reader_def)
                            || definition.kind == DefinitionKind::Function
                                && definition.decorators.is_empty()
                                && definition.defaults.is_empty()
                                && definition.annotations.is_empty() =>
                    {
                        true
                    }
                    StatementKind::Evaluate(Expression {
                        kind: ExpressionKind::Text(_),
                        ..
                    }) => true,
                    StatementKind::Assign {
                        names,
                        value:
                            Some(Expression {
                                kind: ExpressionKind::Sequence { items, .. },
                                ..
                            }),
                        annotation: None,
                    } if names.len() == 1
                        && names[0].text == "__all__"
                        && items
                            .iter()
                            .all(|item| matches!(item.kind, ExpressionKind::Text(_))) =>
                    {
                        true
                    }
                    _ => false,
                });
            if quiet_prefix
                && target_definition.kind == DefinitionKind::Function
                && target_definition.decorators.is_empty()
                && target_definition.defaults.is_empty()
                && quiet_initializer_return(target_definition)
            {
                // A straight-line module assignment replaces the frame reader
                // before any initializer statement can call the reader. Later
                // calls observe the final, literal-returning function.
                return Some(self.binding(replacement, END, depth + 1));
            }
        }
        if self.has_module_binding_write(file, name)
            || self
                .module_member_write(&self.files[file].module, name, (scope, expression.at))
                .is_some()
        {
            return None;
        }
        if let Binding::Variable(Some(value), at) = self.symbols[replacement].binding
            && (closures::inert_default(value)
                || matches!(&value.kind, ExpressionKind::Name(value) if value == name))
            && body[..reader_index]
                .iter()
                .any(|statement| position(statement.at) == position(at))
        {
            // The assignment finished before the reader was created.
            // A self-copy's right hand side resolves at the store's position.
            return Some(self.binding(replacement, END, depth + 1));
        }
        let Binding::Definition(replacement_def, _) = self.symbols[replacement].binding else {
            return None;
        };
        let replacement_index = definition_index(body.iter().copied(), replacement_def)?;
        if replacement_index < reader_index && reader_scope == file {
            // This direct definition was installed before the reader existed.
            return Some(self.binding(replacement, END, depth + 1));
        }
        self.settled_initializer_call_read(
            file,
            reader,
            expression,
            import_binding,
            replacement,
            depth,
        )
    }

    fn settled_import_error_handler_value(
        &self,
        file: ScopeId,
        name: &str,
        replacement: SymbolId,
        bindings: &[SymbolId],
    ) -> Option<Value> {
        let [import_id, assigned_id] = bindings else {
            return None;
        };
        if *assigned_id != replacement {
            return None;
        }
        let Binding::Import(import) = self.symbols[*import_id].binding else {
            return None;
        };
        let Binding::Variable(Some(value), _) = self.symbols[replacement].binding else {
            return None;
        };
        if !matches!(value.kind, ExpressionKind::None) {
            return None;
        }

        let target_at = position(self.symbols[replacement].name.at);
        self.scopes[file].body.iter().find_map(|statement| {
            let StatementKind::TryImportError {
                body,
                handler,
                otherwise,
                body_may_raise,
                ..
            } = &statement.kind
            else {
                return None;
            };
            if !otherwise.is_empty()
                || import_error_flow(body, *body_may_raise) != ImportErrorFlow::Always
                || !matches!(body.first().map(|statement| &statement.kind),
                    Some(StatementKind::Import(actual)) if std::ptr::eq(actual, import))
            {
                return None;
            }
            let [statement] = handler.as_slice() else {
                return None;
            };
            let StatementKind::Assign {
                names,
                value: Some(value),
                annotation: None,
            } = &statement.kind
            else {
                return None;
            };
            let [target] = names.as_slice() else {
                return None;
            };
            if !matches!(value.kind, ExpressionKind::None) {
                return None;
            }
            (target.text == name && position(target.at) == target_at).then_some(Value::None)
        })
    }

    fn settled_initializer_call_read(
        &mut self,
        file: ScopeId,
        reader: SymbolId,
        expression: &Expression,
        import_binding: SymbolId,
        replacement: SymbolId,
        depth: usize,
    ) -> Option<Value> {
        let Binding::Definition(reader_def, _) = self.symbols[reader].binding else {
            return None;
        };
        let Binding::Definition(final_definition, _) = self.symbols[replacement].binding else {
            return None;
        };
        let Binding::Import(import) = self.symbols[import_binding].binding else {
            return None;
        };
        let name = self.symbols[replacement].name.text.as_str();
        if self.scopes[file].names[name].iter().any(|&id| {
            id != import_binding && !matches!(self.symbols[id].binding, Binding::Definition(..))
        }) {
            return None;
        }
        let initializer = self.initializer_statements(file).collect::<Vec<_>>();
        let limit = definition_index(initializer.iter().copied(), final_definition)?;
        let mut read = InitializerRead {
            reader,
            expression,
            active: None,
            reached: BTreeSet::new(),
        };
        for statement in &initializer[..=limit] {
            match &statement.kind {
                StatementKind::Import(actual) if std::ptr::eq(actual, import) => {
                    read.active = Some(import_binding);
                }
                StatementKind::Define(definition) => {
                    if let [decorator] = definition.decorators.as_slice() {
                        if !matches!(decorator.kind, ExpressionKind::Name(_))
                            || definition.kind != DefinitionKind::Function
                            || !definition.defaults.is_empty()
                            || !definition.annotations.is_empty()
                        {
                            return None;
                        }
                        let Value::Callable(invocation) =
                            self.probe_identity(file, decorator, statement.at)
                        else {
                            return None;
                        };
                        self.settled_early_call(invocation, 1, true, &mut read)?;
                    } else if definition.kind == DefinitionKind::Class {
                        let class = self.by_location
                            [&(file, definition.name.at.line, definition.name.at.column)];
                        if !self.quiet_initializer_class(class, 0) {
                            return None;
                        }
                    } else if !closures::passive_definition(definition) {
                        return None;
                    }
                    if definition.name.text == name {
                        read.active = self
                            .by_location
                            .get(&(file, definition.name.at.line, definition.name.at.column))
                            .copied();
                    }
                }
                StatementKind::Assign {
                    names,
                    value: Some(value),
                    annotation: None,
                } if matches!(names.as_slice(), [target] if target.text != name)
                    && self.quiet_initializer_assignment(file, value, statement.at) => {}
                StatementKind::Evaluate(Expression {
                    kind:
                        ExpressionKind::Call {
                            function,
                            arguments,
                            keywords,
                        },
                    ..
                }) if matches!(
                    function.kind,
                    ExpressionKind::Name(_) | ExpressionKind::Member(_, _)
                ) && keywords.is_empty()
                    && arguments.iter().all(closures::inert_default) =>
                {
                    let Value::Callable(invocation) =
                        self.probe_identity(file, function, statement.at)
                    else {
                        return None;
                    };
                    if invocation
                        .receiver
                        .supplied()
                        .is_some_and(|class| !self.quiet_initializer_class(class, 0))
                    {
                        return None;
                    }
                    self.settled_early_call(invocation, arguments.len(), false, &mut read)?;
                }
                _ if self.passive_import_prefix_statement(file, statement) => {}
                _ => return None,
            }
        }
        // Ordinary function reads remain deferred. A direct initializer
        // invocation adds the version it actually saw, while later callers
        // can observe the final binding.
        if read.reached.is_empty()
            && (reader_def.kind != DefinitionKind::Function
                || self.conditional_groups.contains_key(&reader))
        {
            return None;
        }
        read.reached.insert(replacement);
        let values = read
            .reached
            .into_iter()
            .map(|id| self.binding(id, END, depth + 1))
            .collect::<Vec<_>>();
        (!values.iter().any(Value::contains_unknown)).then(|| Value::alternatives(values))
    }

    fn settled_early_call(
        &self,
        invocation: Invocation,
        supplied: usize,
        decorator: bool,
        read: &mut InitializerRead<'_>,
    ) -> Option<()> {
        if invocation.verified || invocation.implicit_descriptor_receiver {
            return None;
        }
        let Binding::Definition(definition, _) = self.symbols[invocation.target].binding else {
            return None;
        };
        let arity = supplied + usize::from(invocation.receiver.supplied().is_some());
        if !field_dispatch::plain_method(definition, arity) || !definition.annotations.is_empty() {
            return None;
        }
        if invocation.target != read.reader {
            return if decorator {
                is_identity_decorator(definition).then_some(())
            } else {
                quiet_initializer_return(definition).then_some(())
            };
        }
        let call = initializer_reader_call(definition, decorator)?;
        let ExpressionKind::Call {
            function,
            arguments,
            keywords,
        } = &call.kind
        else {
            return None;
        };
        if !std::ptr::eq(function.as_ref(), read.expression)
            || !keywords.is_empty()
            || !arguments.iter().all(closures::inert_default)
        {
            return None;
        }
        let binding = read.active?;
        let file = self.scopes[self.symbols[binding].scope].file;
        let target = match self.symbols[binding].binding {
            Binding::Import(import) => self.quiet_definition_import(file, import)?,
            Binding::Definition(target, _) => target,
            _ => return None,
        };
        (field_dispatch::plain_method(target, arguments.len())
            && target.annotations.is_empty()
            && quiet_initializer_return(target))
        .then(|| {
            read.reached.insert(binding);
        })
    }

    fn quiet_initializer_class(&self, class: SymbolId, depth: usize) -> bool {
        let Binding::Definition(definition, _) = self.symbols[class].binding else {
            return false;
        };
        let file = self.symbols[class].scope;
        depth < MAX_BINDING_CHAIN
            && file == self.scopes[file].file
            && definition.kind == DefinitionKind::Class
            && definition.decorators.is_empty()
            && !definition.has_class_keywords()
            && definition.bases.len() <= 1
            && !self.has_unmodeled_class_write(class)
            && !self.has_module_binding_write(file, &definition.name.text)
            && body_without_docstring(definition).iter().all(|statement| {
                matches!(&statement.kind, StatementKind::Define(method)
                    if method.kind == DefinitionKind::Function
                        && !method.name.text.starts_with("__")
                        && closures::passive_definition(method))
            })
            && definition.bases.iter().all(|base| {
                matches!(&base.kind, ExpressionKind::Name(name)
                    if self.local(file, name, definition.name.at)
                        .is_some_and(|base| !self.binding_depends_on_branch(base, definition.name.at)
                            && self.quiet_initializer_class(base, depth + 1)))
            })
    }

    fn quiet_initializer_assignment(
        &mut self,
        file: ScopeId,
        value: &Expression,
        at: Location,
    ) -> bool {
        match &value.kind {
            ExpressionKind::Name(_) => {
                matches!(self.probe_identity(file, value, at), Value::Callable(invocation)
                    if matches!(invocation.receiver, Receiver::Ordinary)
                        && !invocation.verified)
            }
            ExpressionKind::Call {
                function,
                arguments,
                keywords,
            } if matches!(function.kind, ExpressionKind::Name(_))
                && arguments.is_empty()
                && keywords.is_empty() =>
            {
                matches!(self.probe_identity(file, function, at), Value::Callable(invocation)
                    if matches!(invocation.receiver, Receiver::Ordinary)
                        && !invocation.verified
                        && self.quiet_initializer_class(invocation.target, 0))
            }
            _ => false,
        }
    }

    pub(super) fn initializer_decorator_preserves_definition(
        &mut self,
        scope: ScopeId,
        target: SymbolId,
        invocation: Invocation,
    ) -> bool {
        if scope != self.scopes[scope].file
            || self.symbols[invocation.target].scope != scope
            || !matches!(invocation.receiver, Receiver::Ordinary)
            || invocation.verified
            || invocation.implicit_descriptor_receiver
        {
            return false;
        }
        let Binding::Definition(decorator, _) = self.symbols[invocation.target].binding else {
            return false;
        };
        let Some(Expression {
            kind: ExpressionKind::Call { function, .. },
            ..
        }) = initializer_reader_call(decorator, true)
        else {
            return false;
        };
        let ExpressionKind::Name(name) = &function.kind else {
            return false;
        };
        let Some(bindings) = self.scopes[scope].names.get(name.as_str()) else {
            return false;
        };
        let Some(&replacement) = bindings.last() else {
            return false;
        };
        if !bindings.contains(&target) || self.has_module_binding_write(scope, name) {
            return false;
        }
        let Some(import) = bindings
            .iter()
            .copied()
            .find(|&id| matches!(self.symbols[id].binding, Binding::Import(_)))
        else {
            return false;
        };
        self.settled_initializer_call_read(
            scope,
            invocation.target,
            function,
            import,
            replacement,
            0,
        )
        .is_some()
    }

    fn settled_conditional_import_read(
        &mut self,
        file: ScopeId,
        reader: SymbolId,
        [first, last]: [SymbolId; 2],
        depth: usize,
    ) -> Option<Value> {
        let (import_id, fallback_id) =
            match (&self.symbols[first].binding, &self.symbols[last].binding) {
                (Binding::Import(_), Binding::Definition(_, _)) => (first, last),
                (Binding::Definition(_, _), Binding::Import(_)) => (last, first),
                _ => return None,
            };
        let Binding::Import(import) = self.symbols[import_id].binding else {
            unreachable!();
        };
        let Binding::Definition(fallback, _) = self.symbols[fallback_id].binding else {
            unreachable!();
        };
        let Binding::Definition(reader_def, _) = self.symbols[reader].binding else {
            return None;
        };
        if !closures::passive_definition(fallback) {
            return None;
        }
        self.quiet_definition_import(file, import)?;
        let [(group, branch)] = self.conditional_groups.get(&import_id)?.as_slice() else {
            return None;
        };
        if self.conditional_groups.get(&fallback_id)?.as_slice() != [(*group, !*branch)] {
            return None;
        }
        let body: Vec<_> = self.initializer_statements(file).collect();
        let branch_index = body.iter().position(|statement| {
            let StatementKind::If { test, body, otherwise } = &statement.kind else {
                return false;
            };
            let import_arm = if *branch { body } else { otherwise };
            let fallback_arm = if *branch { otherwise } else { body };
            import_arm.iter().any(|statement| {
                matches!(&statement.kind, StatementKind::Import(actual) if std::ptr::eq(actual, import))
            }) && definition_index(fallback_arm.iter(), fallback).is_some()
                && self.stable_platform_comparison(file, test, statement.at)
        })?;
        let StatementKind::If {
            body: then,
            otherwise,
            ..
        } = &body[branch_index].kind
        else {
            unreachable!();
        };
        let reader_branch = match self.conditional_groups.get(&reader).map(Vec::as_slice) {
            Some([(reader_group, reader_branch)]) if reader_group == group => Some(*reader_branch),
            None => None,
            _ => return None,
        };
        let reader_index = match reader_branch {
            Some(_) => branch_index,
            None => definition_index(body.iter().copied(), reader_def)?,
        };
        // Before the relevant definitions/branch complete, the module must
        // have no unmodeled effects that could call a partially initialized reader.
        if body[..=branch_index.max(reader_index)]
            .iter()
            .enumerate()
            .any(|(index, statement)| {
                index != branch_index && !self.passive_import_prefix_statement(file, statement)
            })
        {
            return None;
        }
        for (polarity, arm) in [(true, then), (false, otherwise)] {
            for statement in arm {
                if self.passive_import_prefix_statement(file, statement) {
                    continue;
                }
                // A direct call to this arm's already installed reader cannot
                // observe the name from the mutually exclusive arm.
                if reader_branch != Some(polarity) {
                    return None;
                }
                let StatementKind::Evaluate(Expression {
                    kind:
                        ExpressionKind::Call {
                            function,
                            arguments,
                            keywords,
                        },
                    ..
                }) = &statement.kind
                else {
                    return None;
                };
                if !arguments.is_empty()
                    || !keywords.is_empty()
                    || !field_dispatch::plain_method(reader_def, 0)
                    || !matches!(&function.kind, ExpressionKind::Name(name) if name == &reader_def.name.text)
                    || position(statement.at) <= position(reader_def.name.at)
                    || position(statement.at)
                        <= position(
                            self.symbols[if polarity == *branch {
                                import_id
                            } else {
                                fallback_id
                            }]
                            .name
                            .at,
                        )
                {
                    return None;
                }
            }
        }
        if let Some(reader_branch) = reader_branch {
            self.read_arm_binding(
                if reader_branch == *branch {
                    import_id
                } else {
                    fallback_id
                },
                depth,
            )
        } else {
            self.finite_conditional_value(last, END, depth + 1)
        }
    }

    fn read_arm_binding(&mut self, binding: SymbolId, depth: usize) -> Option<Value> {
        self.read.insert(binding);
        let value = self.binding_value(binding, depth + 1);
        (!value.contains_unknown()).then_some(value)
    }

    fn passive_import_prefix_statement(&self, file: ScopeId, statement: &Statement) -> bool {
        match &statement.kind {
            StatementKind::Import(import) => {
                self.quiet_definition_import(file, import).is_some()
                    || (import.level == 0
                        && import.module == "sys"
                        && import.member.is_none()
                        && !import.wildcard_member
                        && self.scopes[file].names[import.local.text.as_str()].len() == 1
                        && !self.has_module_binding_write(file, &import.local.text)
                        && self.import_module(file, import).as_deref() == Some("sys")
                        && !self.modules.contains_key("sys")
                        && self.imported_module_write("sys", (file, statement.at)).is_none())
            }
            StatementKind::Assign { value, annotation, .. } => {
                value.as_ref().is_none_or(closures::inert_default)
                    && annotation.as_ref().is_none_or(|annotation| {
                        matches!(&annotation.kind, ExpressionKind::Name(name)
                            if matches!(name.as_str(), "int" | "object")
                                && self.local(file, name, statement.at).is_none()
                                && !self.has_module_binding_write(file, name)
                                && self.local(file, "__builtins__", statement.at).is_none()
                                && self.module_member_write("builtins", name, (file, statement.at)).is_none())
                    })
            }
            _ => passive_module_statement(statement),
        }
    }

    fn initializer_statements(&self, file: ScopeId) -> impl Iterator<Item = &'a Statement> + '_ {
        self.scopes[file].body.iter().flat_map(move |statement| {
            let (first, tail) = match &statement.kind {
                StatementKind::GuardedProjectImport {
                    import,
                    raises_import_error,
                    fallback,
                    otherwise,
                } if self.proven_guarded_project_import(
                    file,
                    statement.at,
                    import,
                    *raises_import_error,
                ) =>
                {
                    (
                        import.as_ref(),
                        if *raises_import_error {
                            fallback.as_slice()
                        } else {
                            otherwise.as_slice()
                        },
                    )
                }
                _ => (statement, &[][..]),
            };
            std::iter::once(first).chain(tail)
        })
    }

    fn stable_platform_comparison(&self, file: ScopeId, test: &Expression, at: Location) -> bool {
        let ExpressionKind::Compare {
            left,
            right,
            identity: false,
            ..
        } = &test.kind
        else {
            return false;
        };
        (matches!(right.kind, ExpressionKind::Text(_))
            && self.lazy_provider_member(file, left, at, "sys", "platform"))
            || (matches!(left.kind, ExpressionKind::Text(_))
                && self.lazy_provider_member(file, right, at, "sys", "platform"))
    }

    fn quiet_definition_import(&self, file: ScopeId, import: &Import) -> Option<&Definition> {
        let module = self.import_module(file, import)?;
        let &source = self.modules.get(module.as_str())?;
        let member = import.member.as_deref()?;
        let &[target] = self.scopes[source].names.get(member)?.as_slice() else {
            return None;
        };
        let Binding::Definition(definition, _) = self.symbols[target].binding else {
            return None;
        };
        let access = (file, import.local.at);
        (source != file
            && !import.wildcard_member
            && self.local(file, "__builtins__", import.local.at).is_none()
            && self
                .module_member_write("builtins", "__import__", access)
                .is_none()
            && !self.has_module_binding_write(source, member)
            && !self.scopes[source].names.contains_key("__getattr__")
            && !self.has_module_binding_write(source, "__getattr__")
            && !self.has_module_binding_write(source, "__class__")
            && self.scopes[source]
                .body
                .iter()
                .all(passive_module_statement)
            && module.match_indices('.').all(|(end, _)| {
                self.modules.get(&module[..end]).is_some_and(|&parent| {
                    !self.scopes[parent].names.contains_key("__getattr__")
                        && ["__getattr__", "__class__", "__path__"]
                            .iter()
                            .all(|member| !self.has_module_binding_write(parent, member))
                        && self.scopes[parent]
                            .body
                            .iter()
                            .all(passive_module_statement)
                })
            }))
        .then_some(definition)
    }
}

fn definition_index<'a>(
    body: impl IntoIterator<Item = &'a Statement>,
    expected: &Definition,
) -> Option<usize> {
    body.into_iter().position(|statement| {
        matches!(&statement.kind, StatementKind::Define(actual) if std::ptr::eq(actual, expected))
    })
}

pub(super) fn passive_module_statement(statement: &Statement) -> bool {
    match &statement.kind {
        StatementKind::Define(definition) => closures::passive_definition(definition),
        StatementKind::Evaluate(value) => closures::inert_default(value),
        _ => false,
    }
}

pub(super) fn quiet_initializer_return(definition: &Definition) -> bool {
    match body_without_docstring(definition) {
        []
        | [
            Statement {
                kind: StatementKind::Return(None),
                ..
            },
        ] => true,
        [
            Statement {
                kind: StatementKind::Return(Some(value)),
                ..
            },
        ] => {
            closures::inert_default(value)
                || matches!(&value.kind, ExpressionKind::Name(name)
                    if definition.parameters.iter().any(|parameter| &parameter.text == name))
        }
        _ => false,
    }
}

fn initializer_reader_call(definition: &Definition, decorator: bool) -> Option<&Expression> {
    match (decorator, body_without_docstring(definition)) {
        (
            false,
            [
                Statement {
                    kind: StatementKind::Return(Some(call)),
                    ..
                },
            ],
        ) => Some(call),
        (
            true,
            [
                Statement {
                    kind: StatementKind::Evaluate(call),
                    ..
                },
                Statement {
                    kind:
                        StatementKind::Return(Some(Expression {
                            kind: ExpressionKind::Name(name),
                            ..
                        })),
                    ..
                },
            ],
        ) if matches!(definition.parameters.as_slice(), [parameter] if &parameter.text == name) => {
            Some(call)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use crate::phase02::{Options, Profile, Report, scan};

    fn scan_module(source: &str) -> Report {
        let project = tempfile::tempdir().unwrap();
        let root = project.path();
        fs::create_dir(root.join("pkg")).unwrap();
        fs::write(root.join("pkg/__init__.py"), "").unwrap();
        fs::write(
            root.join("pkg/core.py"),
            "def fn(value): return value\nclass Item: pass\n",
        )
        .unwrap();
        fs::write(root.join("pkg/mod.py"), source).unwrap();
        fs::write(root.join("main.py"), "from pkg.mod import use\nuse()\n").unwrap();
        scan(
            root,
            &Options {
                profile: Profile::SkylosPhase03,
                confidence: Some(0),
                ..Options::default()
            },
        )
        .unwrap()
    }

    #[test]
    fn early_call_and_rebound_alias_have_different_import_usage() {
        let prefix = concat!(
            "from pkg.core import fn\n",
            "def read(): return fn(1)\n",
            "def other(): return 1\n",
            "reader = read\n",
        );
        let suffix = "reader()\ndef fn(value): return value\ndef use(): return fn(1)\n";
        for rebind in ["", "reader = other\n"] {
            let report = scan_module(&format!("{prefix}{rebind}{suffix}"));
            assert!(report.is_complete(), "{:?}", report.coverage.issues);
            let unused = report
                .categories
                .unused_imports
                .iter()
                .any(|finding| finding.file == "pkg/mod.py");
            assert_eq!(unused, !rebind.is_empty(), "{rebind:?}");
        }
    }

    #[test]
    fn annotation_only_preserves_the_runtime_binding() {
        let report = scan_module(concat!(
            "import sys\n",
            "if sys.platform == 'win32':\n",
            "    from pkg.core import fn, Item\n",
            "else:\n",
            "    def fn(value): return value\n",
            "    class Item: pass\n",
            "fn: int = 1\n",
            "Item: object\n",
            "def use(): return fn, Item\n",
        ));
        assert!(report.is_complete(), "{:?}", report.coverage.issues);
        let imports = report
            .categories
            .unused_imports
            .iter()
            .map(|finding| (finding.file.as_str(), finding.name.as_deref()))
            .collect::<Vec<_>>();
        assert_eq!(imports, [("pkg/mod.py", Some("fn"))]);
    }

    #[test]
    fn initializer_does_not_resolve_reads_through_unknown_effects() {
        let report = scan_module(concat!(
            "from pkg.core import fn\n",
            "def read(): return fn(1)\n",
            "from pkg import missing\n",
            "missing(read)\n",
            "def fn(value): return value\n",
            "def use(): return read()\n",
        ));
        assert!(!report.is_complete());
        assert!(
            report
                .coverage
                .issues
                .iter()
                .any(|issue| issue.kind == "ambiguous_binding" && issue.path == "pkg/mod.py"),
            "{:?}",
            report.coverage.issues
        );
    }
}
