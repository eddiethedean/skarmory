//! Bounded evaluation of closed, source-owned type registries.
//!
//! The model visits source facts and commits reachability only after the
//! complete selected program has been checked. It executes no Python code.

use super::*;
use skarmory_python::phase02::{AugmentedOperator, Comparison, ComprehensionForm};
use std::rc::Rc;

const STEPS: usize = 50_000;
const DEPTH: usize = 24;
const ITEMS: usize = 256;
const SCALAR_BYTES: usize = 8_192;
type DirectoryMembers = BTreeMap<Rc<str>, Option<SymbolId>>;
const CALL: &str = "closed_registry_call";
pub(super) const TARGET: &str = "closed_registry_target";
pub(super) const OWNER: &str = "closed_registry_owner";
pub(super) const REFLECTED_MEMBER: &str = "finite_reflective_member";
pub(super) const REFLECTED_CALL: &str = "finite_dispatch_call";
pub(super) const INSPECTED_MEMBER: &str = "inspected_member";
pub(super) const DIRECTORY_MEMBER: &str = "finite_directory_member";
pub(super) const SUBCLASS_DECLARATION: &str = "subclass_registry_declaration";
pub(super) const ABI_CONTRACT: &str = "callable_parameter_contract";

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
    Abc,
    EnumBase(EnumKind),
    Source(SymbolId),
    Dynamic(usize),
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum EnumKind {
    Enum,
    IntEnum,
    Flag,
}

impl EnumKind {
    fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "Enum" => Self::Enum,
            "IntEnum" => Self::IntEnum,
            "Flag" => Self::Flag,
            _ => return None,
        })
    }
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
    DeferredGenerator(usize, SymbolId),
    Directory(Rc<DirectoryMembers>),
    Opaque,
    Identity,
    SecondArgumentIdentity,
    IdentityFactory,
    EmptyDictionaryFactory,
    BuiltinsModule,
    ImportlibModule,
    InspectModule,
    FunctoolsModule,
    IterableAnnotation,
    SysModule,
    SysModules,
    ModuleName(ScopeId),
    GlobalNamespace(ScopeId),
    LocalNamespace(usize),
    InstanceNamespace(usize),
    Argv,
    InputText,
    InputCondition,
    AbsentAttribute,
    Exception(ProvenException),
    ExceptionType(ProvenException),
    Type(Type),
    Module(ScopeId),
    Namespace(Rc<BTreeMap<String, Datum>>),
    Function(usize, Option<usize>),
    StaticFunction(usize),
    NullaryFunction(usize),
    PartialFunction(usize, Option<usize>, Rc<[Datum]>),
    ReflectedFunction(usize, Option<usize>),
    Property(usize),
    SubclassSuper(Type, Type),
    SubclassHook(Type, Option<usize>),
    ObjectSuper(usize),
    ObjectSetAttribute(usize),
    EnumMember(Type, i64),
    EnumMethod(usize, Type, i64),
    Instance(usize),
    XmlRpcDispatcher(usize),
    Table(usize),
    TableValues(usize),
    TableItems(usize),
    Tuple(Rc<[Datum]>),
    List(Rc<[Datum]>),
    CallbackList(usize),
    Keywords(Rc<[(String, Datum)]>),
    Builtin(Builtin),
    Method(Box<Datum>, String),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ProvenException {
    AttributeError,
    Other,
}

