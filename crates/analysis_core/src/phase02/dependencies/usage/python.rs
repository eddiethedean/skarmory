use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use skarmory_python::Location;
use skarmory_python::phase02::{
    DefinitionKind, Expression, ExpressionKind as Expr, Statement, StatementKind as Stmt,
};

use super::{Usage, file_name, module_reference};
use crate::phase02::AnalyzedFile;
use crate::phase02::dependencies::{Reason, is_module};

pub(super) fn collect(
    usage: &mut Usage,
    root: &Path,
    files: &[&AnalyzedFile],
    locals: &BTreeSet<&str>,
) {
    let fixtures: Vec<_> = files
        .iter()
        .filter(|file| Path::new(&file.path).ends_with("conftest.py"))
        .map(|file| {
            (
                Path::new(&file.path).parent().unwrap_or(Path::new("")),
                local_fixtures(&file.facts.body),
            )
        })
        .collect();
    for file in files {
        let path = root.join(&file.path);
        let local = Path::new(&file.path);
        let mut supplied = local_fixtures(&file.facts.body);
        for (parent, names) in &fixtures {
            if local.starts_with(parent) {
                supplied.extend(names);
            }
        }
        Python {
            usage,
            path: &path,
            supplied,
            locals,
            iteration_origin: None,
        }
        .suite(
            &file.facts.body,
            &BTreeMap::from([("__import__", Some("__import__".into()))]),
        );
    }
}

struct Python<'a> {
    usage: &'a mut Usage,
    path: &'a Path,
    supplied: BTreeSet<&'a str>,
    locals: &'a BTreeSet<&'a str>,
    iteration_origin: Option<(Location, String)>,
}

type Bindings<'a> = BTreeMap<&'a str, Option<String>>;

fn body_always_raises_import_error(body: &[Statement]) -> bool {
    body.last().is_some_and(|statement| {
        matches!(
            &statement.kind,
            Stmt::Raise(Some(Expression {
                kind: Expr::Call {
                    function,
                    arguments,
                    keywords,
                },
                ..
            })) if matches!(&function.kind, Expr::Name(name) if name == "ImportError")
                && arguments.is_empty()
                && keywords.is_empty()
        )
    }) && body[..body.len() - 1]
        .iter()
        .all(|statement| !matches!(statement.kind, Stmt::Return(_) | Stmt::Raise(_)))
}

