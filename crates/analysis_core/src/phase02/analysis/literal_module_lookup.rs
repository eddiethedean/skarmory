//! Bounded runtime imports and lookups in source module namespaces.

use super::*;

impl Graph<'_> {
    pub(super) fn passive_importlib_wrapper_return(
        &mut self,
        invocation: Invocation,
        arguments: &[Expression],
        keywords: &[(String, Expression)],
        depth: usize,
    ) -> Option<Value> {
        if !self.full_phase03_sources
            || depth >= MAX_BINDING_CHAIN
            || !arguments.is_empty()
            || !keywords.is_empty()
            || invocation.verified
            || invocation.implicit_descriptor_receiver
            || !matches!(invocation.receiver, Receiver::Ordinary)
        {
            return None;
        }
        let Binding::Definition(definition, body_scope) = self.symbols[invocation.target].binding
        else {
            return None;
        };
        if definition.kind != DefinitionKind::Function
            || !definition.decorators.is_empty()
            || definition.is_generator
            || !definition.simple_positional_parameters
            || definition.parameters.len() != 1
            || definition.defaults.len() != 1
        {
            return None;
        }
        let [assignment, returned_statement] = body_without_docstring(&definition) else {
            return None;
        };
        let StatementKind::Assign {
            names,
            value: Some(loader_expression),
            annotation: None,
        } = &assignment.kind
        else {
            return None;
        };
        let [module] = names.as_slice() else {
            return None;
        };
        let ExpressionKind::Call {
            function: loader,
            arguments: loader_arguments,
            keywords: loader_keywords,
        } = &loader_expression.kind
        else {
            return None;
        };
        let [argument] = loader_arguments.as_slice() else {
            return None;
        };
        let StatementKind::Return(Some(returned)) = &returned_statement.kind else {
            return None;
        };
        let parameter_matches = matches!(&argument.kind, ExpressionKind::Name(parameter)
            if parameter == &definition.parameters[0].text);
        let returned_matches = matches!(&returned.kind, ExpressionKind::Member(receiver, member)
            if member != "__dict__"
                && matches!(&receiver.kind, ExpressionKind::Name(name) if name == &module.text));
        let loader_value = self.identity(body_scope, loader, assignment.at, depth + 1);
        if !loader_keywords.is_empty()
            || !parameter_matches
            || !returned_matches
            || !matches!(loader_value, Value::Provider(provider) if provider == "importlib.import_module")
        {
            return None;
        }
        let value = self.identity(body_scope, returned, returned_statement.at, depth + 1);
        match &value {
            Value::Callable(_) => Some(value),
            Value::Alternatives(values)
                if !values.is_empty()
                    && values
                        .iter()
                        .all(|value| matches!(value, Value::Callable(_))) =>
            {
                Some(value)
            }
            _ => None,
        }
    }

    pub(super) fn passive_importlib_lookup(
        &mut self,
        loader: &Expression,
        call: CallArguments<'_>,
        depth: usize,
    ) -> Option<ScopeId> {
        let [name] = call.positional else {
            return None;
        };
        if !self.full_phase03_sources
            || !call.keywords.is_empty()
            || depth >= MAX_BINDING_CHAIN
            || self
                .module_member_write("importlib", "import_module", (call.scope, call.before))
                .is_some()
            || !matches!(self.identity_with_dormant_declarations(call.scope, loader, call.before, depth + 1),
                Value::Provider(provider) if provider == "importlib.import_module")
        {
            return None;
        }
        let name = match self.identity(call.scope, name, call.before, depth + 1) {
            Value::Text(name) => name,
            _ => self.passive_parameter_text(call.scope, name, call.before, call.at)?,
        };
        let Some(project) = self.discovery else {
            return None;
        };
        let Some(&module) = self.modules.get(name.as_str()) else {
            return None;
        };
        let path = self.files[module].path.as_str();
        let source_is_unambiguous = if let Some((package, child)) = name.rsplit_once('.') {
            project.package_source_unambiguous(package, child, Some(path))
                && package_initializers_are_empty(self, package)
        } else {
            skarmory_python::simple_name(&name) && project.root_flat_module_unambiguous(path, &name)
        };
        let access = (call.scope, call.before);
        if self.scopes[call.scope].file == module
            || name
                .split('.')
                .any(|component| !skarmory_python::simple_name(component))
            || super::super::wildcards::cpython_initial_module(&name)
            || !project.top_level_module_absent("importlib")
            || !source_is_unambiguous
            || self.imported_module_write("importlib", access).is_some()
            || self.imported_module_write(&name, access).is_some()
            // Source can modify import search order or the module cache via
            // a container operation outside the member-write index.
            || self.symbols.iter().any(|symbol| {
                matches!(symbol.binding, Binding::Import(import)
                    if import.level == 0 && import.module == "sys")
            })
        {
            return None;
        }
        let passive = self.scopes[module].body.iter().all(|statement| {
            text_statement(statement)
                || matches!(&statement.kind, StatementKind::Define(definition)
                if !definition.name.text.starts_with("__")
                    && closures::passive_definition(definition))
        });
        passive.then_some(module)
    }

    fn passive_parameter_text(
        &mut self,
        scope: ScopeId,
        expression: &Expression,
        before: Location,
        at: Location,
    ) -> Option<String> {
        let Some(parameter) = self.parameter_binding(scope, expression, before) else {
            return None;
        };
        let symbol_scope = self.symbols[parameter].scope;
        let name = self.symbols[parameter].name.text.clone();
        let Some(owner) = self.scopes[symbol_scope].owner else {
            return None;
        };
        let Some(Value::Text(default)) = self.namespace_parameter_default(parameter) else {
            return None;
        };
        // Function bodies can be visited before their callers. Use a literal
        // default as a tentative loader target, then validate it against the
        // complete caller set once reachability is known. An explicit dynamic
        // caller still makes the scope incomplete in that final check.
        if self.direct_arguments.get(&owner).is_some_and(|calls| {
            calls.iter().any(|call| {
                !call.arguments_bound
                    || call.values.get(&name).is_some_and(
                        |value| !matches!(value, Value::Text(value) if value == &default),
                    )
            })
        }) {
            return None;
        }
        self.passive_parameter_calls.push(PassiveParameterCall {
            owner,
            parameter: name,
            expected: default.clone(),
            scope,
            at,
        });
        Some(default)
    }

    pub(super) fn passive_importlib_member(
        &mut self,
        getter: &Expression,
        call: CallArguments<'_>,
        depth: usize,
    ) -> Option<Value> {
        let [receiver, name] = call.positional else {
            return None;
        };
        if !call.keywords.is_empty()
            || depth >= MAX_BINDING_CHAIN
            || self
                .module_member_write("builtins", "getattr", (call.scope, call.before))
                .is_some()
            || !matches!(self.identity_with_dormant_declarations(call.scope, getter, call.before, depth + 1),
                Value::Provider(provider) if provider == "builtins.getattr")
        {
            return None;
        }
        let (loader, args) = positional_call(receiver)?;
        let module = self.passive_importlib_lookup(
            loader,
            CallArguments {
                positional: args,
                ..call
            },
            depth + 1,
        )?;
        let Value::Text(name) = self.identity(call.scope, name, call.before, depth + 1) else {
            return None;
        };
        if name.starts_with("__") {
            return None;
        }
        let Value::Callable(invocation) = self.member(
            Value::Module(module),
            &name,
            (call.scope, call.before),
            depth + 1,
        ) else {
            return None;
        };
        if self.symbols[invocation.target].scope != module {
            return None;
        }
        Some(Value::Callable(Invocation {
            reflected: true,
            ..invocation
        }))
    }

    pub(super) fn terminal_literal_module_lookup(
        &mut self,
        scope: ScopeId,
        statement: &Statement,
    ) -> bool {
        if !self.full_phase03_sources || !self.grep_verify {
            return false;
        }
        let body = self.scopes[scope].body;
        let [import, define, call] = without_docstring(body) else {
            return false;
        };
        let StatementKind::Define(definition) = &define.kind else {
            return false;
        };
        let StatementKind::Evaluate(call_expression) = &call.kind else {
            return false;
        };
        let Some((callee, [argument])) = positional_call(call_expression) else {
            return false;
        };
        if !std::ptr::eq(call, statement)
            || !plain_import(import, &["importlib"])
            || !matches!(&callee.kind, ExpressionKind::Name(name) if name == &definition.name.text)
            || !field_dispatch::plain_method(definition, 1)
            || !definition.annotations.is_empty()
        {
            return false;
        }
        let Some(lookup) = Lookup::parse(definition) else {
            return false;
        };
        if !missing_literal_key(argument, lookup.key) {
            return false;
        }
        let Some((target, parents)) = self.passive_lookup_target(scope, lookup.module) else {
            return false;
        };
        let owner = self.by_location[&(scope, definition.name.at.line, definition.name.at.column)];
        let Binding::Definition(_, body_scope) = self.symbols[owner].binding else {
            return false;
        };
        let provider = |value, expected| matches!(value, Value::Provider(name) if name == expected);
        if !provider(
            self.probe_identity(body_scope, lookup.loader, lookup.assignment),
            "importlib.import_module",
        ) || !provider(
            self.probe_identity(body_scope, lookup.getter, lookup.returned),
            "builtins.getattr",
        ) {
            return false;
        }
        // These descriptors take precedence over an identically named import
        // in the module namespace.
        if matches!(lookup.member, "__class__" | "__dict__") {
            return false;
        }
        let Some(member) = self.local(target, lookup.member, END) else {
            return false;
        };
        if !matches!(self.symbols[member].binding, Binding::Import(import) if import.module == "math")
        {
            return false;
        }

        // All initializers and both operands up to the KeyError are known.
        // Record the ordinary invocation and the declaration reads that ran.
        self.walk(scope, call_expression, statement.at);
        self.walk(body_scope, lookup.loader, lookup.assignment);
        self.read.insert(member);
        for name in [lookup.local, &definition.parameters[0]] {
            self.read
                .insert(self.by_location[&(body_scope, name.at.line, name.at.column)]);
        }
        self.scopes[body_scope].imports.extend(parents);
        self.scopes[body_scope].imports.push(target);
        self.terminal_module_lookup_bodies.insert(body_scope);
        true
    }

    fn passive_lookup_target(
        &self,
        caller: ScopeId,
        name: &str,
    ) -> Option<(ScopeId, Vec<ScopeId>)> {
        let project = self.discovery?;
        let (package, module) = name.rsplit_once('.')?;
        let root = package.split('.').next()?;
        let target = *self.modules.get(name)?;
        if target == caller
            || super::super::wildcards::cpython_initial_module(root)
            || !project
                .root_flat_module_unambiguous(&self.files[caller].path, &self.files[caller].module)
            || !project.package_source_unambiguous(package, module, Some(&self.files[target].path))
            || ["importlib", "math", "os"]
                .iter()
                .any(|provider| !project.top_level_module_absent(provider))
        {
            return None;
        }
        let parents: Vec<_> = name
            .match_indices('.')
            .map(|(end, _)| self.lazy_import_parent(name, end))
            .collect::<Option<_>>()?;
        if !self.scopes[target]
            .body
            .iter()
            .all(|statement| text_statement(statement) || plain_import(statement, &["math", "os"]))
            || self.files.iter().enumerate().any(|(file, source)| {
                file != caller && file != target && !source.facts.body.iter().all(text_statement)
            })
        {
            // No other selected module can call or change the wrapper, import
            // the target partially, or observe the imported module's namespace.
            return None;
        }
        Some((target, parents))
    }
}