#[derive(Clone, Copy)]
enum Builtin {
    Print,
    Type,
    Repr,
    Dict,
    Globals,
    Locals,
    Vars,
    Input,
    Getattr,
    Hasattr,
    ImportModule,
    SimpleNamespace,
    Setattr,
    Property,
    StaticMethod,
    Dataclass,
    AbstractMethod,
    Partial,
    XmlRpcDispatcher,
    Super,
    GetMembers,
    Dir,
    IsInstance,
    IsSubclass,
    List,
    Len,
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
    attributes: BTreeMap<String, Datum>,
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
        let keyword_rest = definition.has_variadic_keyword_parameter && !self.passthrough_factory;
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
        let named_end = parameters.len() - usize::from(keyword_rest);
        let mut extra = Vec::<(String, Datum)>::new();
        for (name, value) in keywords {
            let index = (definition.positional_only_parameter_count..named_end).find(|&index| {
                parameters[index].text == name && !(variadic && index == positional)
            });
            let Some(index) = index else {
                if self.passthrough_factory {
                    continue;
                }
                if keyword_rest && !extra.iter().any(|(key, _)| key == name) {
                    extra.push((name.to_owned(), value));
                    continue;
                }
                return None;
            };
            if supplied[index].replace(value).is_some() {
                return None;
            }
        }
        if keyword_rest {
            supplied[named_end] = Some(Datum::Keywords(extra.into()));
        }
        let mut defaults = self.defaults.iter();
        let first_keyword = positional + usize::from(variadic);
        for (index, slot) in supplied.iter_mut().enumerate() {
            let has_default = if index < positional {
                index >= definition.required_positional_parameter_count
            } else {
                index >= first_keyword
                    && index < named_end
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
    enum_kind: Option<EnumKind>,
    dataclass_fields: Option<Vec<(String, Datum)>>,
    abstract_methods: Option<BTreeSet<Rc<str>>>,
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
    Failed(ProvenException),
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
    remaining: usize,
}

struct Proof<'graph, 'a> {
    graph: &'graph Graph<'a>,
    frames: Vec<Frame<'a>>,
    modules: Vec<ModuleState>,
    package_members: BTreeMap<(ScopeId, String), ScopeId>,
    builtin_overrides: BTreeMap<String, Datum>,
    functions: Vec<Function<'a>>,
    function_locals: BTreeMap<ScopeId, BTreeSet<&'a str>>,
    nullary_functions: Vec<(usize, &'a Expression)>,
    classes: BTreeMap<Type, Class>,
    dynamic_classes: usize,
    instances: Vec<Instance>,
    xmlrpc_instances: Vec<Option<usize>>,
    tables: Vec<Table>,
    callback_lists: Vec<Vec<Datum>>,
    decorator_argument: Option<(ScopeId, usize)>,
    registrations: BTreeSet<(ScopeId, SymbolId, usize)>,
    subclass_registrations: BTreeSet<(ScopeId, SymbolId, usize, Key)>,
    consumed_generators: BTreeSet<usize>,
    iteration_values: Vec<(ScopeId, [usize; 2], Datum)>,
    local_namespaces: BTreeMap<usize, BTreeMap<&'a str, Slot>>,
    steps: usize,
    step_limit: usize,
    while_budget_location: Option<(ScopeId, Location)>,
    depth: usize,
    read: BTreeSet<SymbolId>,
    edges: RegistryEdges,
    selected: bool,
    raised: Option<ProvenException>,
    stopped_module: bool,
    allow_shared_mutation: bool,
    unknown_truth: Option<bool>,
    unresolved_name: Option<String>,
    uncertain_branch: bool,
    input_choice: InputChoice,
    input_partition: Option<Vec<Rc<str>>>,
    unbounded_attribute: Option<(ScopeId, Location)>,
    input_consumed: bool,
    input_comparison: bool,
    argv_selector: Option<usize>,
    argv_max: usize,
    argv_limit: Option<usize>,
    stdin_read: bool,
    stdin_truth: Option<bool>,
    stdin_used_for_truth: bool,
    stdin_after_truth: bool,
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
                StatementKind::Import(import) => {
                    import.level == 0
                        && (matches!(
                            import.module.as_str(),
                            "importlib" | "inspect" | "dataclasses" | "abc" | "functools"
                        ) || import.module == "xmlrpc.server"
                            && import.member.as_deref() == Some("SimpleXMLRPCDispatcher")
                            || import.module == "enum"
                                && import
                                    .member
                                    .as_deref()
                                    .and_then(EnumKind::from_name)
                                    .is_some())
                }
                StatementKind::Define(definition) => {
                    passthrough_factory(definition) || definition.name.text == "__init_subclass__"
                }
                StatementKind::Return(Some(Expression {
                    kind:
                        ExpressionKind::ForwardingCall { .. }
                        | ExpressionKind::KeywordMappingCall { .. },
                    ..
                })) => true,
                StatementKind::Assign {
                    value: Some(value), ..
                } => uses_bounded_update(statement) || nested_mapping(value),
                StatementKind::Return(Some(value)) => member_list_projection(value),
                _ => uses_bounded_update(statement),
            })
        });
        let method_registration = self.files.iter().enumerate().any(|(file, _)| {
            self.scopes[file].body.iter().any(|statement| {
                matches!(&statement.kind, StatementKind::Define(definition)
                    if definition.decorators.iter().any(|decorator| matches!(decorator.kind, ExpressionKind::Member(..))))
            })
        }) && self.scopes.iter().any(|scope| {
            scope.body.iter().any(|statement| matches!(&statement.kind,
                StatementKind::Evaluate(Expression { kind: ExpressionKind::Call { function, .. }, .. })
                    if matches!(&function.kind, ExpressionKind::Member(_, member) if member == "append")))
        });
        let nested_receivers = self.scopes[..self.files.len()].iter().any(|scope| {
            scope.body.iter().any(|statement| {
                matches!(&statement.kind, StatementKind::Evaluate(expression) if nested_call_receiver(expression, 0))
            })
        });
        if !registry_syntax
            && !method_registration
            && !nested_receivers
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
            if super::super::wildcards::cpython_initial_module(top)
                || file.module.split('.').count() > DEPTH
            {
                return true;
            }
            if file.is_package {
                return !packages.insert(file.module.as_str())
                    || !self.scopes[index].body.is_empty();
            }
            if let Some((package, module)) = file.module.rsplit_once('.') {
                return !self.modules.get(package).is_some_and(|&parent| {
                    self.files[parent].is_package
                        && project.package_source_unambiguous(package, module, Some(&file.path))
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
                    .rsplit_once('.')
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
        let independent_initializers =
            initializers.len() > 1 && !self.ordered_registry_initializers(&initializers);
        if independent_initializers && !packages.is_empty() {
            return false;
        }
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
            if !complete || proof.stdin_read || proof.argv_selector.is_some() {
                #[cfg(test)]
                record_execution(false, proof.steps, limit);
                return false;
            }
            let mut absent = Proof::new(self, limit - proof.steps, !independent_initializers, None);
            absent.absent_module_alias = true;
            if !absent.run()
                || absent.self_module_lookup != proof.self_module_lookup
                || absent.stdin_read
                || absent.argv_selector.is_some()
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
        if !complete && proof.stdin_used_for_truth {
            let Some((effects, (scope, at))) = self.prove_conditional_input_dispatch(
                limit.saturating_sub(proof.steps),
                !independent_initializers,
            ) else {
                return false;
            };
            if !project.closed_registry_root(&packages) {
                return false;
            }
            #[cfg(test)]
            record_execution(false, limit - effects.remaining, limit);
            self.issue(
                self.scopes[scope].file,
                at,
                "unresolved_call",
                "runtime attribute names outside the known source receiver remain outside the bounded model",
            );
            self.retain_input_dispatch(effects);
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
                proof.argv_max,
                None,
            )
            && project.closed_registry_root(&packages)
        {
            #[cfg(test)]
            record_execution(
                proof.unbounded_attribute.is_none(),
                limit - effects.remaining,
                limit,
            );
            if let Some((scope, at)) = proof.unbounded_attribute {
                self.issue(
                    self.scopes[scope].file,
                    at,
                    "unresolved_call",
                    "runtime attribute names outside the known source receiver remain outside the bounded model",
                );
            }
            self.retain_input_dispatch(effects);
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
                let registration = proof.registrations.first().map(|&(_, target, _)| {
                    let symbol = &self.symbols[target];
                    (symbol.scope, symbol.name.at)
                });
                let budget_location = proof
                    .while_budget_location
                    .or(nested_context)
                    .or(type_context)
                    .or(registration);
                self.read_only_registries = false;
                if let Some((scope, at)) = budget_location {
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
                        StatementKind::Import(import)
                            if import.level == 1 && !import.wildcard_member =>
                        {
                            self.import_module(file, import)
                                .and_then(|module| self.modules.get(module.as_str()).copied())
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
        argv_max: usize,
        stdin_truth: Option<bool>,
    ) -> Option<InputDispatchProof> {
        let mut read = BTreeSet::new();
        let mut all = RegistryEdges::new();
        let mut certain = None::<RegistryEdges>;
        for (choice, argv_limit) in keys
            .into_iter()
            .map(|key| InputChoice::Present(Some(key)))
            .chain([InputChoice::Present(None), InputChoice::Missing])
            .map(|choice| (choice, None))
            .chain((1..argv_max).map(|limit| (InputChoice::Present(None), Some(limit))))
        {
            let present = matches!(choice, InputChoice::Present(_)) && argv_limit.is_none();
            let mut proof = Proof::new(self, remaining, allow_shared_mutation, None);
            proof.input_choice = choice;
            proof.argv_limit = argv_limit;
            proof.stdin_truth = stdin_truth;
            if !proof.run()
                || proof.self_module_lookup.is_some()
                || proof.argv_max > argv_max
                || (partitions_input && present && !proof.input_consumed)
                || (stdin_truth.is_some() && !proof.stdin_after_truth)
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
            remaining,
        })
    }

    fn prove_conditional_input_dispatch(
        &self,
        remaining: usize,
        allow_shared_mutation: bool,
    ) -> Option<(InputDispatchProof, (ScopeId, Location))> {
        let mut eof = Proof::new(self, remaining, allow_shared_mutation, None);
        eof.input_choice = InputChoice::Missing;
        if !eof.run() || !eof.stdin_read || eof.self_module_lookup.is_some() {
            return None;
        }
        let mut remaining = remaining - eof.steps;
        let mut read = eof.read;
        let mut all = eof.edges.clone();
        let mut certain = eof.edges;
        let mut location = None;
        for truth in [false, true] {
            let mut branch = Proof::new(self, remaining, allow_shared_mutation, None);
            branch.stdin_truth = Some(truth);
            if !branch.run() || !branch.stdin_after_truth || branch.self_module_lookup.is_some() {
                return None;
            }
            let at = branch.unbounded_attribute?;
            if location.replace(at).is_some_and(|(scope, previous)| {
                scope != at.0 || position(previous) != position(at.1)
            }) {
                return None;
            }
            let effects = self.prove_input_dispatch(
                branch.input_partition?,
                remaining - branch.steps,
                allow_shared_mutation,
                true,
                0,
                Some(truth),
            )?;
            read.extend(effects.read);
            all.extend(effects.all);
            certain.retain(|edge| effects.certain.contains(edge));
            remaining = effects.remaining;
        }
        Some((
            InputDispatchProof {
                read,
                all,
                certain,
                remaining,
            },
            location?,
        ))
    }

    fn retain_input_dispatch(&mut self, effects: InputDispatchProof) {
        self.read.extend(effects.read);
        for edge @ (scope, target, kind) in effects.all {
            let definite = effects.certain.contains(&edge);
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

fn forwarding_wrapper(definition: &Definition) -> bool {
    definition.positional_parameter_count == 0
        && definition.has_variadic_positional_parameter
        && definition.has_variadic_keyword_parameter
        && matches!(
            body_without_docstring(definition),
            [Statement {
                kind: StatementKind::Return(Some(Expression {
                    kind: ExpressionKind::ForwardingCall { .. },
                    ..
                })),
                ..
            }]
        )
}

fn nested_call_receiver(expression: &Expression, depth: usize) -> bool {
    if depth >= 4 {
        return false;
    }
    let ExpressionKind::Call {
        function,
        arguments,
        ..
    } = &expression.kind
    else {
        return false;
    };
    matches!(&function.kind,
        ExpressionKind::Member(receiver, _) | ExpressionKind::Subscript { value: receiver, .. }
            if matches!(receiver.kind, ExpressionKind::Call { .. }))
        || arguments
            .iter()
            .any(|argument| nested_call_receiver(argument, depth + 1))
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

fn uses_bounded_update(statement: &Statement) -> bool {
    match &statement.kind {
        StatementKind::While { .. } | StatementKind::AugmentRegistryAttribute { .. } => true,
        StatementKind::Assign {
            value: Some(value), ..
        } => {
            matches!(value.kind, ExpressionKind::AugmentedAssignment { .. })
        }
        StatementKind::If {
            body, otherwise, ..
        } => body.iter().chain(otherwise).any(uses_bounded_update),
        StatementKind::RegistryLoop { body, .. } => body.iter().any(uses_bounded_update),
        _ => false,
    }
}

fn member_list_projection(expression: &Expression) -> bool {
    let ExpressionKind::Comprehension {
        form: ComprehensionForm::List,
        iterators,
        elements,
    } = &expression.kind
    else {
        return false;
    };
    let ([iterator], [element]) = (iterators.as_slice(), elements.as_slice()) else {
        return false;
    };
    iterator.unpacked_targets.is_empty()
        && iterator.filters.is_empty()
        && matches!(iterator.iterable.kind, ExpressionKind::Member(..))
        && matches!(&element.kind, ExpressionKind::Member(receiver, _)
            if matches!(receiver.kind, ExpressionKind::IterationVariable(at)
                if position(at) == position(iterator.target)))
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
            function_locals: BTreeMap::new(),
            nullary_functions: Vec::new(),
            classes: BTreeMap::new(),
            dynamic_classes: 0,
            instances: Vec::new(),
            xmlrpc_instances: Vec::new(),
            tables: Vec::new(),
            callback_lists: Vec::new(),
            decorator_argument: None,
            registrations: BTreeSet::new(),
            subclass_registrations: BTreeSet::new(),
            consumed_generators: BTreeSet::new(),
            iteration_values: Vec::new(),
            local_namespaces: BTreeMap::new(),
            steps: 0,
            step_limit,
            while_budget_location: None,
            depth: 0,
            read: BTreeSet::new(),
            edges: BTreeSet::new(),
            selected: false,
            raised: None,
            stopped_module: false,
            allow_shared_mutation,
            unknown_truth,
            unresolved_name: None,
            uncertain_branch: false,
            input_choice: InputChoice::Discover,
            input_partition: None,
            unbounded_attribute: None,
            input_consumed: false,
            input_comparison: false,
            argv_selector: None,
            argv_max: 0,
            argv_limit: None,
            stdin_read: false,
            stdin_truth: None,
            stdin_used_for_truth: false,
            stdin_after_truth: false,
            self_module_lookup: None,
            absent_module_alias: false,
        }
    }

    fn run(&mut self) -> bool {
        for file in 0..self.graph.files.len() {
            if self.module(file).is_none() {
                if self.raised.is_none() {
                    return false;
                }
                self.raised = None;
                self.stopped_module = true;
            }
        }
        if !self.registrations.is_empty() && self.retain_published_callbacks().is_none() {
            return false;
        }
        for (scope, frame) in self.frames[..self.graph.files.len()].iter().enumerate() {
            if self.modules[scope] != ModuleState::Ready {
                continue;
            }
            for slot in frame.slots.values() {
                if let Datum::Directory(members) = &slot.value {
                    self.selected = true;
                    self.edges.extend(
                        members
                            .values()
                            .flatten()
                            .map(|&target| (scope, target, DIRECTORY_MEMBER)),
                    );
                }
            }
        }
        for (scope, target, table, key) in &self.subclass_registrations {
            if !matches!(self.tables[*table].entries.get(key), Some(Datum::Type(Type::Source(current))) if current == target)
            {
                continue;
            }
            if self.frames[..self.graph.files.len()]
                .iter()
                .zip(&self.modules)
                .any(|(frame, state)| {
                    *state == ModuleState::Ready
                        && frame
                            .slots
                            .values()
                            .any(|slot| matches!(slot.value, Datum::Table(id) if id == *table))
                })
            {
                self.edges.insert((*scope, *target, SUBCLASS_DECLARATION));
            }
        }
        self.steps <= self.step_limit && (self.unresolved_name.is_none() || self.uncertain_branch)
    }

    fn retain_published_callbacks(&mut self) -> Option<()> {
        let mut lists = BTreeSet::new();
        let mut tables = BTreeSet::new();
        let mut instances = BTreeSet::new();
        let mut pending: Vec<_> = self.frames[..self.graph.files.len()]
            .iter()
            .zip(&self.modules)
            .filter(|(_, state)| **state == ModuleState::Ready)
            .flat_map(|(frame, _)| frame.slots.values().map(|slot| slot.value.clone()))
            .collect();
        while let Some(value) = pending.pop() {
            self.charge(1)?;
            match value {
                Datum::CallbackList(id) if lists.insert(id) => {
                    pending.extend(self.callback_lists[id].iter().cloned());
                }
                Datum::Table(id) if tables.insert(id) => {
                    pending.extend(self.tables[id].entries.values().cloned());
                }
                Datum::Instance(id) | Datum::InstanceNamespace(id) if instances.insert(id) => {
                    pending.extend(self.instances[id].fields.values().cloned());
                }
                Datum::Namespace(fields) => pending.extend(fields.values().cloned()),
                Datum::List(items) | Datum::Tuple(items) => pending.extend(items.iter().cloned()),
                _ => {}
            }
        }
        for &(scope, target, list) in &self.registrations {
            if lists.contains(&list) {
                self.edges
                    .insert((scope, target, callback_registries::DECLARATION));
            }
        }
        Some(())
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
            ModuleState::Failed(error) => {
                self.raised = Some(error);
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
        if let Some(error) = self.raised {
            self.modules[file] = ModuleState::Failed(error);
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
            0 if import.module == "enum"
                && self.graph.discovery?.top_level_module_absent("enum") =>
            {
                return EnumKind::from_name(import.member.as_deref()?)
                    .map(Type::EnumBase)
                    .map(Datum::Type);
            }
            0 if import.module == "types"
                && import.member.as_deref() == Some("SimpleNamespace") =>
            {
                return Some(Datum::Builtin(Builtin::SimpleNamespace));
            }
            0 if import.module == "abc" && self.graph.discovery?.top_level_module_absent("abc") => {
                return match import.member.as_deref() {
                    Some("ABC") => Some(Datum::Type(Type::Abc)),
                    Some("abstractmethod") => Some(Datum::Builtin(Builtin::AbstractMethod)),
                    _ => None,
                };
            }
            0 if import.module == "functools"
                && self.graph.discovery?.top_level_module_absent("functools") =>
            {
                return match import.member.as_deref() {
                    None => Some(Datum::FunctoolsModule),
                    Some("partial") => Some(Datum::Builtin(Builtin::Partial)),
                    _ => None,
                };
            }
            0 if import.module == "xmlrpc.server"
                && import.member.as_deref() == Some("SimpleXMLRPCDispatcher")
                && self.graph.discovery?.top_level_module_absent("xmlrpc") =>
            {
                return Some(Datum::Builtin(Builtin::XmlRpcDispatcher));
            }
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
            0 if import.module == "inspect"
                && subclass_discovery::INSPECT_IMPORTS
                    .split_ascii_whitespace()
                    .all(|module| {
                        self.graph
                            .discovery
                            .is_some_and(|project| project.top_level_module_absent(module))
                    }) =>
            {
                return match import.member.as_deref() {
                    None => Some(Datum::InspectModule),
                    Some("getmembers") => Some(Datum::Builtin(Builtin::GetMembers)),
                    _ => None,
                };
            }
            0 if import.module == "dataclasses"
                && import.member.as_deref() == Some("dataclass")
                && subclass_discovery::INSPECT_IMPORTS
                    .split_ascii_whitespace()
                    .chain(["dataclasses", "copy", "weakref", "_weakrefset"])
                    .all(|module| {
                        self.graph
                            .discovery
                            .is_some_and(|project| project.top_level_module_absent(module))
                    }) =>
            {
                return Some(Datum::Builtin(Builtin::Dataclass));
            }
            0 if import.module == "collections.abc"
                && import.member.as_deref() == Some("Iterable")
                && self.graph.discovery?.top_level_module_absent("collections") =>
            {
                return Some(Datum::IterableAnnotation);
            }
            0 => Cow::Borrowed(import.module.as_str()),
            1 => {
                let source = &self.graph.files[origin];
                let package = if source.is_package {
                    source.module.as_str()
                } else {
                    source.module.rsplit_once('.')?.0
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
        if let Some((package, member)) = name.rsplit_once('.') {
            let parent = self.import_module(package)?;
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
                    if self.unbound_registrar_initializer(frame, name, value, statement.at) {
                        self.selected = true;
                        self.raised = Some(ProvenException::Other);
                        return None;
                    }
                    let value = self.expression(frame, value)?;
                    self.bind(frame, name, value)?;
                }
                StatementKind::AssignUnpack { names, value } => {
                    let value = self.expression(frame, value)?;
                    let items = self.sequence(value)?;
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
                        Datum::Type(class @ Type::Source(_)) if !member.starts_with("__") => {
                            let slot = self
                                .classes
                                .get_mut(&class)?
                                .members
                                .get_mut(member.as_str())?;
                            match (&slot, &value) {
                                (Datum::Table(_), Datum::Table(_))
                                | (Datum::Function(..), Datum::SecondArgumentIdentity) => {}
                                _ => return None,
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
                        Datum::Function(function, None) if !member.starts_with("__") => {
                            let attrs = &mut self.functions[function].attributes;
                            if attrs.len() == ITEMS && !attrs.contains_key(member) {
                                return None;
                            }
                            attrs.insert(member.clone(), value);
                            continue;
                        }
                        _ => return None,
                    };
                    self.assign_instance_field(frame, instance, member, value)?;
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
                    if let Some(Datum::Type(Type::Source(target))) = &value
                        && self
                            .subclass_receiver(frame)
                            .is_some_and(|(_, receiver)| receiver == Type::Source(*target))
                    {
                        self.subclass_registrations.insert((
                            self.frames[frame].scope,
                            *target,
                            table,
                            key.clone(),
                        ));
                    }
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
                    let mut skipped_directory_tail = None;
                    let (items, view, list) = match self.expression(frame, sequence)? {
                        Datum::TableValues(table) => {
                            let values = &self.tables[table];
                            let items: Rc<[_]> = values
                                .order
                                .iter()
                                .map(|key| values.entries[key].clone())
                                .collect();
                            (items, Some((table, values.revision)), None)
                        }
                        Datum::CallbackList(list) => (
                            self.callback_lists[list].clone().into(),
                            None,
                            Some((list, self.callback_lists[list].len())),
                        ),
                        Datum::Directory(directory) => {
                            let (matches, tail) =
                                self.filtered_directory(frame, targets, body, &directory)?;
                            skipped_directory_tail = tail;
                            (matches, None, None)
                        }
                        value => (self.sequence(value)?, None, None),
                    };
                    for value in items.iter().cloned() {
                        self.charge(1)?;
                        if let [target] = targets.as_slice() {
                            self.bind(frame, target, value)?;
                        } else {
                            let values = self.sequence(value)?;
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
                        }) || list
                            .is_some_and(|(list, len)| self.callback_lists[list].len() != len)
                        {
                            return None;
                        }
                        match flow {
                            Flow::Next | Flow::Continue => {}
                            Flow::Break => {
                                skipped_directory_tail = None;
                                break;
                            }
                            returned @ Flow::Return(_) => return Some(returned),
                        }
                    }
                    if let (Some(value), [target]) = (skipped_directory_tail, targets.as_slice()) {
                        self.bind(frame, target, value)?;
                    }
                }
                StatementKind::RegistryBreak => return Some(Flow::Break),
                StatementKind::RegistryContinue => return Some(Flow::Continue),
                StatementKind::While {
                    test,
                    body,
                    otherwise,
                } => {
                    let flow = self.while_loop(frame, test, body, otherwise);
                    if flow.is_none() && self.steps > self.step_limit {
                        self.while_budget_location
                            .get_or_insert((self.frames[frame].scope, statement.at));
                    }
                    let flow = flow?;
                    if !matches!(flow, Flow::Next) {
                        return Some(flow);
                    }
                }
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
                    self.evaluate_expression(frame, expr, true)?;
                }
                StatementKind::Return(value) => {
                    return Some(Flow::Return(match value {
                        Some(value) => self.expression(frame, value)?,
                        None => Datum::None,
                    }));
                }
                StatementKind::Raise(Some(value)) => {
                    if let Datum::Exception(error) | Datum::ExceptionType(error) =
                        self.expression(frame, value)?
                    {
                        self.raised = Some(error);
                    }
                    return None;
                }
                _ => return None,
            }
        }
        Some(Flow::Next)
    }

    fn while_loop(
        &mut self,
        frame: usize,
        test: &'a Expression,
        body: &'a [Statement],
        otherwise: &'a [Statement],
    ) -> Option<Flow> {
        loop {
            // Evaluating the test spends a step even for an empty body.
            let condition = self.expression(frame, test)?;
            if !self.truth(&condition)? {
                self.selected = true;
                return self.suite(frame, otherwise);
            }
            match self.suite(frame, body)? {
                Flow::Next | Flow::Continue => {}
                Flow::Break => {
                    self.selected = true;
                    return Some(Flow::Next);
                }
                result @ Flow::Return(_) => {
                    self.selected = true;
                    return Some(result);
                }
            }
        }
    }

    fn binding(&self, scope: ScopeId, name: &Name) -> Option<SymbolId> {
        self.graph
            .by_location
            .get(&(scope, name.at.line, name.at.column))
            .copied()
    }

    fn unbound_registrar_initializer(
        &self,
        frame: usize,
        binding: &Name,
        value: &Expression,
        before: Location,
    ) -> bool {
        let scope = self.frames[frame].scope;
        let ExpressionKind::Call { function, .. } = &value.kind else {
            return false;
        };
        // The initializer cannot supply a receiver when evaluating its callee
        // raises NameError. Limit the terminal proof to an actual subsequent
        // member decorator in this closed source module.
        scope == self.graph.scopes[scope].file
            && self.graph.unbound_module_name(scope, function, before)
            && self.graph.scopes[scope].body.iter().any(|statement| {
                position(statement.at) > position(before)
                    && matches!(&statement.kind, StatementKind::Define(definition)
                        if definition.decorators.iter().any(|decorator| {
                            matches!(&decorator.kind, ExpressionKind::Member(receiver, _)
                                if matches!(&receiver.kind, ExpressionKind::Name(name) if name == &binding.text))
                        }))
            })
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
            if frame.slots.contains_key(name)
                || self.graph.in_function(frame.scope)
                    && (local
                        || self
                            .function_locals
                            .get(&frame.scope)
                            .is_some_and(|names| names.contains(name)))
            {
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
                for (expression, decorator) in definition.decorators.iter().zip(decorators).rev() {
                    let registration = matches!(expression.kind, ExpressionKind::Member(..));
                    let callback = match value {
                        Datum::Function(function, None) if registration => Some((scope, function)),
                        _ => None,
                    };
                    let previous = std::mem::replace(&mut self.decorator_argument, callback);
                    self.selected |= registration;
                    let original = match value {
                        Datum::Function(function, None) => Some(function),
                        _ => None,
                    };
                    let applied = self.call(frame, decorator, vec![value], Vec::new());
                    self.decorator_argument = previous;
                    value = applied?;
                    self.selected |= matches!((original, &value), (Some(original), Datum::Function(replacement, None))
                        if original != *replacement && forwarding_wrapper(self.functions[*replacement].definition));
                }
                value
            }
            DefinitionKind::Class if !definition.has_class_keywords() => {
                let dataclass = match definition.decorators.as_slice() {
                    [] => false,
                    [decorator]
                        if definition.bases.is_empty()
                            && matches!(
                                self.expression(frame, decorator)?,
                                Datum::Builtin(Builtin::Dataclass)
                            ) =>
                    {
                        true
                    }
                    _ => return None,
                };
                let mut dataclass_fields = dataclass.then(Vec::new);
                let Binding::Definition(_, body) = self.graph.symbols[target].binding else {
                    return None;
                };
                let base = match definition.bases.as_slice() {
                    [] => Type::Object,
                    [base] => {
                        let Datum::Type(
                            base @ (Type::Source(_) | Type::Object | Type::Abc | Type::EnumBase(_)),
                        ) = self.expression(frame, base)?
                        else {
                            return None;
                        };
                        base
                    }
                    _ => return None,
                };
                let enum_kind = match base {
                    Type::EnumBase(kind) => Some(kind),
                    base => match self.classes.get(&base) {
                        Some(class) if class.dataclass_fields.is_some() => return None,
                        Some(class)
                            if class.enum_kind.is_some()
                                && class
                                    .members
                                    .values()
                                    .any(|value| matches!(value, Datum::EnumMember(..))) =>
                        {
                            return None;
                        }
                        Some(class) => class.enum_kind,
                        None => None,
                    },
                };
                let mut abstract_methods = match base {
                    Type::Abc => Some(BTreeSet::new()),
                    Type::Source(_) => self.classes.get(&base)?.abstract_methods.clone(),
                    _ => None,
                };
                let class = Type::Source(target);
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
                                || !dataclass
                                    && annotation.as_ref().is_some_and(|annotation| {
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
                            if let Some(methods) = &mut abstract_methods {
                                methods.remove(name.text.as_str());
                            }
                            if let Some(fields) = &mut dataclass_fields {
                                let annotation = annotation.as_ref()?;
                                if !matches!(
                                    self.expression(class_frame, annotation)?,
                                    Datum::Type(Type::String | Type::Int | Type::Bool)
                                ) || !matches!(
                                    value,
                                    Datum::Text(_) | Datum::Int(_) | Datum::Bool(_) | Datum::None
                                ) {
                                    return None;
                                }
                                fields.push((name.text.clone(), value.clone()));
                                self.bind(class_frame, name, value)?;
                                continue;
                            }
                            let value = if let Some(kind) = enum_kind {
                                let Datum::Int(number) = value else {
                                    return None;
                                };
                                if annotation.is_some()
                                    || !name
                                        .text
                                        .as_bytes()
                                        .first()
                                        .is_some_and(u8::is_ascii_uppercase)
                                    || !name.text.bytes().all(|b| {
                                        b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_'
                                    })
                                    || kind == EnumKind::Flag
                                        && !(number > 0 && (number as u64).is_power_of_two())
                                {
                                    return None;
                                }
                                let binding = self.binding(body, name)?;
                                self.read.insert(binding);
                                self.edges
                                    .insert((scope, binding, "enum_member_declaration"));
                                Datum::EnumMember(class, number)
                            } else if matches!(
                                value,
                                Datum::Table(_)
                                    | Datum::Text(_)
                                    | Datum::Int(_)
                                    | Datum::Bool(_)
                                    | Datum::None
                                    | Datum::Function(_, None)
                                    | Datum::StaticFunction(_)
                            ) || matches!(&value, Datum::Tuple(items) if items.iter().all(|item|
                                matches!(item, Datum::None | Datum::Int(_) | Datum::Bool(_) | Datum::Text(_))))
                            {
                                value
                            } else {
                                return None;
                            };
                            self.bind(class_frame, name, value)?;
                            continue;
                        }
                        _ => return None,
                    };
                    let name = method.name.text.as_str();
                    if abstract_methods.is_some() && is_private_name(name) {
                        return None;
                    }
                    if enum_kind.is_some()
                        && (name.starts_with('_')
                            || matches!(name, "name" | "value")
                            || !method.decorators.is_empty())
                    {
                        return None;
                    }
                    if dataclass && matches!(name, "__init__" | "__getattr__") {
                        return None;
                    }
                    let descriptor = match method.decorators.as_slice() {
                        [] => None,
                        [decorator] if !name.starts_with("__") => {
                            Some(self.expression(class_frame, decorator)?)
                        }
                        _ => return None,
                    };
                    if name.starts_with("__")
                        && !matches!(name, "__init__" | "__init_subclass__" | "__get__")
                        && !(dataclass && name == "__setattr__")
                        && !(name == "__getattr__" && bounded_missing_attribute_hook(method))
                        && !is_private_name(name)
                    {
                        return None;
                    }
                    let member = self.binding(body, &method.name)?;
                    let mut value = self.function(class_frame, frame, member, method)?;
                    if let Some(methods) = &mut abstract_methods {
                        methods.remove(name);
                    }
                    if let Some(Datum::Function(parent, _) | Datum::StaticFunction(parent)) =
                        self.class_slot(base, name)?
                    {
                        self.record_abi_contract(scope, self.functions[parent].target);
                        self.record_abi_contract(scope, member);
                    }
                    if let Some(descriptor) = descriptor {
                        let Datum::Function(function, None) = value else {
                            return None;
                        };
                        value = match descriptor {
                            Datum::Builtin(Builtin::Property) => Datum::Property(function),
                            Datum::Builtin(Builtin::StaticMethod) => {
                                Datum::StaticFunction(function)
                            }
                            Datum::Builtin(Builtin::AbstractMethod) => {
                                abstract_methods.as_mut()?.insert(Rc::from(name));
                                self.record_abi_contract(scope, member);
                                Datum::Function(function, None)
                            }
                            Datum::Type(class @ Type::Source(_))
                                if matches!(
                                    self.class_slot(class, "__get__")?,
                                    Some(Datum::Function(_, None))
                                ) =>
                            {
                                self.call(
                                    class_frame,
                                    Datum::Type(class),
                                    vec![Datum::Function(function, None)],
                                    Vec::new(),
                                )?
                            }
                            _ => return None,
                        };
                    }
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
                let name = Rc::from(definition.name.text.as_str());
                if self
                    .classes
                    .insert(
                        class,
                        Class {
                            name,
                            base,
                            members,
                            enum_kind,
                            dataclass_fields,
                            abstract_methods,
                        },
                    )
                    .is_some()
                {
                    return None;
                }
                self.selected |= enum_kind.is_some();
                self.selected |= dataclass;
                if let Type::Source(parent) = base {
                    self.edges.insert((scope, parent, "base_class"));
                    if let Datum::SubclassHook(_, Some(hook)) = self.subclass_hook(class, base)? {
                        self.selected = true;
                        let target = self.functions[hook].target;
                        self.edges.insert((scope, target, "subclass_hook"));
                        self.call(
                            frame,
                            Datum::SubclassHook(class, Some(hook)),
                            Vec::new(),
                            Vec::new(),
                        )?;
                    }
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
        if !definition
            .annotations
            .iter()
            .all(|annotation| self.source_annotation(defaults_frame, annotation))
        {
            return None;
        }
        let scope = self.graph.symbols[target].scope;
        let alternatives = self.graph.scopes[scope]
            .names
            .get(definition.name.text.as_str())
            .into_iter()
            .flatten()
            .filter(|&&id| matches!(self.graph.symbols[id].binding, Binding::Definition(..)))
            .nth(1)
            .is_some();
        let body_without_docstring = body_without_docstring(definition);
        let documented_default = body_without_docstring.len() < definition.body.len()
            && matches!(
                body_without_docstring,
                [Statement {
                    kind: StatementKind::Return(Some(Expression {
                        kind: ExpressionKind::Text(_)
                            | ExpressionKind::Scalar(_)
                            | ExpressionKind::Bool(_)
                            | ExpressionKind::None,
                        ..
                    })),
                    ..
                }]
            );
        if alternatives
            || documented_default
            || definition.has_variadic_positional_parameter
            || definition.has_variadic_keyword_parameter
        {
            self.record_abi_contract(self.frames[defaults_frame].scope, target);
        }
        self.function_locals
            .entry(body)
            .or_insert_with(|| namespace_bound_and_free_names(definition, false).0);
        let id = self.functions.len();
        self.functions.push(Function {
            target,
            body,
            parent,
            definition,
            defaults,
            passthrough_factory,
            attributes: BTreeMap::new(),
        });
        Some(Datum::Function(id, None))
    }

    fn record_abi_contract(&mut self, scope: ScopeId, target: SymbolId) {
        let symbol = &self.graph.symbols[target];
        if symbol.name.text.starts_with('_')
            && matches!(symbol.binding, Binding::Definition(definition, _)
                if definition.parameters.iter().any(|parameter| !matches!(parameter.text.as_str(), "self" | "cls")))
        {
            self.edges.insert((scope, target, ABI_CONTRACT));
            self.selected = true;
        }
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
                Datum::Function(..)
                    | Datum::ReflectedFunction(..)
                    | Datum::EnumMethod(..)
                    | Datum::PartialFunction(..)
                    | Datum::Type(Type::Source(_))
                    | Datum::SubclassHook(..)
                    | Datum::Builtin(Builtin::SimpleNamespace)
            )
        {
            return None;
        }
        let caller = self.frames[frame].scope;
        for value in args.iter().chain(keywords.iter().map(|(_, value)| value)) {
            if let Datum::Function(callback, _) | Datum::ReflectedFunction(callback, _) = value {
                self.record_abi_contract(caller, self.functions[*callback].target);
            }
        }
        match callable {
            Datum::NullaryFunction(id) if args.is_empty() && self.depth < DEPTH => {
                let (parent, body) = self.nullary_functions[id];
                self.selected = true;
                self.depth += 1;
                let value = self.expression(parent, body);
                self.depth -= 1;
                value
            }
            Datum::PartialFunction(function, receiver, prefix) => {
                let mut supplied = prefix.to_vec();
                supplied.append(&mut args);
                self.call(
                    frame,
                    Datum::Function(function, receiver),
                    supplied,
                    keywords,
                )
            }
            Datum::EnumMethod(function, class, value) => {
                args.insert(0, Datum::EnumMember(class, value));
                self.call(frame, Datum::Function(function, None), args, keywords)
            }
            Datum::Function(function, receiver) | Datum::ReflectedFunction(function, receiver) => {
                if self.depth >= DEPTH {
                    return None;
                }
                if let Some(receiver) = receiver {
                    args.insert(0, Datum::Instance(receiver));
                }
                let function = &self.functions[function];
                let Some(supplied) = function.bind_arguments(args, keywords) else {
                    if self.unbounded_attribute.is_some() {
                        self.raised = Some(ProvenException::Other);
                    }
                    return None;
                };
                let Function {
                    body,
                    parent,
                    target,
                    definition,
                    ..
                } = *function;
                let scope = self.frames[frame].scope;
                let deferred_generator = definition.is_generator
                    && matches!(
                        body_without_docstring(definition),
                        [Statement {
                            kind: StatementKind::ModuleSubclassYield { .. }
                                | StatementKind::DirectorySuffixYield { .. },
                            ..
                        }]
                    );
                if definition.is_generator && !deferred_generator {
                    self.edges.insert((scope, target, "type_reference"));
                    return Some(Datum::Generator);
                }
                self.selected |= function.passthrough_factory;
                let kind = if matches!(callable, Datum::ReflectedFunction(..)) {
                    REFLECTED_CALL
                } else {
                    CALL
                };
                self.edges.insert((
                    scope,
                    target,
                    if deferred_generator {
                        "type_reference"
                    } else {
                        kind
                    },
                ));
                let child = self.frames.len();
                self.frames.push(Frame {
                    scope: body,
                    parent: Some(parent),
                    slots: BTreeMap::new(),
                });
                for (parameter, value) in supplied {
                    self.bind(child, parameter, value)?;
                }
                if deferred_generator {
                    return Some(Datum::DeferredGenerator(child, target));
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
            Datum::ExceptionType(error)
                if args.is_empty()
                    || error == ProvenException::AttributeError
                        && matches!(args.as_slice(), [Datum::Text(_)]) =>
            {
                Some(Datum::Exception(error))
            }
            Datum::Type(class @ (Type::Source(_) | Type::Dynamic(_))) => {
                if self
                    .classes
                    .get(&class)
                    .is_some_and(|definition| definition.enum_kind.is_some())
                {
                    return None;
                }
                if self
                    .classes
                    .get(&class)?
                    .abstract_methods
                    .as_ref()
                    .is_some_and(|names| !names.is_empty())
                {
                    self.raised = Some(ProvenException::Other);
                    return None;
                }
                if let Type::Source(class) = class {
                    self.edges.insert((self.frames[frame].scope, class, CALL));
                }
                let instance = self.instances.len();
                self.instances.push(Instance {
                    class,
                    fields: BTreeMap::new(),
                });
                let fields = self.classes.get(&class)?.dataclass_fields.clone();
                if let Some(fields) = fields {
                    self.initialize_dataclass(frame, instance, fields, args, keywords)?;
                } else if let Some(initializer) = self.class_slot(class, "__init__")? {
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
            Datum::Builtin(Builtin::Print)
                if args
                    .iter()
                    .all(|value| self.display_without_dispatch(value, 0)) =>
            {
                Some(Datum::None)
            }
            Datum::Builtin(Builtin::Super) if args.is_empty() => {
                if let Some(instance) = self.object_setter_receiver(frame) {
                    return Some(Datum::ObjectSuper(instance));
                }
                let (owner, actual) = self.subclass_receiver(frame)?;
                let Datum::Tuple(lineage) = self.mro(actual)? else {
                    return None;
                };
                if !lineage
                    .iter()
                    .any(|base| matches!(base, Datum::Type(base) if *base == owner))
                {
                    return None;
                }
                Some(Datum::SubclassSuper(self.classes.get(&owner)?.base, actual))
            }
            Datum::ObjectSetAttribute(instance) => {
                let [Datum::Text(member), value] = args.as_slice() else {
                    return None;
                };
                self.store_instance_field(instance, member, value.clone())?;
                Some(Datum::None)
            }
            Datum::SubclassHook(_, None) if args.is_empty() && keywords.is_empty() => {
                Some(Datum::None)
            }
            Datum::SubclassHook(class, Some(hook)) if args.is_empty() => {
                self.call(
                    frame,
                    Datum::Function(hook, None),
                    vec![Datum::Type(class)],
                    keywords,
                )?;
                Some(Datum::None)
            }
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
            Datum::SecondArgumentIdentity if args.len() == 2 => args.pop(),
            Datum::Builtin(Builtin::SimpleNamespace)
                if args.is_empty() && keywords.len() <= ITEMS =>
            {
                let mut fields = BTreeMap::new();
                for (name, value) in keywords {
                    if name.starts_with("__") || fields.insert(name.to_owned(), value).is_some() {
                        return None;
                    }
                }
                Some(Datum::Namespace(Rc::new(fields)))
            }
            Datum::Builtin(Builtin::Setattr) if self.allow_shared_mutation => {
                let [Datum::Instance(instance), Datum::Text(member), value] = args.as_slice()
                else {
                    return None;
                };
                self.assign_instance_field(frame, *instance, member, value.clone())?;
                Some(Datum::None)
            }
            Datum::EmptyDictionaryFactory if args.is_empty() => {
                self.selected = true;
                self.alloc_table(Table::default())
            }
            Datum::Builtin(Builtin::Globals) if args.is_empty() => Some(Datum::GlobalNamespace(
                self.graph.scopes[self.frames[frame].scope].file,
            )),
            Datum::Builtin(Builtin::Locals) if args.is_empty() => {
                let scope = &self.graph.scopes[self.frames[frame].scope];
                let owner = scope.owner?;
                // A top-level function has no enclosing closure or class locals.
                if self.graph.symbols[owner].scope != scope.file
                    || !self.graph.in_function(self.frames[frame].scope)
                {
                    return None;
                }
                self.charge(self.frames[frame].slots.len())?;
                self.local_namespaces
                    .insert(frame, self.frames[frame].slots.clone());
                Some(Datum::LocalNamespace(frame))
            }
            Datum::Builtin(Builtin::Vars) => match args.as_slice() {
                [Datum::Instance(id)] => self.instance_namespace(*id),
                _ => None,
            },
            Datum::Builtin(Builtin::Input)
                if args.is_empty() && !self.stdin_read && self.argv_selector.is_none() =>
            {
                self.stdin_read = true;
                if self.stdin_truth.is_some() {
                    Some(Datum::InputCondition)
                } else {
                    self.external_text()
                }
            }
            Datum::Builtin(Builtin::Input)
                if args.is_empty() && self.stdin_used_for_truth && !self.stdin_after_truth =>
            {
                self.stdin_after_truth = true;
                self.external_text()
            }
            Datum::Builtin(builtin @ (Builtin::Getattr | Builtin::Hasattr)) => {
                self.reflective_lookup(frame, builtin, args)
            }
            Datum::Builtin(Builtin::GetMembers) => {
                let [receiver] = args.as_slice() else {
                    return None;
                };
                let members = self.source_directory(receiver, true)?;
                let scope = self.frames[frame].scope;
                self.edges.extend(
                    members
                        .values()
                        .flatten()
                        .map(|&target| (scope, target, INSPECTED_MEMBER)),
                );
                self.selected = true;
                Some(Datum::Opaque)
            }
            Datum::Builtin(Builtin::Dir) => {
                let [receiver] = args.as_slice() else {
                    return None;
                };
                self.source_directory(receiver, false)
                    .map(Rc::new)
                    .map(Datum::Directory)
            }
            Datum::Builtin(Builtin::List) => match args.as_slice() {
                [Datum::DeferredGenerator(generator, target)] => {
                    self.collect_generator(frame, *generator, *target)
                }
                [items] => self.sequence(items.clone()).map(Datum::List),
                _ => None,
            },
            Datum::Builtin(Builtin::Partial) => {
                let [Datum::Function(function, receiver), prefix @ ..] = args.as_slice() else {
                    return None;
                };
                Some(Datum::PartialFunction(
                    *function,
                    *receiver,
                    Rc::from(prefix),
                ))
            }
            Datum::Builtin(Builtin::XmlRpcDispatcher) if args.is_empty() => {
                let dispatcher = self.xmlrpc_instances.len();
                self.xmlrpc_instances.push(None);
                Some(Datum::XmlRpcDispatcher(dispatcher))
            }
            Datum::Builtin(Builtin::Len) => match args.as_slice() {
                [Datum::Text(text)] => Some(Datum::Int(text.chars().count().try_into().ok()?)),
                [Datum::Tuple(items) | Datum::List(items)] => {
                    Some(Datum::Int(items.len().try_into().ok()?))
                }
                _ => None,
            },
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
            Datum::RegistryText(name) => (Some(name.as_ref()), true),
            Datum::Text(name) => (Some(name.as_ref()), false),
            Datum::AbsentAttribute => (None, false),
            _ => return None,
        };
        if name.is_some_and(|name| name.starts_with("__")) {
            return None;
        }
        if matches!(
            (builtin, receiver, name),
            (Builtin::Hasattr, Datum::FunctoolsModule, Some("cache"))
        ) {
            return Some(Datum::Bool(true));
        }
        let (value, kind) = match (receiver, name) {
            (_, None) => (None, REFLECTED_MEMBER),
            (Datum::Module(module), Some(name)) => (
                self.module_member(*module, name),
                if registry {
                    read_only_registry::MEMBER_READ
                } else {
                    REFLECTED_MEMBER
                },
            ),
            (Datum::Instance(instance), Some(name)) => {
                let value = match self.read_instance_member(frame, *instance, name) {
                    None if self.raised == Some(ProvenException::AttributeError) => {
                        self.recover_attribute_error()?;
                        None
                    }
                    lookup => lookup?,
                };
                (value, REFLECTED_MEMBER)
            }
            (Datum::Object, Some(_)) if !registry && matches!(builtin, Builtin::Getattr) => {
                (None, REFLECTED_MEMBER)
            }
            _ => return None,
        };
        if let Some(Datum::Function(function, _)) = value {
            self.edges.insert((
                self.frames[frame].scope,
                self.functions[function].target,
                kind,
            ));
        } else if matches!(value, Some(Datum::Table(_) | Datum::Tuple(_)))
            && let Datum::Instance(id) = receiver
            && let Some(name) = name
            && !self.instances[*id].fields.contains_key(name)
            && let Some(target) = self.class_data_member(self.instances[*id].class, name)
        {
            self.read.insert(target);
            self.edges
                .insert((self.frames[frame].scope, target, REFLECTED_MEMBER));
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
                    self.raised = Some(ProvenException::AttributeError);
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

    fn partition_attribute_names(
        &mut self,
        frame: usize,
        at: Location,
        receiver: &Datum,
    ) -> Option<Datum> {
        if self.input_consumed || self.input_partition.is_some() || self.argv_max != 0 {
            return None;
        }
        self.input_consumed = true;
        self.unbounded_attribute = Some((self.frames[frame].scope, at));
        match &self.input_choice {
            InputChoice::Discover => {
                let names: Vec<Rc<str>> = match receiver {
                    Datum::Module(module) if self.modules[*module] == ModuleState::Ready => self
                        .frames[*module]
                        .slots
                        .keys()
                        .map(|&name| Rc::from(name))
                        .collect(),
                    Datum::Instance(_) => self
                        .source_directory(receiver, false)?
                        .into_keys()
                        .collect(),
                    Datum::Object if self.stdin_after_truth => Vec::new(),
                    _ => return None,
                };
                if names.len() > 32 {
                    return None;
                }
                self.input_partition = Some(
                    names
                        .into_iter()
                        .filter(|name| !name.starts_with("__"))
                        .collect(),
                );
                self.raised = Some(ProvenException::Other);
                None
            }
            InputChoice::Present(Some(name)) => Some(Datum::Text(name.clone())),
            InputChoice::Present(None) => Some(Datum::AbsentAttribute),
            InputChoice::Missing => None,
        }
    }
    fn collect_generator(
        &mut self,
        caller: usize,
        frame: usize,
        target: SymbolId,
    ) -> Option<Datum> {
        if !self.consumed_generators.insert(frame) {
            return Some(Datum::List(Rc::from([])));
        }
        let Binding::Definition(definition, _) = self.graph.symbols[target].binding else {
            return None;
        };
        let [statement] = body_without_docstring(definition) else {
            return None;
        };
        let result = match &statement.kind {
            StatementKind::ModuleSubclassYield {
                module,
                base,
                builtins,
                ..
            } => self.collect_module_subclasses(frame, module, base, builtins)?,
            StatementKind::DirectorySuffixYield {
                receiver,
                directory,
                prefix,
                starts_at,
                ..
            } => self.collect_directory_suffixes(frame, receiver, directory, prefix, *starts_at)?,
            _ => return None,
        };
        self.edges.insert((self.frames[caller].scope, target, CALL));
        self.selected = true;
        Some(result)
    }

    fn collect_module_subclasses(
        &mut self,
        frame: usize,
        module: &'a Expression,
        base: &'a Expression,
        builtins: &'a [Expression],
    ) -> Option<Datum> {
        let Datum::Module(module) = self.expression(frame, module)? else {
            return None;
        };
        if self.modules[module] != ModuleState::Ready {
            return None;
        }
        let Datum::Type(base @ Type::Source(_)) = self.expression(frame, base)? else {
            return None;
        };
        let actual = builtins
            .iter()
            .map(|expr| self.expression(frame, expr))
            .collect::<Option<Vec<_>>>()?;
        if !matches!(
            actual.as_slice(),
            [
                Datum::Builtin(Builtin::Dir),
                Datum::Builtin(Builtin::Getattr),
                Datum::Builtin(Builtin::IsInstance),
                Datum::Builtin(Builtin::Type),
                Datum::Builtin(Builtin::IsSubclass),
            ]
        ) {
            return None;
        }
        // The implicit attributes of an ordinary initialized module are
        // metadata, not classes. Decline modules that replace those attributes
        // or define lookup hooks. Every other name is in the proven namespace.
        let slots = &self.frames[module].slots;
        if slots.len() > ITEMS || slots.keys().any(|name| name.starts_with("__")) {
            return None;
        }
        let candidates: Vec<_> = slots
            .values()
            .filter_map(|slot| match slot.value {
                Datum::Type(class @ Type::Source(_)) if class != base => {
                    Some((slot.binding, class))
                }
                _ => None,
            })
            .collect();
        self.charge(slots.len())?;
        let mut selected = Vec::new();
        let scope = self.frames[frame].scope;
        for (binding, class) in candidates {
            let Type::Source(symbol) = class else {
                return None;
            };
            let Datum::Tuple(lineage) = self.mro(class)? else {
                return None;
            };
            if lineage
                .iter()
                .any(|value| matches!(value, Datum::Type(class) if *class == base))
            {
                self.read.insert(binding);
                self.edges.insert((scope, symbol, "subclass_discovery"));
                selected.push(Datum::Type(class));
            }
        }
        Some(Datum::List(selected.into()))
    }

    fn collect_directory_suffixes(
        &mut self,
        frame: usize,
        receiver: &'a Expression,
        directory: &'a Expression,
        prefix: &'a Expression,
        starts_at: usize,
    ) -> Option<Datum> {
        if !matches!(
            self.expression(frame, directory)?,
            Datum::Builtin(Builtin::Dir)
        ) {
            return None;
        }
        let receiver = self.expression(frame, receiver)?;
        let directory = self.source_directory(&receiver, false)?;
        let Datum::Text(prefix) = self.expression(frame, prefix)? else {
            return None;
        };
        let selected = Self::directory_partition(&directory, &prefix)?;
        let scope = self.frames[frame].scope;
        let mut suffixes = Vec::new();
        for value in selected.iter() {
            let Datum::Text(name) = value else {
                return None;
            };
            if let Some(Some(target)) = directory.get(name) {
                self.edges.insert((scope, *target, DIRECTORY_MEMBER));
            }
            let suffix = name
                .char_indices()
                .nth(starts_at)
                .map_or("", |(byte, _)| &name[byte..]);
            suffixes.push(Datum::Text(Rc::from(suffix)));
        }
        Some(Datum::List(suffixes.into()))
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
                enum_kind: None,
                dataclass_fields: None,
                abstract_methods: None,
            },
        );
        Some(Datum::Type(class))
    }

    fn class_member(&self, class: Type, name: &str) -> Option<Datum> {
        self.class_slot(class, name).flatten()
    }

    fn class_data_member(&self, mut class: Type, name: &str) -> Option<SymbolId> {
        for _ in 0..DEPTH {
            let Type::Source(symbol) = class else {
                return None;
            };
            let definition = self.classes.get(&class)?;
            if let Some(member) = definition.members.get(name) {
                if !matches!(member, Datum::Table(_) | Datum::Tuple(_)) {
                    return None;
                }
                let Binding::Definition(_, body) = self.graph.symbols[symbol].binding else {
                    return None;
                };
                return self.graph.local(body, name, END);
            }
            class = definition.base;
        }
        None
    }

    fn instance_namespace(&self, id: usize) -> Option<Datum> {
        let class = self.instances[id].class;
        if self.class_slot(class, "__getattr__")?.is_some() {
            return None;
        }
        // Closed source classes cannot replace __dict__, use __slots__,
        // or alter their attribute lookup protocol.
        Some(Datum::InstanceNamespace(id))
    }

    fn initialize_dataclass(
        &mut self,
        frame: usize,
        instance: usize,
        fields: Vec<(String, Datum)>,
        arguments: Vec<Datum>,
        keywords: Vec<(&str, Datum)>,
    ) -> Option<()> {
        if arguments.len() > fields.len() {
            return None;
        }
        let positional = arguments.len();
        let mut values: BTreeMap<_, _> = keywords.into_iter().collect();
        let mut arguments = arguments.into_iter();
        for (index, (field, default)) in fields.into_iter().enumerate() {
            let keyword = values.remove(field.as_str());
            if keyword.is_some() && index < positional {
                return None;
            }
            let value = arguments.next().or(keyword).unwrap_or(default);
            self.assign_instance_field(frame, instance, &field, value)?;
        }
        values.is_empty().then_some(())
    }

    fn object_setter_receiver(&self, frame: usize) -> Option<usize> {
        let frame = &self.frames[frame];
        let symbol = &self.graph.symbols[self.graph.scopes[frame.scope].owner?];
        if symbol.name.text != "__setattr__" {
            return None;
        }
        let Binding::Definition(method, _) = symbol.binding else {
            return None;
        };
        let expected = Type::Source(self.graph.scopes[symbol.scope].owner?);
        let first = method.parameters.first()?;
        let Datum::Instance(id) = frame.slots.get(first.text.as_str())?.value else {
            return None;
        };
        (self.instances[id].class == expected && self.classes.get(&expected)?.base == Type::Object)
            .then_some(id)
    }

    fn assign_instance_field(
        &mut self,
        frame: usize,
        instance: usize,
        member: &str,
        value: Datum,
    ) -> Option<()> {
        match self.class_slot(self.instances[instance].class, "__setattr__")? {
            Some(Datum::Function(setter, None)) => {
                self.call(
                    frame,
                    Datum::Function(setter, Some(instance)),
                    vec![Datum::Text(Rc::from(member)), value],
                    Vec::new(),
                )?;
                Some(())
            }
            None => self.store_instance_field(instance, member, value),
            Some(_) => None,
        }
    }

    fn source_directory(&mut self, receiver: &Datum, inspect: bool) -> Option<DirectoryMembers> {
        let (mut class, fields) = match receiver {
            Datum::Type(class @ Type::Source(_)) => (*class, None),
            Datum::Instance(id) => {
                let instance = &self.instances[*id];
                (instance.class, Some(&instance.fields))
            }
            _ => return None,
        };
        let target = |value: &Datum| match value {
            Datum::Function(function, _) | Datum::StaticFunction(function) => {
                Some(self.functions[*function].target)
            }
            _ => None,
        };
        let mut directory = BTreeMap::new();
        if let Some(fields) = fields {
            directory.extend(
                fields
                    .iter()
                    .map(|(name, value)| (Rc::from(name.as_str()), target(value))),
            );
        }
        let mut steps = directory.len();
        while let Type::Source(owner) = class {
            let source = self.classes.get(&class)?;
            if source.enum_kind.is_some()
                || source.members.contains_key("__getattr__")
                || inspect
                    && source
                        .members
                        .values()
                        .any(|value| matches!(value, Datum::Property(_) | Datum::Instance(_)))
            {
                return None;
            }
            let Binding::Definition(_, body) = self.graph.symbols[owner].binding else {
                return None;
            };
            steps += source.members.len() + 1;
            if steps > ITEMS {
                return None;
            }
            for (name, value) in &source.members {
                directory
                    .entry(name.clone())
                    .or_insert_with(|| target(value).or_else(|| self.graph.local(body, name, END)));
            }
            class = source.base;
        }
        if class != Type::Object {
            return None;
        }
        self.charge(steps)?;
        Some(directory)
    }

    fn filtered_directory(
        &mut self,
        frame: usize,
        targets: &[Name],
        body: &'a [Statement],
        directory: &DirectoryMembers,
    ) -> Option<(Rc<[Datum]>, Option<Datum>)> {
        let [target] = targets else { return None };
        let [
            Statement {
                kind: StatementKind::If {
                    test, otherwise, ..
                },
                ..
            },
        ] = body
        else {
            return None;
        };
        let ExpressionKind::Call {
            function,
            arguments,
            keywords,
        } = &test.kind
        else {
            return None;
        };
        let ExpressionKind::Member(receiver, member) = &function.kind else {
            return None;
        };
        let [prefix] = arguments.as_slice() else {
            return None;
        };
        if member != "startswith"
            || !otherwise.is_empty()
            || !keywords.is_empty()
            || !matches!(&receiver.kind, ExpressionKind::Name(name) if *name == target.text)
            || !matches!(prefix.kind, ExpressionKind::Text(_))
        {
            return None;
        }
        let Datum::Text(prefix) = self.expression(frame, prefix)? else {
            return None;
        };
        let items = Self::directory_partition(directory, &prefix)?;
        // Filtered iterations skip the body but still assign the loop variable.
        let tail = match directory.last_key_value() {
            Some((name, _)) if name.as_ref() > "__" && !name.starts_with("__") => {
                (!name.starts_with(prefix.as_ref())).then(|| Datum::Text(name.clone()))
            }
            // Inherited dunder names may sort last. Their spelling is unknown.
            _ => Some(Datum::Opaque),
        };
        Some((items, tail))
    }

    fn directory_partition(directory: &DirectoryMembers, prefix: &str) -> Option<Rc<[Datum]>> {
        // Every additional inherited name on a plain object starts with "__".
        if "__".starts_with(prefix) || prefix.starts_with("__") {
            return None;
        }
        Some(
            directory
                .keys()
                .filter(|name| name.starts_with(prefix))
                .cloned()
                .map(Datum::Text)
                .collect(),
        )
    }

    fn subclass_receiver(&self, frame: usize) -> Option<(Type, Type)> {
        let frame = &self.frames[frame];
        let owner = self.graph.scopes[frame.scope].owner?;
        let symbol = &self.graph.symbols[owner];
        if symbol.name.text != "__init_subclass__" {
            return None;
        }
        let Binding::Definition(definition, _) = symbol.binding else {
            return None;
        };
        let class = self.graph.scopes[symbol.scope].owner?;
        let parameter = definition.parameters.first()?;
        let Datum::Type(actual) = frame.slots.get(parameter.text.as_str())?.value else {
            return None;
        };
        Some((Type::Source(class), actual))
    }

    fn subclass_hook(&self, actual: Type, base: Type) -> Option<Datum> {
        let hook = match self.class_slot(base, "__init_subclass__")? {
            Some(Datum::Function(id, None)) => Some(id),
            Some(_) => return None,
            None => None,
        };
        Some(Datum::SubclassHook(actual, hook))
    }

    fn class_slot(&self, mut class: Type, name: &str) -> Option<Option<Datum>> {
        for _ in 0..DEPTH {
            if class == Type::Abc && name == "_abc_impl" {
                return None;
            }
            if matches!(class, Type::Object | Type::Abc | Type::EnumBase(_)) {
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
                    Datum::StaticFunction(function) => Datum::Function(function, None),
                    Datum::SecondArgumentIdentity => Datum::Identity,
                    value => value,
                }),
        )
    }

    fn read_descriptor(
        &mut self,
        frame: usize,
        value: Datum,
        instance: Option<usize>,
        class: Type,
    ) -> Option<Datum> {
        let Datum::Instance(descriptor) = value else {
            return Some(value);
        };
        let slot = self.class_slot(self.instances[descriptor].class, "__get__")?;
        match slot {
            Some(Datum::Function(getter, None)) => {
                let actual = instance.map_or(Datum::None, Datum::Instance);
                self.call(
                    frame,
                    Datum::Function(getter, Some(descriptor)),
                    vec![actual, Datum::Type(class)],
                    Vec::new(),
                )
            }
            None => Some(value),
            Some(_) => None,
        }
    }

    fn store_instance_field(&mut self, id: usize, name: &str, value: Datum) -> Option<()> {
        if matches!(
            self.class_slot(self.instances[id].class, name)?,
            Some(Datum::Property(_))
        ) {
            return None;
        }
        let fields = &mut self.instances[id].fields;
        if name.starts_with("__") || fields.len() == ITEMS && !fields.contains_key(name) {
            return None;
        }
        fields.insert(name.to_owned(), value);
        Some(())
    }

    fn sequence(&mut self, value: Datum) -> Option<Rc<[Datum]>> {
        match value {
            Datum::Tuple(items) | Datum::List(items) => Some(items),
            Datum::CallbackList(list) => {
                self.charge(self.callback_lists[list].len())?;
                Some(self.callback_lists[list].clone().into())
            }
            _ => None,
        }
    }

    fn read_instance_member(
        &mut self,
        frame: usize,
        id: usize,
        name: &str,
    ) -> Option<Option<Datum>> {
        let class = self.instances[id].class;
        let value = if let Some(Datum::Property(getter)) = self.class_slot(class, name)? {
            self.call(
                frame,
                Datum::Function(getter, Some(id)),
                Vec::new(),
                Vec::new(),
            )
            .map(Some)
        } else if let Some(member) = self.instance_member(id, name)? {
            self.selected |= matches!(member, Datum::Instance(_));
            if self.instances[id].fields.contains_key(name) {
                return Some(Some(member));
            }
            if matches!(member, Datum::Tuple(_))
                && let Some(target) = self.class_data_member(class, name)
            {
                self.read.insert(target);
            }
            self.read_descriptor(frame, member, Some(id), class)
                .map(Some)
        } else {
            Some(None)
        };
        if matches!(value, Some(Some(_)))
            || value.is_none() && self.raised != Some(ProvenException::AttributeError)
        {
            return value;
        }
        let Some(Datum::Function(hook, None)) = self.class_member(class, "__getattr__") else {
            return value;
        };
        if value.is_none() {
            self.recover_attribute_error()?;
        }
        self.selected = true;
        self.call(
            frame,
            Datum::Function(hook, Some(id)),
            vec![Datum::Text(Rc::from(name))],
            Vec::new(),
        )
        .map(Some)
    }

    fn recover_attribute_error(&mut self) -> Option<()> {
        self.raised = None;
        // A subsequent import could rerun a failed initializer.
        (!self
            .modules
            .contains(&ModuleState::Failed(ProvenException::AttributeError)))
        .then_some(())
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
            (Datum::CallbackList(list), "append", [value]) if self.allow_shared_mutation => {
                self.extend_callbacks(frame, list, std::slice::from_ref(value))
            }
            (Datum::CallbackList(list), "extend", [sequence]) if self.allow_shared_mutation => {
                let values = self.sequence(sequence.clone())?;
                self.charge(values.len())?;
                self.extend_callbacks(frame, list, &values)
            }
            (Datum::XmlRpcDispatcher(dispatcher), "register_instance", [Datum::Instance(id)])
                if self.allow_shared_mutation =>
            {
                self.xmlrpc_instances[dispatcher] = Some(*id);
                self.selected = true;
                Some(Datum::None)
            }
            (
                Datum::XmlRpcDispatcher(dispatcher),
                "_dispatch",
                [Datum::Text(name), Datum::Tuple(args)],
            ) if skarmory_python::simple_name(name) && !name.starts_with('_') => {
                let id = self.xmlrpc_instances[dispatcher]?;
                let class = self.instances[id].class;
                if self.instance_member(id, "_dispatch")?.is_some()
                    || self.class_slot(class, "__getattr__")?.is_some()
                {
                    return None;
                }
                let Datum::Function(function, receiver) =
                    self.read_instance_member(frame, id, name)??
                else {
                    return None;
                };
                self.call(
                    frame,
                    Datum::ReflectedFunction(function, receiver),
                    args.to_vec(),
                    Vec::new(),
                )
            }
            (Datum::Table(id), "copy", []) => self.copy_table(id),
            (Datum::Table(id), "values", []) => Some(Datum::TableValues(id)),
            (Datum::Table(id), "items", []) => Some(Datum::TableItems(id)),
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
            (Datum::Text(text), "startswith", [Datum::Text(prefix)]) => {
                Some(Datum::Bool(text.starts_with(prefix.as_ref())))
            }
            (
                Datum::Text(template),
                "format",
                [Datum::Text(value) | Datum::RegistryText(value)],
            ) => interpolate(&template, "{}", &['{', '}'], value),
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

    fn extend_callbacks(&mut self, frame: usize, list: usize, values: &[Datum]) -> Option<Datum> {
        let items = &mut self.callback_lists[list];
        if items.len() + values.len() > ITEMS {
            return None;
        }
        items.extend_from_slice(values);
        if let Some((scope, callback)) = self.decorator_argument
            && values
                .iter()
                .any(|value| matches!(value, Datum::Function(id, None) if *id == callback))
        {
            self.registrations
                .insert((scope, self.functions[callback].target, list));
        }
        let scope = self.frames[frame].scope;
        for value in values {
            if let Datum::Function(id, Some(_)) | Datum::ReflectedFunction(id, Some(_)) = value {
                self.registrations
                    .insert((scope, self.functions[*id].target, list));
            }
        }
        Some(Datum::None)
    }

    fn external_text(&mut self) -> Option<Datum> {
        if matches!(self.input_choice, InputChoice::Missing) {
            self.raised = Some(ProvenException::Other);
            None
        } else {
            Some(Datum::InputText)
        }
    }

    fn display_without_dispatch(&mut self, value: &Datum, depth: usize) -> bool {
        if depth >= 8 || self.charge(1).is_none() {
            return false;
        }
        match value {
            Datum::Tuple(items) | Datum::List(items) => items
                .iter()
                .all(|item| self.display_without_dispatch(item, depth + 1)),
            _ => displayable(value),
        }
    }

    fn command_line_argument(&mut self, index: i64) -> Option<Datum> {
        let index = usize::try_from(index)
            .ok()
            .filter(|index| (1..=8).contains(index))?;
        self.argv_max = self.argv_max.max(index);
        if self.argv_limit.is_some_and(|limit| index > limit) {
            self.raised = Some(ProvenException::Other);
            return None;
        }
        if *self.argv_selector.get_or_insert(index) == index {
            self.external_text()
        } else {
            // Other arguments are exact strings with unknown contents. They
            // can flow to data positions, but cannot select dispatch targets.
            Some(Datum::TextResult)
        }
    }

    fn compare_input(&mut self, text: Rc<str>) -> Option<bool> {
        if self.input_consumed && !self.input_comparison {
            return None;
        }
        self.input_consumed = true;
        self.input_comparison = true;
        match &self.input_choice {
            InputChoice::Discover => {
                let keys = self.input_partition.get_or_insert_with(Vec::new);
                if !keys.contains(&text) {
                    if keys.len() == 32 {
                        return None;
                    }
                    keys.push(text);
                }
                Some(false)
            }
            InputChoice::Present(value) => Some(value.as_ref() == Some(&text)),
            InputChoice::Missing => None,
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
            ExpressionKind::Operands(items) | ExpressionKind::BitwiseUnion(items)
                if items.len() <= 8 =>
            {
                items
                    .iter()
                    .all(|item| self.builtin_annotation(frame, item, depth + 1))
            }
            ExpressionKind::Subscript { value, index } => {
                matches!(&value.kind, ExpressionKind::Name(name) if matches!(self.lookup(frame, name),
                    Some(Datum::Type(Type::Tuple)) | Some(Datum::Builtin(Builtin::Dict))))
                    && self.builtin_annotation(frame, index, depth + 1)
            }
            _ => false,
        }
    }

    fn source_annotation(&mut self, frame: usize, annotation: &'a Expression) -> bool {
        match &annotation.kind {
            ExpressionKind::BitwiseUnion(arms) => {
                let [left, right] = arms.as_slice() else {
                    return false;
                };
                if !arms
                    .iter()
                    .all(|arm| matches!(arm.kind, ExpressionKind::Name(_) | ExpressionKind::None))
                {
                    return false;
                }
                matches!(
                    (self.expression(frame, left), self.expression(frame, right)),
                    (Some(Datum::Type(_)), Some(Datum::Type(_) | Datum::None))
                        | (Some(Datum::None), Some(Datum::Type(_)))
                )
            }
            ExpressionKind::Subscript { value, index }
                if matches!(value.kind, ExpressionKind::Name(_)) =>
            {
                matches!(
                    self.expression(frame, value),
                    Some(Datum::IterableAnnotation)
                ) && matches!(index.kind, ExpressionKind::Name(_))
                    && matches!(self.expression(frame, index), Some(Datum::Type(_)))
            }
            ExpressionKind::Name(_) | ExpressionKind::None => {
                matches!(
                    self.expression(frame, annotation),
                    Some(Datum::Type(_)) | Some(Datum::None)
                )
            }
            _ => false,
        }
    }

    fn expression(&mut self, frame: usize, expr: &'a Expression) -> Option<Datum> {
        self.evaluate_expression(frame, expr, false)
    }

    fn evaluate_expression(
        &mut self,
        frame: usize,
        expr: &'a Expression,
        discard_result: bool,
    ) -> Option<Datum> {
        self.charge(1)?;
        let scope = self.frames[frame].scope;
        let file = self.graph.scopes[scope].file;
        let facts = &self.graph.files[file].facts.registry_syntax;
        match &expr.kind {
            ExpressionKind::IterationVariable(binding) => self
                .iteration_values
                .iter()
                .rev()
                .find(|(owner, at, _)| *owner == scope && *at == position(*binding))
                .map(|(_, _, value)| value.clone()),
            ExpressionKind::Comprehension {
                form,
                iterators,
                elements,
            } => {
                let mut output = Vec::new();
                match (form, elements.as_slice()) {
                    (ComprehensionForm::Dictionary, [_, _]) | (ComprehensionForm::List, [_]) => {}
                    _ => return None,
                }
                self.collect_comprehension(frame, iterators, elements, &mut output)?;
                if member_list_projection(expr)
                    && output.iter().all(|item| matches!(item, Datum::Text(_)))
                {
                    self.selected = true;
                }
                match form {
                    ComprehensionForm::Dictionary => {
                        let Datum::Table(table) = self.alloc_table(Table::default())? else {
                            unreachable!()
                        };
                        let (pairs, []) = output.as_chunks::<2>() else {
                            return None;
                        };
                        for [key, value] in pairs {
                            let key = self.key(key.clone(), 0)?;
                            self.edit(table, key, Some(value.clone()))?;
                        }
                        Some(Datum::Table(table))
                    }
                    ComprehensionForm::List => Some(Datum::List(output.into())),
                    _ => None,
                }
            }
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
            ExpressionKind::IntegerHexFormat { value, width } => {
                let Datum::Int(value) = self.expression(frame, value)? else {
                    return None;
                };
                let magnitude = value.unsigned_abs();
                let text = if value < 0 {
                    format!("-{magnitude:0digits$x}", digits = width.saturating_sub(1))
                } else {
                    format!("{magnitude:0width$x}")
                };
                Some(Datum::Text(text.into()))
            }
            ExpressionKind::Scalar(Some(value)) => Some(Datum::Int(*value)),
            ExpressionKind::Scalar(None) if facts.bytes_at(expr.at).is_some() => Some(Datum::Bytes),
            ExpressionKind::Bool(value) => Some(Datum::Bool(*value)),
            ExpressionKind::None => Some(Datum::None),
            ExpressionKind::ConstantLambda | ExpressionKind::NullaryConstantLambda => {
                Some(Datum::Opaque)
            }
            ExpressionKind::VariadicIdentityFactoryLambda => Some(Datum::IdentityFactory),
            ExpressionKind::IdentityLambda => Some(Datum::Identity),
            ExpressionKind::SecondArgumentIdentityLambda => Some(Datum::SecondArgumentIdentity),
            ExpressionKind::DeferredLambda(body) if matches!(&body.kind, ExpressionKind::Dictionary(items) if items.is_empty()) => {
                Some(Datum::EmptyDictionaryFactory)
            }
            ExpressionKind::DeferredLambda(body) => {
                let id = self.nullary_functions.len();
                self.nullary_functions.push((frame, body));
                Some(Datum::NullaryFunction(id))
            }
            ExpressionKind::Sequence { items, list: true } if items.is_empty() => {
                let list = self.callback_lists.len();
                self.callback_lists.push(Vec::new());
                Some(Datum::CallbackList(list))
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
                Datum::Namespace(fields) if !member.starts_with("__") => {
                    fields.get(member).cloned()
                }
                Datum::Function(function, None) if !member.starts_with("__") => {
                    self.functions[function].attributes.get(member).cloned()
                }
                Datum::BuiltinsModule => self.builtin(member),
                Datum::ImportlibModule if member == "import_module" => {
                    Some(Datum::Builtin(Builtin::ImportModule))
                }
                Datum::InspectModule if member == "getmembers" => {
                    Some(Datum::Builtin(Builtin::GetMembers))
                }
                Datum::FunctoolsModule if member == "partial" => {
                    Some(Datum::Builtin(Builtin::Partial))
                }
                Datum::SysModule if member == "argv" => Some(Datum::Argv),
                Datum::SysModule if member == "modules" => Some(Datum::SysModules),
                Datum::SubclassSuper(base, actual) if member == "__init_subclass__" => {
                    self.subclass_hook(actual, base)
                }
                Datum::ObjectSuper(instance) if member == "__setattr__" => {
                    Some(Datum::ObjectSetAttribute(instance))
                }
                Datum::Instance(id) if member == "__dict__" => self.instance_namespace(id),
                Datum::EnumMember(_, value) if member == "value" => Some(Datum::Int(value)),
                Datum::EnumMember(class, value)
                    if skarmory_python::simple_name(member) && !member.starts_with('_') =>
                {
                    let Datum::Function(function, None) = self.class_member(class, member)? else {
                        return None;
                    };
                    Some(Datum::EnumMethod(function, class, value))
                }
                Datum::Instance(id) if !member.starts_with("__") => {
                    let value = self.read_instance_member(frame, id, member)?;
                    if value.is_none() && self.decorator_argument.is_some() {
                        // A bounded registration call reached ordinary attribute
                        // lookup on its actual receiver. A missing member ends
                        // this initializer before its decorated name is bound.
                        self.raised = Some(ProvenException::Other);
                    }
                    value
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
                        Type::Abc => "ABC",
                        Type::EnumBase(kind) => match kind {
                            EnumKind::Enum => "Enum",
                            EnumKind::IntEnum => "IntEnum",
                            EnumKind::Flag => "Flag",
                        },
                        id @ (Type::Source(_) | Type::Dynamic(_)) => &self.classes.get(&id)?.name,
                    };
                    Some(Datum::Text(Rc::from(name)))
                }
                Datum::Type(class @ (Type::Source(_) | Type::Dynamic(_)))
                    if !member.starts_with("__") =>
                {
                    let value = self.class_slot(class, member)?;
                    if value.is_none()
                        && self
                            .subclass_receiver(frame)
                            .is_some_and(|(_, actual)| actual == class)
                    {
                        self.raised = Some(ProvenException::Other);
                    }
                    let value = match value? {
                        Datum::StaticFunction(function) => Datum::Function(function, None),
                        value => value,
                    };
                    self.read_descriptor(frame, value, None, class)
                }
                receiver @ (Datum::Table(_)
                | Datum::CallbackList(_)
                | Datum::XmlRpcDispatcher(_)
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
                            if matches!(value, Some(Datum::Function(..))) {
                                self.record_abi_contract(scope, target);
                            }
                        }
                        if value.is_none() && self.steps <= self.step_limit {
                            self.raised = Some(ProvenException::Other);
                        }
                        value.map(|value| match value {
                            Datum::Function(id, receiver) => Datum::ReflectedFunction(id, receiver),
                            value => value,
                        })
                    }
                    (Datum::SysModules, Datum::ModuleName(module)) => Some(Datum::Module(module)),
                    (Datum::LocalNamespace(local), Datum::Text(name)) => {
                        self.selected = true;
                        let Some(slot) = self.local_namespaces.get(&local)?.get(name.as_ref())
                        else {
                            self.raised = Some(ProvenException::Other);
                            return None;
                        };
                        self.read.insert(slot.binding);
                        Some(match slot.value.clone() {
                            Datum::Function(function, receiver) => {
                                Datum::ReflectedFunction(function, receiver)
                            }
                            value => value,
                        })
                    }
                    (Datum::InstanceNamespace(id), Datum::Text(name)) => {
                        self.selected = true;
                        let value = self.instances[id].fields.get(name.as_ref()).cloned();
                        if value.is_none() {
                            self.raised = Some(ProvenException::Other);
                        }
                        value.map(|value| match value {
                            Datum::Function(function, receiver) => {
                                Datum::ReflectedFunction(function, receiver)
                            }
                            value => value,
                        })
                    }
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
                                self.raised = Some(ProvenException::Other);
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
                    (Datum::CallbackList(list), Datum::Int(index)) => self.callback_lists[list]
                        .get(usize::try_from(index).ok()?)
                        .cloned()
                        .map(|value| match value {
                            Datum::Function(function, receiver) => {
                                Datum::ReflectedFunction(function, receiver)
                            }
                            value => value,
                        }),
                    (Datum::Argv, Datum::Int(index)) if index > 0 && !self.stdin_read => {
                        self.command_line_argument(index)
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
                self.selected |= matches!(function, Datum::ReflectedFunction(..));
                let source_function =
                    matches!(function, Datum::Function(..) | Datum::ReflectedFunction(..));
                let mut arguments: Vec<_> = arguments
                    .iter()
                    .map(|argument| {
                        if let Some(value) = self.expression(frame, argument) {
                            return Some(value);
                        }
                        let ExpressionKind::Name(name) = &argument.kind else {
                            return None;
                        };
                        if !source_function
                            || self.raised.is_some()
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
                if discard_result
                    && matches!(function, Datum::Builtin(Builtin::Getattr))
                    && matches!(
                        arguments.as_slice(),
                        [Datum::Object, Datum::InputText, Datum::None]
                    )
                    && keywords.is_empty()
                {
                    // Lookup on a fresh object only exposes builtin members or
                    // the default. Keep the result opaque and let the input
                    // proof account for EOF independently.
                    self.selected = true;
                    return Some(Datum::Opaque);
                }
                if matches!(
                    function,
                    Datum::Builtin(Builtin::Getattr | Builtin::Hasattr)
                ) && let [receiver, name @ Datum::InputText, ..] = arguments.as_mut_slice()
                {
                    *name = self.partition_attribute_names(frame, expr.at, receiver)?;
                }
                self.call(frame, function, arguments, keywords)
            }
            ExpressionKind::ForwardingCall {
                function,
                positional,
                keywords,
            } => {
                let function = self.expression(frame, function)?;
                let Datum::Tuple(positional) = self.expression(frame, positional)? else {
                    return None;
                };
                let Datum::Keywords(keywords) = self.expression(frame, keywords)? else {
                    return None;
                };
                let keywords = keywords
                    .iter()
                    .map(|(name, value)| (name.as_str(), value.clone()))
                    .collect();
                self.call(frame, function, positional.to_vec(), keywords)
            }
            ExpressionKind::KeywordMappingCall {
                function,
                arguments,
                mapping,
            } => {
                let function = self.expression(frame, function)?;
                let positional = arguments
                    .iter()
                    .map(|arg| self.expression(frame, arg))
                    .collect::<Option<Vec<_>>>()?;
                let mapping = self.expression(frame, mapping)?;
                let literal_table = matches!(mapping, Datum::Table(_));
                let mapping = match mapping {
                    Datum::Keywords(keywords) => keywords,
                    Datum::Table(table) => {
                        let table = &self.tables[table];
                        table
                            .order
                            .iter()
                            .map(|key| {
                                let Key::Text(name) = key else {
                                    return None;
                                };
                                Some((name.to_string(), table.entries.get(key)?.clone()))
                            })
                            .collect::<Option<_>>()?
                    }
                    _ => return None,
                };
                let keywords = mapping
                    .iter()
                    .map(|(name, value)| (name.as_str(), value.clone()))
                    .collect::<Vec<_>>();
                self.selected = true;
                if literal_table
                    && let Datum::Function(id, receiver) = function
                    && self.functions[id].definition.simple_positional_parameters
                {
                    let args = receiver
                        .into_iter()
                        .map(Datum::Instance)
                        .chain(positional.iter().cloned())
                        .collect();
                    if self.functions[id]
                        .bind_arguments(args, keywords.clone())
                        .is_none()
                    {
                        // CPython rejects the argument list before the body runs.
                        self.raised = Some(ProvenException::Other);
                        return None;
                    }
                }
                self.call(frame, function, positional, keywords)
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
            ExpressionKind::Boolean { and, values } => {
                let (last, prefix) = values.split_last()?;
                for value in prefix {
                    let value = self.expression(frame, value)?;
                    if self.truth(&value)? != *and {
                        return Some(value);
                    }
                }
                self.expression(frame, last)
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
            ExpressionKind::Compare {
                left,
                right,
                identity: false,
                equal,
            } => {
                let left = self.expression(frame, left)?;
                let right = self.expression(frame, right)?;
                let same = match (left, right) {
                    (Datum::InputText, Datum::Text(text) | Datum::RegistryText(text))
                    | (Datum::Text(text) | Datum::RegistryText(text), Datum::InputText) => {
                        self.compare_input(text)?
                    }
                    (
                        Datum::Text(left) | Datum::RegistryText(left),
                        Datum::Text(right) | Datum::RegistryText(right),
                    ) => left == right,
                    (Datum::Int(left), Datum::Int(right)) => left == right,
                    _ => return None,
                };
                Some(Datum::Bool(same == *equal))
            }
            ExpressionKind::OrderingComparison {
                operator,
                left,
                right,
            } => {
                let order = match (
                    self.expression(frame, left)?,
                    self.expression(frame, right)?,
                ) {
                    (Datum::Int(left), Datum::Int(right)) => left.cmp(&right),
                    (Datum::Text(left), Datum::Text(right)) => left.cmp(&right),
                    _ => return None,
                };
                let result = match operator {
                    Comparison::Less => order.is_lt(),
                    Comparison::LessOrEqual => order.is_le(),
                    Comparison::Greater => order.is_gt(),
                    Comparison::GreaterOrEqual => order.is_ge(),
                    _ => return None,
                };
                Some(Datum::Bool(result))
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
            ExpressionKind::BitwiseUnion(operands) => {
                let [left, right] = operands.as_slice() else {
                    return None;
                };
                let Datum::EnumMember(class, left) = self.expression(frame, left)? else {
                    return None;
                };
                let Datum::EnumMember(other, right) = self.expression(frame, right)? else {
                    return None;
                };
                (class == other && self.classes.get(&class)?.enum_kind == Some(EnumKind::Flag))
                    .then_some(Datum::EnumMember(class, left | right))
            }
            ExpressionKind::Addition(operands) => {
                let [lhs, rhs] = operands.as_slice() else {
                    return None;
                };
                add_values(self.expression(frame, lhs)?, self.expression(frame, rhs)?)
            }
            ExpressionKind::AugmentedAssignment {
                operator,
                left,
                right,
            } => {
                // Read the prior binding before evaluating the operand. Only
                // values with a known immutable result may rebind the name.
                let left = self.expression(frame, left)?;
                let right = self.expression(frame, right)?;
                let value = match (operator, left, right) {
                    (AugmentedOperator::Add, Datum::Tuple(left), Datum::Tuple(right))
                        if left.len() + right.len() <= ITEMS =>
                    {
                        self.charge(left.len() + right.len())?;
                        Some(Datum::Tuple(
                            left.iter().chain(right.iter()).cloned().collect(),
                        ))
                    }
                    (AugmentedOperator::Add, left, right) => add_values(left, right),
                    (AugmentedOperator::Subtract, Datum::Int(left), Datum::Int(right)) => {
                        left.checked_sub(right).map(Datum::Int)
                    }
                    (AugmentedOperator::BitwiseOr, Datum::Int(left), Datum::Int(right)) => {
                        Some(Datum::Int(left | right))
                    }
                    (AugmentedOperator::BitwiseOr, Datum::Bool(left), Datum::Bool(right)) => {
                        Some(Datum::Bool(left | right))
                    }
                    _ => None,
                }?;
                self.selected = true;
                Some(value)
            }
            ExpressionKind::PercentFormat(operands) => {
                let [template, value] = operands.as_slice() else {
                    return None;
                };
                let Datum::Text(template) = self.expression(frame, template)? else {
                    return None;
                };
                let (Datum::Text(value) | Datum::RegistryText(value)) =
                    self.expression(frame, value)?
                else {
                    return None;
                };
                interpolate(&template, "%s", &['%'], &value)
            }
            ExpressionKind::SuffixSlice(operands) | ExpressionKind::PrefixSlice(operands) => {
                let [text, start] = operands.as_slice() else {
                    return None;
                };
                let Datum::Text(text) = self.expression(frame, text)? else {
                    return None;
                };
                let Datum::Int(start) = self.expression(frame, start)? else {
                    return None;
                };
                let count = i64::try_from(text.chars().count()).ok()?;
                let start = if start < 0 {
                    (count + start).max(0)
                } else {
                    start.min(count)
                };
                let byte = text
                    .char_indices()
                    .nth(usize::try_from(start).ok()?)
                    .map_or(text.len(), |(byte, _)| byte);
                let result = if matches!(&expr.kind, ExpressionKind::SuffixSlice(_)) {
                    &text[byte..]
                } else {
                    &text[..byte]
                };
                Some(Datum::Text(Rc::from(result)))
            }
            _ => None,
        }
    }

    fn truth(&mut self, value: &Datum) -> Option<bool> {
        if self.stdin_read
            && !self.input_consumed
            && !self.stdin_after_truth
            && matches!(value, Datum::InputText | Datum::InputCondition)
        {
            self.stdin_used_for_truth = true;
            return self.stdin_truth;
        }
        if matches!(value, Datum::UnknownTruth) {
            self.uncertain_branch = true;
            return self.unknown_truth;
        }
        truth(value)
    }

    fn collect_comprehension(
        &mut self,
        frame: usize,
        iterators: &'a [skarmory_python::phase02::ComprehensionIterator],
        elements: &'a [Expression],
        output: &mut Vec<Datum>,
    ) -> Option<()> {
        let Some((iterator, nested)) = iterators.split_first() else {
            if output.len() / elements.len() == ITEMS {
                return None;
            }
            for element in elements {
                output.push(self.expression(frame, element)?);
            }
            return Some(());
        };
        let value = self.expression(frame, &iterator.iterable)?;
        let mut list_revision = None;
        let mut table_revision = None;
        let items = match value {
            Datum::Tuple(items) | Datum::List(items) => items,
            Datum::CallbackList(list) => {
                let values = &self.callback_lists[list];
                list_revision = Some((list, values.len()));
                values.clone().into()
            }
            Datum::TableItems(id) => {
                let table = &self.tables[id];
                table_revision = Some((id, table.revision));
                table
                    .order
                    .iter()
                    .map(|key| {
                        let Key::Text(name) = key else { return None };
                        let value = table.entries.get(key)?.clone();
                        Some(Datum::Tuple(Rc::from([Datum::Text(name.clone()), value])))
                    })
                    .collect::<Option<Vec<_>>>()?
                    .into()
            }
            Datum::Directory(directory)
                if nested.is_empty()
                    && matches!(elements, [Expression { kind: ExpressionKind::IterationVariable(target), .. }]
                    if position(*target) == position(iterator.target)) =>
            {
                let [test] = iterator.filters.as_slice() else {
                    return None;
                };
                let ExpressionKind::Call {
                    function,
                    arguments,
                    keywords,
                } = &test.kind
                else {
                    return None;
                };
                let ExpressionKind::Member(receiver, method) = &function.kind else {
                    return None;
                };
                let [prefix] = arguments.as_slice() else {
                    return None;
                };
                if method != "startswith"
                    || !keywords.is_empty()
                    || !matches!(receiver.kind, ExpressionKind::IterationVariable(target) if position(target) == position(iterator.target))
                {
                    return None;
                }
                let prefix = match &prefix.kind {
                    ExpressionKind::Text(text) => Rc::from(text.as_str()),
                    ExpressionKind::Member(class, field)
                        if !field.starts_with("__")
                            && matches!(class.kind, ExpressionKind::Name(_)) =>
                    {
                        let Datum::Type(class @ Type::Source(_)) = self.expression(frame, class)?
                        else {
                            return None;
                        };
                        let Datum::Text(prefix) = self.class_slot(class, field)?? else {
                            return None;
                        };
                        prefix
                    }
                    _ => return None,
                };
                Self::directory_partition(&directory, &prefix)?
            }
            _ => return None,
        };
        for item in items.iter().cloned() {
            self.charge(1)?;
            let before = self.iteration_values.len();
            let scope = self.frames[frame].scope;
            if iterator.unpacked_targets.is_empty() {
                self.iteration_values
                    .push((scope, position(iterator.target), item));
            } else {
                let items = self.sequence(item)?;
                if items.len() != iterator.unpacked_targets.len() {
                    return None;
                }
                self.iteration_values.extend(
                    iterator
                        .unpacked_targets
                        .iter()
                        .zip(items.iter())
                        .map(|(target, value)| (scope, position(*target), value.clone())),
                );
            }
            let selected = iterator.filters.iter().try_fold(true, |selected, test| {
                if selected {
                    let value = self.expression(frame, test)?;
                    self.truth(&value)
                } else {
                    Some(false)
                }
            });
            let result = match selected {
                Some(true) => self.collect_comprehension(frame, nested, elements, output),
                Some(false) => Some(()),
                None => None,
            };
            self.iteration_values.truncate(before);
            result?;
            if list_revision.is_some_and(|(list, len)| self.callback_lists[list].len() != len)
                || table_revision.is_some_and(|(id, revision)| self.tables[id].revision != revision)
            {
                return None;
            }
        }
        Some(())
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
                        self.raised = Some(ProvenException::Other);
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
            self.raised = Some(ProvenException::Other);
        }
        value
            .map(|value| match value {
                Datum::Text(text) => Datum::RegistryText(text),
                other => other,
            })
            .or(default)
    }
}

fn interpolate(template: &str, placeholder: &str, syntax: &[char], value: &str) -> Option<Datum> {
    let (prefix, suffix) = template.split_once(placeholder)?;
    if prefix.contains(syntax)
        || suffix.contains(syntax)
        || prefix.len() + value.len() + suffix.len() > SCALAR_BYTES
    {
        return None;
    }
    Some(Datum::Text(format!("{prefix}{value}{suffix}").into()))
}

fn bounded_missing_attribute_hook(method: &Definition) -> bool {
    if !field_dispatch::plain_method(method, 2) {
        return false;
    }
    let [owner, name] = method.parameters.as_slice() else {
        return false;
    };
    let [
        Statement {
            kind: StatementKind::Return(Some(value)),
            ..
        },
    ] = body_without_docstring(method)
    else {
        return false;
    };
    match &value.kind {
        ExpressionKind::Name(_) => true,
        ExpressionKind::Call {
            function,
            arguments,
            keywords,
        } => {
            let [receiver, attribute] = arguments.as_slice() else {
                return false;
            };
            keywords.is_empty()
                && matches!(&function.kind, ExpressionKind::Name(builtin) if builtin == "getattr")
                && matches!(&receiver.kind, ExpressionKind::Member(value, _)
                    if matches!(&value.kind, ExpressionKind::Name(binding) if binding == &owner.text))
                && matches!(&attribute.kind, ExpressionKind::Name(binding) if binding == &name.text)
        }
        _ => false,
    }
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
        Datum::Object
        | Datum::Function(..)
        | Datum::ReflectedFunction(..)
        | Datum::EnumMethod(..) => true,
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
            | Datum::NullaryFunction(_)
    )
}

fn add_values(left: Datum, right: Datum) -> Option<Datum> {
    match (left, right) {
        (Datum::Int(left), Datum::Int(right)) => left.checked_add(right).map(Datum::Int),
        (
            Datum::Text(left) | Datum::RegistryText(left),
            Datum::Text(right) | Datum::RegistryText(right),
        ) => (left.len() + right.len() <= SCALAR_BYTES)
            .then(|| Datum::Text(format!("{left}{right}").into())),
        _ => None,
    }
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
        "locals" => Datum::Builtin(Builtin::Locals),
        "vars" => Datum::Builtin(Builtin::Vars),
        "input" => Datum::Builtin(Builtin::Input),
        "getattr" => Datum::Builtin(Builtin::Getattr),
        "hasattr" => Datum::Builtin(Builtin::Hasattr),
        "setattr" => Datum::Builtin(Builtin::Setattr),
        "property" => Datum::Builtin(Builtin::Property),
        "staticmethod" => Datum::Builtin(Builtin::StaticMethod),
        "super" => Datum::Builtin(Builtin::Super),
        "dir" => Datum::Builtin(Builtin::Dir),
        "isinstance" => Datum::Builtin(Builtin::IsInstance),
        "issubclass" => Datum::Builtin(Builtin::IsSubclass),
        "list" => Datum::Builtin(Builtin::List),
        "len" => Datum::Builtin(Builtin::Len),
        "AttributeError" => Datum::ExceptionType(ProvenException::AttributeError),
        "ValueError" | "RuntimeError" | "NotImplementedError" | "StopIteration" => {
            Datum::ExceptionType(ProvenException::Other)
        }
        _ => return None,
    })
}