impl<'a> Python<'a> {
    fn suite(&mut self, body: &'a [Statement], inherited: &Bindings<'a>) -> Bindings<'a> {
        let mut bindings = inherited.clone();
        for statement in body {
            match &statement.kind {
                Stmt::Import(import) => {
                    let qualified = (import.level == 0 && !is_local(self.locals, &import.module))
                        .then(|| {
                            import.member.as_ref().map_or_else(
                                || {
                                    if import.exposes_top_level {
                                        import.local.text.clone()
                                    } else {
                                        import.module.clone()
                                    }
                                },
                                |member| format!("{}.{}", import.module, member),
                            )
                        });
                    if import.level == 0 {
                        let reference = match import.member.as_deref() {
                            Some(member) if member != "*" => format!("{}.{member}", import.module),
                            _ => import.module.clone(),
                        };
                        self.module(statement.at.line, &reference, "python_import");
                    }
                    bindings.insert(&import.local.text, qualified);
                }
                Stmt::ProviderWildcardImport(imports) => {
                    if let Some(import) = imports.first() {
                        self.module(statement.at.line, &import.module, "python_import");
                    }
                    for import in imports {
                        bindings.insert(&import.local.text, None);
                    }
                }
                Stmt::ProjectWildcardImport { module, level, .. } => {
                    if *level == 0 {
                        self.module(statement.at.line, module, "python_import");
                    }
                }
                Stmt::OptionalProjectClassFallback {
                    package, fallback, ..
                } => {
                    self.module(statement.at.line, package, "python_import");
                    bindings = self.suite(fallback, &bindings);
                }
                Stmt::GuardedProjectImport {
                    import,
                    raises_import_error,
                    fallback,
                    otherwise,
                } => {
                    let success = self.suite(std::slice::from_ref(import.as_ref()), &bindings);
                    if *raises_import_error {
                        bindings = self.suite(fallback, &merge_bindings(success, bindings));
                    } else {
                        let success = self.suite(otherwise, &success);
                        let fallback = self.suite(fallback, &bindings);
                        bindings = merge_bindings(success, fallback);
                    }
                }
                Stmt::TryImportError {
                    body,
                    handler,
                    otherwise,
                    body_may_raise,
                    optional_matcher,
                } => {
                    let entry = bindings.clone();
                    let body_after = self.suite(body, &entry);
                    if body_always_raises_import_error(body) {
                        // The body still executes, so keep dependency evidence
                        // from its imports, but only the handler's bindings
                        // can reach the following statements.
                        bindings = self.suite(handler, &entry);
                    } else if *body_may_raise {
                        let success = self.suite(otherwise, &body_after);
                        let failure_start = merge_bindings(entry, body_after);
                        if let Some(matcher) = optional_matcher {
                            self.expression(matcher, &failure_start);
                        }
                        let failure = self.suite(handler, &failure_start);
                        bindings = merge_bindings(success, failure);
                    } else {
                        bindings = self.suite(otherwise, &body_after);
                    }
                }
                Stmt::GuardedEventLoopRun { run, handler } => {
                    self.expression(run, &bindings);
                    self.expression(handler, &bindings);
                }
                Stmt::Assign {
                    names,
                    value,
                    annotation,
                } => {
                    if let Some(annotation) = annotation {
                        self.expression(annotation, &bindings);
                    }
                    if let Some(value) = value {
                        self.expression(value, &bindings);
                        if names
                            .iter()
                            .any(|name| python_configuration(self.path, &name.text))
                        {
                            self.configuration(value, &bindings);
                        }
                    }
                    let origin = value.as_ref().and_then(|value| qualified(value, &bindings));
                    for name in names {
                        bindings.insert(&name.text, origin.clone());
                    }
                }
                Stmt::AssignUnpack { names, value }
                | Stmt::GuardedLazyUnpack { names, value, .. } => {
                    self.expression(value, &bindings);
                    if let Expr::Sequence { items, .. } = &value.kind
                        && items.len() == names.len()
                    {
                        let origins: Vec<_> = items
                            .iter()
                            .map(|item| qualified(item, &bindings))
                            .collect();
                        for (name, item) in names.iter().zip(items) {
                            if python_configuration(self.path, &name.text) {
                                self.configuration(item, &bindings);
                            }
                        }
                        for (name, origin) in names.iter().zip(origins) {
                            bindings.insert(&name.text, origin);
                        }
                    } else {
                        for name in names {
                            bindings.insert(&name.text, None);
                        }
                        self.usage.reasons.push(Reason::new(
                            "unresolved_dependency_configuration",
                            self.path,
                            Some(statement.at.line),
                            "assignment unpacking may change dependency resolution",
                        ));
                    }
                }
                Stmt::DeleteName(name) => {
                    bindings.insert(&name.text, None);
                }
                Stmt::ForwardSuperInit {
                    super_name,
                    positional,
                    keywords,
                } => {
                    self.expression(super_name, &bindings);
                    self.expression(positional, &bindings);
                    self.expression(keywords, &bindings);
                }
                Stmt::SetGlobalName { value, .. } | Stmt::SetClassGlobal { value, .. } => {
                    self.expression(value, &bindings);
                }
                Stmt::SetNonlocalName { value, .. } => {
                    self.expression(value, &bindings);
                    self.usage.reasons.push(Reason::new(
                        "unresolved_dependency_configuration",
                        self.path,
                        Some(statement.at.line),
                        "a local callback can rebind a dependency configuration alias",
                    ));
                }
                Stmt::DjangoSettingsGlobalCall(value) => {
                    self.expression(value, &bindings);
                    self.usage.reasons.push(Reason::new(
                        "unresolved_dependency_configuration",
                        self.path,
                        Some(statement.at.line),
                        "a call can change Django dependency configuration",
                    ));
                }
                Stmt::LiteralReceiverLoop {
                    target,
                    values,
                    call,
                } => {
                    // Every iterable element is evaluated before the loop
                    // starts, including aliases of the previous target.
                    let mut origins = Vec::with_capacity(values.len());
                    for value in values {
                        self.expression(value, &bindings);
                        origins.push(qualified(value, &bindings));
                    }
                    for origin in origins {
                        self.iteration_origin = origin.map(|origin| (target.at, origin));
                        self.expression(call, &bindings);
                    }
                    // The nonempty literal loop leaves its last receiver bound.
                    let last = self.iteration_origin.take().map(|(_, origin)| origin);
                    bindings.insert(&target.text, last);
                }
                Stmt::CallbackRegistryLoop {
                    target,
                    registry,
                    call,
                } => {
                    self.expression(registry, &bindings);
                    bindings.insert(&target.text, None);
                    self.expression(call, &bindings);
                }
                Stmt::RegistryBreak | Stmt::RegistryContinue => {}
                Stmt::AugmentRegistryAttribute { receiver, .. } => {
                    self.expression(receiver, &bindings)
                }
                Stmt::RegistryLoop {
                    targets,
                    sequence,
                    body,
                } => {
                    self.expression(sequence, &bindings);
                    for target in targets {
                        bindings.insert(&target.text, None);
                    }
                    self.suite(body, &bindings);
                }
                Stmt::ModuleSubclassLoop {
                    target,
                    module,
                    class_test,
                    subclass_test,
                    base,
                    result,
                } => {
                    self.expression(module, &bindings);
                    bindings.insert(&target.text, None);
                    for value in [class_test, subclass_test, base, result] {
                        self.expression(value, &bindings);
                    }
                }
                Stmt::ModuleSubclassYield {
                    targets,
                    module,
                    base,
                    builtins,
                } => {
                    self.expression(module, &bindings);
                    for target in targets {
                        bindings.insert(&target.text, None);
                    }
                    for value in builtins.iter().chain([base]) {
                        self.expression(value, &bindings);
                    }
                }
                Stmt::DirectorySuffixYield {
                    target,
                    receiver,
                    directory,
                    prefix,
                    ..
                } => {
                    for value in [receiver, directory, prefix] {
                        self.expression(value, &bindings);
                    }
                    bindings.insert(&target.text, None);
                }
                Stmt::LiteralRouteLoop {
                    path, registration, ..
                } => {
                    bindings.insert(&path.text, None);
                    self.expression(registration, &bindings);
                }
                Stmt::Define(definition) => {
                    for expression in definition.decorators.iter().chain(&definition.defaults) {
                        self.expression(expression, &bindings);
                    }
                    let scoped_bindings;
                    let type_scope = if definition.type_parameters.is_empty() {
                        &bindings
                    } else {
                        scoped_bindings = bindings
                            .iter()
                            .map(|(&key, value)| (key, value.clone()))
                            .chain(
                                definition
                                    .type_parameters
                                    .iter()
                                    .map(|p| (p.name.text.as_str(), None)),
                            )
                            .collect();
                        &scoped_bindings
                    };
                    for expression in definition.annotations.iter().chain(&definition.bases) {
                        self.expression(expression, type_scope);
                    }
                    if let (Some(target), [value]) =
                        (&definition.default_binding, definition.defaults.as_slice())
                    {
                        let origin = qualified(value, &bindings);
                        bindings.insert(&target.text, origin);
                    }
                    if is_test_file(self.path)
                        && definition.name.text.starts_with("test_")
                        && definition.kind != DefinitionKind::Class
                    {
                        for parameter in &definition.parameters {
                            self.fixture(&parameter.text, parameter.at.line);
                        }
                    }
                    bindings.insert(&definition.name.text, None);
                }
                Stmt::TypeAlias { name, .. } => {
                    bindings.insert(&name.text, None);
                }
                Stmt::If {
                    test,
                    body,
                    otherwise,
                } => {
                    self.expression(test, &bindings);
                    let then_bindings = self.suite(body, &bindings);
                    let else_bindings = self.suite(otherwise, &bindings);
                    bindings = merge_bindings(then_bindings, else_bindings);
                }
                Stmt::While {
                    test,
                    body,
                    otherwise,
                } => {
                    self.expression(test, &bindings);
                    let iterated = self.suite(body, &bindings);
                    let exit_bindings = merge_bindings(bindings, iterated);
                    self.expression(test, &exit_bindings);
                    let normal_exit = self.suite(otherwise, &exit_bindings);
                    bindings = merge_bindings(exit_bindings, normal_exit);
                }
                Stmt::With { items, body } => {
                    let mut inside = bindings.clone();
                    for (value, name) in items {
                        self.expression(value, &inside);
                        if let Some(name) = name {
                            inside.insert(&name.text, None);
                            bindings.insert(&name.text, None);
                        }
                    }
                    let after = self.suite(body, &inside);
                    bindings = merge_bindings(after, bindings);
                }
                Stmt::Return(value) | Stmt::Raise(value) => {
                    if let Some(value) = value {
                        self.expression(value, &bindings);
                    }
                }
                Stmt::AssignDjangoSettings { environment, value } => {
                    self.expression(value, &bindings);
                    self.expression(environment, &bindings);
                    if qualified(environment, &bindings).as_deref() == Some("os.environ")
                        && let Expr::Text(module) = &value.kind
                        && is_module(module)
                    {
                        self.module(value.at.line, module, "python_configuration");
                    } else {
                        self.usage.reasons.push(Reason::new(
                            "unresolved_dependency_configuration",
                            self.path,
                            Some(statement.at.line),
                            "Django settings assignment could not be resolved",
                        ));
                    }
                }
                Stmt::EditDjangoBackendList { receiver, edit } => {
                    self.expression(receiver, &bindings);
                    if let Some(value) = edit.value() {
                        self.expression(value, &bindings);
                    }
                    self.usage.reasons.push(Reason::new(
                        "unresolved_dependency_configuration",
                        self.path,
                        Some(statement.at.line),
                        "Django backend list mutation can change selected dependencies",
                    ));
                }
                Stmt::WriteAttribute {
                    receiver, value, ..
                }
                | Stmt::WriteModuleEntry {
                    mapping: receiver,
                    value,
                    ..
                }
                | Stmt::WriteCeleryConfigEntry {
                    mapping: receiver,
                    value,
                    ..
                }
                | Stmt::WriteDictionaryEntry {
                    mapping: receiver,
                    value,
                    ..
                } => {
                    self.expression(receiver, &bindings);
                    if let Stmt::WriteCeleryConfigEntry { key, .. }
                    | Stmt::WriteDictionaryEntry { key, .. } = &statement.kind
                    {
                        self.expression(key, &bindings);
                    }
                    if let Some(value) = value {
                        self.expression(value, &bindings);
                    }
                    self.usage.reasons.push(Reason::new(
                        "unresolved_dependency_configuration",
                        self.path,
                        Some(statement.at.line),
                        "mutable Python attributes may change dependency resolution",
                    ));
                }
                Stmt::Assert(value)
                | Stmt::Evaluate(value)
                | Stmt::DiscardedComprehension(value) => {
                    self.expression(value, &bindings);
                }
                Stmt::DeferredRecordMutationLoop {
                    names,
                    receiver,
                    mapping,
                    setter,
                } => {
                    for operand in [receiver, mapping, setter] {
                        self.expression(operand, &bindings);
                    }
                    for name in names {
                        bindings.insert(name.text.as_str(), None);
                    }
                    self.usage.reasons.push(Reason::new(
                        "unresolved_dependency_configuration",
                        self.path,
                        Some(statement.at.line),
                        "a record mutation loop can change dependency resolution",
                    ));
                }
            }
        }
        for statement in body {
            if let Stmt::Define(definition) = &statement.kind {
                let mut inner = bindings.clone();
                for parameter in &definition.type_parameters {
                    inner.insert(&parameter.name.text, None);
                }
                for parameter in &definition.parameters {
                    inner.insert(&parameter.text, None);
                }
                shadow(&definition.body, &mut inner);
                self.suite(&definition.body, &inner);
            }
        }
        bindings
    }

    fn fixture(&mut self, name: &str, line: usize) {
        if self.supplied.contains(name) {
            return;
        }
        let distribution = match name {
            "cli_runner" | "isolated_cli_runner" => "pytest-click",
            "subtests" => "pytest-subtests",
            _ => return,
        };
        self.usage
            .plugin(self.path, line, distribution, "pytest_fixture");
    }

    fn configuration(&mut self, value: &Expression, bindings: &Bindings<'_>) {
        match &value.kind {
            Expr::Text(text) => self.module(value.at.line, text, "python_configuration"),
            Expr::Sequence { items: values, .. } => {
                for value in values {
                    self.configuration(value, bindings);
                }
            }
            Expr::Dictionary(values) => {
                for [_, value] in values.as_chunks::<2>().0 {
                    self.configuration(value, bindings);
                }
            }
            Expr::Bool(_) | Expr::Scalar(_) | Expr::IdentityDecoratorLambda => {}
            _ if qualified(value, bindings).is_some_and(|name| name.starts_with("os.environ"))
                && !self.locals.contains("os") => {}
            _ => self.usage.reasons.push(Reason::new(
                "unresolved_dependency_configuration",
                self.path,
                Some(value.at.line),
                "module references in configuration are dynamic",
            )),
        }
    }

    fn module(&mut self, line: usize, name: &str, kind: &'static str) {
        if !module_reference(name).is_some_and(|name| is_local(self.locals, name)) {
            self.usage.module(self.path, line, name, kind);
        }
    }

    fn expression(&mut self, expression: &Expression, bindings: &Bindings<'_>) {
        match &expression.kind {
            Expr::Call {
                function,
                arguments,
                keywords,
            } => {
                let origin = self.expression_origin(function, bindings);
                let origin = origin.as_deref().unwrap_or_default();
                if is_import_call(origin) {
                    let target = arguments.first().or_else(|| {
                        keywords
                            .iter()
                            .find(|(name, _)| {
                                matches!(
                                    name.as_str(),
                                    "name" | "module_name" | "dotted_path" | "import_name"
                                )
                            })
                            .map(|(_, value)| value)
                    });
                    let reference = target.and_then(|value| match &value.kind {
                        Expr::Text(name) if origin == "importlib.import_module" => {
                            let package = arguments.get(1).or_else(|| {
                                keywords
                                    .iter()
                                    .find(|(key, _)| key == "package")
                                    .map(|(_, value)| value)
                            });
                            import_module_reference(name, package)
                        }
                        Expr::Text(name) => Some(Cow::Borrowed(name.as_str())),
                        _ => None,
                    });
                    if let Some(reference) = reference {
                        self.module(expression.at.line, &reference, "literal_dynamic_import");
                    } else {
                        self.usage.reasons.push(Reason::new(
                            "unresolved_dynamic_import",
                            self.path,
                            Some(expression.at.line),
                            "a dynamic import target could not be resolved",
                        ));
                    }
                }
                if origin == "pkg_resources.load_entry_point" {
                    if let Some(Expr::Text(spec)) = arguments.first().map(|value| &value.kind)
                        && let Ok(requirement) = spec.parse::<pep508_rs::Requirement>()
                    {
                        self.usage.plugin(
                            self.path,
                            expression.at.line,
                            requirement.name.as_ref(),
                            "literal_entry_point",
                        );
                    } else {
                        self.usage.reasons.push(Reason::new(
                            "unresolved_dynamic_import",
                            self.path,
                            Some(expression.at.line),
                            "a dynamic package entry-point target could not be resolved",
                        ));
                    }
                }
                if origin == "importlib.util.find_spec"
                    && let Some(Expr::Text(name)) = arguments.first().map(|value| &value.kind)
                {
                    self.module(expression.at.line, name, "module_probe");
                }
                if origin == "pytest.mark.usefixtures" {
                    for argument in arguments {
                        if let Expr::Text(name) = &argument.kind
                            && is_test_file(self.path)
                        {
                            self.fixture(name, argument.at.line);
                        }
                    }
                }
                self.expression(function, bindings);
                for argument in arguments
                    .iter()
                    .chain(keywords.iter().map(|(_, expression)| expression))
                {
                    self.expression(argument, bindings);
                }
            }
            Expr::KeywordMappingCall {
                function,
                arguments,
                mapping,
            } => {
                self.expression(function, bindings);
                for argument in arguments {
                    self.expression(argument, bindings);
                }
                self.expression(mapping, bindings);
                self.usage.reasons.push(Reason::new(
                    "unresolved_dependency_configuration",
                    self.path,
                    Some(expression.at.line),
                    "expanded keyword dependency bindings are outside the bounded model",
                ));
            }
            Expr::RepeatedKeywordCall {
                function,
                arguments,
            } => {
                self.expression(function, bindings);
                for argument in arguments {
                    self.expression(argument, bindings);
                }
                self.usage.reasons.push(Reason::new(
                    "unresolved_dependency_configuration",
                    self.path,
                    Some(expression.at.line),
                    "expanded keyword dependency bindings are outside the bounded model",
                ));
            }
            Expr::Member(value, _) => {
                let origin = self.expression_origin(expression, bindings);
                let plugin = match origin.as_deref() {
                    Some("pytest.mark.timeout") => Some("pytest-timeout"),
                    Some("pytest.mark.flaky") => Some("pytest-rerunfailures"),
                    _ => None,
                };
                if let Some(plugin) = plugin {
                    self.usage
                        .plugin(self.path, expression.at.line, plugin, "pytest_marker");
                }
                self.expression(value, bindings);
            }
            Expr::Not(value) | Expr::Await(value) | Expr::IntegerHexFormat { value, .. } => {
                self.expression(value, bindings);
            }
            Expr::DeferredLambda(value) => {
                self.expression(value, bindings);
                self.usage.reasons.push(Reason::new(
                    "unresolved_dependency_configuration",
                    self.path,
                    Some(expression.at.line),
                    "deferred callable dependency bindings are outside the bounded model",
                ));
            }
            Expr::DeferredCallbackLambda | Expr::RegistryDeferredLambda => {
                self.usage.reasons.push(Reason::new(
                    "unresolved_dependency_configuration",
                    self.path,
                    Some(expression.at.line),
                    "deferred callable dependency bindings are outside the bounded model",
                ))
            }
            Expr::Sequence { items: values, .. }
            | Expr::Dictionary(values)
            | Expr::FormattedString(values)
            | Expr::Boolean { values, .. }
            | Expr::Addition(values)
            | Expr::Divide(values)
            | Expr::RegistryProduct(values)
            | Expr::Operands(values) => {
                for item in values {
                    self.expression(item, bindings);
                }
            }
            Expr::Subscript { value, index }
            | Expr::Membership {
                element: value,
                container: index,
                ..
            }
            | Expr::Compare {
                left: value,
                right: index,
                ..
            }
            | Expr::OrderingComparison {
                left: value,
                right: index,
                ..
            }
            | Expr::AugmentedAssignment {
                left: value,
                right: index,
                ..
            } => {
                self.expression(value, bindings);
                self.expression(index, bindings);
            }
            Expr::ComparisonChain { first, rest } => {
                self.expression(first, bindings);
                for (_, operand) in rest {
                    self.expression(operand, bindings);
                }
            }
            Expr::Conditional {
                test,
                body,
                otherwise,
            } => {
                for value in [test, body, otherwise] {
                    self.expression(value, bindings);
                }
            }
            Expr::Comprehension {
                iterators,
                elements,
                ..
            } => {
                for iterator in iterators {
                    self.expression(&iterator.iterable, bindings);
                    for filter in &iterator.filters {
                        self.expression(filter, bindings);
                    }
                }
                for element in elements {
                    self.expression(element, bindings);
                }
                self.usage.reasons.push(Reason::new(
                    "unresolved_dependency_configuration",
                    self.path,
                    Some(expression.at.line),
                    "comprehension-local dependency bindings are outside the bounded model",
                ));
            }
            _ => {}
        }
    }

    fn expression_origin(
        &self,
        expression: &Expression,
        bindings: &Bindings<'_>,
    ) -> Option<String> {
        if let Expr::Member(value, member) = &expression.kind
            && let Expr::IterationVariable(at) = value.kind
            && let Some((target, origin)) = &self.iteration_origin
            && (at.line, at.column) == (target.line, target.column)
        {
            return Some(format!("{origin}.{member}"));
        }
        qualified(expression, bindings)
    }
}

