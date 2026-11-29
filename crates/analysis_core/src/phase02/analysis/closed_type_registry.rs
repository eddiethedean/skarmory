//! Bounded evaluation of closed, source-owned type registries.
//!
//! The model visits source facts and commits reachability only after the
//! complete selected program has been checked. It executes no Python code.

use super::*;
use std::rc::Rc;

const STEPS: usize = 50_000;
const DEPTH: usize = 24;
const ITEMS: usize = 256;
const SCALAR_BYTES: usize = 8_192;
const CALL: &str = "closed_registry_call";
pub(super) const TARGET: &str = "closed_registry_target";
pub(super) const OWNER: &str = "closed_registry_owner";
pub(super) const REFLECTED_MEMBER: &str = "finite_reflective_member";
pub(super) const REFLECTED_CALL: &str = "finite_dispatch_call";

#[cfg(test)]
#[derive(Clone, Copy, serde::Serialize)]
pub(super) struct ExecutionAudit {
    limit: usize,
    complete: bool,
    steps: usize,
    incomplete_reason: Option<&'static str>,
}

#[cfg(test)]
thread_local! {
    static EXECUTION_AUDIT: std::cell::Cell<Option<ExecutionAudit>> = const { std::cell::Cell::new(None) };
}

fn step_limit() -> usize {
    #[cfg(test)]
    if let Some(audit) = EXECUTION_AUDIT.get() {
        return audit.limit;
    }
    STEPS
}

#[cfg(test)]
pub(super) fn audit_execution<T>(
    limit: Option<usize>,
    scan: impl FnOnce() -> T,
) -> (T, ExecutionAudit) {
    let previous = EXECUTION_AUDIT.replace(Some(ExecutionAudit {
        limit: limit.unwrap_or(STEPS),
        complete: false,
        steps: 0,
        incomplete_reason: Some("unsupported_source"),
    }));
    let report = scan();
    (report, EXECUTION_AUDIT.replace(previous).unwrap())
}