fn package_initializers_are_empty(graph: &Graph<'_>, package: &str) -> bool {
    let mut prefix = String::new();
    package.split('.').all(|component| {
        if !prefix.is_empty() {
            prefix.push('.');
        }
        prefix.push_str(component);
        graph
            .modules
            .get(prefix.as_str())
            .is_some_and(|&file| graph.scopes[file].body.is_empty())
    })
}

struct Lookup<'a> {
    assignment: Location,
    returned: Location,
    local: &'a Name,
    loader: &'a Expression,
    module: &'a str,
    getter: &'a Expression,
    member: &'a str,
    key: &'a str,
}

impl<'a> Lookup<'a> {
    fn parse(definition: &'a Definition) -> Option<Self> {
        let [assignment, returned] = body_without_docstring(definition) else {
            return None;
        };
        let StatementKind::Assign {
            names,
            value: Some(value),
            annotation: None,
        } = &assignment.kind
        else {
            return None;
        };
        let [local] = names.as_slice() else {
            return None;
        };
        let (loader, [module]) = positional_call(value)? else {
            return None;
        };
        let ExpressionKind::Text(module) = &module.kind else {
            return None;
        };
        let StatementKind::Return(Some(expression)) = &returned.kind else {
            return None;
        };
        let ExpressionKind::Sequence { items, list: false } = &expression.kind else {
            return None;
        };
        let [operation, lookup] = items.as_slice() else {
            return None;
        };
        let (operation, [operand]) = positional_call(operation)? else {
            return None;
        };
        let ExpressionKind::Member(receiver, operation) = &operation.kind else {
            return None;
        };
        // A nonnegative i64 converts to a finite double and cannot run
        // user-defined conversion code or fail sqrt's domain check.
        if operation != "sqrt" || !matches!(operand.kind, ExpressionKind::Scalar(Some(n)) if n >= 0)
        {
            return None;
        }
        let (getter, [object, member]) = positional_call(receiver)? else {
            return None;
        };
        let ExpressionKind::Text(member) = &member.kind else {
            return None;
        };
        let ExpressionKind::Subscript {
            value: mapping,
            index,
        } = &lookup.kind
        else {
            return None;
        };
        let ExpressionKind::Text(key) = &index.kind else {
            return None;
        };
        let parameter = &definition.parameters[0].text;
        if &local.text == parameter
            || !matches!(&object.kind, ExpressionKind::Name(name) if name == &local.text)
            || !matches!(&mapping.kind, ExpressionKind::Name(name) if name == parameter)
        {
            return None;
        }
        Some(Self {
            assignment: assignment.at,
            returned: returned.at,
            local,
            loader,
            module,
            getter,
            member,
            key,
        })
    }
}