fn import_module_reference<'a>(
    name: &'a str,
    package: Option<&'a Expression>,
) -> Option<Cow<'a, str>> {
    let member = name.trim_start_matches('.');
    let level = name.len() - member.len();
    if level == 0 {
        return is_module(name).then_some(Cow::Borrowed(name));
    }
    let Expr::Text(package) = &package?.kind else {
        return None;
    };
    if !is_module(package) {
        return None;
    }
    let mut parent = package.as_str();
    for _ in 1..level {
        parent = parent.rsplit_once('.')?.0;
    }
    if member.is_empty() {
        Some(Cow::Borrowed(parent))
    } else {
        is_module(member).then(|| Cow::Owned(format!("{parent}.{member}")))
    }
}

fn qualified(expression: &Expression, bindings: &Bindings<'_>) -> Option<String> {
    match &expression.kind {
        Expr::Name(name) => bindings
            .get(name.as_str())
            .cloned()
            .unwrap_or_else(|| (name == "__import__").then(|| name.clone())),
        Expr::Member(value, name) => {
            qualified(value, bindings).map(|base| format!("{base}.{name}"))
        }
        _ => None,
    }
}

fn merge_bindings<'a>(mut left: Bindings<'a>, mut right: Bindings<'a>) -> Bindings<'a> {
    for (name, value) in &mut left {
        let other = right.remove(name).unwrap_or_default();
        if *value != other && !value.as_deref().is_some_and(runtime_loader) {
            *value = other.filter(|origin| runtime_loader(origin));
        }
    }
    left.extend(
        right
            .into_iter()
            .map(|(name, value)| (name, value.filter(|origin| runtime_loader(origin)))),
    );
    left
}