#[cfg(test)]
fn record_execution(complete: bool, steps: usize, limit: usize) {
    if let Some(mut audit) = EXECUTION_AUDIT.get() {
        audit.complete = complete;
        audit.steps = steps;
        audit.incomplete_reason = if complete {
            None
        } else if steps > limit {
            Some("step_budget")
        } else {
            Some("unsupported_effect")
        };
        EXECUTION_AUDIT.set(Some(audit));
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Type {
    Bool,
    Int,
    String,
    Bytes,
    Tuple,
    None,
    Object,
    Source(SymbolId),
    Dynamic(usize),
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Key {
    Integer(i64),
    Text(Rc<str>),
    Type(Type),
    Tuple(Rc<[Key]>),
    None,
}

#[derive(Clone)]
enum Datum {
    None,
    Bool(bool),
    Int(i64),
    Text(Rc<str>),
    RegistryText(Rc<str>),
    TextResult,
    Bytes,
    Object,
    UnknownTruth,
    Generator,
    Opaque,
    Identity,
    IdentityFactory,
    EmptyDictionaryFactory,
    BuiltinsModule,
    ImportlibModule,
    SysModule,
    SysModules,
    ModuleName(ScopeId),
    GlobalNamespace(ScopeId),
    Argv,
    InputText,
    Exception,
    ExceptionType,
    Type(Type),
    Module(ScopeId),
    Function(usize, Option<usize>),
    ReflectedFunction(usize, Option<usize>),
    Instance(usize),
    Table(usize),
    TableValues(usize),
    Tuple(Rc<[Datum]>),
    List(Rc<[Datum]>),
    Builtin(Builtin),
    Method(Box<Datum>, String),
}

#[derive(Clone, Copy)]
enum Builtin {
    Print,
    Type,
    Repr,
    Dict,
    Globals,
    Input,
    Getattr,
    Hasattr,
    ImportModule,
}

#[derive(Clone)]
struct Slot {
    value: Datum,
    binding: SymbolId,
}

struct Frame<'a> {
    scope: ScopeId,
    parent: Option<usize>,
    slots: BTreeMap<&'a str, Slot>,
}

struct Function<'a> {
    target: SymbolId,
    body: ScopeId,
    parent: usize,
    definition: &'a Definition,
    defaults: Vec<Datum>,
    passthrough_factory: bool,
}

impl<'a> Function<'a> {
    fn bind_arguments(
        &self,
        arguments: Vec<Datum>,
        keywords: Vec<(&str, Datum)>,
    ) -> Option<impl Iterator<Item = (&'a Name, Datum)> + use<'a>> {
        let definition = self.definition;
        let positional = definition.positional_parameter_count;
        let variadic = definition.has_variadic_positional_parameter;
        let parameters = if self.passthrough_factory {
            &definition.parameters[..1]
        } else {
            definition.parameters.as_slice()
        };
        if arguments.len() > positional && !variadic {
            return None;
        }
        let mut supplied = vec![None; parameters.len()];
        let mut arguments = arguments.into_iter();
        for (slot, value) in supplied[..positional].iter_mut().zip(&mut arguments) {
            *slot = Some(value);
        }
        if variadic && !self.passthrough_factory {
            supplied[positional] = Some(Datum::Tuple(arguments.collect()));
        }
        for (name, value) in keywords {
            let index = parameters
                .iter()
                .enumerate()
                .find_map(|(index, parameter)| {
                    (parameter.text == name && !(variadic && index == positional)).then_some(index)
                });
            let Some(index) = index else {
                if self.passthrough_factory {
                    continue;
                }
                return None;
            };
            if index < definition.positional_only_parameter_count
                || supplied[index].replace(value).is_some()
            {
                return None;
            }
        }
        let mut defaults = self.defaults.iter();
        let first_keyword = positional + usize::from(variadic);
        for (index, slot) in supplied.iter_mut().enumerate() {
            let has_default = if index < positional {
                index >= definition.required_positional_parameter_count
            } else {
                index >= first_keyword
                    && !definition
                        .required_keyword_only_parameters
                        .contains(&(index - first_keyword))
            };
            if has_default {
                let default = defaults.next()?;
                if slot.is_none() {
                    *slot = Some(default.clone());
                }
            }
        }
        if defaults.next().is_some() {
            return None;
        }
        let values = supplied.into_iter().collect::<Option<Vec<_>>>()?;
        Some(parameters.iter().zip(values))
    }
}

struct Class {
    name: Rc<str>,
    base: Type,
    members: BTreeMap<Rc<str>, Datum>,
}

struct Instance {
    class: Type,
    fields: BTreeMap<String, Datum>,
}

#[derive(Clone, Default)]
struct Table {
    entries: BTreeMap<Key, Datum>,
    order: Vec<Key>,
    revision: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ModuleState {
    Fresh,
    Initializing,
    Ready,
    Failed,
}

enum Flow {
    Next,
    Return(Datum),
    Break,
    Continue,
}

#[derive(Default)]
enum InputChoice {
    #[default]
    Discover,
    Present(Option<Rc<str>>),
    Missing,
}

type RegistryEdges = BTreeSet<(ScopeId, SymbolId, &'static str)>;

struct InputDispatchProof {
    read: BTreeSet<SymbolId>,
    all: RegistryEdges,
    certain: RegistryEdges,
    #[cfg(test)]
    remaining: usize,
}

struct Proof<'graph, 'a> {
    graph: &'graph Graph<'a>,
    frames: Vec<Frame<'a>>,
    modules: Vec<ModuleState>,
    package_members: BTreeMap<(ScopeId, String), ScopeId>,
    builtin_overrides: BTreeMap<String, Datum>,
    functions: Vec<Function<'a>>,
    classes: BTreeMap<Type, Class>,
    dynamic_classes: usize,
    instances: Vec<Instance>,
    tables: Vec<Table>,
    steps: usize,
    step_limit: usize,
    depth: usize,
    read: BTreeSet<SymbolId>,
    edges: RegistryEdges,
    selected: bool,
    raised: bool,
    stopped_module: bool,
    allow_shared_mutation: bool,
    unknown_truth: Option<bool>,
    unresolved_name: Option<String>,
    uncertain_branch: bool,
    input_choice: InputChoice,
    input_partition: Option<Vec<Rc<str>>>,
    input_consumed: bool,
    argv_read: bool,
    stdin_read: bool,
    self_module_lookup: Option<ScopeId>,
    absent_module_alias: bool,
}

impl<'a> Graph<'a> {
    pub(super) fn registry_trace_is_leaf_only(
        &self,
        snapshot: &runtime_evidence::Snapshot,
    ) -> bool {
        self.full_phase03_sources && self.files.len() <= 32
            && (1..=32).contains(&snapshot.observations.len())
            && snapshot.observations.iter().all(|observation| {
            if observation.provenance != runtime_evidence::Provenance::Verified {
                return false;
            }
            let mut matches = self.symbols.iter().filter_map(|symbol| {
                let Binding::Definition(definition, body) = symbol.binding else { return None; };
                let file = &self.files[self.scopes[body].file];
                let name = &definition.name;
                (file.path == observation.file && Some(name.text.as_str()) == observation.function.as_deref()
                    && name.at.line == observation.line).then_some(definition)
            });
            matches.next().is_some_and(|definition| {
                definition.kind == DefinitionKind::Function && !definition.is_generator
                    && matches!(body_without_docstring(definition), [Statement { kind: StatementKind::Return(value), .. }]
                        if value.as_ref().is_none_or(|value| matches!(value.kind,
                            ExpressionKind::Text(_) | ExpressionKind::Scalar(Some(_)) | ExpressionKind::Bool(_) | ExpressionKind::None)))
            }) && matches.next().is_none()
        })
    }

    pub(super) fn prove_closed_type_registries(&mut self, leaf_registry_trace: bool) -> bool {
        if !self.full_phase03_sources
            || (!self.terminal_proofs && !leaf_registry_trace)
            || self.files.len() > 32
            || self
                .files
                .iter()
                .any(|file| file.facts.postponed_annotations)
        {
            return false;
        }
        let registry_syntax = self.scopes.iter().any(|scope| {
            scope.body.iter().any(|statement| match &statement.kind {
                StatementKind::WriteDictionaryEntry { .. } => true,
                StatementKind::Import(import) => import.level == 0 && import.module == "importlib",
                StatementKind::Define(definition) => passthrough_factory(definition),
                StatementKind::Assign {
                    value: Some(value), ..
                } => nested_mapping(value),
                _ => false,
            })
        });
        if !registry_syntax
            && !self
                .files
                .iter()
                .any(|file| file.facts.registry_syntax.source_dispatch)
        {
            return false;
        }
        let Some(project) = self.discovery else {
            return false;
        };
        let mut packages = BTreeSet::new();
        if self.files.iter().enumerate().any(|(index, file)| {
            let top = file.module.split('.').next().unwrap_or(&file.module);
            if super::super::wildcards::cpython_initial_module(top) {
                return true;
            }
            if file.is_package {
                return !packages.insert(file.module.as_str())
                    || !self.scopes[index].body.is_empty();
            }
            if let Some((package, module)) = file.module.split_once('.') {
                return !self.modules.get(package).is_some_and(|&parent| {
                    self.files[parent].is_package
                        && project.root_package_source_unambiguous(
                            &self.files[parent].path,
                            &file.path,
                            package,
                            module,
                        )
                });
            }
            !skarmory_python::simple_name(&file.module)
                || file.path != format!("{}.py", file.module)
                || !project.root_flat_module_unambiguous(&file.path, &file.module)
        }) {
            return false;
        }
        if packages.iter().any(|package| {
            !self.files.iter().any(|file| {
                file.module
                    .split_once('.')
                    .is_some_and(|(parent, _)| parent == *package)
            })
        }) {
            return false;
        }
        // Multiple entry modules may be inspected in any order when their
        // initialization can only affect their own namespaces.
        let initializers: Vec<_> = (0..self.files.len())
            .filter(|&file| {
                self.scopes[file]
                    .body
                    .iter()
                    .any(|statement| !passive_initializer(statement))
            })
            .collect();
        if !registry_syntax && initializers.is_empty() {
            return false;
        }
        if initializers.len() > 1 && !packages.is_empty() {
            return false;
        }
        let independent_initializers =
            initializers.len() > 1 && !self.ordered_registry_initializers(&initializers);
        let type_context = self.scopes.iter().enumerate().find_map(|(scope, facts)| {
            facts
                .body
                .iter()
                .find_map(|statement| is_type_lookup(statement).then_some((scope, statement.at)))
        });
        let nested_context = registry_syntax
            .then(|| self.nested_lookup_context())
            .flatten();
        let bounded_nested_loop = nested_context.is_some()
            && self.scopes.iter().any(|scope| {
                scope
                    .body
                    .iter()
                    .any(|statement| matches!(statement.kind, StatementKind::RegistryLoop { .. }))
            });
        if !project.closed_registry_root(&packages) {
            if let Some((scope, at)) = type_context {
                self.registry_abstention(
                    scope,
                    at,
                    "external entrypoint context leaves the type registry open",
                );
            }
            return false;
        }
        let limit = step_limit();
        let mut proof = Proof::new(self, limit, !independent_initializers, None);
        let complete = proof.run();
        #[cfg(test)]
        record_execution(complete, proof.steps, limit);
        if proof.self_module_lookup.is_some() {
            if !complete || proof.stdin_read || proof.argv_read {
                #[cfg(test)]
                record_execution(false, proof.steps, limit);
                return false;
            }
            let mut absent = Proof::new(self, limit - proof.steps, !independent_initializers, None);
            absent.absent_module_alias = true;
            if !absent.run()
                || absent.self_module_lookup != proof.self_module_lookup
                || absent.stdin_read
                || absent.argv_read
                || !project.closed_registry_root(&packages)
            {
                #[cfg(test)]
                record_execution(false, proof.steps + absent.steps, limit);
                return false;
            }
            #[cfg(test)]
            record_execution(true, proof.steps + absent.steps, limit);
            let Proof { read, edges, .. } = proof;
            let Proof {
                read: absent_reads,
                edges: absent_edges,
                ..
            } = absent;
            self.read.extend(read);
            self.read.extend(absent_reads);
            for &(scope, target, kind) in edges.union(&absent_edges) {
                let certain = edges.contains(&(scope, target, kind))
                    && absent_edges.contains(&(scope, target, kind));
                if certain && matches!(kind, CALL | REFLECTED_CALL) {
                    self.direct.insert(target);
                }
                self.edge(
                    scope,
                    target,
                    kind,
                    if certain { "certain" } else { "possible" },
                );
            }
            return true;
        }
        let partitions_input = proof.input_partition.is_some();
        let unconsumed_input =
            complete && proof.selected && proof.stdin_read && !proof.input_consumed;
        if let Some(keys) = proof
            .input_partition
            .take()
            .or_else(|| unconsumed_input.then(Vec::new))
            && let Some(effects) = self.prove_input_dispatch(
                keys,
                limit.saturating_sub(proof.steps),
                !independent_initializers,
                partitions_input,
            )
            && project.closed_registry_root(&packages)
        {
            #[cfg(test)]
            record_execution(true, limit - effects.remaining, limit);
            let InputDispatchProof {
                read, all, certain, ..
            } = effects;
            self.read.extend(read);
            for edge @ (scope, target, kind) in all {
                let definite = certain.contains(&edge);
                if definite && matches!(kind, CALL | REFLECTED_CALL) {
                    self.direct.insert(target);
                }
                self.edge(
                    scope,
                    target,
                    kind,
                    if definite { "certain" } else { "possible" },
                );
            }
            return true;
        }
        if unconsumed_input {
            return false;
        }
        if !complete
            && let Some((scope, at)) = nested_context
            && type_context.is_none()
            && proof.unresolved_name.is_some()
            && proof.steps < limit
        {
            let mut remaining = limit - proof.steps;
            let mut edges = BTreeSet::new();
            if [true, false].into_iter().all(|choice| {
                let mut branch = Proof::new(self, remaining, false, Some(choice));
                if !branch.run()
                    || !branch.uncertain_branch
                    || branch.unresolved_name != proof.unresolved_name
                    || branch.self_module_lookup.is_some()
                {
                    return false;
                }
                remaining -= branch.steps;
                edges.extend(branch.edges);
                true
            }) {
                #[cfg(test)]
                record_execution(false, limit - remaining, limit);
                self.issue(
                    self.scopes[scope].file,
                    at,
                    "unresolved_registry_input",
                    "the nested registry is reachable only under an unresolved input assumption",
                );
                for (scope, target, kind) in edges {
                    self.edge(scope, target, kind, "possible");
                }
                return true;
            }
        }
        if !complete {
            if proof.steps > limit {
                self.read_only_registries = false;
                if let Some((scope, at)) = nested_context.or(type_context) {
                    self.issue(
                        self.scopes[scope].file,
                        at,
                        "registry_step_budget",
                        "registry proof exhausted its step budget",
                    );
                }
            }
            if let Some((scope, at)) = type_context {
                self.registry_abstention(
                    scope,
                    at,
                    "the type registry proof encountered an unbounded source effect",
                );
            } else if let Some((scope, at)) = nested_context {
                self.uncertainties.push(
                    Issue::new(
                        "nested_registry_abstention",
                        &self.files[self.scopes[scope].file].path,
                        "the nested registry proof encountered an unbounded source effect",
                    )
                    .at(at),
                );
            }
            return false;
        }
        if (!proof.selected
            && !bounded_nested_loop
            && !(proof.stopped_module && nested_context.is_some()))
            || !project.closed_registry_root(&packages)
        {
            return false;
        }
        let Proof { read, edges, .. } = proof;
        self.read.extend(read);
        for (scope, target, kind) in edges {
            if matches!(kind, CALL | REFLECTED_CALL) {
                self.direct.insert(target);
            }
            self.edge(scope, target, kind, "certain");
        }
        true
    }

    fn ordered_registry_initializers(&self, initializers: &[ScopeId]) -> bool {
        // Each initializer's unconditional import prefix runs before its
        // first effect. A total order through those imports makes shared
        // mutation independent of which module is loaded first.
        let imports: Vec<Vec<_>> = (0..self.files.len())
            .map(|file| {
                self.scopes[file]
                    .body
                    .iter()
                    .take_while(|statement| passive_initializer(statement))
                    .filter_map(|statement| match &statement.kind {
                        StatementKind::Import(import)
                            if import.level == 0 && !import.wildcard_member =>
                        {
                            self.modules.get(import.module.as_str()).copied()
                        }
                        _ => None,
                    })
                    .collect()
            })
            .collect();
        let dependencies: Vec<_> = initializers
            .iter()
            .map(|&file| initializer_dependencies(&imports, file))
            .collect();
        initializers.iter().enumerate().all(|(index, &file)| {
            initializers[..index]
                .iter()
                .enumerate()
                .all(|(prior, &other)| {
                    dependencies[index].contains(&other) || dependencies[prior].contains(&file)
                })
        })
    }

    fn prove_input_dispatch(
        &self,
        keys: Vec<Rc<str>>,
        mut remaining: usize,
        allow_shared_mutation: bool,
        partitions_input: bool,
    ) -> Option<InputDispatchProof> {
        let mut read = BTreeSet::new();
        let mut all = RegistryEdges::new();
        let mut certain = None::<RegistryEdges>;
        for choice in keys
            .into_iter()
            .map(|key| InputChoice::Present(Some(key)))
            .chain([InputChoice::Present(None), InputChoice::Missing])
        {
            let present = matches!(choice, InputChoice::Present(_));
            let mut proof = Proof::new(self, remaining, allow_shared_mutation, None);
            proof.input_choice = choice;
            if !proof.run()
                || proof.self_module_lookup.is_some()
                || (partitions_input && present && !proof.input_consumed)
            {
                return None;
            }
            remaining -= proof.steps;
            read.extend(proof.read);
            all.extend(&proof.edges);
            if let Some(certain) = &mut certain {
                certain.retain(|edge| proof.edges.contains(edge));
            } else {
                certain = Some(proof.edges);
            }
        }
        Some(InputDispatchProof {
            read,
            all,
            certain: certain.unwrap_or_default(),
            #[cfg(test)]
            remaining,
        })
    }

    fn nested_lookup_context(&self) -> Option<(ScopeId, Location)> {
        self.scopes.iter().enumerate().find_map(|(scope, facts)| {
            let mut statements: Vec<_> = facts.body.iter().rev().collect();
            while let Some(statement) = statements.pop() {
                let expr = match &statement.kind {
                    StatementKind::Evaluate(expr) | StatementKind::Return(Some(expr)) => expr,
                    StatementKind::RegistryLoop { body, .. } => {
                        statements.extend(body.iter().rev());
                        continue;
                    }
                    StatementKind::If {
                        body, otherwise, ..
                    } => {
                        statements.extend(otherwise.iter().rev());
                        statements.extend(body.iter().rev());
                        continue;
                    }
                    _ => continue,
                };
                if matches!(&expr.kind, ExpressionKind::Call { function, .. }
                    if matches!(&function.kind, ExpressionKind::Name(name)
                        if matches!(name.as_str(), "getattr" | "hasattr")))
                {
                    return Some((scope, statement.at));
                }
            }
            None
        })
    }

    fn registry_abstention(&mut self, scope: ScopeId, at: Location, reason: &str) {
        self.uncertainties.push(
            Issue::new(
                "closed_type_registry_abstention",
                &self.files[self.scopes[scope].file].path,
                reason,
            )
            .at(at),
        );
    }
}

fn passive_initializer(statement: &Statement) -> bool {
    match &statement.kind {
        StatementKind::Import(_) => true,
        StatementKind::ProviderWildcardImport(imports) => imports
            .first()
            .is_some_and(|import| import.module == "builtins"),
        StatementKind::Define(definition) => {
            definition.decorators.is_empty()
                && definition.annotations.is_empty()
                && definition.defaults.iter().all(passive_value)
                && (definition.kind != DefinitionKind::Class
                    || !definition.has_class_keywords()
                        && definition.bases.iter().all(passive_value)
                        && body_without_docstring(definition).iter().all(|stmt| {
                            matches!(
                                stmt.kind,
                                StatementKind::Define(_)
                                    | StatementKind::Assign {
                                        annotation: None,
                                        value: Some(Expression {
                                            kind: ExpressionKind::Dictionary(_),
                                            ..
                                        }),
                                        ..
                                    }
                            ) && passive_initializer(stmt)
                        }))
        }
        StatementKind::Assign {
            value: Some(value),
            annotation: None,
            ..
        } => passive_value(value),
        StatementKind::Evaluate(expr) => matches!(expr.kind, ExpressionKind::Text(_)),
        _ => false,
    }
}

fn initializer_dependencies(imports: &[Vec<ScopeId>], file: ScopeId) -> BTreeSet<ScopeId> {
    let mut pending = vec![file];
    let mut dependencies = BTreeSet::new();
    while let Some(file) = pending.pop() {
        if dependencies.insert(file) {
            pending.extend(imports[file].iter().copied());
        }
    }
    dependencies
}

fn passthrough_factory(definition: &Definition) -> bool {
    if definition.kind != DefinitionKind::Function
        || definition.positional_parameter_count != 1
        || definition.required_positional_parameter_count != 1
        || definition.positional_only_parameter_count != 0
        || definition.parameters.len() != 3
        || !definition.has_variadic_positional_parameter
        || !definition.has_variadic_keyword_parameter
        || !closures::passive_definition(definition)
    {
        return false;
    }
    let [create, returned] = body_without_docstring(definition) else {
        return false;
    };
    let StatementKind::Define(inner) = &create.kind else {
        return false;
    };
    let [parameter] = inner.parameters.as_slice() else {
        return false;
    };
    inner.kind == DefinitionKind::Function
        && inner.simple_positional_parameters
        && closures::passive_definition(inner)
        && matches!(&returned.kind, StatementKind::Return(Some(expr))
            if matches!(&expr.kind, ExpressionKind::Name(name) if *name == inner.name.text))
        && matches!(body_without_docstring(inner), [Statement { kind: StatementKind::Return(Some(expr)), .. }]
            if matches!(&expr.kind, ExpressionKind::Name(name) if *name == parameter.text))
}

fn passive_value(expr: &Expression) -> bool {
    match &expr.kind {
        ExpressionKind::Name(_)
        | ExpressionKind::Text(_)
        | ExpressionKind::Bool(_)
        | ExpressionKind::Scalar(_)
        | ExpressionKind::None => true,
        ExpressionKind::Dictionary(items) | ExpressionKind::Sequence { items, .. } => {
            items.iter().all(passive_value)
        }
        _ => false,
    }
}

fn nested_mapping(expr: &Expression) -> bool {
    match &expr.kind {
        ExpressionKind::Dictionary(items) => items
            .iter()
            .any(|item| matches!(item.kind, ExpressionKind::Dictionary(_)) || nested_mapping(item)),
        ExpressionKind::Sequence { items, .. } => items.iter().any(nested_mapping),
        _ => false,
    }
}

fn is_type_lookup(statement: &Statement) -> bool {
    match &statement.kind {
        StatementKind::RegistryLoop { sequence, .. } => {
            matches!(&sequence.kind, ExpressionKind::Member(_, member) if member == "__mro__")
        }
        StatementKind::Assign {
            value: Some(value), ..
        } => {
            matches!(&value.kind, ExpressionKind::Call { function, arguments, .. }
                if matches!(&function.kind, ExpressionKind::Member(_, member) if member == "get")
                    && matches!(arguments.first().map(|arg| &arg.kind), Some(ExpressionKind::Call { function, .. })
                        if matches!(&function.kind, ExpressionKind::Name(name) if name == "type")))
        }
        _ => false,
    }
}

impl<'graph, 'a> Proof<'graph, 'a> {
    fn new(
        graph: &'graph Graph<'a>,
        step_limit: usize,
        allow_shared_mutation: bool,
        unknown_truth: Option<bool>,
    ) -> Self {
        Self {
            graph,
            frames: (0..graph.files.len())
                .map(|scope| Frame {
                    scope,
                    parent: None,
                    slots: BTreeMap::new(),
                })
                .collect(),
            modules: vec![ModuleState::Fresh; graph.files.len()],
            package_members: BTreeMap::new(),
            builtin_overrides: BTreeMap::new(),
            functions: Vec::new(),
            classes: BTreeMap::new(),
            dynamic_classes: 0,
            instances: Vec::new(),
            tables: Vec::new(),
            steps: 0,
            step_limit,
            depth: 0,
            read: BTreeSet::new(),
            edges: BTreeSet::new(),
            selected: false,
            raised: false,
            stopped_module: false,
            allow_shared_mutation,
            unknown_truth,
            unresolved_name: None,
            uncertain_branch: false,
            input_choice: InputChoice::Discover,
            input_partition: None,
            input_consumed: false,
            argv_read: false,
            stdin_read: false,
            self_module_lookup: None,
            absent_module_alias: false,
        }
    }

    fn run(&mut self) -> bool {
        for file in 0..self.graph.files.len() {
            if self.module(file).is_none() {
                if !self.raised {
                    return false;
                }
                self.raised = false;
                self.stopped_module = true;
            }
        }
        self.steps <= self.step_limit && (self.unresolved_name.is_none() || self.uncertain_branch)
    }

    fn charge(&mut self, amount: usize) -> Option<()> {
        self.steps += amount;
        (self.steps <= self.step_limit).then_some(())
    }

    fn module(&mut self, file: ScopeId) -> Option<()> {
        match self.modules[file] {
            ModuleState::Ready => return Some(()),
            ModuleState::Initializing => return None,
            ModuleState::Fresh => {}
            ModuleState::Failed => {
                self.raised = true;
                return None;
            }
        }
        if self.depth >= DEPTH {
            return None;
        }
        self.modules[file] = ModuleState::Initializing;
        self.depth += 1;
        let result = self.suite(file, self.graph.scopes[file].body);
        self.depth -= 1;
        if self.raised {
            self.modules[file] = ModuleState::Failed;
        }
        if !matches!(result, Some(Flow::Next)) {
            return None;
        }
        self.modules[file] = ModuleState::Ready;
        Some(())
    }

    fn import(&mut self, frame: usize, import: &skarmory_python::phase02::Import) -> Option<Datum> {
        let origin = self.graph.scopes[self.frames[frame].scope].file;
        let module = match import.level {
            0 if import.module == "sys" && import.member.is_none() => {
                return Some(Datum::SysModule);
            }
            0 if import.module == "builtins" => {
                return match &import.member {
                    Some(member) => self.builtin(member),
                    None => Some(Datum::BuiltinsModule),
                };
            }
            0 if import.module == "importlib"
                && self.graph.discovery?.top_level_module_absent("importlib") =>
            {
                return match import.member.as_deref() {
                    None => Some(Datum::ImportlibModule),
                    Some("import_module") => Some(Datum::Builtin(Builtin::ImportModule)),
                    _ => None,
                };
            }
            0 => Cow::Borrowed(import.module.as_str()),
            1 => {
                let source = &self.graph.files[origin];
                let package = if source.is_package {
                    source.module.as_str()
                } else {
                    source.module.split_once('.')?.0
                };
                if import.module.is_empty() {
                    Cow::Borrowed(package)
                } else {
                    Cow::Owned(format!("{package}.{}", import.module))
                }
            }
            _ => return None,
        };
        let imported = self.import_module(&module)?;
        match &import.member {
            Some(member) => {
                if let Some(value) = self.module_member(imported, member) {
                    return Some(value);
                }
                if !self.graph.files[imported].is_package {
                    return None;
                }
                self.import_module(&format!("{module}.{member}"))
                    .map(Datum::Module)
            }
            None if import.exposes_top_level => {
                let (package, _) = module.split_once('.')?;
                self.graph.modules.get(package).copied().map(Datum::Module)
            }
            None => Some(Datum::Module(imported)),
        }
    }

    fn import_module(&mut self, name: &str) -> Option<ScopeId> {
        let id = *self.graph.modules.get(name)?;
        if let Some((package, member)) = name.split_once('.') {
            let parent = *self.graph.modules.get(package)?;
            self.module(parent)?;
            self.module(id)?;
            self.package_members.insert((parent, member.to_owned()), id);
        } else {
            self.module(id)?;
        }
        Some(id)
    }

    fn module_member(&mut self, module: ScopeId, name: &str) -> Option<Datum> {
        self.read_slot(module, name, false).or_else(|| {
            self.package_members
                .get(&(module, name.to_owned()))
                .copied()
                .map(Datum::Module)
        })
    }

    fn suite(&mut self, frame: usize, statements: &'a [Statement]) -> Option<Flow> {
        for statement in statements {
            self.charge(1)?;
            match &statement.kind {
                StatementKind::Import(import) if !import.wildcard_member => {
                    let value = self.import(frame, import)?;
                    self.bind(frame, &import.local, value)?;
                }
                StatementKind::ProviderWildcardImport(imports)
                    if imports
                        .first()
                        .is_some_and(|import| import.module == "builtins") =>
                {
                    let scope = self.frames[frame].scope;
                    // Optional site hooks and names added by an unmodeled loader
                    // may replace an existing binding. Require a pristine namespace
                    // beyond imports that cannot be overwritten by standard builtins.
                    if self.frames[frame].slots.iter().any(|(name, slot)| {
                        !matches!(slot.value, Datum::Module(_))
                            || imports.iter().any(|item| item.local.text == **name)
                    }) || !self.builtin_overrides.is_empty()
                    {
                        return None;
                    }
                    for import in imports {
                        self.charge(1)?;
                        let name = &import.local.text;
                        let binding = self.graph.scopes[scope].names.get(name.as_str())?.iter().copied().find(|&symbol| {
                            matches!(self.graph.symbols[symbol].binding, Binding::Import(candidate) if std::ptr::eq(candidate, import))
                        })?;
                        let value = self.builtin(name).unwrap_or(Datum::Opaque);
                        self.frames[frame]
                            .slots
                            .insert(name, Slot { value, binding });
                    }
                }
                StatementKind::Assign {
                    names,
                    value: Some(value),
                    annotation: None,
                } => {
                    let [name] = names.as_slice() else {
                        return None;
                    };
                    let value = self.expression(frame, value)?;
                    self.bind(frame, name, value)?;
                }
                StatementKind::AssignUnpack { names, value } => {
                    let (Datum::Tuple(items) | Datum::List(items)) =
                        self.expression(frame, value)?
                    else {
                        return None;
                    };
                    if items.len() != names.len() {
                        return None;
                    }
                    for (name, value) in names.iter().zip(items.iter().cloned()) {
                        self.bind(frame, name, value)?;
                    }
                }
                StatementKind::Define(definition) => self.define(frame, definition)?,
                StatementKind::WriteAttribute {
                    receiver,
                    member,
                    value: Some(value),
                } if self.allow_shared_mutation => {
                    let value = self.expression(frame, value)?;
                    let instance = match self.expression(frame, receiver)? {
                        Datum::Instance(instance) => instance,
                        Datum::BuiltinsModule
                            if !member.starts_with("__") && self.builtin(member).is_some() =>
                        {
                            self.builtin_overrides.insert(member.clone(), value);
                            continue;
                        }
                        Datum::Type(class @ Type::Source(_))
                            if matches!(value, Datum::Table(_)) =>
                        {
                            let slot = self
                                .classes
                                .get_mut(&class)?
                                .members
                                .get_mut(member.as_str())?;
                            if !matches!(slot, Datum::Table(_)) {
                                return None;
                            }
                            *slot = value;
                            self.selected = true;
                            continue;
                        }
                        Datum::Module(module)
                            if !member.starts_with("__")
                                && matches!(value, Datum::Function(..)) =>
                        {
                            let slot = self.frames[module].slots.get_mut(member.as_str())?;
                            if !matches!(slot.value, Datum::Function(..)) {
                                return None;
                            }
                            slot.value = value;
                            continue;
                        }
                        _ => return None,
                    };
                    if member.starts_with("__") {
                        return None;
                    }
                    let fields = &mut self.instances[instance].fields;
                    if fields.len() == ITEMS && !fields.contains_key(member) {
                        return None;
                    }
                    fields.insert(member.clone(), value);
                }
                StatementKind::AugmentRegistryAttribute {
                    receiver,
                    member,
                    addend,
                } if self.allow_shared_mutation && !member.starts_with("__") => {
                    let Datum::Instance(instance) = self.expression(frame, receiver)? else {
                        return None;
                    };
                    let Datum::Int(value) = self.instances[instance].fields.get_mut(member)? else {
                        return None;
                    };
                    *value = value.checked_add(*addend)?;
                }
                StatementKind::WriteDictionaryEntry {
                    mapping,
                    key,
                    value,
                } if self.allow_shared_mutation => {
                    let value = match value {
                        Some(value) => Some(self.expression(frame, value)?),
                        None => None,
                    };
                    let Datum::Table(table) = self.expression(frame, mapping)? else {
                        return None;
                    };
                    let key = self.expression(frame, key)?;
                    let key = self.key(key, 0)?;
                    self.edit(table, key, value)?;
                }
                StatementKind::WriteModuleEntry {
                    mapping,
                    module,
                    value,
                } if self.allow_shared_mutation => {
                    let value = match value {
                        Some(value) => Some(self.expression(frame, value)?),
                        None => None,
                    };
                    let Datum::Table(table) = self.expression(frame, mapping)? else {
                        return None;
                    };
                    self.edit(table, Key::Text(Rc::from(module.as_str())), value)?;
                }
                StatementKind::RegistryLoop {
                    targets,
                    sequence,
                    body,
                } => {
                    let (items, view) = match self.expression(frame, sequence)? {
                        Datum::Tuple(items) | Datum::List(items) => (items, None),
                        Datum::TableValues(table) => {
                            let values = &self.tables[table];
                            let items: Rc<[_]> = values
                                .order
                                .iter()
                                .map(|key| values.entries[key].clone())
                                .collect();
                            (items, Some((table, values.revision)))
                        }
                        _ => return None,
                    };
                    for value in items.iter().cloned() {
                        self.charge(1)?;
                        if let [target] = targets.as_slice() {
                            self.bind(frame, target, value)?;
                        } else {
                            let (Datum::Tuple(values) | Datum::List(values)) = value else {
                                return None;
                            };
                            if targets.len() != values.len() {
                                return None;
                            }
                            for (target, value) in targets.iter().zip(values.iter().cloned()) {
                                self.bind(frame, target, value)?;
                            }
                        }
                        let flow = self.suite(frame, body)?;
                        if view.is_some_and(|(table, revision)| {
                            self.tables[table].revision != revision
                        }) {
                            return None;
                        }
                        match flow {
                            Flow::Next | Flow::Continue => {}
                            Flow::Break => break,
                            returned @ Flow::Return(_) => return Some(returned),
                        }
                    }
                }
                StatementKind::RegistryBreak => return Some(Flow::Break),
                StatementKind::RegistryContinue => return Some(Flow::Continue),
                StatementKind::If {
                    test,
                    body,
                    otherwise,
                } => {
                    let value = self.expression(frame, test)?;
                    let arm = if self.truth(&value)? { body } else { otherwise };
                    let branch = self.suite(frame, arm)?;
                    if !matches!(branch, Flow::Next) {
                        return Some(branch);
                    }
                }
                StatementKind::Evaluate(expr) => {
                    self.expression(frame, expr)?;
                }
                StatementKind::Return(value) => {
                    return Some(Flow::Return(match value {
                        Some(value) => self.expression(frame, value)?,
                        None => Datum::None,
                    }));
                }
                StatementKind::Raise(Some(value)) => {
                    if matches!(
                        self.expression(frame, value)?,
                        Datum::Exception | Datum::ExceptionType
                    ) {
                        self.raised = true;
                    }
                    return None;
                }
                _ => return None,
            }
        }
        Some(Flow::Next)
    }

    fn binding(&self, scope: ScopeId, name: &Name) -> Option<SymbolId> {
        self.graph
            .by_location
            .get(&(scope, name.at.line, name.at.column))
            .copied()
    }

    fn bind(&mut self, frame: usize, name: &'a Name, value: Datum) -> Option<()> {
        if name.text.starts_with("__") {
            return None;
        }
        let binding = self.binding(self.frames[frame].scope, name)?;
        self.frames[frame]
            .slots
            .insert(&name.text, Slot { value, binding });
        Some(())
    }

    fn read_slot(&mut self, frame: usize, name: &str, parents: bool) -> Option<Datum> {
        let mut current = Some(frame);
        while let Some(frame) = current {
            self.charge(1)?;
            let scope = &self.frames[frame];
            if let Some(slot) = scope.slots.get(name) {
                self.read.insert(slot.binding);
                if let Datum::Type(Type::Source(class)) = slot.value {
                    self.edges
                        .insert((self.frames[frame].scope, class, "type_reference"));
                }
                return Some(slot.value.clone());
            } else if self.graph.scopes[scope.scope].names.contains_key(name) {
                // Python predeclares function locals and rejects a read
                // before their first assignment.
                if self.graph.in_function(scope.scope) {
                    return None;
                }
            }
            current = if parents { scope.parent } else { None };
        }
        None
    }

    fn lookup(&mut self, frame: usize, name: &str) -> Option<Datum> {
        let mut current = Some(frame);
        while let Some(index) = current {
            self.charge(1)?;
            let frame = &self.frames[index];
            let scope = &self.graph.scopes[frame.scope];
            let local = scope.names.contains_key(name);
            if frame.slots.contains_key(name) || local && self.graph.in_function(frame.scope) {
                return self.read_slot(index, name, false);
            }
            current = if local && scope.owner.is_some_and(|owner| self.graph.is_class(owner)) {
                // An uninitialized class-local name falls back to globals.
                Some(scope.file)
            } else {
                frame.parent
            };
        }
        if name == "__name__" {
            return Some(Datum::ModuleName(
                self.graph.scopes[self.frames[frame].scope].file,
            ));
        }
        self.builtin(name)
    }

    fn builtin(&self, name: &str) -> Option<Datum> {
        self.builtin_overrides
            .get(name)
            .cloned()
            .or_else(|| builtin(name))
    }

    fn define(&mut self, frame: usize, definition: &'a Definition) -> Option<()> {
        let scope = self.frames[frame].scope;
        let target = self.binding(scope, &definition.name)?;
        let value = match definition.kind {
            DefinitionKind::Function => {
                let decorators = definition
                    .decorators
                    .iter()
                    .map(|item| self.expression(frame, item))
                    .collect::<Option<Vec<_>>>()?;
                let mut value = self.function(frame, frame, target, definition)?;
                for decorator in decorators.into_iter().rev() {
                    value = self.call(frame, decorator, vec![value], Vec::new())?;
                }
                value
            }
            DefinitionKind::Class
                if definition.decorators.is_empty() && !definition.has_class_keywords() =>
            {
                let Binding::Definition(_, body) = self.graph.symbols[target].binding else {
                    return None;
                };
                let base = match definition.bases.as_slice() {
                    [] => Type::Object,
                    [base] => {
                        let Datum::Type(base @ (Type::Source(_) | Type::Object)) =
                            self.expression(frame, base)?
                        else {
                            return None;
                        };
                        base
                    }
                    _ => return None,
                };
                // Defaults see previously defined class members. Method bodies
                // close over the scope containing the class.
                let class_frame = self.frames.len();
                self.frames.push(Frame {
                    scope: body,
                    parent: Some(frame),
                    slots: BTreeMap::new(),
                });
                for statement in body_without_docstring(definition) {
                    self.charge(1)?;
                    let method = match &statement.kind {
                        StatementKind::Define(method) => method,
                        StatementKind::Assign {
                            names,
                            value: Some(value),
                            annotation,
                        } if passive_value(value) => {
                            let [name] = names.as_slice() else {
                                return None;
                            };
                            if name.text.starts_with("__")
                                || self.frames[class_frame]
                                    .slots
                                    .contains_key(name.text.as_str())
                                || annotation.as_ref().is_some_and(|annotation| {
                                    !self.graph.files[self.graph.scopes[body].file]
                                        .facts
                                        .registry_syntax
                                        .literal_table_annotations
                                        .contains(&position(annotation.at))
                                        || !self.builtin_annotation(class_frame, annotation, 0)
                                })
                            {
                                return None;
                            }
                            let value = self.expression(class_frame, value)?;
                            if !matches!(value, Datum::Table(_)) {
                                return None;
                            }
                            self.bind(class_frame, name, value)?;
                            continue;
                        }
                        _ => return None,
                    };
                    let name = method.name.text.as_str();
                    if !method.decorators.is_empty()
                        || (name.starts_with("__")
                            && name != "__init__"
                            && !(name == "__getattr__" && bounded_missing_attribute_hook(method))
                            && !is_private_name(name))
                    {
                        return None;
                    }
                    let member = self.binding(body, &method.name)?;
                    let value = self.function(class_frame, frame, member, method)?;
                    if self.frames[class_frame]
                        .slots
                        .insert(
                            &method.name.text,
                            Slot {
                                value,
                                binding: member,
                            },
                        )
                        .is_some()
                    {
                        return None;
                    }
                }
                let private_class = definition.name.text.trim_start_matches('_');
                let mut members = BTreeMap::new();
                for (name, slot) in std::mem::take(&mut self.frames[class_frame].slots) {
                    let spelling = if is_private_name(name) && !private_class.is_empty() {
                        Rc::from(format!("_{private_class}{name}"))
                    } else {
                        Rc::from(name)
                    };
                    if members.insert(spelling, slot.value).is_some() {
                        return None;
                    }
                }
                let class = Type::Source(target);
                let name = Rc::from(definition.name.text.as_str());
                if self
                    .classes
                    .insert(
                        class,
                        Class {
                            name,
                            base,
                            members,
                        },
                    )
                    .is_some()
                {
                    return None;
                }
                Datum::Type(class)
            }
            _ => return None,
        };
        self.bind(frame, &definition.name, value)
    }

    fn function(
        &mut self,
        defaults_frame: usize,
        parent: usize,
        target: SymbolId,
        definition: &'a Definition,
    ) -> Option<Datum> {
        let passthrough_factory = passthrough_factory(definition);
        if definition.kind != DefinitionKind::Function
            || !definition.annotations.is_empty()
            || (definition.has_variadic_keyword_parameter && !passthrough_factory)
            || definition.parameters.len() > 32
            || definition.defaults.len() > definition.parameters.len()
        {
            return None;
        }
        let Binding::Definition(_, body) = self.graph.symbols[target].binding else {
            return None;
        };
        let defaults = definition
            .defaults
            .iter()
            .map(|item| self.expression(defaults_frame, item))
            .collect::<Option<_>>()?;
        let id = self.functions.len();
        self.functions.push(Function {
            target,
            body,
            parent,
            definition,
            defaults,
            passthrough_factory,
        });
        Some(Datum::Function(id, None))
    }

    fn call(
        &mut self,
        frame: usize,
        callable: Datum,
        mut args: Vec<Datum>,
        keywords: Vec<(&str, Datum)>,
    ) -> Option<Datum> {
        self.charge(1 + args.len() + keywords.len())?;
        if !keywords.is_empty()
            && !matches!(
                callable,
                Datum::Function(..) | Datum::ReflectedFunction(..) | Datum::Type(Type::Source(_))
            )
        {
            return None;
        }
        match callable {
            Datum::Function(function, receiver) | Datum::ReflectedFunction(function, receiver) => {
                if self.depth >= DEPTH {
                    return None;
                }
                if let Some(receiver) = receiver {
                    args.insert(0, Datum::Instance(receiver));
                }
                let function = &self.functions[function];
                let supplied = function.bind_arguments(args, keywords)?;
                let Function {
                    body,
                    parent,
                    target,
                    definition,
                    ..
                } = *function;
                let scope = self.frames[frame].scope;
                if definition.is_generator {
                    self.edges.insert((scope, target, "type_reference"));
                    return Some(Datum::Generator);
                }
                self.selected |= function.passthrough_factory;
                let kind = if matches!(callable, Datum::ReflectedFunction(..)) {
                    REFLECTED_CALL
                } else {
                    CALL
                };
                self.edges.insert((scope, target, kind));
                let child = self.frames.len();
                self.frames.push(Frame {
                    scope: body,
                    parent: Some(parent),
                    slots: BTreeMap::new(),
                });
                for (parameter, value) in supplied {
                    self.bind(child, parameter, value)?;
                }
                self.depth += 1;
                let result = self.suite(child, &definition.body);
                self.depth -= 1;
                match result? {
                    Flow::Next => Some(Datum::None),
                    Flow::Return(value) => Some(value),
                    Flow::Break | Flow::Continue => None,
                }
            }
            Datum::Type(Type::Object) if args.is_empty() => Some(Datum::Object),
            Datum::ExceptionType if args.is_empty() => Some(Datum::Exception),
            Datum::Type(class @ (Type::Source(_) | Type::Dynamic(_))) => {
                if let Type::Source(class) = class {
                    self.edges.insert((self.frames[frame].scope, class, CALL));
                }
                let instance = self.instances.len();
                self.instances.push(Instance {
                    class,
                    fields: BTreeMap::new(),
                });
                if let Some(initializer) = self.class_slot(class, "__init__")? {
                    let Datum::Function(function, None) = initializer else {
                        return None;
                    };
                    if !matches!(
                        self.call(
                            frame,
                            Datum::Function(function, Some(instance)),
                            args,
                            keywords
                        )?,
                        Datum::None
                    ) {
                        return None;
                    }
                } else if !args.is_empty() || !keywords.is_empty() {
                    return None;
                }
                Some(Datum::Instance(instance))
            }
            Datum::Builtin(Builtin::Print) if args.iter().all(displayable) => Some(Datum::None),
            Datum::Builtin(Builtin::Repr) if matches!(args.as_slice(), [value] if displayable(value) && !matches!(value, Datum::TextResult)) => {
                Some(Datum::TextResult)
            }
            Datum::Builtin(Builtin::Type) => {
                let value = match args.as_slice() {
                    [value] => value,
                    [
                        Datum::Text(name),
                        Datum::Tuple(bases),
                        Datum::Table(namespace),
                    ] => {
                        return self.dynamic_class(name, bases, *namespace);
                    }
                    _ => return None,
                };
                Some(Datum::Type(match value {
                    Datum::Bool(_) => Type::Bool,
                    Datum::Int(_) => Type::Int,
                    Datum::Text(_) | Datum::RegistryText(_) | Datum::TextResult => Type::String,
                    Datum::Bytes => Type::Bytes,
                    Datum::None => Type::None,
                    Datum::Object => Type::Object,
                    Datum::Instance(id) => self.instances[*id].class,
                    _ => return None,
                }))
            }
            Datum::Builtin(Builtin::Dict) => match args.as_slice() {
                [] => self.alloc_table(Table::default()),
                [Datum::Table(id)] => self.copy_table(*id),
                _ => None,
            },
            Datum::IdentityFactory => {
                self.selected = true;
                Some(Datum::Identity)
            }
            Datum::Identity if args.len() == 1 => args.pop(),
            Datum::EmptyDictionaryFactory if args.is_empty() => {
                self.selected = true;
                self.alloc_table(Table::default())
            }
            Datum::Builtin(Builtin::Globals) if args.is_empty() => Some(Datum::GlobalNamespace(
                self.graph.scopes[self.frames[frame].scope].file,
            )),
            Datum::Builtin(Builtin::Input)
                if args.is_empty() && !self.stdin_read && !self.argv_read =>
            {
                self.stdin_read = true;
                self.external_text()
            }
            Datum::Builtin(builtin @ (Builtin::Getattr | Builtin::Hasattr)) => {
                self.reflective_lookup(frame, builtin, args)
            }
            Datum::Builtin(Builtin::ImportModule) => match args.as_slice() {
                [Datum::RegistryText(module)]
                    if module.split('.').all(skarmory_python::simple_name) =>
                {
                    self.import_module(module).map(Datum::Module)
                }
                _ => None,
            },
            Datum::Method(receiver, method) => self.builtin_method(frame, *receiver, &method, args),
            _ => None,
        }
    }

    fn reflective_lookup(
        &mut self,
        frame: usize,
        builtin: Builtin,
        args: Vec<Datum>,
    ) -> Option<Datum> {
        let (receiver, name, default) = match (builtin, args.as_slice()) {
            (_, [receiver, name]) => (receiver, name, None),
            (Builtin::Getattr, [receiver, name, default]) => (receiver, name, Some(default)),
            _ => return None,
        };
        let (name, registry) = match name {
            Datum::RegistryText(name) => (name.as_ref(), true),
            Datum::Text(name) => (name.as_ref(), false),
            _ => return None,
        };
        if name.starts_with("__") {
            return None;
        }
        let (value, kind) = match *receiver {
            Datum::Module(module) => (
                self.module_member(module, name),
                if registry {
                    read_only_registry::MEMBER_READ
                } else {
                    REFLECTED_MEMBER
                },
            ),
            Datum::Instance(instance) => (
                self.read_instance_member(frame, instance, name)?,
                REFLECTED_MEMBER,
            ),
            _ => return None,
        };
        if let Some(Datum::Function(function, _)) = value {
            self.edges.insert((
                self.frames[frame].scope,
                self.functions[function].target,
                kind,
            ));
        }
        self.selected = true;
        if let Some(Datum::Function(function, _)) = default {
            self.edges.insert((
                self.frames[frame].scope,
                self.functions[*function].target,
                "type_reference",
            ));
        }
        match builtin {
            Builtin::Getattr => {
                if value.is_none() && default.is_none() && self.steps <= self.step_limit {
                    self.raised = true;
                }
                value
                    .map(|value| match value {
                        Datum::Function(id, receiver) if kind == REFLECTED_MEMBER => {
                            Datum::ReflectedFunction(id, receiver)
                        }
                        value => value,
                    })
                    .or_else(|| default.cloned())
            }
            Builtin::Hasattr => Some(Datum::Bool(value.is_some())),
            _ => None,
        }
    }

    fn dynamic_class(
        &mut self,
        name: &Rc<str>,
        bases: &[Datum],
        namespace: usize,
    ) -> Option<Datum> {
        if !matches!(bases, [] | [Datum::Type(Type::Object)]) || name.contains('\0') {
            return None;
        }
        let mut members = BTreeMap::new();
        self.charge(self.tables[namespace].entries.len())?;
        for (key, value) in &self.tables[namespace].entries {
            let Key::Text(member) = key else {
                return None;
            };
            if member.starts_with("__")
                || !(matches!(value, Datum::Function(_, None)) || displayable(value))
            {
                return None;
            }
            members.insert(member.clone(), value.clone());
        }
        let class = Type::Dynamic(self.dynamic_classes);
        self.dynamic_classes += 1;
        let base = Type::Object;
        self.classes.insert(
            class,
            Class {
                name: name.clone(),
                base,
                members,
            },
        );
        Some(Datum::Type(class))
    }

    fn class_member(&self, class: Type, name: &str) -> Option<Datum> {
        self.class_slot(class, name).flatten()
    }

    fn class_slot(&self, mut class: Type, name: &str) -> Option<Option<Datum>> {
        for _ in 0..DEPTH {
            if class == Type::Object {
                return Some(None);
            }
            let source = self.classes.get(&class)?;
            if let Some(value) = source.members.get(name) {
                return Some(Some(value.clone()));
            }
            class = source.base;
        }
        None
    }

    fn instance_member(&self, id: usize, name: &str) -> Option<Option<Datum>> {
        let instance = &self.instances[id];
        if let Some(value) = instance.fields.get(name) {
            return Some(Some(value.clone()));
        }
        Some(
            self.class_slot(instance.class, name)?
                .map(|value| match value {
                    Datum::Function(function, None) => Datum::Function(function, Some(id)),
                    value => value,
                }),
        )
    }

    fn read_instance_member(
        &mut self,
        frame: usize,
        id: usize,
        name: &str,
    ) -> Option<Option<Datum>> {
        let member = self.instance_member(id, name)?;
        if member.is_some() {
            return Some(member);
        }
        let Some(Datum::Function(hook, None)) =
            self.class_member(self.instances[id].class, "__getattr__")
        else {
            return Some(None);
        };
        self.selected = true;
        self.call(
            frame,
            Datum::Function(hook, Some(id)),
            vec![Datum::Text(Rc::from(name))],
            Vec::new(),
        )
        .map(Some)
    }

    fn mro(&mut self, mut class: Type) -> Option<Datum> {
        let mut types = Vec::new();
        for _ in 0..DEPTH {
            self.charge(1)?;
            types.push(Datum::Type(class));
            class = match class {
                Type::Bool => Type::Int,
                Type::Object => return Some(Datum::Tuple(types.into())),
                id @ (Type::Source(_) | Type::Dynamic(_)) => self.classes.get(&id)?.base,
                _ => Type::Object,
            };
        }
        None
    }

    fn builtin_method(
        &mut self,
        frame: usize,
        receiver: Datum,
        method: &str,
        args: Vec<Datum>,
    ) -> Option<Datum> {
        match (receiver, method, args.as_slice()) {
            (Datum::Table(id), "copy", []) => self.copy_table(id),
            (Datum::Table(id), "values", []) => Some(Datum::TableValues(id)),
            (Datum::Table(id), "update", [Datum::Table(other)]) if self.allow_shared_mutation => {
                self.charge(self.tables[*other].entries.len())?;
                let source = self.tables[*other].clone();
                for key in source.order {
                    let value = source.entries[&key].clone();
                    self.edit(id, key, Some(value))?;
                }
                Some(Datum::None)
            }
            (Datum::Table(id), "get", [key]) => {
                self.table_lookup(frame, id, key.clone(), Some(Datum::None))
            }
            (Datum::Table(id), "get", [key, default]) => {
                self.table_lookup(frame, id, key.clone(), Some(default.clone()))
            }
            (Datum::Text(text), "upper", []) if text.is_ascii() => {
                Some(Datum::Text(text.to_ascii_uppercase().into()))
            }
            (Datum::Text(text), "lower" | "casefold", []) if text.is_ascii() => {
                Some(Datum::Text(text.to_ascii_lowercase().into()))
            }
            (Datum::Text(_), "encode", []) => Some(Datum::Bytes),
            (Datum::RegistryText(text), "split", [Datum::Text(separator)])
                if !separator.is_empty() =>
            {
                let parts: Vec<_> = text
                    .split(separator.as_ref())
                    .take(ITEMS + 1)
                    .map(|part| Datum::RegistryText(part.into()))
                    .collect();
                self.charge(parts.len())?;
                (parts.len() <= ITEMS).then(|| Datum::List(parts.into()))
            }
            (Datum::Text(text), "strip", []) if text.is_ascii() => Some(Datum::Text(
                text.trim_matches(|ch| matches!(ch, ' ' | '\t'..='\r' | '\x1c'..='\x1f'))
                    .into(),
            )),
            (Datum::Bytes, "hex", []) => Some(Datum::TextResult),
            _ => None,
        }
    }

    fn external_text(&mut self) -> Option<Datum> {
        if matches!(self.input_choice, InputChoice::Missing) {
            self.raised = true;
            None
        } else {
            Some(Datum::InputText)
        }
    }

    fn builtin_annotation(&mut self, frame: usize, annotation: &Expression, depth: usize) -> bool {
        if depth >= 8 || self.charge(1).is_none() {
            return false;
        }
        match &annotation.kind {
            ExpressionKind::Name(name) => matches!(
                self.lookup(frame, name),
                Some(Datum::Type(Type::String | Type::Int | Type::Tuple))
                    | Some(Datum::Builtin(Builtin::Dict))
            ),
            ExpressionKind::Operands(items) if items.len() <= 8 => items
                .iter()
                .all(|item| self.builtin_annotation(frame, item, depth + 1)),
            ExpressionKind::Subscript { value, index } => {
                matches!(&value.kind, ExpressionKind::Name(name) if matches!(self.lookup(frame, name),
                    Some(Datum::Type(Type::Tuple)) | Some(Datum::Builtin(Builtin::Dict))))
                    && self.builtin_annotation(frame, index, depth + 1)
            }
            _ => false,
        }
    }

    fn expression(&mut self, frame: usize, expr: &'a Expression) -> Option<Datum> {
        self.charge(1)?;
        let scope = self.frames[frame].scope;
        let file = self.graph.scopes[scope].file;
        let facts = &self.graph.files[file].facts.registry_syntax;
        match &expr.kind {
            ExpressionKind::Name(name) => {
                if let Some(class) = self.graph.lexical_private_class(scope)
                    && (is_private_name(name)
                        || self.graph.scopes[scope]
                            .owner
                            .is_some_and(|owner| self.graph.is_class(owner))
                            && private_source_spelling(class, name).is_some())
                {
                    return None;
                }
                self.lookup(frame, name)
            }
            ExpressionKind::Text(text) if text.len() <= SCALAR_BYTES => {
                Some(Datum::Text(Rc::from(text.as_str())))
            }
            ExpressionKind::FormattedString(values) => {
                let position = position(expr.at);
                let index = facts
                    .format_fragments
                    .binary_search_by_key(&position, |entry| entry.0)
                    .ok()?;
                let (prefix, suffixes) = facts.format_fragments[index].1.split_first()?;
                if suffixes.len() != values.len() {
                    return None;
                }
                let mut text = prefix.clone();
                for (value, suffix) in values.iter().zip(suffixes) {
                    let (Datum::Text(part) | Datum::RegistryText(part)) =
                        self.expression(frame, value)?
                    else {
                        return None;
                    };
                    if text.len() + part.len() + suffix.len() > SCALAR_BYTES {
                        return None;
                    }
                    text.push_str(&part);
                    text.push_str(suffix);
                }
                Some(Datum::Text(text.into()))
            }
            ExpressionKind::Scalar(Some(value)) => Some(Datum::Int(*value)),
            ExpressionKind::Scalar(None) if facts.bytes.contains(&position(expr.at)) => {
                Some(Datum::Bytes)
            }
            ExpressionKind::Bool(value) => Some(Datum::Bool(*value)),
            ExpressionKind::None => Some(Datum::None),
            ExpressionKind::ConstantLambda | ExpressionKind::NullaryConstantLambda => {
                Some(Datum::Opaque)
            }
            ExpressionKind::VariadicIdentityFactoryLambda => Some(Datum::IdentityFactory),
            ExpressionKind::DeferredLambda(body) if matches!(&body.kind, ExpressionKind::Dictionary(items) if items.is_empty()) => {
                Some(Datum::EmptyDictionaryFactory)
            }
            ExpressionKind::Sequence { items, list } if items.len() <= ITEMS => {
                let items = items
                    .iter()
                    .map(|item| self.expression(frame, item))
                    .collect::<Option<Vec<_>>>()?
                    .into();
                Some(if *list {
                    Datum::List(items)
                } else {
                    Datum::Tuple(items)
                })
            }
            ExpressionKind::Dictionary(items) => {
                let (pairs, []) = items.as_chunks::<2>() else {
                    return None;
                };
                if pairs.len() > ITEMS {
                    return None;
                }
                let table = self.alloc_table(Table::default())?;
                let Datum::Table(table) = table else {
                    unreachable!()
                };
                for [key, value] in pairs {
                    let key = self.expression(frame, key)?;
                    let key = self.key(key, 0)?;
                    let value = self.expression(frame, value)?;
                    self.edit(table, key, Some(value))?;
                }
                Some(Datum::Table(table))
            }
            ExpressionKind::Member(receiver, member) => match self.expression(frame, receiver)? {
                Datum::Module(module) => self.module_member(module, member),
                Datum::BuiltinsModule => self.builtin(member),
                Datum::ImportlibModule if member == "import_module" => {
                    Some(Datum::Builtin(Builtin::ImportModule))
                }
                Datum::SysModule if member == "argv" => Some(Datum::Argv),
                Datum::SysModule if member == "modules" => Some(Datum::SysModules),
                Datum::Instance(id) if !member.starts_with("__") => {
                    self.read_instance_member(frame, id, member).flatten()
                }
                Datum::Type(class) if member == "__mro__" => self.mro(class),
                Datum::Type(class) if member == "__name__" => {
                    let name = match class {
                        Type::Bool => "bool",
                        Type::Int => "int",
                        Type::String => "str",
                        Type::Bytes => "bytes",
                        Type::Tuple => "tuple",
                        Type::None => "NoneType",
                        Type::Object => "object",
                        id @ (Type::Source(_) | Type::Dynamic(_)) => &self.classes.get(&id)?.name,
                    };
                    Some(Datum::Text(Rc::from(name)))
                }
                Datum::Type(class @ (Type::Source(_) | Type::Dynamic(_)))
                    if !member.starts_with("__") =>
                {
                    self.class_member(class, member)
                }
                receiver @ (Datum::Table(_)
                | Datum::Text(_)
                | Datum::RegistryText(_)
                | Datum::Bytes)
                    if !member.starts_with("__") =>
                {
                    Some(Datum::Method(Box::new(receiver), member.clone()))
                }
                _ => None,
            },
            ExpressionKind::Subscript { value, index } => {
                let container = self.expression(frame, value)?;
                let key = self.expression(frame, index)?;
                match (container, key) {
                    (Datum::Table(table), key) => self.table_lookup(frame, table, key, None),
                    (
                        Datum::GlobalNamespace(module),
                        Datum::Text(key) | Datum::RegistryText(key),
                    ) if !key.starts_with("__") => {
                        self.selected = true;
                        let value = self.read_slot(module, &key, false);
                        let target = match value {
                            Some(Datum::Function(id, _)) => Some(self.functions[id].target),
                            Some(Datum::Type(Type::Source(class))) => Some(class),
                            _ => None,
                        };
                        if let Some(target) = target {
                            self.edges.insert((
                                scope,
                                target,
                                local_namespaces::GLOBAL_NAMESPACE_REFERENCE,
                            ));
                        }
                        if value.is_none() && self.steps <= self.step_limit {
                            self.raised = true;
                        }
                        value.map(|value| match value {
                            Datum::Function(id, receiver) => Datum::ReflectedFunction(id, receiver),
                            value => value,
                        })
                    }
                    (Datum::SysModules, Datum::ModuleName(module)) => Some(Datum::Module(module)),
                    (Datum::SysModules, Datum::Text(name) | Datum::RegistryText(name)) => {
                        let module = *self.graph.modules.get(name.as_ref())?;
                        if module == file && self.modules[module] == ModuleState::Initializing {
                            // The module is published under its import name when
                            // imported. A direct script can be registered only
                            // under __main__, so the canonical key can be absent.
                            if self
                                .self_module_lookup
                                .is_some_and(|previous| previous != module)
                            {
                                return None;
                            }
                            self.self_module_lookup = Some(module);
                            if self.absent_module_alias {
                                self.raised = true;
                                return None;
                            }
                            return Some(Datum::Module(module));
                        }
                        (self.modules[module] == ModuleState::Ready)
                            .then_some(Datum::Module(module))
                    }
                    (Datum::Tuple(items) | Datum::List(items), Datum::Int(index)) => {
                        items.get(usize::try_from(index).ok()?).cloned()
                    }
                    (Datum::Argv, Datum::Int(index)) if index > 0 && !self.stdin_read => {
                        self.argv_read = true;
                        self.external_text()
                    }
                    _ => None,
                }
            }
            ExpressionKind::Call {
                function,
                arguments,
                keywords,
            } => {
                let returned_callable = matches!(function.kind, ExpressionKind::Call { .. });
                let function = match self.expression(frame, function)? {
                    Datum::Function(id, receiver) if returned_callable => {
                        self.selected = true;
                        Datum::ReflectedFunction(id, receiver)
                    }
                    value => value,
                };
                let source_function =
                    matches!(function, Datum::Function(..) | Datum::ReflectedFunction(..));
                let arguments = arguments
                    .iter()
                    .map(|argument| {
                        if let Some(value) = self.expression(frame, argument) {
                            return Some(value);
                        }
                        let ExpressionKind::Name(name) = &argument.kind else {
                            return None;
                        };
                        if !source_function
                            || self.raised
                            || self.steps > self.step_limit
                            || !matches!(
                                self.graph.lexical_binding(scope, name, argument.at, false),
                                LexicalBinding::Missing
                            )
                            || self
                                .unresolved_name
                                .as_ref()
                                .is_some_and(|previous| previous != name)
                        {
                            return None;
                        }
                        self.unresolved_name = Some(name.clone());
                        Some(Datum::UnknownTruth)
                    })
                    .collect::<Option<_>>()?;
                let keywords = keywords
                    .iter()
                    .map(|(name, expr)| Some((name.as_str(), self.expression(frame, expr)?)))
                    .collect::<Option<Vec<_>>>()?;
                self.call(frame, function, arguments, keywords)
            }
            ExpressionKind::Conditional {
                test,
                body,
                otherwise,
            } => {
                let test = self.expression(frame, test)?;
                let arm = if self.truth(&test)? { body } else { otherwise };
                self.expression(frame, arm)
            }
            ExpressionKind::Compare {
                left,
                right,
                identity: true,
                equal,
            } => {
                let left = self.expression(frame, left)?;
                let right = self.expression(frame, right)?;
                if !matches!(left, Datum::None) && !matches!(right, Datum::None) {
                    return None;
                }
                Some(Datum::Bool(
                    (matches!(left, Datum::None) && matches!(right, Datum::None)) == *equal,
                ))
            }
            ExpressionKind::RegistryProduct(operands) => {
                let [lhs, rhs] = operands.as_slice() else {
                    return None;
                };
                let Datum::Int(lhs) = self.expression(frame, lhs)? else {
                    return None;
                };
                let Datum::Int(rhs) = self.expression(frame, rhs)? else {
                    return None;
                };
                Some(Datum::Int(lhs.checked_mul(rhs)?))
            }
            ExpressionKind::Addition(operands) => {
                let [lhs, rhs] = operands.as_slice() else {
                    return None;
                };
                let (Datum::Text(lhs) | Datum::RegistryText(lhs)) = self.expression(frame, lhs)?
                else {
                    return None;
                };
                let (Datum::Text(rhs) | Datum::RegistryText(rhs)) = self.expression(frame, rhs)?
                else {
                    return None;
                };
                (lhs.len() + rhs.len() <= SCALAR_BYTES)
                    .then(|| Datum::Text(format!("{lhs}{rhs}").into()))
            }
            _ => None,
        }
    }

    fn truth(&mut self, value: &Datum) -> Option<bool> {
        if matches!(value, Datum::UnknownTruth) {
            self.uncertain_branch = true;
            return self.unknown_truth;
        }
        truth(value)
    }

    fn key(&mut self, value: Datum, depth: usize) -> Option<Key> {
        self.charge(1)?;
        if depth > 4 {
            return None;
        }
        Some(match value {
            Datum::None => Key::None,
            Datum::Bool(value) => Key::Integer(i64::from(value)),
            Datum::Int(value) => Key::Integer(value),
            Datum::Text(value) | Datum::RegistryText(value) => Key::Text(value),
            Datum::Type(value) => Key::Type(value),
            Datum::Tuple(items) if items.len() <= 16 => Key::Tuple(
                items
                    .iter()
                    .cloned()
                    .map(|item| self.key(item, depth + 1))
                    .collect::<Option<Vec<_>>>()?
                    .into(),
            ),
            _ => return None,
        })
    }

    fn edit(&mut self, table: usize, key: Key, value: Option<Datum>) -> Option<()> {
        let table = &mut self.tables[table];
        if let Some(value) = value {
            if !table.entries.contains_key(&key) {
                if table.entries.len() == ITEMS {
                    return None;
                }
                table.order.push(key.clone());
            }
            table.entries.insert(key, value);
        } else {
            table.entries.remove(&key)?;
            table.order.retain(|stored| stored != &key);
        }
        table.revision += 1;
        Some(())
    }

    fn alloc_table(&mut self, table: Table) -> Option<Datum> {
        self.charge(1 + table.entries.len())?;
        let id = self.tables.len();
        self.tables.push(table);
        Some(Datum::Table(id))
    }

    fn copy_table(&mut self, table: usize) -> Option<Datum> {
        self.alloc_table(self.tables[table].clone())
    }

    fn table_lookup(
        &mut self,
        frame: usize,
        table: usize,
        key: Datum,
        default: Option<Datum>,
    ) -> Option<Datum> {
        let external = matches!(key, Datum::InputText);
        let key = if external {
            if self.input_consumed {
                return None;
            }
            self.input_consumed = true;
            match &self.input_choice {
                InputChoice::Discover => {
                    let entries = &self.tables[table].entries;
                    if entries.len() > 32 {
                        return None;
                    }
                    self.input_partition = Some(
                        entries
                            .keys()
                            .map(|key| match key {
                                Key::Text(text) => Some(text.clone()),
                                _ => None,
                            })
                            .collect::<Option<_>>()?,
                    );
                    return None;
                }
                InputChoice::Present(Some(text)) => Key::Text(text.clone()),
                InputChoice::Present(None) => {
                    if default.is_none() {
                        self.raised = true;
                    }
                    return default;
                }
                InputChoice::Missing => return None,
            }
        } else {
            self.key(key, 0)?
        };
        let value = self.tables[table].entries.get(&key).cloned();
        if external || key.has_type() {
            self.selected = true;
            let scope = self.frames[frame].scope;
            if let Some(owner) = self.graph.scopes[scope].owner {
                self.edges.insert((scope, owner, OWNER));
            }
            if let Some(Datum::Function(function, _)) = value {
                self.edges
                    .insert((scope, self.functions[function].target, TARGET));
            }
        }
        if value.is_none() && default.is_none() {
            self.raised = true;
        }
        value
            .map(|value| match value {
                Datum::Text(text) => Datum::RegistryText(text),
                other => other,
            })
            .or(default)
    }
}

fn bounded_missing_attribute_hook(method: &Definition) -> bool {
    field_dispatch::plain_method(method, 2)
        && matches!(body_without_docstring(method),
            [Statement { kind: StatementKind::Return(Some(value)), .. }]
                if matches!(value.kind, ExpressionKind::Name(_)))
}

impl Key {
    fn has_type(&self) -> bool {
        match self {
            Self::Type(_) => true,
            Self::Tuple(items) => items.iter().any(Self::has_type),
            _ => false,
        }
    }
}

fn truth(value: &Datum) -> Option<bool> {
    Some(match value {
        Datum::None => false,
        Datum::Bool(value) => *value,
        Datum::Int(value) => *value != 0,
        Datum::Text(value) | Datum::RegistryText(value) => !value.is_empty(),
        Datum::Object => true,
        _ => return None,
    })
}

fn displayable(value: &Datum) -> bool {
    matches!(
        value,
        Datum::None
            | Datum::Int(_)
            | Datum::Bool(_)
            | Datum::Text(_)
            | Datum::RegistryText(_)
            | Datum::TextResult
            | Datum::Bytes
    )
}

fn builtin(name: &str) -> Option<Datum> {
    Some(match name {
        "bool" => Datum::Type(Type::Bool),
        "int" => Datum::Type(Type::Int),
        "str" => Datum::Type(Type::String),
        "bytes" => Datum::Type(Type::Bytes),
        "tuple" => Datum::Type(Type::Tuple),
        "object" => Datum::Type(Type::Object),
        "print" => Datum::Builtin(Builtin::Print),
        "type" => Datum::Builtin(Builtin::Type),
        "repr" => Datum::Builtin(Builtin::Repr),
        "dict" => Datum::Builtin(Builtin::Dict),
        "globals" => Datum::Builtin(Builtin::Globals),
        "input" => Datum::Builtin(Builtin::Input),
        "getattr" => Datum::Builtin(Builtin::Getattr),
        "hasattr" => Datum::Builtin(Builtin::Hasattr),
        "ValueError" | "RuntimeError" | "NotImplementedError" => Datum::ExceptionType,
        _ => return None,
    })
}