fn positional_call(expression: &Expression) -> Option<(&Expression, &[Expression])> {
    match &expression.kind {
        ExpressionKind::Call {
            function,
            arguments,
            keywords,
        } if keywords.is_empty() => Some((function, arguments)),
        _ => None,
    }
}

fn missing_literal_key(argument: &Expression, name: &str) -> bool {
    let ExpressionKind::Dictionary(items) = &argument.kind else {
        return false;
    };
    let (pairs, remainder) = items.as_chunks::<2>();
    remainder.is_empty()
        && pairs.iter().all(|[key, value]| {
            matches!(&key.kind, ExpressionKind::Text(key) if key != name)
                && closures::inert_default(value)
        })
}

fn plain_import(statement: &Statement, modules: &[&str]) -> bool {
    matches!(&statement.kind, StatementKind::Import(import)
        if import.level == 0 && import.member.is_none() && modules.contains(&import.module.as_str()))
}

fn text_statement(statement: &Statement) -> bool {
    matches!(
        statement.kind,
        StatementKind::Evaluate(Expression {
            kind: ExpressionKind::Text(_),
            ..
        })
    )
}

fn without_docstring(body: &[Statement]) -> &[Statement] {
    match body {
        [first, remainder @ ..] if text_statement(first) => remainder,
        _ => body,
    }
}