fn runtime_loader(origin: &str) -> bool {
    matches!(
        origin,
        "__import__"
            | "builtins"
            | "importlib"
            | "pkg_resources"
            | "django"
            | "django.utils"
            | "django.utils.module_loading"
            | "werkzeug"
            | "werkzeug.utils"
    ) || is_import_call(origin)
        || origin == "pkg_resources.load_entry_point"
}

fn is_import_call(origin: &str) -> bool {
    matches!(
        origin,
        "__import__"
            | "builtins.__import__"
            | "importlib.import_module"
            | "django.utils.module_loading.import_string"
            | "werkzeug.utils.import_string"
    )
}

pub(super) fn is_local(locals: &BTreeSet<&str>, module: &str) -> bool {
    locals.contains(module)
        || module
            .match_indices('.')
            .any(|(split, _)| locals.contains(&module[..split]))
}

fn shadow<'a>(body: &'a [Statement], bindings: &mut Bindings<'a>) {
    for statement in body {
        match &statement.kind {
            Stmt::Assign { names, .. }
            | Stmt::AssignUnpack { names, .. }
            | Stmt::RegistryLoop { targets: names, .. } => {
                for name in names {
                    bindings.insert(&name.text, None);
                }
            }
            Stmt::DeleteName(name) => {
                bindings.insert(&name.text, None);
            }
            Stmt::LiteralReceiverLoop { target, .. }
            | Stmt::ModuleSubclassLoop { target, .. }
            | Stmt::DirectorySuffixYield { target, .. }
            | Stmt::CallbackRegistryLoop { target, .. } => {
                bindings.insert(&target.text, None);
            }
            Stmt::ModuleSubclassYield { targets, .. } => {
                for target in targets {
                    bindings.insert(&target.text, None);
                }
            }
            Stmt::LiteralRouteLoop { path, .. } => {
                bindings.insert(&path.text, None);
            }
            Stmt::Define(definition) => {
                bindings.insert(&definition.name.text, None);
                if let Some(target) = &definition.default_binding {
                    bindings.insert(&target.text, None);
                }
            }
            Stmt::Import(import) => {
                bindings.insert(&import.local.text, None);
            }
            Stmt::TypeAlias { name, .. } => {
                bindings.insert(&name.text, None);
            }
            Stmt::If {
                body, otherwise, ..
            }
            | Stmt::While {
                body, otherwise, ..
            } => {
                shadow(body, bindings);
                shadow(otherwise, bindings);
            }
            Stmt::With { items, body } => {
                for (_, name) in items {
                    if let Some(name) = name {
                        bindings.insert(&name.text, None);
                    }
                }
                shadow(body, bindings);
            }
            _ => {}
        }
    }
}

fn local_fixtures(body: &[Statement]) -> BTreeSet<&str> {
    let mut aliases = Bindings::new();
    let mut names = BTreeSet::new();
    for statement in body {
        match &statement.kind {
            Stmt::Import(import) if import.level == 0 && import.module == "pytest" => {
                aliases.insert(
                    &import.local.text,
                    Some(
                        import
                            .member
                            .as_ref()
                            .map_or_else(|| "pytest".into(), |name| format!("pytest.{name}")),
                    ),
                );
            }
            Stmt::Define(definition) => {
                for decorator in &definition.decorators {
                    let (function, keywords) = if let Expr::Call {
                        function, keywords, ..
                    } = &decorator.kind
                    {
                        (function.as_ref(), keywords.as_slice())
                    } else {
                        (decorator, &[][..])
                    };
                    if qualified(function, &aliases).as_deref() == Some("pytest.fixture") {
                        let name = keywords
                            .iter()
                            .find_map(|(key, value)| match &value.kind {
                                Expr::Text(text) if key == "name" => Some(text.as_str()),
                                _ => None,
                            })
                            .unwrap_or(&definition.name.text);
                        names.insert(name);
                    }
                }
            }
            _ => {}
        }
    }
    names
}

fn python_configuration(path: &Path, name: &str) -> bool {
    matches!(
        name,
        "pytest_plugins"
            | "INSTALLED_APPS"
            | "MIDDLEWARE"
            | "MIDDLEWARE_CLASSES"
            | "CACHES"
            | "STORAGES"
            | "TEMPLATES"
            | "REST_FRAMEWORK"
            | "AUTHENTICATION_BACKENDS"
            | "DATABASES"
            | "ROOT_URLCONF"
            | "WSGI_APPLICATION"
            | "ASGI_APPLICATION"
    ) || name == "extensions" && file_name(path) == "conf.py"
}

fn is_test_file(path: &Path) -> bool {
    let name = file_name(path);
    name.starts_with("test_") || name.ends_with("_test.py")
}
