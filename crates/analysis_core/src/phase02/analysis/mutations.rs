//! Statically ordered writes that affect framework identity and discovery.

use super::*;

#[derive(Clone, Ord, PartialOrd, Eq, PartialEq)]
enum ReceiverKey {
    Class(SymbolId),
    Module(String),
    Signal(Object),
    FlaskLoginManager(Object),
    TyperApp(Object),
    FlaskApplication(Object),
    FlaskBase(ObjectKind),
    Fastapi(Object),
    FastapiBase,
    McpServer(Object),
    McpServerBase,
    Future(Object),
}

#[derive(Clone)]
pub(super) enum MemberWriteValue {
    Replacement(Value),
    Deleted,
    Ambiguous,
}

struct Write {
    file: ScopeId,
    at: Location,
    value: MemberWriteValue,
}

struct FlaskLoginEffectCall {
    callee: SymbolId,
    forwarded: Option<Invocation>,
}

#[derive(Clone, Eq, Ord, PartialEq, PartialOrd)]
enum ProofMember {
    Known(String),
    Parameter(String),
    Unknown,
}

#[derive(Clone, Eq, Ord, PartialEq, PartialOrd)]
struct ParameterProofWrite {
    receiver: String,
    member: ProofMember,
}

#[derive(Clone, Copy, Ord, PartialOrd, Eq, PartialEq)]
enum SourceReceiver {
    Class(SymbolId),
    Instance(SymbolId),
    Function(SymbolId),
}

struct SourceWrite {
    scope: ScopeId,
    at: Location,
    member: Option<String>,
}

#[derive(Default)]
pub(super) struct Mutations {
    members: BTreeMap<ReceiverKey, BTreeMap<String, Vec<Write>>>,
    modules: BTreeMap<String, Vec<Write>>,
    command_namespaces: BTreeSet<ScopeId>,
    module_globals: BTreeMap<ScopeId, BTreeMap<String, Vec<Write>>>,
    property_global_writers: BTreeMap<ScopeId, (Location, Value)>,
    property_global_setters: BTreeSet<ScopeId>,
    property_factory_code: BTreeMap<SymbolId, Vec<Write>>,
    flask_global_setters: BTreeSet<ScopeId>,
    command_code: BTreeMap<SymbolId, Vec<Write>>,
    django_command_installers: BTreeSet<(ScopeId, [usize; 2])>,
    flask_login_code: BTreeMap<String, Vec<Write>>,
    flask_login_writers: BTreeMap<SymbolId, Location>,
    flask_login_effect_calls: BTreeMap<(ScopeId, [usize; 2]), FlaskLoginEffectCall>,
    form_table_fields: BTreeMap<SymbolId, BTreeMap<String, Vec<Write>>>,
    unmodeled_class_writes: BTreeSet<SymbolId>,
    deferred_member_writes: BTreeMap<ReceiverKey, BTreeSet<String>>,
    parameter_proof_writes: BTreeMap<SymbolId, Vec<ParameterProofWrite>>,
    source_receiver_writes: BTreeMap<SourceReceiver, Vec<SourceWrite>>,
    framework_escapes: BTreeMap<ReceiverKey, Vec<Write>>,
    modeled: BTreeSet<(ScopeId, [usize; 2])>,
    ordered_typing_protocol: BTreeMap<ScopeId, Value>,
}

pub(super) const JSON_ENCODER_PROVIDERS: &[&str] = &[
    "json.JSONEncoder",
    "json.encoder.JSONEncoder",
    "json._default_encoder",
];
pub(super) const JSON_ENCODER_MEMBERS: &[&str] = &["encode", "iterencode", "default"];
pub(super) const JSON_ENCODER_GLOBALS: &[&str] = &[
    "encode_basestring",
    "encode_basestring_ascii",
    "c_make_encoder",
    "_make_iterencode",
];

fn proof_provider_members() -> impl Iterator<Item = (&'static str, &'static [&'static str])> {
    const MODULE_MEMBERS: &[(&str, &[&str])] = &[
        ("abc", &["ABC", "ABCMeta", "_abc_init", "abstractmethod"]),
        ("abc.ABC", &["__init_subclass__"]),
        ("enum", &["Enum", "EnumMeta", "EnumType"]),
        ("functools", &["cached_property"]),
        ("asyncio", &["new_event_loop"]),
        ("asyncio.events", &["new_event_loop"]),
        ("asyncio.base_events", &["BaseEventLoop"]),
        ("asyncio.tasks", &["Task"]),
        ("asyncio.futures", &["Future"]),
        (
            futures::EVENT_LOOP,
            &["create_task", "run_until_complete", "close"],
        ),
        (
            futures::ASYNC_TASK,
            &["__init__", "add_done_callback", "exception", "cancelled"],
        ),
        (
            futures::ASYNC_FUTURE,
            &["add_done_callback", "exception", "cancelled"],
        ),
        (
            "unittest.TestCase",
            &["__init__", "__new__", "shortDescription"],
        ),
        (
            "unittest.case.TestCase",
            &["__init__", "__new__", "shortDescription"],
        ),
        ("setuptools", &["Command"]),
        ("setuptools._distutils.cmd", &["Command"]),
        ("distutils.core", &["Command"]),
        ("distutils.cmd", &["Command"]),
        ("twisted.web.resource", &["Resource"]),
        ("twisted.web.server", &["Site"]),
        (
            class_protocols::RESOURCE,
            &[
                "__init__",
                "__new__",
                "__init_subclass__",
                "putChild",
                "render",
                "getChildWithDefault",
            ],
        ),
        (class_protocols::SITE, &["__init__"]),
        ("unittest.mock", &["patch", "_patch", "_get_target"]),
        ("unittest.mock._patch", &["start", "__enter__"]),
        (
            "ctypes",
            &[
                "Structure",
                "Union",
                "Array",
                "c_int",
                "c_uint32",
                "c_char",
                "POINTER",
            ],
        ),
        (futures::FUTURE_MODULE, &["Future", "ThreadPoolExecutor"]),
        (
            futures::FUTURE_CLASS,
            &[
                "__init__",
                "__new__",
                "add_done_callback",
                "set_result",
                "set_exception",
                "result",
                "exception",
                "cancelled",
            ],
        ),
        (futures::THREAD_POOL, &["__init__", "__new__", "submit"]),
        (
            "typing",
            &[
                "cast",
                "Any",
                "TypeVar",
                "ForwardRef",
                "Union",
                "_UnionGenericAlias",
                "_type_check",
                "_type_convert",
                "TypedDict",
                "_TypedDictMeta",
                "_is_dunder",
                "_caller",
                "sys",
                "Generic",
                "_GenericAlias",
                "_collect_parameters",
                "Protocol",
                "_ProtocolMeta",
                "_get_protocol_attrs",
                "_no_init_or_replace_init",
            ],
        ),
        (
            "typing.Generic",
            &["__class_getitem__", "__init_subclass__"],
        ),
        ("typing.sys", &["_getframe"]),
        ("typing.Protocol", &["__init_subclass__"]),
        ("time", &["time"]),
        ("time", mock_import_patch::MODULE_LOOKUP_MEMBERS),
        ("os", mock_import_patch::MODULE_LOOKUP_MEMBERS),
        ("json", mock_import_patch::MODULE_LOOKUP_MEMBERS),
        ("sys", &["platform", "stdout", "stderr", "_getframe"]),
        ("sys.stdout", &["write"]),
        ("sys.stderr", &["write"]),
        ("linecache", &["getline"]),
        (
            "builtins",
            &[
                "open",
                "str",
                "print",
                "classmethod",
                "staticmethod",
                "property",
                "setattr",
                "type",
                "globals",
                "dict",
                "vars",
                "ValueError",
                "TypeError",
                "RuntimeError",
                "Exception",
            ],
        ),
        ("builtins", deprecation::WARNING_CATEGORIES),
        ("warnings", deprecation::WARNING_DISPATCH_MEMBERS),
        ("typing_extensions", &["deprecated", "override"]),
        (
            "json",
            &["dump", "dumps", "_default_encoder", "JSONEncoder"],
        ),
        ("json.encoder", &["JSONEncoder"]),
        ("json.encoder", JSON_ENCODER_GLOBALS),
    ];
    MODULE_MEMBERS
        .iter()
        .chain(mock_import_patch::MOCK_PROVIDER_MEMBERS)
        .chain(local_stdlib::COOKIEJAR_MEMBERS)
        .chain(local_stdlib::PATH_JOIN_MEMBERS)
        .copied()
        .chain(
            JSON_ENCODER_PROVIDERS
                .iter()
                .map(|&module| (module, JSON_ENCODER_MEMBERS)),
        )
}

fn proof_mutation_providers(member: &str) -> impl Iterator<Item = &'static str> + '_ {
    proof_provider_members()
        .filter_map(move |(module, members)| members.contains(&member).then_some(module))
}

fn protected_provider_members(provider: &str) -> impl Iterator<Item = &'static str> + '_ {
    proof_provider_members()
        .filter(move |(module, _)| *module == provider)
        .flat_map(|(_, members)| members.iter().copied())
}

fn tracked_provider_member(module: &str, member: &str) -> bool {
    proof_mutation_providers(member).any(|provider| provider == module)
        || matches!(
            (module, member),
            ("typing", "TYPE_CHECKING")
                | ("importlib", "import_module")
                | (
                    "builtins",
                    "getattr" | "__import__" | "KeyError" | "AttributeError"
                )
        )
}

fn tracked_deferred_member(member: &str) -> bool {
    proof_mutation_providers(member).next().is_some()
        || matches!(
            member,
            "__getattr__"
                | "_LAZY"
                | "getattr"
                | "__import__"
                | "KeyError"
                | "AttributeError"
                | "TYPE_CHECKING"
                | "import_module"
        )
}

impl<'a> Graph<'a> {
    #[cfg(test)]
    pub(super) fn property_mutation_audit(&self) -> BTreeSet<String> {
        let mut mutations = BTreeSet::new();
        if self
            .mutations
            .members
            .get(&ReceiverKey::Module("builtins".into()))
            .is_some_and(|members| members.contains_key("property"))
        {
            mutations.insert("builtins.property".into());
        }
        for (&file, globals) in &self.mutations.module_globals {
            if globals.contains_key("property") {
                mutations.insert(format!("{}.*", self.files[file].module));
            }
        }
        mutations
    }

    pub(super) fn index_framework_mutations(&mut self) {
        let track_framework_escapes = self.symbols.iter().any(|symbol| {
            matches!(symbol.binding, Binding::Import(import) if import.level == 0
                && matches!(import.module.split('.').next(), Some("flask" | "flask_login" | "mcp")))
        });
        self.register_settled_import_members();
        self.index_command_namespaces();
        for file in 0..self.files.len() {
            self.index_module_mutations(
                file,
                self.scopes[file].body,
                false,
                track_framework_escapes,
            );
        }
        let reads = std::mem::take(&mut self.read);
        for scope in self.files.len()..self.scopes.len() {
            self.index_deferred_proof_writes(scope, self.scopes[scope].body);
        }
        self.index_ordered_typing_protocol_writes();
        self.index_property_global_setters();
        self.index_parameter_proof_writes();
        self.read = reads;
    }

    fn index_ordered_typing_protocol_writes(&mut self) {
        if !self.terminal_proofs
            || !self.full_phase03_sources
            || self.files.len() != 1
            || !self.native_class_provider_available("typing")
        {
            return;
        }
        let file = 0;
        let body = self.scopes[file].body;
        for pair in body.windows(2) {
            let [write, read] = pair else { unreachable!() };
            let StatementKind::Evaluate(write_call) = &write.kind else {
                continue;
            };
            let StatementKind::Assign {
                names,
                value: Some(read_call),
                annotation: None,
            } = &read.kind
            else {
                continue;
            };
            let [result] = names.as_slice() else { continue };
            let Some((writer, write_scope)) =
                self.closed_nullary_module_call(file, write_call, write.at)
            else {
                continue;
            };
            let Some((reader, read_scope)) =
                self.closed_nullary_module_call(file, read_call, read.at)
            else {
                continue;
            };
            let [operation] = body_without_docstring(writer) else {
                continue;
            };
            let StatementKind::WriteAttribute {
                receiver,
                member,
                value: Some(value),
            } = &operation.kind
            else {
                continue;
            };
            if member != "Protocol"
                || !matches!(self.probe_identity(write_scope, receiver, operation.at),
                    Value::Provider(provider) if provider == "typing")
            {
                continue;
            }
            let Value::Callable(replacement) =
                self.probe_identity(write_scope, value, operation.at)
            else {
                continue;
            };
            let Binding::Definition(class, _) = self.symbols[replacement.target].binding else {
                continue;
            };
            if replacement.verified
                || class.kind != DefinitionKind::Class
                || self.symbols[replacement.target].scope != file
                || !closures::passive_definition(class)
                || self.source_class_may_change(replacement.target, (file, read.at))
            {
                continue;
            }
            let [
                Statement {
                    kind: StatementKind::Define(nested),
                    ..
                },
                Statement {
                    kind:
                        StatementKind::Return(Some(Expression {
                            kind: ExpressionKind::Name(returned),
                            ..
                        })),
                    ..
                },
            ] = body_without_docstring(reader)
            else {
                continue;
            };
            if nested.kind != DefinitionKind::Class
                || &nested.name.text != returned
                || nested.has_class_keywords()
                || !nested.decorators.is_empty()
                || !body.iter().all(|statement| {
                    std::ptr::eq(statement, write)
                        || std::ptr::eq(statement, read)
                        || match &statement.kind {
                            StatementKind::Import(import) => {
                                import.level == 0
                                    && import.member.is_none()
                                    && import.module == "typing"
                                    && position(statement.at) < position(write.at)
                            }
                            StatementKind::Define(definition) => {
                                closures::passive_definition(definition)
                                    && position(statement.at) < position(write.at)
                            }
                            StatementKind::Assign {
                                value:
                                    Some(Expression {
                                        kind: ExpressionKind::Name(name),
                                        ..
                                    }),
                                annotation: None,
                                ..
                            } => name == &result.text && position(statement.at) > position(read.at),
                            _ => false,
                        }
                })
                || !matches!(nested.bases.as_slice(), [Expression {
                    kind: ExpressionKind::Member(module, name), ..
                }] if name == "Protocol" && matches!(self.probe_identity(read_scope, module, nested.name.at),
                    Value::Provider(provider) if provider == "typing"))
            {
                continue;
            }
            if self.foreign_module_member_write("typing", "Protocol", file)
                || self
                    .mutations
                    .members
                    .get(&ReceiverKey::Module("typing".into()))
                    .is_some_and(|members| members.contains_key("Protocol"))
            {
                continue;
            }
            self.mutations
                .ordered_typing_protocol
                .insert(read_scope, Value::Callable(replacement));
            self.mutations
                .modeled
                .insert((write_scope, position(operation.at)));
        }
    }

    fn closed_nullary_module_call(
        &mut self,
        file: ScopeId,
        call: &Expression,
        at: Location,
    ) -> Option<(&'a Definition, ScopeId)> {
        let ExpressionKind::Call {
            function,
            arguments,
            keywords,
        } = &call.kind
        else {
            return None;
        };
        let ExpressionKind::Name(name) = &function.kind else {
            return None;
        };
        if !arguments.is_empty() || !keywords.is_empty() {
            return None;
        }
        let target = self.local(file, name, at)?;
        let Binding::Definition(definition, scope) = self.symbols[target].binding else {
            return None;
        };
        (field_dispatch::plain_method(definition, 0)
            && !self.binding_depends_on_branch(target, at)
            && !self.source_function_may_change(target, (file, at)))
        .then_some((definition, scope))
    }

    fn index_deferred_proof_writes(&mut self, scope: ScopeId, body: &'a [Statement]) {
        for statement in body {
            self.index_statement_proof_expressions(scope, statement);
            match &statement.kind {
                StatementKind::WriteAttribute {
                    receiver, member, ..
                } => self.index_deferred_proof_write(
                    scope,
                    statement.at,
                    receiver,
                    Some(member),
                    None,
                    false,
                ),
                StatementKind::WriteModuleEntry { mapping, value, .. } => {
                    self.index_function_namespace_write(scope, statement.at, mapping);
                    if let Some(value) = value
                        && self.property_namespace_store(scope, statement)
                            == Some(source_properties::PropertyNamespace::ModuleGlobals)
                    {
                        let replacement = self.probe_identity(scope, value, statement.at);
                        self.mutations
                            .property_global_writers
                            .insert(scope, (statement.at, replacement));
                    }
                }
                StatementKind::Evaluate(expression) => {
                    self.index_deferred_attribute_call(scope, statement.at, expression, false);
                }
                StatementKind::Return(Some(expression)) => {
                    self.index_deferred_attribute_call(scope, statement.at, expression, true);
                    break;
                }
                StatementKind::If {
                    test,
                    body,
                    otherwise,
                } => {
                    let known = self.indexed_bool(scope, test, statement.at, 0);
                    if known != Some(false) {
                        self.index_deferred_proof_writes(scope, body);
                    }
                    if known != Some(true) {
                        self.index_deferred_proof_writes(scope, otherwise);
                    }
                }
                StatementKind::With { body, .. } => {
                    self.index_deferred_proof_writes(scope, body);
                }
                StatementKind::Return(_) | StatementKind::Raise(_) => break,
                _ => {}
            }
        }
    }

    fn index_statement_proof_expressions(&mut self, scope: ScopeId, statement: &'a Statement) {
        self.visit_statement_proof_calls(scope, statement, false, &mut |graph, call| {
            let reads = std::mem::take(&mut graph.read);
            graph.index_expression_reflection(scope, statement.at, call);
            graph.read = reads;
        });
    }

    pub(super) fn visit_statement_proof_calls(
        &mut self,
        scope: ScopeId,
        statement: &'a Statement,
        include_standalone_calls: bool,
        visitor: &mut impl FnMut(&mut Self, &'a Expression),
    ) {
        let before = statement.at;
        let mut visit = |graph: &mut Self, value: &'a Expression, include_root| {
            graph.visit_expression_proof_calls(scope, before, value, &mut |graph, call| {
                if include_root || !std::ptr::eq(value, call) {
                    visitor(graph, call);
                }
            });
        };
        match &statement.kind {
            StatementKind::Evaluate(value) | StatementKind::Return(Some(value)) => {
                // The existing mutation pass handles a standalone reflective call.
                visit(self, value, include_standalone_calls);
            }
            StatementKind::Define(definition) => {
                for value in definition
                    .decorators
                    .iter()
                    .chain(&definition.defaults)
                    .chain(&definition.bases)
                    .chain(&definition.metaclass)
                {
                    visit(self, value, true);
                }
                if !self.files[self.scopes[scope].file]
                    .facts
                    .postponed_annotations
                {
                    for value in &definition.annotations {
                        visit(self, value, true);
                    }
                }
            }
            StatementKind::Assign {
                value, annotation, ..
            } => {
                if let Some(value) = value {
                    visit(self, value, true);
                }
                if !self.files[self.scopes[scope].file]
                    .facts
                    .postponed_annotations
                    && self.scopes[scope]
                        .owner
                        .is_none_or(|owner| self.is_class(owner))
                    && let Some(annotation) = annotation
                {
                    visit(self, annotation, true);
                }
            }
            StatementKind::If { test: value, .. }
            | StatementKind::AssignUnpack { value, .. }
            | StatementKind::GuardedLazyUnpack { value, .. }
            | StatementKind::Assert(value)
            | StatementKind::Raise(Some(value))
            | StatementKind::DiscardedComprehension(value) => visit(self, value, true),
            StatementKind::With { items, .. } => {
                for (value, _) in items {
                    visit(self, value, true);
                }
            }
            StatementKind::WriteAttribute {
                receiver, value, ..
            }
            | StatementKind::WriteModuleEntry {
                mapping: receiver,
                value,
                ..
            } => {
                for value in value.iter().chain(std::iter::once(receiver)) {
                    visit(self, value, true);
                }
            }
            StatementKind::WriteCeleryConfigEntry {
                mapping,
                key,
                value,
            }
            | StatementKind::WriteDictionaryEntry {
                mapping,
                key,
                value,
            } => {
                for value in value.iter().chain([mapping, key]) {
                    visit(self, value, true);
                }
            }
            _ => {}
        }
    }

    fn visit_expression_proof_calls(
        &mut self,
        scope: ScopeId,
        before: Location,
        expression: &'a Expression,
        visitor: &mut impl FnMut(&mut Self, &'a Expression),
    ) {
        let mut visit = |graph: &mut Self, child| {
            graph.visit_expression_proof_calls(scope, before, child, visitor);
        };
        match &expression.kind {
            ExpressionKind::Call {
                function,
                arguments,
                keywords,
            }
            | ExpressionKind::SingleArgumentExpansion {
                function,
                arguments,
                keywords,
            } => {
                visit(self, function);
                for argument in arguments
                    .iter()
                    .chain(keywords.iter().map(|(_, value)| value))
                {
                    visit(self, argument);
                }
            }
            ExpressionKind::ForwardingCall {
                function,
                positional,
                keywords,
            } => {
                visit(self, function);
                visit(self, positional);
                visit(self, keywords);
            }
            ExpressionKind::KeywordMappingCall {
                function,
                arguments,
                mapping,
            } => {
                visit(self, function);
                for argument in arguments {
                    visit(self, argument);
                }
                visit(self, mapping);
            }
            ExpressionKind::RepeatedKeywordCall {
                function,
                arguments,
            } => {
                visit(self, function);
                for argument in arguments {
                    visit(self, argument);
                }
            }
            ExpressionKind::Boolean { and, values } => {
                for value in values {
                    visit(self, value);
                    if self.indexed_bool(scope, value, before, 1) == Some(!and) {
                        break;
                    }
                }
            }
            ExpressionKind::ComparisonChain { first, rest } => {
                visit(self, first);
                let mut left = first.as_ref();
                for (operator, right) in rest {
                    visit(self, right);
                    if literal_comparison(operator, left, right) == Some(false) {
                        break;
                    }
                    left = right;
                }
            }
            ExpressionKind::Conditional {
                test,
                body,
                otherwise,
            } => {
                visit(self, test);
                let known = self.indexed_bool(scope, test, before, 1);
                if known != Some(false) {
                    visit(self, body);
                }
                if known != Some(true) {
                    visit(self, otherwise);
                }
            }
            ExpressionKind::Comprehension {
                form,
                iterators,
                elements,
            } => {
                // Constructing a generator evaluates only its outer iterable.
                for iterator in iterators {
                    visit(self, &iterator.iterable);
                    if matches!(form, ComprehensionForm::Generator)
                        || matches!(&iterator.iterable.kind,
                            ExpressionKind::Sequence { items, .. } if items.is_empty())
                    {
                        return;
                    }
                    for filter in &iterator.filters {
                        visit(self, filter);
                        if self.indexed_bool(scope, filter, before, 1) == Some(false) {
                            return;
                        }
                    }
                }
                for element in elements {
                    visit(self, element);
                }
            }
            ExpressionKind::FormattedString(values)
            | ExpressionKind::Sequence { items: values, .. }
            | ExpressionKind::Dictionary(values)
            | ExpressionKind::Addition(values)
            | ExpressionKind::Divide(values)
            | ExpressionKind::RegistryProduct(values)
            | ExpressionKind::Operands(values) => {
                for value in values {
                    visit(self, value);
                }
            }
            ExpressionKind::IdentityDefaultLambda(value)
            | ExpressionKind::StringConversion { value, .. }
            | ExpressionKind::StaticStringFormat { value, .. }
            | ExpressionKind::Member(value, _)
            | ExpressionKind::Not(value)
            | ExpressionKind::Await(value) => visit(self, value),
            ExpressionKind::SliceRead { receiver, bounds } => {
                visit(self, receiver);
                for bound in bounds.expressions() {
                    visit(self, bound);
                }
            }
            ExpressionKind::ExpandedDictionary(items) => {
                for value in items.iter().flat_map(DictionaryElement::expressions) {
                    visit(self, value);
                }
            }
            ExpressionKind::Subscript {
                value: left,
                index: right,
            }
            | ExpressionKind::Membership {
                element: left,
                container: right,
                ..
            }
            | ExpressionKind::Compare { left, right, .. }
            | ExpressionKind::OrderingComparison { left, right, .. }
            | ExpressionKind::AugmentedAssignment { left, right, .. } => {
                visit(self, left);
                visit(self, right);
            }
            _ => {}
        }
        if matches!(expression.kind, ExpressionKind::Call { .. }) {
            visitor(self, expression);
        }
    }

    fn index_expression_reflection(
        &mut self,
        scope: ScopeId,
        before: Location,
        expression: &Expression,
    ) {
        if scope != self.scopes[scope].file {
            self.index_deferred_attribute_call(scope, before, expression, true);
            return;
        }
        let Some((receiver, member, _)) = self.attribute_mutation(scope, before, expression) else {
            return;
        };
        let resolved = self.probe_identity(scope, receiver, before);
        let member = match self.probe_identity(scope, member, before) {
            Value::Text(member) => Some(member),
            _ => None,
        };
        self.record_source_receiver_write(scope, before, &resolved, member.as_deref());
        let Some(module) = self.proof_receiver_module(&resolved) else {
            return;
        };
        let protected = self.protected_module_members(&module);
        for slot in protected
            .into_iter()
            .filter(|slot| member.as_ref().is_none_or(|name| slot == name))
        {
            // The containing expression can control whether this call runs and
            // which later operands observe it. Invalidate proofs using that slot.
            self.mutations
                .members
                .entry(ReceiverKey::Module(module.clone()))
                .or_default()
                .entry(slot)
                .or_default()
                .push(Write {
                    file: scope,
                    at: expression.at,
                    value: MemberWriteValue::Ambiguous,
                });
        }
    }

    fn index_deferred_attribute_call(
        &mut self,
        scope: ScopeId,
        at: Location,
        expression: &Expression,
        proof_only: bool,
    ) {
        let Some((receiver, name, _)) = self.attribute_mutation(scope, at, expression) else {
            return;
        };
        // A literal stored in an unconditional local assignment is available
        // at the setter, even when the receiver comes from a parameter.
        let member = match &name.kind {
            ExpressionKind::Text(member) => Some(member.as_str()),
            ExpressionKind::Name(name)
                if let LexicalBinding::Found(id) = self.lexical_binding(scope, name, at, true)
                    && self.symbols[id].scope == scope
                    && self.scopes[scope]
                        .names
                        .get(name.as_str())
                        .is_some_and(|ids| ids.len() == 1)
                    && !self.conditional.contains_key(&id)
                    && let Binding::Variable(Some(value), _) = self.symbols[id].binding
                    && let ExpressionKind::Text(member) = &value.kind =>
            {
                Some(member.as_str())
            }
            _ => None,
        };
        self.index_deferred_proof_write(
            scope,
            at,
            receiver,
            member,
            member.is_none().then_some(name),
            proof_only,
        );
    }

    fn index_deferred_proof_write(
        &mut self,
        scope: ScopeId,
        at: Location,
        receiver: &Expression,
        member: Option<&str>,
        dynamic_name: Option<&Expression>,
        proof_only: bool,
    ) {
        let resolved = self.probe_identity(scope, receiver, at);
        let deferred_unittest_base = member == Some("TestCase")
            && matches!(&resolved, Value::Provider(name) if matches!(name.as_str(), "unittest" | "unittest.case"));
        self.record_source_receiver_write(scope, at, &resolved, member);
        if let Some(parameter) = self.parameter_binding(scope, receiver, at)
            && self.symbols[parameter].scope == scope
            && let Some(owner) = self.scopes[scope].owner
        {
            let receiver = self.symbols[parameter].name.text.clone();
            let member = if let Some(name) = member {
                ProofMember::Known(name.into())
            } else if let Some(parameter) = dynamic_name
                .and_then(|name| self.parameter_binding(scope, name, at))
                .filter(|&parameter| self.symbols[parameter].scope == scope)
            {
                ProofMember::Parameter(self.symbols[parameter].name.text.clone())
            } else {
                ProofMember::Unknown
            };
            self.mutations
                .parameter_proof_writes
                .entry(owner)
                .or_default()
                .push(ParameterProofWrite { receiver, member });
        }
        if !deferred_unittest_base
            && member.is_some_and(|name| {
                !self.guarded_import_mutation_name(name)
                    && if proof_only {
                        proof_mutation_providers(name).next().is_none()
                    } else {
                        !is_truth_hook(name) && !tracked_deferred_member(name)
                    }
            })
        {
            return;
        }
        let Some(member) = member else {
            if let Some(module) = self.proof_receiver_module(&resolved) {
                // An opaque name can modify any protected slot of this provider.
                let protected = self.protected_module_members(&module);
                self.mutations
                    .deferred_member_writes
                    .entry(ReceiverKey::Module(module))
                    .or_default()
                    .extend(protected);
            }
            return;
        };
        let receiver = match resolved {
            Value::Callable(invocation)
                if is_truth_hook(member) && self.is_class(invocation.target) =>
            {
                ReceiverKey::Class(invocation.target)
            }
            Value::Module(file)
                if matches!(member, "__getattr__" | "_LAZY")
                    || self.guarded_import_mutation(&self.files[file].module, member) =>
            {
                ReceiverKey::Module(self.files[file].module.clone())
            }
            Value::Provider(module)
                if deferred_unittest_base
                    || tracked_provider_member(&module, member)
                    || self.guarded_import_mutation(&module, member) =>
            {
                ReceiverKey::Module(module)
            }
            Value::Unknown | Value::ReceiverParameter(_) => {
                // Preserve the existing fallback for the standard-library guards.
                // Deprecation providers passed to helpers are resolved at the call.
                for module in proof_mutation_providers(member).filter(|module| {
                    !matches!(*module, "warnings" | "typing_extensions")
                        && !["asyncio", "twisted", "unittest", "setuptools", "distutils"]
                            .iter()
                            .any(|root| module.split('.').next() == Some(root))
                        && !matches!(
                            (*module, member),
                            (
                                "builtins",
                                "dict"
                                    | "vars"
                                    | "Exception"
                                    | "ValueError"
                                    | "TypeError"
                                    | "RuntimeError"
                            )
                        )
                        && !deprecation::WARNING_CATEGORIES.contains(&member)
                }) {
                    self.mutations
                        .deferred_member_writes
                        .entry(ReceiverKey::Module(module.into()))
                        .or_default()
                        .insert(member.into());
                }
                return;
            }
            _ => return,
        };
        self.mutations
            .deferred_member_writes
            .entry(receiver)
            .or_default()
            .insert(member.into());
    }

    fn index_parameter_proof_writes(&mut self) {
        let mut pending: Vec<_> = std::mem::take(&mut self.mutations.parameter_proof_writes)
            .into_iter()
            .flat_map(|(callee, writes)| writes.into_iter().map(move |write| (callee, write)))
            .collect();
        if pending.is_empty() {
            return;
        }
        let mut calls = BTreeMap::new();
        for scope in 0..self.scopes.len() {
            self.collect_proof_writer_calls(scope, self.scopes[scope].body, &mut calls);
        }
        let mut visited = BTreeSet::new();
        while let Some((callee, write)) = pending.pop() {
            // Cyclic wrappers cannot repeat an already propagated write.
            if !visited.insert((callee, write.clone())) {
                continue;
            }
            for &call in calls.get(&callee).into_iter().flatten() {
                let Some(values) = self.call_argument_values(
                    call.scope,
                    callee,
                    call.before,
                    call.positional,
                    call.keywords,
                ) else {
                    continue;
                };
                let forwarded = |parameter| self.forwarded_proof_argument(callee, call, parameter);
                let member = match &write.member {
                    ProofMember::Parameter(parameter) => match values.get(parameter) {
                        Some(Value::Text(name)) => ProofMember::Known(name.clone()),
                        _ => forwarded(parameter)
                            .map_or(ProofMember::Unknown, ProofMember::Parameter),
                    },
                    other => other.clone(),
                };
                if let Some(receiver) = forwarded(&write.receiver)
                    && let Some(owner) = self.scopes[call.scope].owner
                {
                    pending.push((owner, ParameterProofWrite { receiver, member }));
                } else if let Some(value) = values.get(&write.receiver) {
                    self.index_proof_receiver_value(call, value, &member);
                }
            }
        }
    }

    fn forwarded_proof_argument(
        &self,
        callee: SymbolId,
        call: CallArguments<'_>,
        parameter: &str,
    ) -> Option<String> {
        let Binding::Definition(definition, _) = self.symbols[callee].binding else {
            return None;
        };
        let actual = call
            .keywords
            .iter()
            .find_map(|(key, value)| (key == parameter).then_some(value))
            .or_else(|| {
                let index = definition
                    .parameters
                    .iter()
                    .position(|name| name.text == parameter)?;
                call.positional.get(index)
            })?;
        let id = self.parameter_binding(call.scope, actual, call.before)?;
        (self.symbols[id].scope == call.scope).then(|| self.symbols[id].name.text.clone())
    }

    fn collect_proof_writer_calls(
        &mut self,
        scope: ScopeId,
        body: &'a [Statement],
        calls: &mut BTreeMap<SymbolId, Vec<CallArguments<'a>>>,
    ) {
        for statement in body {
            let before = statement.at;
            self.visit_statement_proof_calls(scope, statement, true, &mut |graph, expression| {
                let ExpressionKind::Call { function, arguments, keywords } = &expression.kind else {
                    return;
                };
                if let Value::Callable(invocation) = graph.probe_identity(scope, function, before)
                    && matches!(graph.symbols[invocation.target].binding, Binding::Definition(definition, _)
                        if definition.simple_positional_parameters && !definition.is_generator
                            && definition.kind == DefinitionKind::Function)
                {
                    calls.entry(invocation.target).or_default().push(CallArguments {
                        scope,
                        before,
                        at: expression.at,
                        positional: arguments,
                        keywords,
                    });
                }
            });
            match &statement.kind {
                StatementKind::If {
                    test,
                    body,
                    otherwise,
                } => {
                    let known = self.indexed_bool(scope, test, before, 0);
                    if known != Some(false) {
                        self.collect_proof_writer_calls(scope, body, calls);
                    }
                    if known != Some(true) {
                        self.collect_proof_writer_calls(scope, otherwise, calls);
                    }
                }
                StatementKind::With { body, .. } => {
                    self.collect_proof_writer_calls(scope, body, calls)
                }
                StatementKind::GuardedProjectImport {
                    import,
                    raises_import_error,
                    fallback,
                    otherwise,
                } if self.proven_guarded_project_import(
                    scope,
                    before,
                    import,
                    *raises_import_error,
                ) =>
                {
                    let selected = if *raises_import_error {
                        fallback
                    } else {
                        otherwise
                    };
                    self.collect_proof_writer_calls(scope, selected, calls);
                }
                StatementKind::Return(_) | StatementKind::Raise(_) => break,
                _ => {}
            }
        }
    }

    fn index_proof_receiver_value(
        &mut self,
        call: CallArguments<'_>,
        value: &Value,
        member: &ProofMember,
    ) {
        let name = match member {
            ProofMember::Known(name) => Some(name.as_str()),
            _ => None,
        };
        match value {
            Value::Callable(_) | Value::Instance(_) => {
                self.record_source_receiver_write(call.scope, call.before, value, name);
            }
            Value::Provider(_) | Value::Module(_) => {
                let Some(module) = self.proof_receiver_module(value) else {
                    return;
                };
                for member in self
                    .protected_module_members(&module)
                    .into_iter()
                    .filter(|member| name.is_none_or(|name| name == member))
                {
                    let receiver = ReceiverKey::Module(module.clone());
                    if call.scope == self.scopes[call.scope].file {
                        self.mutations
                            .members
                            .entry(receiver)
                            .or_default()
                            .entry(member)
                            .or_default()
                            .push(Write {
                                file: call.scope,
                                at: call.at,
                                value: MemberWriteValue::Ambiguous,
                            });
                    } else {
                        self.mutations
                            .deferred_member_writes
                            .entry(receiver)
                            .or_default()
                            .insert(member);
                    }
                }
            }
            Value::Alternatives(values) => {
                for value in values {
                    self.index_proof_receiver_value(call, value, member);
                }
            }
            Value::Unknown | Value::ReceiverParameter(_) => {
                if let Some(name) = name {
                    for provider in proof_mutation_providers(name) {
                        self.mutations
                            .deferred_member_writes
                            .entry(ReceiverKey::Module(provider.into()))
                            .or_default()
                            .insert(name.into());
                    }
                }
            }
            _ => {}
        }
    }

    fn attribute_mutation<'expr>(
        &mut self,
        scope: ScopeId,
        at: Location,
        expression: &'expr Expression,
    ) -> Option<(
        &'expr Expression,
        &'expr Expression,
        Option<&'expr Expression>,
    )> {
        let ExpressionKind::Call {
            function,
            arguments,
            keywords,
        } = &expression.kind
        else {
            return None;
        };
        let [receiver, name, rest @ ..] = arguments.as_slice() else {
            return None;
        };
        if !keywords.is_empty() || rest.len() > 1 {
            return None;
        }
        let Value::Provider(provider) = self.probe_identity(scope, function, at) else {
            return None;
        };
        matches!(
            (provider.as_str(), rest.len()),
            ("builtins.setattr", 1) | ("builtins.delattr", 0)
        )
        .then_some((receiver, name, rest.first()))
    }

    fn index_command_namespaces(&mut self) {
        let reads = std::mem::take(&mut self.read);
        for target in 0..self.symbols.len() {
            if self.is_class(target)
                && self.framework_class_role(target, &mut BTreeSet::new(), 0)
                    == Some(FrameworkClassRole::DjangoCommand)
            {
                self.mutations
                    .command_namespaces
                    .insert(self.scopes[self.symbols[target].scope].file);
            }
        }
        for file in 0..self.files.len() {
            if let Some(command) = self.local(file, "Command", END)
                && let Some(binding) = self.probe_callable_binding(command)
                && self.is_class(binding.target)
                && self.framework_class_role(binding.target, &mut BTreeSet::new(), 0)
                    == Some(FrameworkClassRole::DjangoCommand)
            {
                self.mutations.command_namespaces.insert(file);
            }
        }
        self.read = reads;
    }

    pub(super) fn has_command_namespace(&self, scope: ScopeId) -> bool {
        self.mutations.command_namespaces.contains(&scope)
    }

    pub(super) fn is_current_command_module(
        &self,
        scope: ScopeId,
        mapping: &Value,
        key: &Expression,
        before: Location,
    ) -> bool {
        self.has_command_namespace(scope)
            && matches!(mapping, Value::Provider(provider) if provider == "sys.modules")
            && matches!(&key.kind, ExpressionKind::Name(name) if name == "__name__")
            && matches!(
                self.lexical_binding(scope, "__name__", before, true),
                LexicalBinding::Missing
            )
    }

    pub(super) fn module_global_value(
        &mut self,
        scope: ScopeId,
        at: Location,
        write: MemberWriteValue,
    ) -> Value {
        match write {
            MemberWriteValue::Replacement(value) => value,
            MemberWriteValue::Deleted => Value::MissingFrameworkMember,
            MemberWriteValue::Ambiguous => {
                self.scope_issue(
                    scope,
                    at,
                    "unresolved_attribute_write",
                    "module lookup depends on an unresolved namespace write",
                );
                Value::Unknown
            }
        }
    }

    fn index_module_mutations(
        &mut self,
        file: ScopeId,
        body: &'a [Statement],
        conditional: bool,
        track_framework_escapes: bool,
    ) {
        for statement in body {
            let at = statement.at;
            self.index_statement_proof_expressions(file, statement);
            match &statement.kind {
                StatementKind::WriteAttribute {
                    receiver,
                    member,
                    value,
                } => {
                    self.index_member_write(file, at, receiver, member, value.as_ref(), conditional)
                }
                StatementKind::WriteModuleEntry {
                    mapping,
                    module: name,
                    value: Some(value),
                } if self.has_command_namespace(file)
                    && matches!(self.probe_identity(file, mapping, at), Value::CommandNamespace(owner) if owner == file) =>
                {
                    self.index_command_global(file, at, name, value, conditional);
                }
                StatementKind::WriteModuleEntry {
                    mapping,
                    module: name,
                    value: Some(value),
                } if name == "property"
                    && (self.property_globals(file, mapping, at)
                        || self.function_owns_module_globals(file, mapping, at)) =>
                {
                    let replacement = self.probe_identity(file, value, at);
                    self.index_module_global_value(file, at, name, replacement, conditional);
                }
                StatementKind::WriteModuleEntry { mapping, .. }
                    if self.index_function_namespace_write(file, at, mapping) => {}
                StatementKind::WriteModuleEntry {
                    mapping,
                    module: name,
                    value: Some(value),
                } if !name.starts_with("__")
                    && let Value::ModuleNamespace(owner) =
                        self.probe_identity(file, mapping, at)
                    && (name == "property"
                        || self
                            .local(owner, name, if owner == file { at } else { END })
                            .is_some()) =>
                {
                    let value = self.probe_identity(file, value, at);
                    if owner == file {
                        self.index_module_global_value(file, at, name, value, conditional);
                    } else {
                        let value = if conditional || value.contains_unknown() {
                            MemberWriteValue::Ambiguous
                        } else {
                            self.mutations.modeled.insert((file, position(at)));
                            MemberWriteValue::Replacement(value)
                        };
                        self.mutations
                            .members
                            .entry(ReceiverKey::Module(self.files[owner].module.clone()))
                            .or_default()
                            .entry(name.clone())
                            .or_default()
                            .push(Write { file, at, value });
                    }
                }
                StatementKind::WriteModuleEntry {
                    mapping:
                        Expression {
                            kind: ExpressionKind::Member(class, table),
                            ..
                        },
                    module: field,
                    value: Some(value),
                } if matches!(table.as_str(), "base_fields" | "declared_fields") => {
                    self.index_django_form_table_field(file, at, class, field, value, conditional);
                }
                StatementKind::WriteModuleEntry {
                    mapping:
                        Expression {
                            kind: ExpressionKind::Member(receiver, table),
                            ..
                        },
                    module: member,
                    value: Some(value),
                } if table == "__dict__" && flask_login_callback(member) => {
                    let kind = ObjectKind::FlaskLoginManager;
                    if let Value::Object(site, ObjectKind::FlaskLoginManager) =
                        self.probe_identity(file, receiver, at)
                        && matches!(
                            self.flask_member(site, kind, member, (file, at)),
                            Value::Method(..)
                        )
                    {
                        // An unmodified LoginManager callback is a non-data
                        // descriptor. A literal instance slot shadows it.
                        self.index_member_write(
                            file,
                            at,
                            receiver,
                            member,
                            Some(value),
                            conditional,
                        );
                    }
                }
                StatementKind::WriteModuleEntry {
                    mapping,
                    module,
                    value: Some(value),
                } if provider_module(module) => {
                    if matches!(self.probe_identity(file, mapping, at),
                        Value::Provider(provider) if provider == "sys.modules")
                        && let ExpressionKind::Call {
                            function,
                            arguments,
                            keywords,
                        } = &value.kind
                        && arguments.is_empty()
                        && keywords.is_empty()
                        && matches!(self.probe_identity(file, function, at),
                            Value::Provider(provider) if provider == "builtins.object")
                    {
                        self.mutations
                            .modules
                            .entry(module.clone())
                            .or_default()
                            .push(Write {
                                file,
                                at,
                                value: if conditional {
                                    MemberWriteValue::Ambiguous
                                } else {
                                    MemberWriteValue::Replacement(Value::MissingFrameworkMember)
                                },
                            });
                        if !conditional {
                            self.mutations.modeled.insert((file, position(at)));
                        }
                    }
                }
                StatementKind::Evaluate(expression)
                    if !conditional && self.index_wildcard_patch_call(file, at, expression) => {}
                StatementKind::Evaluate(expression)
                    if !conditional && self.index_property_mock_start(file, at, expression) => {}
                StatementKind::Evaluate(expression)
                    if track_framework_escapes
                        && (self.index_flask_login_mock_start(
                            file,
                            at,
                            expression,
                            conditional,
                        ) || !conditional
                            && (self.index_flask_global_setter(file, at, expression)
                                || self.index_flask_login_effect_call(file, at, expression))) => {}
                StatementKind::Evaluate(
                    expression @ Expression {
                        kind:
                            ExpressionKind::Call {
                                function,
                                arguments,
                                keywords,
                            },
                        ..
                    },
                ) if !arguments.is_empty() || !keywords.is_empty() => {
                    if self.has_command_namespace(file) {
                        if self.index_django_command_installer(
                            file,
                            at,
                            function,
                            arguments,
                            keywords,
                            conditional,
                        ) {
                            continue;
                        }
                        self.index_opaque_command_escape(file, at, function, arguments, keywords);
                    }
                    if track_framework_escapes
                        && self.index_flask_globals_update(file, at, expression, conditional)
                    {
                        continue;
                    }
                    if let Some((receiver, name, value)) =
                        self.attribute_mutation(file, at, expression)
                    {
                        self.index_attribute_call(file, at, receiver, name, value, conditional);
                    } else if track_framework_escapes {
                        match self.probe_identity(file, function, at) {
                            Value::Unknown => {
                                self.index_framework_escape(file, at, arguments, keywords)
                            }
                            Value::Provider(provider) if !is_known_call(&provider, true) => {
                                self.index_framework_escape(file, at, arguments, keywords);
                            }
                            _ => {}
                        }
                    }
                }
                StatementKind::GuardedProjectImport {
                    import,
                    raises_import_error,
                    fallback,
                    otherwise,
                } if self.proven_guarded_project_import(file, at, import, *raises_import_error) => {
                    let selected = if *raises_import_error {
                        fallback
                    } else {
                        otherwise
                    };
                    self.index_module_mutations(
                        file,
                        selected,
                        conditional,
                        track_framework_escapes,
                    );
                }
                StatementKind::If {
                    test,
                    body,
                    otherwise,
                } => match self.indexed_bool(file, test, at, 0) {
                    Some(true) => self.index_module_mutations(
                        file,
                        body,
                        conditional,
                        track_framework_escapes,
                    ),
                    Some(false) => self.index_module_mutations(
                        file,
                        otherwise,
                        conditional,
                        track_framework_escapes,
                    ),
                    None => {
                        self.index_module_mutations(file, body, true, track_framework_escapes);
                        self.index_module_mutations(file, otherwise, true, track_framework_escapes);
                    }
                },
                StatementKind::Return(_) | StatementKind::Raise(_) => break,
                _ => {}
            }
        }
    }

    fn index_attribute_call(
        &mut self,
        file: ScopeId,
        at: Location,
        receiver: &Expression,
        name: &Expression,
        value: Option<&Expression>,
        conditional: bool,
    ) {
        if let ExpressionKind::Text(member) = &name.kind {
            self.index_member_write(file, at, receiver, member, value, conditional);
            return;
        }
        let resolved = self.probe_identity(file, receiver, at);
        let member = self.probe_identity(file, name, at);
        self.record_source_receiver_write(
            file,
            at,
            &resolved,
            match &member {
                Value::Text(name) => Some(name),
                _ => None,
            },
        );
        let Some(module) = self.proof_receiver_module(&resolved) else {
            return;
        };
        let protected = self.protected_module_members(&module);
        if protected.is_empty() {
            return;
        }
        if let Value::Text(member) = member {
            if protected.contains(&member) {
                self.index_member_write(file, at, receiver, &member, value, conditional);
            }
        } else {
            for member in protected {
                let possible = conditional || self.guarded_import_mutation(&module, &member);
                self.index_member_write(file, at, receiver, &member, value, possible);
            }
        }
    }

    fn guarded_import_mutation_name(&self, name: &str) -> bool {
        self.guarded_import_members
            .values()
            .any(|members| members.contains(name))
    }

    fn guarded_import_mutation(&self, module: &str, member: &str) -> bool {
        self.guarded_import_members
            .get(module)
            .is_some_and(|members| members.contains(member))
    }

    fn proof_receiver_module(&self, value: &Value) -> Option<String> {
        match value {
            Value::Provider(module) => Some(module.clone()),
            Value::Module(file)
                if self
                    .guarded_import_members
                    .contains_key(&self.files[*file].module) =>
            {
                Some(self.files[*file].module.clone())
            }
            _ => None,
        }
    }

    fn protected_module_members(&self, module: &str) -> BTreeSet<String> {
        let mut members: BTreeSet<_> = protected_provider_members(module)
            .map(str::to_owned)
            .collect();
        members.extend(
            self.guarded_import_members
                .get(module)
                .into_iter()
                .flatten()
                .cloned(),
        );
        members
    }

    fn index_framework_escape(
        &mut self,
        file: ScopeId,
        at: Location,
        arguments: &[Expression],
        keywords: &[(String, Expression)],
    ) {
        let mut escaped = BTreeSet::new();
        let mut visited = BTreeSet::new();
        for expression in arguments
            .iter()
            .chain(keywords.iter().map(|(_, value)| value))
        {
            let value = self.probe_identity(file, expression, at);
            let read = std::mem::take(&mut self.read);
            self.framework_escape_keys(value, (file, at), &mut escaped, &mut visited, 0);
            self.read = read;
        }
        for receiver in escaped {
            self.mutations
                .framework_escapes
                .entry(receiver)
                .or_default()
                .push(Write {
                    file,
                    at,
                    value: MemberWriteValue::Ambiguous,
                });
        }
    }

    fn framework_escape_keys(
        &mut self,
        value: Value,
        access: (ScopeId, Location),
        escaped: &mut BTreeSet<ReceiverKey>,
        visited: &mut BTreeSet<SymbolId>,
        depth: usize,
    ) {
        match value {
            Value::Object(site, ObjectKind::FlaskLoginManager)
            | Value::Method(site, ObjectKind::FlaskLoginManager, _) => {
                escaped.insert(ReceiverKey::FlaskLoginManager(site));
            }
            Value::Object(site, ObjectKind::FlaskApp | ObjectKind::FlaskBlueprint)
            | Value::Method(site, ObjectKind::FlaskApp | ObjectKind::FlaskBlueprint, _) => {
                escaped.insert(ReceiverKey::FlaskApplication(site));
            }
            Value::McpServer(site) => {
                escaped.insert(ReceiverKey::McpServer(site));
            }
            Value::Provider(name) if mcp_tools::is_server_provider(&name) => {
                escaped.insert(ReceiverKey::McpServerBase);
            }
            Value::Provider(name) => {
                escaped.extend(flask::provider_kind(&name).map(ReceiverKey::FlaskBase));
            }
            Value::Sequence(values) | Value::Mapping(values) | Value::Alternatives(values) => {
                for value in values {
                    self.framework_escape_keys(value, access, escaped, visited, depth);
                }
            }
            Value::Callable(Invocation {
                target,
                receiver: Receiver::Ordinary,
                verified: false,
                ..
            }) if depth < MAX_BINDING_CHAIN && visited.insert(target) => {
                let file = self.symbols[target].scope;
                if file != self.scopes[file].file {
                    return;
                }
                let Binding::Definition(definition, _) = self.symbols[target].binding else {
                    return;
                };
                if definition.kind == DefinitionKind::Class {
                    return;
                }
                // A module function resolves its free names when invoked by the
                // opaque caller. Function defaults are evaluated at declaration.
                let (caller, at) = access;
                let before = if caller == file { at } else { END };
                let postponed = self.files[file].facts.postponed_annotations;
                for name in namespace_free_names(definition, postponed) {
                    let expression = Expression {
                        kind: ExpressionKind::Name(name.into()),
                        at: before,
                    };
                    let value = self.probe_identity(file, &expression, before);
                    self.framework_escape_keys(value, access, escaped, visited, depth + 1);
                }
                for default in &definition.defaults {
                    let value = self.probe_identity(file, default, definition.name.at);
                    self.framework_escape_keys(value, access, escaped, visited, depth + 1);
                }
            }
            _ => {}
        }
    }

    fn index_member_write(
        &mut self,
        file: ScopeId,
        at: Location,
        receiver: &Expression,
        member: &str,
        value: Option<&Expression>,
        conditional: bool,
    ) {
        if member == "__code__"
            && let Some(value) = value
            && (self.index_flask_login_code(file, at, receiver, value, conditional)
                || !conditional && self.index_property_factory_code(file, at, receiver, value))
        {
            return;
        }
        let receiver = self.probe_identity(file, receiver, at);
        self.record_source_receiver_write(file, at, &receiver, Some(member));
        if member == "__code__"
            && let Value::Callable(invocation) = receiver
            && !matches!(invocation.receiver, Receiver::Bound(_))
            && !invocation.implicit_descriptor_receiver
            && self.index_django_command_code(file, at, invocation.target, value, conditional)
        {
            return;
        }
        if matches!(receiver, Value::Module(owner) if owner == file)
            && self.has_command_namespace(file)
            && let Some(value) = value
            && self.index_command_global(file, at, member, value, conditional)
        {
            return;
        }
        let Some(receiver) = self.mutation_receiver(&receiver) else {
            return;
        };
        let wildcard_static = match &receiver {
            ReceiverKey::Class(class) => self.wildcard_static_method(*class, member).is_some(),
            _ => false,
        };
        let changes_lazy_lookup = matches!(&receiver, ReceiverKey::Module(module)
            if tracked_provider_member(module, member)
                || matches!(member, "__getattr__" | "_LAZY")
                    && self.modules.contains_key(module.as_str())
                || self.guarded_import_mutation(module, member));
        let changes_truth_hook = if let ReceiverKey::Class(class) = &receiver
            && is_truth_hook(member)
        {
            self.mutations.unmodeled_class_writes.insert(*class);
            true
        } else {
            false
        };
        let replaces_subclass_lookup = member == "__subclasses__"
            && !conditional
            && matches!(&receiver, ReceiverKey::Class(class) if self.plain_subclass_base(*class))
            && value.is_some_and(subclass_discovery::empty_list_lambda);
        let replaces_property = matches!(&receiver, ReceiverKey::Class(class)
            if self.symbols[*class].scope == file && self.property_descriptor_slot(*class, member));
        let replaces_property_factory = value.is_some_and(|value| {
            matches!(
                value.kind,
                ExpressionKind::ConstantLambda | ExpressionKind::NullaryConstantLambda
            )
        }) && matches!(&receiver, ReceiverKey::Module(module)
        if self.modules.get(module.as_str()).copied().is_some_and(|owner| {
            self.property_factory_slot(owner, member)
        }));
        if !changes_lazy_lookup
            && !changes_truth_hook
            && !replaces_subclass_lookup
            && !replaces_property
            && !replaces_property_factory
            && !self.modeled_mutation_member(&receiver, member)
        {
            if let ReceiverKey::Class(class) = receiver {
                self.mutations.unmodeled_class_writes.insert(class);
            }
            return;
        }
        let deletes_inherited_method = value.is_none()
            && matches!(
                receiver,
                ReceiverKey::Fastapi(_)
                    | ReceiverKey::FlaskApplication(_)
                    | ReceiverKey::FlaskLoginManager(_)
            )
            && !matches!(
                self.member_write(&receiver, member, (file, at)),
                Some(MemberWriteValue::Replacement(_))
            );
        let login_replacement = match (&receiver, value) {
            (ReceiverKey::FlaskBase(ObjectKind::FlaskLoginManager), Some(value))
                if !conditional =>
            {
                match member {
                    "__new__" => self.flask_login_allocator_patch(file, at, value),
                    name if flask_login_callback(name) => {
                        self.flask_login_identity_replacement(file, at, value)
                    }
                    _ => None,
                }
            }
            _ => None,
        };
        let warning_replacement = match (&receiver, value) {
            (ReceiverKey::Module(module), Some(value))
                if module == "warnings" && member == "warn" && !conditional =>
            {
                let replacement = self.probe_identity(file, value, at);
                (matches!(replacement, Value::Provider(name) if name == "builtins.print")
                    && self
                        .module_member_write("builtins", "print", (file, at))
                        .is_none())
                .then_some(Value::WarningPrintReplacement)
            }
            _ => None,
        };
        let property_replacement = match (&receiver, value) {
            (ReceiverKey::Module(module), Some(value))
                if !conditional
                    && module == "builtins"
                    && member == "property"
                    && matches!(
                        value.kind,
                        ExpressionKind::ConstantLambda | ExpressionKind::NullaryConstantLambda
                    ) =>
            {
                Some(self.probe_identity(file, value, at))
            }
            _ => None,
        };
        // A write to a provider or hook invalidates the corresponding proof.
        // Unless the replacement is modeled, later dispatch stays unresolved.
        let value = if replaces_subclass_lookup {
            MemberWriteValue::Replacement(Value::EmptyListFunction)
        } else if let Some(replacement) = login_replacement
            .or(warning_replacement)
            .or(property_replacement)
        {
            MemberWriteValue::Replacement(replacement)
        } else if changes_lazy_lookup
            || changes_truth_hook
            || conditional
            || deletes_inherited_method
            || matches!(
                receiver,
                ReceiverKey::FastapiBase | ReceiverKey::FlaskBase(_) | ReceiverKey::McpServerBase
            )
        {
            MemberWriteValue::Ambiguous
        } else if let Some(value) = value {
            let value = if wildcard_static && wildcard_literal_lambda(value) {
                Value::NullaryConstantFunction
            } else if matches!(value.kind, ExpressionKind::IdentityLambda)
                && matches!(
                    receiver,
                    ReceiverKey::FlaskApplication(_)
                        | ReceiverKey::FlaskLoginManager(_)
                        | ReceiverKey::Fastapi(_)
                        | ReceiverKey::Future(_)
                )
            {
                // A direct write to an instance stores the function without
                // descriptor binding to the instance on later reads.
                Value::IdentityFunction
            } else {
                self.probe_identity(file, value, at)
            };
            if value.contains_unknown() {
                MemberWriteValue::Ambiguous
            } else {
                MemberWriteValue::Replacement(value)
            }
        } else {
            MemberWriteValue::Deleted
        };
        // An ordered write to this resolved module slot has a bounded
        // destination even when its replacement value is opaque. Diagnose
        // later reads of that value without invalidating earlier captures.
        let ordered_receiver_write = !conditional
            && matches!(&receiver, ReceiverKey::Module(module)
                if is_django_receiver(&format!("{module}.{member}")));
        if ordered_receiver_write || !matches!(value, MemberWriteValue::Ambiguous) {
            self.mutations.modeled.insert((file, position(at)));
        }
        self.mutations
            .members
            .entry(receiver)
            .or_default()
            .entry(member.into())
            .or_default()
            .push(Write { file, at, value });
    }

    fn index_wildcard_patch_call(
        &mut self,
        file: ScopeId,
        at: Location,
        expression: &Expression,
    ) -> bool {
        if self.wildcard_modules.is_none_or(BTreeSet::is_empty) {
            return false;
        }
        let ExpressionKind::Call {
            function,
            arguments,
            keywords,
        } = &expression.kind
        else {
            return false;
        };
        if !arguments.is_empty()
            || !keywords.is_empty()
            || !matches!(function.kind, ExpressionKind::Name(_))
        {
            return false;
        }
        let Value::Callable(invocation) = self.probe_identity(file, function, at) else {
            return false;
        };
        let symbol = &self.symbols[invocation.target];
        let Binding::Definition(definition, scope) = symbol.binding else {
            return false;
        };
        if symbol.scope != file
            || !field_dispatch::plain_method(definition, 0)
            || !self.source_provider_definition_precedes(invocation.target, (file, at))
        {
            return false;
        }
        let Some((
            Statement {
                at: write_at,
                kind:
                    StatementKind::WriteAttribute {
                        receiver,
                        member,
                        value: Some(value),
                    },
            },
            imports,
        )) = body_without_docstring(definition).split_last()
        else {
            return false;
        };
        if !imports
            .iter()
            .all(|statement| matches!(statement.kind, StatementKind::Import(_)))
            || !wildcard_literal_lambda(value)
        {
            return false;
        }
        let Value::Callable(class) = self.probe_identity(scope, receiver, *write_at) else {
            return false;
        };
        if self.wildcard_static_method(class.target, member).is_none() {
            return false;
        }
        self.mutations.modeled.insert((scope, position(*write_at)));
        self.mutations
            .members
            .entry(ReceiverKey::Class(class.target))
            .or_default()
            .entry(member.clone())
            .or_default()
            .push(Write {
                file,
                at,
                value: MemberWriteValue::Replacement(Value::NullaryConstantFunction),
            });
        true
    }

    fn index_flask_login_code(
        &mut self,
        file: ScopeId,
        at: Location,
        receiver: &Expression,
        value: &Expression,
        conditional: bool,
    ) -> bool {
        let ExpressionKind::Member(class, method) = &receiver.kind else {
            return false;
        };
        let ExpressionKind::Member(replacement, member) = &value.kind else {
            return false;
        };
        let class_key = ReceiverKey::FlaskBase(ObjectKind::FlaskLoginManager);
        let access = (file, at);
        if member != "__code__"
            || !flask_login_callback(method)
            || !matches!(self.probe_identity(file, class, at), Value::Provider(name)
                if is_flask_login_constructor(&name))
            || self.member_write(&class_key, method, access).is_some()
            || self.framework_receiver_has_escaped(&class_key, None, access)
        {
            return false;
        }
        let Some(Value::Callable(replacement)) =
            self.flask_login_identity_replacement(file, at, replacement)
        else {
            return false;
        };
        let value = if conditional {
            MemberWriteValue::Ambiguous
        } else {
            // The framework function keeps its identity and globals. These
            // replacement instructions only return the bound callback parameter.
            self.mutations.modeled.insert((file, position(at)));
            MemberWriteValue::Replacement(Value::FrameworkCode(replacement.target))
        };
        self.mutations
            .flask_login_code
            .entry(method.clone())
            .or_default()
            .push(Write { file, at, value });
        true
    }

    pub(super) fn retain_flask_login_code_source(
        &mut self,
        scope: ScopeId,
        at: Location,
        receiver: &Expression,
    ) {
        let ExpressionKind::Member(_, method) = &receiver.kind else {
            return;
        };
        let write = self
            .mutations
            .flask_login_code
            .get(method)
            .and_then(|writes| {
                writes
                    .iter()
                    .find(|write| write.file == scope && position(write.at) == position(at))
            });
        if let Some(Write {
            value: MemberWriteValue::Replacement(Value::FrameworkCode(source)),
            ..
        }) = write
        {
            self.edge(scope, *source, "code_reference", "certain");
        }
    }

    pub(super) fn flask_login_code_at_call(
        &self,
        site: Object,
        method: &str,
        access: (ScopeId, Location),
    ) -> Option<Value> {
        let writes = self.mutations.flask_login_code.get(method)?;
        let code = self.write_value(writes, Some(site.0), access)?;
        let class = ReceiverKey::FlaskBase(ObjectKind::FlaskLoginManager);
        // A class slot write may change which function receives the code
        // assignment. A later slot write leaves an earlier bound alias intact.
        if self.framework_receiver_has_escaped(&class, None, access)
            || writes.iter().any(|write| {
                self.member_write(&class, method, (write.file, write.at))
                    .is_some()
            })
        {
            return Some(Value::Unknown);
        }
        Some(match code {
            MemberWriteValue::Replacement(Value::FrameworkCode(_)) => Value::IdentityFunction,
            _ => Value::Unknown,
        })
    }

    fn flask_login_identity_replacement(
        &mut self,
        file: ScopeId,
        at: Location,
        value: &Expression,
    ) -> Option<Value> {
        if !matches!(value.kind, ExpressionKind::Name(_)) {
            return None;
        }
        let Value::Callable(call) = self.probe_identity(file, value, at) else {
            return None;
        };
        let symbol = &self.symbols[call.target];
        let Binding::Definition(definition, _) = symbol.binding else {
            return None;
        };
        // Assigning a plain function to LoginManager's class dictionary
        // binds its first parameter when read through a manager instance.
        (!call.verified
            && matches!(call.receiver, Receiver::Ordinary)
            && !call.implicit_descriptor_receiver
            && symbol.scope == file
            && field_dispatch::plain_method(definition, 2)
            && returns_parameter(definition, &definition.parameters[1]))
        .then_some(Value::Callable(Invocation {
            implicit_descriptor_receiver: true,
            ..call
        }))
    }

    fn flask_login_allocator_patch(
        &mut self,
        file: ScopeId,
        at: Location,
        value: &Expression,
    ) -> Option<Value> {
        if !matches!(value.kind, ExpressionKind::Name(_)) {
            return None;
        }
        let Value::Callable(call) = self.probe_identity(file, value, at) else {
            return None;
        };
        (self.symbols[call.target].scope == file
            && self.flask_login_allocator_class(call).is_some())
        .then_some(Value::Callable(call))
    }

    fn flask_login_allocator_class(&self, call: Invocation) -> Option<&str> {
        let Binding::Definition(definition, _) = self.symbols[call.target].binding else {
            return None;
        };
        if call.verified
            || !matches!(call.receiver, Receiver::Ordinary)
            || call.implicit_descriptor_receiver
            || !field_dispatch::plain_method(definition, 1)
            || !definition.annotations.is_empty()
        {
            return None;
        }
        let [
            Statement {
                kind:
                    StatementKind::Return(Some(Expression {
                        kind:
                            ExpressionKind::Call {
                                function,
                                arguments,
                                keywords,
                            },
                        ..
                    })),
                ..
            },
        ] = body_without_docstring(definition)
        else {
            return None;
        };
        if let ExpressionKind::Name(class) = &function.kind
            && arguments.is_empty()
            && keywords.is_empty()
            && *class != definition.parameters[0].text
        {
            return Some(class);
        }
        None
    }

    fn index_command_global(
        &mut self,
        file: ScopeId,
        at: Location,
        name: &str,
        value: &Expression,
        conditional: bool,
    ) -> bool {
        let Some(binding) = self.local(file, name, at) else {
            return false;
        };
        if self.probe_callable_binding(binding).is_none() || name.starts_with("__") {
            return false;
        }
        let replacement = self.probe_identity(file, value, at);
        self.index_module_global_value(file, at, name, replacement, conditional);
        true
    }

    fn index_module_global_value(
        &mut self,
        file: ScopeId,
        at: Location,
        name: &str,
        replacement: Value,
        conditional: bool,
    ) {
        let value = if conditional || replacement.contains_unknown() {
            MemberWriteValue::Ambiguous
        } else {
            self.mutations.modeled.insert((file, position(at)));
            MemberWriteValue::Replacement(replacement)
        };
        self.mutations
            .module_globals
            .entry(file)
            .or_default()
            .entry(name.into())
            .or_default()
            .push(Write { file, at, value });
    }

    fn index_flask_globals_update(
        &mut self,
        file: ScopeId,
        at: Location,
        expression: &Expression,
        conditional: bool,
    ) -> bool {
        let Some((globals, name, replacement)) = flask_globals_update(expression) else {
            return false;
        };
        let current = Expression {
            kind: ExpressionKind::Name(name.to_owned()),
            at,
        };
        if name.starts_with("__")
            || !matches!(self.probe_identity(file, globals, at), Value::Provider(provider)
                if provider == "builtins.globals")
            || !matches!(
                self.probe_identity(file, &current, at),
                Value::Object(_, ObjectKind::FlaskLoginManager)
            )
        {
            return false;
        }
        let Value::Instance(class) = self.probe_identity(file, replacement, at) else {
            return false;
        };
        if !self.plain_default_provider(class, (file, at), &BTreeSet::new()) {
            return false;
        }
        self.index_module_global_value(file, at, name, Value::Instance(class), conditional);
        true
    }

    fn index_flask_global_setter(
        &mut self,
        file: ScopeId,
        at: Location,
        expression: &Expression,
    ) -> bool {
        let ExpressionKind::Call {
            function,
            arguments,
            keywords,
        } = &expression.kind
        else {
            return false;
        };
        if !arguments.is_empty()
            || !keywords.is_empty()
            || !matches!(function.kind, ExpressionKind::Name(_))
        {
            return false;
        }
        let Value::Callable(invocation) = self.probe_identity(file, function, at) else {
            return false;
        };
        let symbol = &self.symbols[invocation.target];
        let Binding::Definition(setter, scope) = symbol.binding else {
            return false;
        };
        let [
            Statement {
                kind: StatementKind::SetGlobalName { name, value },
                ..
            },
        ] = setter.body.as_slice()
        else {
            return false;
        };
        let ExpressionKind::Name(replacement) = &value.kind else {
            return false;
        };
        if invocation.verified
            || !matches!(invocation.receiver, Receiver::Ordinary)
            || symbol.scope != file
            || setter.kind != DefinitionKind::Function
            || !setter.decorators.is_empty()
            || !setter.parameters.is_empty()
            || !setter.defaults.is_empty()
            || !setter.annotations.is_empty()
            || !self.scopes[file].names.get(replacement.as_str()).is_some_and(|ids| ids.len() == 1)
            || !self.scopes[file].body.windows(2).any(|pair| {
                matches!(&pair[0].kind, StatementKind::Define(definition)
                    if std::ptr::eq(definition, setter))
                    && position(pair[1].at) == position(at)
            })
            || self.scopes.iter().enumerate().any(|(other, row)| {
                other != scope && row.file == file
                    && matches!(row.body, [Statement { kind: StatementKind::SetGlobalName { name: other, .. }, .. }]
                        if other.text == *replacement || other.text == name.text)
            })
        {
            return false;
        }

        // The immediately invoked helper can only assign the same bounded
        // instance when called again. Earlier lexical reads see the old slot.
        let current = Expression {
            kind: ExpressionKind::Name(name.text.clone()),
            at,
        };
        if !matches!(self.probe_identity(file, &current, at),
            Value::Object(site, ObjectKind::FlaskLoginManager) if site.0 == file)
        {
            return false;
        }
        let Value::Instance(class) = self.probe_identity(file, value, at) else {
            return false;
        };
        if !self.plain_default_provider(class, (file, at), &BTreeSet::new()) {
            return false;
        }
        self.index_module_global_value(file, at, &name.text, Value::Instance(class), false);
        self.mutations.flask_global_setters.insert(scope);
        true
    }

    pub(super) fn modeled_flask_global_setter(&self, scope: ScopeId) -> bool {
        self.mutations.flask_global_setters.contains(&scope)
    }

    fn index_flask_login_effect_call(
        &mut self,
        file: ScopeId,
        at: Location,
        expression: &Expression,
    ) -> bool {
        let ExpressionKind::Call {
            function,
            arguments,
            keywords,
        } = &expression.kind
        else {
            return false;
        };
        if !keywords.is_empty() {
            return false;
        }
        let Some((callee, call_scope, function)) =
            self.flask_login_effect_function(file, at, function)
        else {
            return false;
        };
        let (writer, scope, definition, arguments) = if let (
            [parameter],
            [argument],
            [
                Statement {
                    kind:
                        StatementKind::Evaluate(Expression {
                            kind:
                                ExpressionKind::Call {
                                    function: forwarded,
                                    arguments: forwarded_args,
                                    keywords: forwarded_keywords,
                                },
                            ..
                        }),
                    ..
                },
            ],
        ) = (
            function.parameters.as_slice(),
            arguments.as_slice(),
            body_without_docstring(function),
        ) && matches!(&forwarded.kind, ExpressionKind::Name(name) if *name == parameter.text)
            && forwarded_args.is_empty()
            && forwarded_keywords.is_empty()
        {
            let Some((writer, scope, definition)) =
                self.flask_login_effect_function(file, at, argument)
            else {
                return false;
            };
            (writer, scope, definition, &[][..])
        } else {
            (callee, call_scope, function, arguments.as_slice())
        };
        let [
            Statement {
                at: write_at,
                kind:
                    StatementKind::WriteAttribute {
                        receiver,
                        member,
                        value: Some(value),
                    },
            },
        ] = body_without_docstring(definition)
        else {
            return false;
        };
        let ExpressionKind::Name(name) = &receiver.kind else {
            return false;
        };
        let receiver = match (definition.parameters.as_slice(), arguments) {
            ([], []) => receiver,
            ([parameter], [argument]) if parameter.text == *name => argument,
            _ => return false,
        };
        if !flask_login_callback(member)
            || !matches!(&value.kind, ExpressionKind::Name(replacement)
                if definition.parameters.iter().all(|parameter| parameter.text != *replacement))
        {
            return false;
        }
        let resolved = self.probe_identity(file, receiver, at);
        if !match resolved {
            Value::Provider(provider) if is_flask_login_constructor(&provider) => self
                .flask_login_identity_replacement(file, at, value)
                .is_some(),
            Value::Object(_, ObjectKind::FlaskLoginManager) => matches!(
                self.flask_login_effect_function(file, at, value),
                Some((_, _, replacement)) if replacement.parameters.len() == 1
                    && returns_parameter(replacement, &replacement.parameters[0])
            ),
            _ => false,
        } {
            return false;
        }

        self.index_member_write(file, at, receiver, member, Some(value), false);
        if !self.modeled_framework_write(file, at) {
            return false;
        }
        self.mutations.modeled.insert((scope, position(*write_at)));
        self.mutations
            .flask_login_writers
            .insert(writer.target, *write_at);
        self.mutations.flask_login_effect_calls.insert(
            (file, position(at)),
            FlaskLoginEffectCall {
                callee: callee.target,
                forwarded: (writer.target != callee.target).then_some(writer),
            },
        );
        true
    }

    fn flask_login_effect_function(
        &mut self,
        file: ScopeId,
        at: Location,
        expression: &Expression,
    ) -> Option<(Invocation, ScopeId, &'a Definition)> {
        if !matches!(expression.kind, ExpressionKind::Name(_)) {
            return None;
        }
        let Value::Callable(invocation) = self.probe_identity(file, expression, at) else {
            return None;
        };
        let symbol = &self.symbols[invocation.target];
        let Binding::Definition(function, scope) = symbol.binding else {
            return None;
        };
        (symbol.scope == file
            && !invocation.verified
            && matches!(invocation.receiver, Receiver::Ordinary)
            && !invocation.implicit_descriptor_receiver
            && function.annotations.is_empty()
            && field_dispatch::plain_method(function, function.parameters.len()))
        .then_some((invocation, scope, function))
    }

    pub(super) fn flask_login_mutator_dispatch(
        &mut self,
        callee: SymbolId,
        call: CallArguments<'_>,
    ) -> Option<Invocation> {
        let modeled = self
            .mutations
            .flask_login_effect_calls
            .get(&(call.scope, position(call.at)))
            .filter(|effect| effect.callee == callee);
        let forwarded = modeled.and_then(|effect| effect.forwarded);
        if modeled.is_none() && self.mutations.flask_login_writers.contains_key(&callee) {
            self.scope_issue(
                call.scope,
                call.at,
                "unresolved_attribute_write",
                "Flask callback mutation is outside the bounded initializer",
            );
        }
        forwarded
    }

    pub(super) fn report_escaped_flask_login_mutators(&mut self, reach: &Reachability) {
        self.issues.extend(
            self.mutations
                .flask_login_writers
                .iter()
                .filter(|&(&target, _)| {
                    reach
                        .evidence
                        .range((target, "", "")..)
                        .take_while(|(id, _, _)| *id == target)
                        .any(|(_, kind, _)| !matches!(*kind, "direct_call" | "type_reference"))
                })
                .map(|(&target, &at)| {
                    Issue::new(
                        "unresolved_attribute_write",
                        &self.files[self.symbols[target].scope].path,
                        "Flask callback mutation can escape the bounded initializer",
                    )
                    .at(at)
                }),
        );
    }

    pub(super) fn walk_flask_globals_update(
        &mut self,
        scope: ScopeId,
        expression: &Expression,
        at: Location,
    ) -> bool {
        if self.modeled_framework_write(scope, at)
            && let Some((_, _, replacement)) = flask_globals_update(expression)
        {
            self.walk(scope, replacement, at);
            return true;
        }
        false
    }

    fn index_flask_login_mock_start(
        &mut self,
        file: ScopeId,
        at: Location,
        expression: &Expression,
        conditional: bool,
    ) -> bool {
        let Some((constructor, arguments)) = mock_start(expression) else {
            return false;
        };
        let Value::Provider(provider) = self.probe_identity(file, constructor, at) else {
            return false;
        };
        let dotted_receiver;
        let (receiver, member, replacement) = match (provider.as_str(), arguments) {
            (
                "unittest.mock.patch",
                [
                    Expression {
                        kind: ExpressionKind::Text(target),
                        ..
                    },
                    value,
                ],
            ) => {
                let Some(rest) = target
                    .strip_prefix(self.files[file].module.as_str())
                    .and_then(|rest| rest.strip_prefix('.'))
                else {
                    return false;
                };
                let Some((name, member)) = rest.split_once('.') else {
                    return false;
                };
                dotted_receiver = Expression {
                    kind: ExpressionKind::Name(name.to_owned()),
                    at,
                };
                (&dotted_receiver, member, value)
            }
            (
                "unittest.mock.patch.object",
                [
                    receiver,
                    Expression {
                        kind: ExpressionKind::Text(member),
                        ..
                    },
                    value,
                ],
            ) => (receiver, member.as_str(), value),
            _ => return false,
        };
        if !flask_login_callback(member) {
            return false;
        }
        let kind = ObjectKind::FlaskLoginManager;
        let known_target = match self.probe_identity(file, receiver, at) {
            Value::Object(site, ObjectKind::FlaskLoginManager) => matches!(
                self.flask_member(site, kind, member, (file, at)),
                Value::Method(..)
            ),
            Value::Provider(name)
                if provider == "unittest.mock.patch.object"
                    && is_flask_login_constructor(&name) =>
            {
                let class = ReceiverKey::FlaskBase(kind);
                !self.framework_receiver_has_escaped(&class, None, (file, at))
                    && self.member_write(&class, member, (file, at)).is_none()
            }
            _ => false,
        };
        if known_target {
            self.index_member_write(file, at, receiver, member, Some(replacement), conditional);
        }
        known_target
    }

    fn index_property_mock_start(
        &mut self,
        file: ScopeId,
        at: Location,
        expression: &Expression,
    ) -> bool {
        let Some((
            constructor,
            [
                Expression {
                    kind: ExpressionKind::Text(target),
                    ..
                },
                replacement,
            ],
        )) = mock_start(expression)
        else {
            return false;
        };
        let access = (file, at);
        if !matches!(
            replacement.kind,
            ExpressionKind::ConstantLambda | ExpressionKind::NullaryConstantLambda
        ) || !self.native_class_provider_available("unittest")
            || !matches!(self.probe_identity(file, constructor, at), Value::Provider(provider)
                if provider == "unittest.mock.patch")
            || self
                .imported_module_write("unittest.mock", access)
                .is_some()
            || ["patch", "_patch", "_get_target"].into_iter().any(|name| {
                self.module_member_write("unittest.mock", name, access)
                    .is_some()
            })
            || ["start", "__enter__"].into_iter().any(|name| {
                self.module_member_write("unittest.mock._patch", name, access)
                    .is_some()
            })
        {
            return false;
        }
        let Some((module, name)) = target.rsplit_once('.') else {
            return false;
        };
        let value = self.probe_identity(file, replacement, at);
        if module == "builtins" && name == "property" {
            self.mutations
                .members
                .entry(ReceiverKey::Module(module.into()))
                .or_default()
                .entry(name.into())
                .or_default()
                .push(Write {
                    file,
                    at,
                    value: MemberWriteValue::Replacement(value),
                });
            self.mutations.modeled.insert((file, position(at)));
            return true;
        }
        if module != self.files[file].module || !skarmory_python::simple_name(name) {
            return false;
        }
        let Some(binding) = self.local(file, name, at) else {
            return false;
        };
        if self.binding_depends_on_branch(binding, at) {
            return false;
        }
        let original = self.binding(binding, at, 0);
        let known_slot = match original {
            Value::Provider(provider) => provider == "builtins.property",
            Value::Callable(call) => {
                !call.verified
                    && matches!(call.receiver, Receiver::Ordinary)
                    && self.property_factory_definition(call.target)
            }
            _ => false,
        };
        if !known_slot {
            return false;
        }
        self.read.insert(binding);
        self.index_module_global_value(file, at, name, value, false);
        true
    }

    fn index_property_factory_code(
        &mut self,
        file: ScopeId,
        at: Location,
        receiver: &Expression,
        value: &Expression,
    ) -> bool {
        let ExpressionKind::Member(replacement, member) = &value.kind else {
            return false;
        };
        if member != "__code__" {
            return false;
        }
        let Value::Callable(target) = self.probe_identity(file, receiver, at) else {
            return false;
        };
        let Value::Callable(replacement) = self.probe_identity(file, replacement, at) else {
            return false;
        };
        let Binding::Definition(definition, _) = self.symbols[replacement.target].binding else {
            return false;
        };
        if [target, replacement].iter().any(|call| {
            call.verified
                || !matches!(call.receiver, Receiver::Ordinary)
                || self.symbols[call.target].scope != file
        }) || !field_dispatch::plain_method(definition, 0)
            || !matches!(body_without_docstring(definition), [Statement {
                kind: StatementKind::Return(Some(value)), ..
            }] if closures::inert_default(value))
            || !self.property_factory_definition(target.target)
        {
            return false;
        }
        self.record_source_receiver_write(file, at, &Value::Callable(target), Some("__code__"));
        self.mutations
            .property_factory_code
            .entry(target.target)
            .or_default()
            .push(Write {
                file,
                at,
                value: MemberWriteValue::Replacement(Value::NullaryConstantFunction),
            });
        self.mutations.modeled.insert((file, position(at)));
        self.edge(file, replacement.target, "code_reference", "certain");
        true
    }

    pub(super) fn property_factory_call_target(
        &self,
        function: SymbolId,
        access: (ScopeId, Location),
    ) -> Option<Value> {
        let origin = self.symbols[function].scope;
        match self.write_value(
            self.mutations.property_factory_code.get(&function)?,
            Some(origin),
            access,
        )? {
            MemberWriteValue::Replacement(value) => Some(value),
            _ => Some(Value::Unknown),
        }
    }

    pub(super) fn walk_modeled_mock_start(
        &mut self,
        scope: ScopeId,
        expression: &Expression,
        at: Location,
    ) -> bool {
        if self.modeled_framework_write(scope, at)
            && let Some((constructor, arguments)) = mock_start(expression)
        {
            self.walk(scope, constructor, at);
            for argument in arguments {
                self.walk(scope, argument, at);
            }
            return true;
        }
        false
    }

    fn index_opaque_command_escape(
        &mut self,
        file: ScopeId,
        at: Location,
        function: &Expression,
        arguments: &[Expression],
        keywords: &[(String, Expression)],
    ) {
        let opaque = match self.probe_identity(file, function, at) {
            Value::Unknown => true,
            Value::Provider(provider) => !is_known_call(&provider, true),
            _ => false,
        };
        if !opaque {
            return;
        }
        for argument in arguments
            .iter()
            .chain(keywords.iter().map(|(_, value)| value))
        {
            let Value::Callable(target) = self.probe_identity(file, argument, at) else {
                continue;
            };
            if target.verified {
                continue;
            }
            let write = Write {
                file,
                at,
                value: MemberWriteValue::Ambiguous,
            };
            if self.is_django_command_class(target.target) {
                self.mutations
                    .members
                    .entry(ReceiverKey::Class(target.target))
                    .or_default()
                    .entry("handle".into())
                    .or_default()
                    .push(write);
            } else if self.symbols[target.target].name.text == "handle"
                && let Some(owner) = self.scopes[self.symbols[target.target].scope].owner
                && self.is_django_command_class(owner)
            {
                self.mutations
                    .command_code
                    .entry(target.target)
                    .or_default()
                    .push(write);
            }
        }
    }

    fn index_django_command_installer(
        &mut self,
        file: ScopeId,
        at: Location,
        function: &Expression,
        arguments: &[Expression],
        keywords: &[(String, Expression)],
        conditional: bool,
    ) -> bool {
        let ([supplied], []) = (arguments, keywords) else {
            return false;
        };
        let Value::Callable(callee) = self.probe_identity(file, function, at) else {
            return false;
        };
        let Binding::Definition(definition, body) = self.symbols[callee.target].binding else {
            return false;
        };
        if callee.verified
            || !matches!(callee.receiver, Receiver::Ordinary)
            || callee.implicit_descriptor_receiver
            || !field_dispatch::plain_method(definition, 1)
            || !definition.annotations.is_empty()
            || self.symbols[callee.target].scope != self.scopes[body].file
        {
            return false;
        }
        let [statement] = body_without_docstring(definition) else {
            return false;
        };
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
            return false;
        };
        let ([receiver, field, value], []) = (arguments.as_slice(), keywords.as_slice()) else {
            return false;
        };
        let ExpressionKind::Text(field) = &field.kind else {
            return false;
        };
        if !matches!(&receiver.kind, ExpressionKind::Name(parameter) if parameter == &definition.parameters[0].text)
            || !matches!(self.probe_identity(body, function, statement.at),
                Value::Provider(provider) if provider == "builtins.setattr")
        {
            return false;
        }

        let Value::Callable(target) = self.probe_identity(file, supplied, at) else {
            return false;
        };
        if target.verified || target.implicit_descriptor_receiver {
            return false;
        }
        if field == "__code__" {
            let ExpressionKind::Member(code, attribute) = &value.kind else {
                return false;
            };
            let symbol = &self.symbols[target.target];
            if symbol.name.text != "handle"
                || matches!(target.receiver, Receiver::Bound(_))
                || attribute != "__code__"
            {
                return false;
            }
            let Some(owner) = self.scopes[symbol.scope].owner else {
                return false;
            };
            if !self.plain_installer_command(owner) {
                return false;
            }
            let Value::Callable(replacement) = self.probe_identity(body, code, statement.at) else {
                return false;
            };
            if replacement.verified
                || !matches!(replacement.receiver, Receiver::Ordinary)
                || replacement.implicit_descriptor_receiver
                || !self.closed_django_command_code(
                    target.target,
                    replacement.target,
                    self.scopes[body].file,
                )
            {
                return false;
            }
            // The code retains the old function's globals and needs no
            // calling edge in the installer.
            self.edge(body, replacement.target, "code_reference", "possible");
            self.mutations
                .command_code
                .entry(target.target)
                .or_default()
                .push(Write {
                    file,
                    at,
                    value: if conditional {
                        MemberWriteValue::Ambiguous
                    } else {
                        MemberWriteValue::Replacement(Value::FrameworkCode(replacement.target))
                    },
                });
            self.mutations
                .django_command_installers
                .insert((file, position(at)));
            return true;
        }
        if field != "handle"
            || !matches!(target.receiver, Receiver::Ordinary)
            || !self.plain_installer_command(target.target)
        {
            return false;
        }
        let Value::Callable(replacement) = self.probe_identity(body, value, statement.at) else {
            return false;
        };
        if replacement.verified
            || !matches!(replacement.receiver, Receiver::Ordinary)
            || replacement.implicit_descriptor_receiver
            || !self.bounded_framework_function(replacement.target)
        {
            return false;
        }
        self.mutations
            .members
            .entry(ReceiverKey::Class(target.target))
            .or_default()
            .entry(field.clone())
            .or_default()
            .push(Write {
                file,
                at,
                value: if conditional {
                    MemberWriteValue::Ambiguous
                } else {
                    MemberWriteValue::Replacement(Value::Callable(replacement))
                },
            });
        self.mutations
            .django_command_installers
            .insert((file, position(at)));
        true
    }

    fn plain_installer_command(&mut self, class: SymbolId) -> bool {
        let scope = self.symbols[class].scope;
        let Binding::Definition(definition, _) = self.symbols[class].binding else {
            return false;
        };
        let [base] = definition.bases.as_slice() else {
            return false;
        };
        self.is_django_command_class(class)
            && !definition.has_class_keywords()
            && definition.decorators.is_empty()
            && matches!(self.probe_identity(scope, base, definition.name.at), Value::Provider(provider)
                if framework_class_provider(&provider) == Some(FrameworkClassRole::DjangoCommand))
    }

    pub(super) fn modeled_django_command_installer(&self, scope: ScopeId, at: Location) -> bool {
        self.mutations
            .django_command_installers
            .contains(&(scope, position(at)))
    }

    fn index_django_command_code(
        &mut self,
        file: ScopeId,
        at: Location,
        target: SymbolId,
        value: Option<&Expression>,
        conditional: bool,
    ) -> bool {
        let symbol = &self.symbols[target];
        let Some(class) = self.scopes[symbol.scope].owner else {
            return false;
        };
        if symbol.name.text != "handle"
            || !self.is_class(class)
            || self.framework_class_role(class, &mut BTreeSet::new(), 0)
                != Some(FrameworkClassRole::DjangoCommand)
        {
            return false;
        }
        let replacement = value.and_then(|value| {
            let Value::FrameworkCode(replacement) = self.probe_identity(file, value, at) else {
                return None;
            };
            self.closed_django_command_code(target, replacement, file)
                .then_some(replacement)
        });
        let value = match replacement {
            Some(replacement) if !conditional => {
                self.mutations.modeled.insert((file, position(at)));
                MemberWriteValue::Replacement(Value::FrameworkCode(replacement))
            }
            _ => MemberWriteValue::Ambiguous,
        };
        self.mutations
            .command_code
            .entry(target)
            .or_default()
            .push(Write { file, at, value });
        true
    }

    fn closed_django_command_code(
        &self,
        target: SymbolId,
        replacement: SymbolId,
        file: ScopeId,
    ) -> bool {
        let Binding::Definition(original, _) = self.symbols[target].binding else {
            return false;
        };
        let replacement = &self.symbols[replacement];
        let Binding::Definition(code, _) = replacement.binding else {
            return false;
        };
        let original_class = self.scopes[self.symbols[target].scope]
            .owner
            .expect("command method has a class");
        let original_file = self.scopes[self.symbols[original_class].scope].file;
        // A module function's inert code has no free variables. A method in
        // a module class can still close over Python's implicit __class__ cell.
        replacement.scope == file
            && self.symbols[original_class].scope == original_file
            && original.kind == DefinitionKind::Function
            && code.kind == DefinitionKind::Function
            && !original.is_generator
            && !code.is_generator
            && original.decorators.is_empty()
            && code.decorators.is_empty()
            && !namespace_free_names(
                original,
                self.files[original_file].facts.postponed_annotations,
            )
            .iter()
            .any(|name| matches!(*name, "__class__" | "super"))
            && original
                .parameters
                .iter()
                .map(|p| &p.text)
                .eq(code.parameters.iter().map(|p| &p.text))
            && original.positional_parameter_count == code.positional_parameter_count
            && original.positional_only_parameter_count == code.positional_only_parameter_count
            && original.has_variadic_positional_parameter == code.has_variadic_positional_parameter
            && original.has_variadic_keyword_parameter == code.has_variadic_keyword_parameter
            && matches!(
                body_without_docstring(code),
                [Statement {
                    kind: StatementKind::Return(None)
                        | StatementKind::Return(Some(Expression {
                            kind: ExpressionKind::None,
                            ..
                        })),
                    ..
                }]
            )
    }

    pub(super) fn django_command_code_write(
        &self,
        target: SymbolId,
        access: (ScopeId, Location),
    ) -> Option<MemberWriteValue> {
        let original = self.scopes[self.symbols[target].scope].file;
        self.write_value(
            self.mutations.command_code.get(&target)?,
            Some(original),
            access,
        )
    }

    pub(super) fn django_command_has_code_write(&self, target: SymbolId) -> bool {
        self.mutations.command_code.contains_key(&target)
    }

    fn index_django_form_table_field(
        &mut self,
        file: ScopeId,
        at: Location,
        class: &Expression,
        field: &str,
        value: &Expression,
        conditional: bool,
    ) {
        let Value::Callable(invocation) = self.probe_identity(file, class, at) else {
            return;
        };
        let class = invocation.target;
        if !self.is_class(class) || !self.django_plain_form_tables(class, (file, at)) {
            return;
        }
        let replacement = self.probe_identity(file, value, at);
        let value = if conditional
            || !matches!(
                replacement,
                Value::DjangoField(django_forms::Field::Form { widget: None })
            ) {
            MemberWriteValue::Ambiguous
        } else {
            self.mutations.modeled.insert((file, position(at)));
            MemberWriteValue::Replacement(replacement)
        };
        self.mutations
            .form_table_fields
            .entry(class)
            .or_default()
            .entry(field.into())
            .or_default()
            .push(Write { file, at, value });
    }

    pub(super) fn has_django_form_table_edits(&self, class: SymbolId) -> bool {
        self.mutations.form_table_fields.contains_key(&class)
    }

    pub(super) fn django_form_table_fields_at(
        &self,
        class: SymbolId,
        access: (ScopeId, Location),
    ) -> Option<Vec<String>> {
        let original = self.scopes[self.symbols[class].scope].file;
        let mut fields = Vec::new();
        if let Some(table) = self.mutations.form_table_fields.get(&class) {
            for (name, writes) in table {
                match self.write_value(writes, Some(original), access) {
                    Some(MemberWriteValue::Replacement(_)) => fields.push(name.clone()),
                    None => {}
                    _ => return None,
                }
            }
        }
        Some(fields)
    }

    pub(super) fn has_module_binding_write(&self, file: ScopeId, name: &str) -> bool {
        let module = &self.files[file].module;
        (name == "property"
            && self
                .mutations
                .property_global_writers
                .keys()
                .any(|&scope| self.scopes[scope].file == file))
            || self
                .mutations
                .module_globals
                .get(&file)
                .is_some_and(|members| members.contains_key(name))
            || self
                .mutations
                .members
                .get(&ReceiverKey::Module(module.clone()))
                .is_some_and(|members| members.contains_key(name))
            || self.mutations.modules.contains_key(module)
    }

    pub(super) fn has_module_global_store(&self, file: ScopeId, name: &str) -> bool {
        self.mutations
            .module_globals
            .get(&file)
            .is_some_and(|members| members.contains_key(name))
    }

    pub(super) fn property_global_read(
        &mut self,
        scope: ScopeId,
        before: Location,
        implicit_builtin: bool,
    ) -> Option<Value> {
        if let Some((written, value)) = self.mutations.property_global_writers.get(&scope)
            && position(*written) < position(before)
        {
            return Some(value.clone());
        }
        if self
            .mutations
            .property_global_writers
            .keys()
            .any(|&writer| self.scopes[writer].file == self.scopes[scope].file)
        {
            self.scope_issue(
                scope,
                before,
                "unresolved_global_write",
                "property can depend on a deferred write to the module namespace",
            );
            return Some(Value::Unknown);
        }
        if !implicit_builtin {
            return None;
        }
        let file = self.scopes[scope].file;
        let writes = self.mutations.module_globals.get(&file)?.get("property")?;
        match self.write_value(writes, Some(file), (scope, before)) {
            Some(MemberWriteValue::Replacement(value)) => Some(value),
            Some(MemberWriteValue::Ambiguous)
                if self.full_phase03_sources
                    && scope != file
                    && !self.scopes[file].open_wildcard
                    && self.local(file, "__builtins__", END).is_none()
                    && self
                        .module_member_write("builtins", "property", (scope, before))
                        .is_none()
                    && writes.iter().all(|write| {
                        matches!(
                            write.value,
                            MemberWriteValue::Replacement(Value::ConstantFunction)
                        )
                    }) =>
            {
                Some(Value::alternatives(vec![
                    Value::Provider("builtins.property".into()),
                    Value::ConstantFunction,
                ]))
            }
            Some(write) => Some(self.module_global_value(scope, before, write)),
            None => None,
        }
    }

    fn function_owns_module_globals(
        &mut self,
        file: ScopeId,
        mapping: &Expression,
        at: Location,
    ) -> bool {
        let ExpressionKind::Member(receiver, name) = &mapping.kind else {
            return false;
        };
        name == "__globals__"
            && matches!(self.probe_identity(file, receiver, at), Value::Callable(call)
                if !call.verified && matches!(call.receiver, Receiver::Ordinary)
                    && self.symbols[call.target].scope == file
                    && matches!(self.symbols[call.target].binding,
                        Binding::Definition(definition, _) if definition.kind == DefinitionKind::Function
                            && definition.decorators.is_empty()))
    }

    fn index_property_global_setters(&mut self) {
        if !self.scopes.iter().any(|scope| {
            matches!(scope.body, [
            Statement { kind: StatementKind::SetGlobalName { name, .. }, .. }
        ] if name.text == "property")
        }) {
            return;
        }
        for scope in self.files.len()..self.scopes.len() {
            let [
                first,
                Statement {
                    kind: StatementKind::Return(Some(_)),
                    ..
                },
            ] = self.scopes[scope].body
            else {
                continue;
            };
            let StatementKind::Evaluate(Expression {
                kind:
                    ExpressionKind::Call {
                        function,
                        arguments,
                        keywords,
                    },
                ..
            }) = &first.kind
            else {
                continue;
            };
            if !arguments.is_empty()
                || !keywords.is_empty()
                || !matches!(function.kind, ExpressionKind::Name(_))
            {
                continue;
            }
            let Value::Callable(call) = self.probe_identity(scope, function, first.at) else {
                continue;
            };
            let Binding::Definition(definition, setter) = self.symbols[call.target].binding else {
                continue;
            };
            let [
                Statement {
                    kind: StatementKind::SetGlobalName { name, value },
                    ..
                },
            ] = definition.body.as_slice()
            else {
                continue;
            };
            if call.verified
                || !matches!(call.receiver, Receiver::Ordinary)
                || self.scopes[setter].file != self.scopes[scope].file
                || !field_dispatch::plain_method(definition, 0)
                || name.text != "property"
                || !matches!(
                    value.kind,
                    ExpressionKind::ConstantLambda | ExpressionKind::NullaryConstantLambda
                )
                || self.source_function_may_change(call.target, (scope, first.at))
            {
                continue;
            }
            let replacement = self.probe_identity(setter, value, value.at);
            self.mutations
                .property_global_writers
                .insert(scope, (first.at, replacement));
            self.mutations.property_global_setters.insert(setter);
        }
    }

    pub(super) fn modeled_property_global_setter(&self, scope: ScopeId) -> bool {
        self.mutations.property_global_setters.contains(&scope)
    }

    pub(super) fn property_globals(
        &mut self,
        scope: ScopeId,
        mapping: &Expression,
        at: Location,
    ) -> bool {
        matches!(&mapping.kind, ExpressionKind::Call { function, arguments, keywords }
            if arguments.is_empty() && keywords.is_empty()
                && matches!(self.probe_identity(scope, function, at), Value::Provider(provider)
                    if provider == "builtins.globals"))
    }

    pub(super) fn module_global_write(
        &self,
        file: ScopeId,
        name: &str,
        before: Location,
        access: (ScopeId, Location),
    ) -> Option<MemberWriteValue> {
        let writes = self.mutations.module_globals.get(&file)?.get(name)?;
        let before = if access.0 == file && position(access.1) < position(before) {
            access.1
        } else {
            before
        };
        let end = writes.partition_point(|write| position(write.at) < position(before));
        let binding = self.local(file, name, before)?;
        let start = writes
            .partition_point(|write| position(write.at) < position(self.symbols[binding].name.at));
        let writes = writes.get(start..end)?;
        if !writes.is_empty() && self.binding_depends_on_branch(binding, before) {
            return Some(MemberWriteValue::Ambiguous);
        }
        self.write_value(writes, Some(file), access)
    }

    fn modeled_mutation_member(&mut self, receiver: &ReceiverKey, member: &str) -> bool {
        match receiver {
            ReceiverKey::Class(class) => {
                if self.wildcard_static_method(*class, member).is_some() {
                    return true;
                }
                if self.fastapi_direct_subclass_scope(*class, 0).is_some() {
                    return fastapi::is_supported_app_method(member)
                        || matches!(
                            member,
                            "__new__" | "__init__" | "__getattr__" | "__getattribute__"
                        );
                }
                let role = self.framework_class_role(*class, &mut BTreeSet::new(), 0);
                role.is_some_and(|role| {
                    role.is_unittest()
                        && (member.starts_with("test")
                            || matches!(
                                member,
                                "runTest"
                                    | "setUp"
                                    | "tearDown"
                                    | "setUpClass"
                                    | "tearDownClass"
                                    | "asyncSetUp"
                                    | "asyncTearDown"
                                    | "setUpTestData"
                                    | "_pre_setup"
                                    | "_post_teardown"
                            ))
                        || role == FrameworkClassRole::DjangoAppConfig && member == "ready"
                        || role == FrameworkClassRole::DjangoView
                            && (matches!(
                                member,
                                "__init__"
                                    | "__new__"
                                    | "__getattribute__"
                                    | "__getattr__"
                                    | "setup"
                                    | "dispatch"
                                    | "http_method_names"
                                    | "http_method_not_allowed"
                                    | "request"
                            ) || self
                                .class_lineage(*class)
                                .0
                                .into_iter()
                                .any(|body| self.local(body, member, END).is_some()))
                        || role == FrameworkClassRole::DjangoCommand
                            && (matches!(
                                member,
                                "__new__"
                                    | "__init__"
                                    | "__getattribute__"
                                    | "run_from_argv"
                                    | "print_help"
                                    | "create_parser"
                                    | "add_arguments"
                                    | "execute"
                                    | "handle"
                            ) || self
                                .class_lineage(*class)
                                .0
                                .into_iter()
                                .any(|body| self.local(body, member, END).is_some()))
                        || role == FrameworkClassRole::DjangoSignal && member == "connect"
                        || role == FrameworkClassRole::ClickCommand && member == "invoke"
                        || role == FrameworkClassRole::DrfViewSet && drf::is_viewset_action(member)
                        || role == FrameworkClassRole::DrfSerializer
                            && drf::is_serializer_mutation(member)
                        || matches!(
                            role,
                            FrameworkClassRole::DjangoForm | FrameworkClassRole::DjangoModelForm
                        ) && matches!(member, "base_fields" | "declared_fields")
                })
            }
            ReceiverKey::Module(module) => {
                if let Some(&file) = self.modules.get(module.as_str()) {
                    if self.is_wildcard_module(file)
                        && !member.starts_with("__")
                        && self.local(file, member, END).is_some()
                    {
                        return true;
                    }
                    return self
                        .local(file, member, END)
                        .and_then(|binding| self.probe_callable_binding(binding))
                        .filter(|binding| self.is_class(binding.target))
                        .is_some_and(|binding| {
                            self.framework_class_role(binding.target, &mut BTreeSet::new(), 0)
                                .is_some_and(|role| {
                                    role.is_unittest()
                                        || role == FrameworkClassRole::DjangoAppConfig
                                        || role == FrameworkClassRole::DjangoCommand
                                            && member == "Command"
                                })
                        });
                }
                let qualified = format!("{module}.{member}");
                framework_class_provider(&qualified).is_some_and(|role| {
                    role.is_unittest()
                        || matches!(
                            role,
                            FrameworkClassRole::DjangoForm
                                | FrameworkClassRole::DjangoModelForm
                                | FrameworkClassRole::DjangoFormField
                        )
                }) || matches!(
                    qualified.as_str(),
                    "flask.Flask"
                        | "flask.app.Flask"
                        | "flask.Blueprint"
                        | "flask.blueprints.Blueprint"
                        | "celery.Celery"
                        | "celery.signals.setup_logging"
                        | celery::LOGGING_CONNECT
                ) || is_flask_login_constructor(&qualified)
                    || gin::tracks_provider_member(&qualified)
                    || traitlets::tracks_provider_member(&qualified)
                    || click_command_provider(&qualified)
                    || mcp_tools::is_server_provider(&qualified)
                    || is_typer_constructor(&qualified)
                    || is_django_receiver(&qualified)
                    || is_django_signal_constructor(&qualified)
                    || is_django_runpython(&qualified)
                    || django_template_paths::is_pathlib_member(module, member)
                    || matches!(
                        qualified.as_str(),
                        logging_config::DICT_CONFIG | "logging.config.dictConfigClass"
                    )
                    || matches!(
                        qualified.as_str(),
                        "django.urls" | "django.utils.autoreload.run_with_reloader"
                    )
                    || member == "connect" && is_django_signal(module)
            }
            ReceiverKey::Signal(_) => member == "connect",
            ReceiverKey::Future(_) => {
                matches!(member, "add_done_callback" | "set_result" | "result")
            }
            ReceiverKey::McpServer(_) => {
                matches!(member, "tool" | "add_tool" | "_tool_manager" | "__class__")
            }
            ReceiverKey::McpServerBase => matches!(
                member,
                "tool" | "add_tool" | "__new__" | "__init__" | "__getattr__" | "__getattribute__"
            ),
            ReceiverKey::TyperApp(_) => matches!(member, "callback" | "__class__"),
            ReceiverKey::FlaskLoginManager(_) => {
                flask_login_callback(member)
                    || matches!(member, "__class__" | "config" | "login_view")
            }
            ReceiverKey::FlaskApplication(_) => {
                matches!(member, "__class__" | "config" | "register_blueprint")
                    || [ObjectKind::FlaskApp, ObjectKind::FlaskBlueprint]
                        .into_iter()
                        .any(|kind| {
                            is_route(kind, member, true) || is_imperative_registration(kind, member)
                        })
            }
            ReceiverKey::FlaskBase(kind) => {
                is_route(*kind, member, true)
                    || is_imperative_registration(*kind, member)
                    || matches!(
                        member,
                        "__new__" | "__init__" | "__getattr__" | "__getattribute__"
                    )
                    || matches!(kind, ObjectKind::FlaskApp | ObjectKind::FlaskBlueprint)
                        && member == "register_blueprint"
                    || *kind == ObjectKind::FlaskApp
                        && matches!(member, "config" | "config_class" | "make_config")
                    || *kind == ObjectKind::FlaskLoginManager && member == "config"
            }
            ReceiverKey::Fastapi(_) => {
                is_route(ObjectKind::App, member, true)
                    || is_imperative_registration(ObjectKind::App, member)
                    || matches!(
                        member,
                        "include_router" | "mount" | "middleware" | "add_middleware"
                    )
            }
            ReceiverKey::FastapiBase => {
                fastapi::is_supported_app_method(member)
                    || matches!(
                        member,
                        "__new__" | "__init__" | "__getattr__" | "__getattribute__"
                    )
            }
        }
    }

    fn mutation_receiver(&self, receiver: &Value) -> Option<ReceiverKey> {
        match receiver {
            Value::Callable(invocation) if self.is_class(invocation.target) => {
                Some(ReceiverKey::Class(invocation.target))
            }
            Value::Module(file) => Some(ReceiverKey::Module(self.files[*file].module.clone())),
            Value::Provider(provider) if fastapi::is_app_constructor(provider) => {
                Some(ReceiverKey::FastapiBase)
            }
            Value::McpServer(site) => Some(ReceiverKey::McpServer(*site)),
            Value::Future(future) => Some(ReceiverKey::Future(future.site)),
            Value::Provider(provider) if mcp_tools::is_server_provider(provider) => {
                Some(ReceiverKey::McpServerBase)
            }
            Value::Provider(provider) if flask::provider_kind(provider).is_some() => {
                flask::provider_kind(provider).map(ReceiverKey::FlaskBase)
            }
            Value::Provider(module)
                if provider_module(module)
                    || module == "importlib"
                    || protected_provider_members(module).next().is_some()
                    || is_django_signal(module)
                    || module == "celery.signals.setup_logging" =>
            {
                Some(ReceiverKey::Module(module.clone()))
            }
            Value::DjangoSignal(site) => Some(ReceiverKey::Signal(*site)),
            Value::Object(site, ObjectKind::TyperApp) => Some(ReceiverKey::TyperApp(*site)),
            Value::Object(site, ObjectKind::FlaskLoginManager) => {
                Some(ReceiverKey::FlaskLoginManager(*site))
            }
            Value::Object(site, ObjectKind::FlaskApp | ObjectKind::FlaskBlueprint) => {
                Some(ReceiverKey::FlaskApplication(*site))
            }
            Value::Object(
                site,
                ObjectKind::App
                | ObjectKind::Router
                | ObjectKind::StarletteApp
                | ObjectKind::AiohttpRouteTable,
            )
            | Value::FastapiSubclassApp(site, _) => Some(ReceiverKey::Fastapi(*site)),
            _ => None,
        }
    }

    pub(super) fn modeled_framework_write(&self, scope: ScopeId, at: Location) -> bool {
        self.mutations.modeled.contains(&(scope, position(at)))
    }

    fn record_source_receiver_write(
        &mut self,
        scope: ScopeId,
        at: Location,
        receiver: &Value,
        member: Option<&str>,
    ) {
        let receiver = match receiver {
            Value::Callable(invocation) if self.is_class(invocation.target) => {
                SourceReceiver::Class(invocation.target)
            }
            Value::Instance(class) => SourceReceiver::Instance(*class),
            Value::Callable(invocation)
                if member.is_none_or(|name| {
                    matches!(
                        name,
                        "__code__" | "__defaults__" | "__kwdefaults__" | "__globals__" | "__dict__"
                    )
                }) =>
            {
                SourceReceiver::Function(invocation.target)
            }
            Value::Alternatives(receivers) => {
                for receiver in receivers {
                    self.record_source_receiver_write(scope, at, receiver, member);
                }
                return;
            }
            _ => return,
        };
        self.mutations
            .source_receiver_writes
            .entry(receiver)
            .or_default()
            .push(SourceWrite {
                scope,
                at,
                member: member.map(str::to_owned),
            });
    }

    pub(super) fn source_class_may_change(
        &self,
        class: SymbolId,
        access: (ScopeId, Location),
    ) -> bool {
        self.source_receiver_may_change(SourceReceiver::Class(class), access, None)
    }

    pub(super) fn source_function_may_change(
        &self,
        function: SymbolId,
        access: (ScopeId, Location),
    ) -> bool {
        self.source_receiver_may_change(SourceReceiver::Function(function), access, None)
    }

    fn index_function_namespace_write(
        &mut self,
        scope: ScopeId,
        at: Location,
        mapping: &Expression,
    ) -> bool {
        let ExpressionKind::Member(receiver, name) = &mapping.kind else {
            return false;
        };
        if !matches!(name.as_str(), "__globals__" | "__dict__") {
            return false;
        }
        let Value::Callable(invocation) = self.probe_identity(scope, receiver, at) else {
            return false;
        };
        if self.is_class(invocation.target) {
            return false;
        }
        self.record_source_receiver_write(scope, at, &Value::Callable(invocation), Some(name));
        true
    }

    pub(super) fn source_class_member_may_change(
        &self,
        class: SymbolId,
        member: &str,
        access: (ScopeId, Location),
    ) -> bool {
        self.source_receiver_may_change(SourceReceiver::Class(class), access, Some(member))
    }

    pub(super) fn source_class_lineage_may_change(
        &mut self,
        class: SymbolId,
        access: (ScopeId, Location),
    ) -> bool {
        if self.mutations.source_receiver_writes.is_empty() {
            return false;
        }
        let (lineage, resolved) = self.class_lineage(class);
        !resolved
            || lineage.into_iter().any(|scope| {
                self.scopes[scope]
                    .owner
                    .is_some_and(|class| self.source_class_may_change(class, access))
            })
    }

    pub(super) fn source_instance_member_may_change(
        &self,
        class: SymbolId,
        member: &str,
        access: (ScopeId, Location),
    ) -> bool {
        self.source_receiver_may_change(SourceReceiver::Instance(class), access, Some(member))
    }

    fn source_receiver_may_change(
        &self,
        receiver: SourceReceiver,
        (scope, at): (ScopeId, Location),
        member: Option<&str>,
    ) -> bool {
        // A deferred initializer or another module can run before the read.
        // Operations in the same statement may include earlier operands.
        self.mutations
            .source_receiver_writes
            .get(&receiver)
            .is_some_and(|writes| {
                writes.iter().any(|write| {
                    (scope != self.scopes[scope].file
                        || write.scope != scope
                        || position(write.at) <= position(at))
                        && member.is_none_or(|member| {
                            write.member.as_deref().is_none_or(|written| {
                                written == member || matches!(written, "__class__" | "__dict__")
                            })
                        })
                })
            })
    }

    pub(super) fn record_unmodeled_class_write(
        &mut self,
        scope: ScopeId,
        receiver: &Expression,
        before: Location,
    ) {
        if let Value::Callable(invocation) = self.probe_identity(scope, receiver, before)
            && self.is_class(invocation.target)
        {
            self.mutations
                .unmodeled_class_writes
                .insert(invocation.target);
        }
    }

    pub(super) fn has_unmodeled_class_write(&self, class: SymbolId) -> bool {
        self.mutations.unmodeled_class_writes.contains(&class)
    }

    pub(super) fn class_discovery_write(
        &self,
        class: SymbolId,
        name: &str,
        reader: ScopeId,
    ) -> Option<MemberWriteValue> {
        self.member_write(&ReceiverKey::Class(class), name, (reader, END))
    }

    pub(super) fn class_discovery_writes(
        &self,
        class: SymbolId,
        reader: ScopeId,
    ) -> BTreeMap<String, MemberWriteValue> {
        let receiver = ReceiverKey::Class(class);
        self.mutations
            .members
            .get(&receiver)
            .into_iter()
            .flat_map(|members| members.keys())
            .filter_map(|name| {
                self.class_discovery_write(class, name, reader)
                    .map(|write| (name.clone(), write))
            })
            .collect()
    }

    pub(super) fn class_member_write(
        &self,
        class: SymbolId,
        name: &str,
        access: (ScopeId, Location),
    ) -> Option<MemberWriteValue> {
        self.member_write(&ReceiverKey::Class(class), name, access)
    }

    pub(super) fn wildcard_static_replacements(
        &self,
        class: SymbolId,
        member: &str,
    ) -> Option<Vec<Value>> {
        let receiver = ReceiverKey::Class(class);
        if self
            .mutations
            .deferred_member_writes
            .get(&receiver)
            .is_some_and(|names| names.contains(member))
        {
            return None;
        }
        let writes = self.mutations.members.get(&receiver)?.get(member)?;
        if writes.len() >= MAX_BINDING_CHAIN {
            return None;
        }
        writes
            .iter()
            .map(|write| match &write.value {
                MemberWriteValue::Replacement(value @ Value::NullaryConstantFunction) => {
                    Some(value.clone())
                }
                _ => None,
            })
            .collect()
    }

    pub(super) fn module_member_write(
        &self,
        module: &str,
        name: &str,
        access: (ScopeId, Location),
    ) -> Option<MemberWriteValue> {
        if (module, name) == ("typing", "Protocol")
            && let Some(value) = self.mutations.ordered_typing_protocol.get(&access.0)
        {
            return Some(MemberWriteValue::Replacement(value.clone()));
        }
        self.member_write(&ReceiverKey::Module(module.into()), name, access)
    }

    pub(super) fn future_instance_write(
        &self,
        future: Object,
        name: &str,
        access: (ScopeId, Location),
    ) -> Option<MemberWriteValue> {
        self.member_write(&ReceiverKey::Future(future), name, access)
    }

    pub(super) fn foreign_module_member_write(
        &self,
        module: &str,
        name: &str,
        file: ScopeId,
    ) -> bool {
        self.mutations
            .members
            .get(&ReceiverKey::Module(module.into()))
            .and_then(|members| members.get(name))
            .is_some_and(|writes| writes.iter().any(|write| write.file != file))
    }

    pub(super) fn wildcard_scalar_writes(&self, module: &str, name: &str) -> Option<Vec<Value>> {
        let file = *self.modules.get(module)?;
        if !self.is_wildcard_module(file)
            || name.starts_with("__")
            || self.local(file, name, END).is_none()
            || self.mutations.modules.contains_key(module)
        {
            return None;
        }
        let receiver = ReceiverKey::Module(module.into());
        if self
            .mutations
            .deferred_member_writes
            .get(&receiver)
            .is_some_and(|names| names.contains(name))
        {
            return None;
        }
        let writes = self.mutations.members.get(&receiver)?.get(name)?;
        if writes.len() >= MAX_BINDING_CHAIN {
            return None;
        }
        writes
            .iter()
            .map(|write| match &write.value {
                MemberWriteValue::Replacement(value) if is_wildcard_scalar(value) => {
                    Some(value.clone())
                }
                _ => None,
            })
            .collect()
    }

    pub(super) fn typer_callback_member(&self, site: Object, access: (ScopeId, Location)) -> Value {
        let receiver = ReceiverKey::TyperApp(site);
        if self.member_write(&receiver, "__class__", access).is_some() {
            return Value::Unknown;
        }
        match self.member_write(&receiver, "callback", access) {
            Some(MemberWriteValue::Replacement(value)) => value,
            Some(MemberWriteValue::Ambiguous) => Value::Unknown,
            Some(MemberWriteValue::Deleted) | None => {
                Value::Method(site, ObjectKind::TyperApp, "callback".into())
            }
        }
    }

    pub(super) fn flask_member(
        &mut self,
        site: Object,
        kind: ObjectKind,
        name: &str,
        access: (ScopeId, Location),
    ) -> Value {
        let receiver = if matches!(kind, ObjectKind::FlaskLoginManager) {
            ReceiverKey::FlaskLoginManager(site)
        } else {
            ReceiverKey::FlaskApplication(site)
        };
        let class = ReceiverKey::FlaskBase(kind);
        if self.framework_receiver_has_escaped(&receiver, Some(site.0), access)
            || self.framework_receiver_has_escaped(&class, None, access)
            || ["__getattr__", "__getattribute__"]
                .iter()
                .any(|member| self.member_write(&class, member, access).is_some())
        {
            return Value::Unknown;
        }
        if let Some(class_write) = self.member_write(&receiver, "__class__", access) {
            if matches!(kind, ObjectKind::FlaskLoginManager)
                && flask_login_callback(name)
                && self.member_write(&receiver, name, access).is_none()
                && let MemberWriteValue::Replacement(Value::Callable(replacement)) = class_write
                && !replacement.verified
                && matches!(replacement.receiver, Receiver::Ordinary)
                && !replacement.implicit_descriptor_receiver
                && self.closed_flask_login_layout(replacement.target, access)
            {
                return self.member(Value::Instance(replacement.target), name, access, 0);
            }
            return Value::Unknown;
        }
        match self.member_write(&receiver, name, access) {
            Some(MemberWriteValue::Replacement(value)) => value,
            Some(MemberWriteValue::Ambiguous) => Value::Unknown,
            Some(MemberWriteValue::Deleted) | None => {
                // An imported manager can only expose this class method after
                // the module that created the instance has initialized.
                let class_write = if matches!(kind, ObjectKind::FlaskLoginManager)
                    && flask_login_callback(name)
                {
                    self.mutations
                        .members
                        .get(&class)
                        .and_then(|members| members.get(name))
                        .and_then(|writes| self.write_value(writes, Some(site.0), access))
                } else {
                    self.member_write(&class, name, access)
                };
                match class_write {
                    Some(MemberWriteValue::Replacement(value)) => value,
                    Some(_) => Value::Unknown,
                    None if kind == ObjectKind::FlaskApp
                        && name == "config"
                        && ["config_class", "make_config"].iter().all(|name| {
                            self.member_write(&class, name, access).is_none()
                                && self.member_write(&receiver, name, access).is_none()
                        }) =>
                    {
                        Value::FlaskConfig
                    }
                    None => Value::Method(site, kind, name.into()),
                }
            }
        }
    }

    fn closed_flask_login_layout(&mut self, class: SymbolId, access: (ScopeId, Location)) -> bool {
        // Flask-Login's plain Python manager has the ordinary object layout.
        // Only a class with that same layout can replace it here.
        matches!(self.symbols[class].binding, Binding::Definition(definition, _)
            if definition.kind == DefinitionKind::Class && definition.bases.is_empty())
            && self.plain_default_provider(class, access, &BTreeSet::new())
            && ["__slots__", "__dict__", "__weakref__"]
                .iter()
                .all(|member| {
                    self.class_member_at(class, member, 0, Some(access))
                        .is_none()
                })
    }

    pub(super) fn flask_login_allocation(
        &mut self,
        scope: ScopeId,
        before: Location,
    ) -> Option<(Invocation, SymbolId)> {
        let kind = ObjectKind::FlaskLoginManager;
        let class = ReceiverKey::FlaskBase(kind);
        let access = (scope, before);
        if scope != self.scopes[scope].file
            || self.framework_receiver_has_escaped(&class, None, access)
            || self.member_write(&class, "__init__", access).is_some()
        {
            return None;
        }
        let MemberWriteValue::Replacement(Value::Callable(allocator)) =
            self.member_write(&class, "__new__", access)?
        else {
            return None;
        };
        if self.symbols[allocator.target].scope != scope {
            return None;
        }
        // The allocator reads this global when called, not when it is
        // assigned to __new__. Resolve the class at that execution point.
        let name = self.flask_login_allocator_class(allocator)?.to_owned();
        if self.scopes[scope].names.get(name.as_str())?.len() != 1 {
            return None;
        }
        let expression = Expression {
            kind: ExpressionKind::Name(name),
            at: before,
        };
        let Value::Callable(class) = self.probe_identity(scope, &expression, before) else {
            return None;
        };
        (!class.verified
            && matches!(class.receiver, Receiver::Ordinary)
            && !class.implicit_descriptor_receiver
            && self.closed_flask_login_layout(class.target, access))
        .then_some((allocator, class.target))
    }

    pub(super) fn flask_constructor_changed(
        &self,
        kind: ObjectKind,
        access: (ScopeId, Location),
    ) -> bool {
        let class = ReceiverKey::FlaskBase(kind);
        self.framework_receiver_has_escaped(&class, None, access)
            || ["__new__", "__init__"]
                .iter()
                .any(|member| self.member_write(&class, member, access).is_some())
    }

    fn framework_receiver_has_escaped(
        &self,
        receiver: &ReceiverKey,
        origin: Option<ScopeId>,
        access: (ScopeId, Location),
    ) -> bool {
        self.mutations
            .framework_escapes
            .get(receiver)
            .is_some_and(|writes| self.write_value(writes, origin, access).is_some())
    }

    pub(super) fn mcp_tool_available(&self, site: Object, access: (ScopeId, Location)) -> bool {
        let receiver = ReceiverKey::McpServer(site);
        let base = ReceiverKey::McpServerBase;
        !self.framework_receiver_has_escaped(&receiver, Some(site.0), access)
            && !self.framework_receiver_has_escaped(&base, None, access)
            && ["tool", "add_tool", "_tool_manager", "__class__"]
                .iter()
                .all(|member| self.member_write(&receiver, member, access).is_none())
            && [
                "tool",
                "add_tool",
                "__new__",
                "__init__",
                "__getattr__",
                "__getattribute__",
            ]
            .iter()
            .all(|member| self.member_write(&base, member, access).is_none())
    }

    pub(super) fn signal_member_write(
        &self,
        site: Object,
        name: &str,
        access: (ScopeId, Location),
    ) -> Option<MemberWriteValue> {
        self.member_write(&ReceiverKey::Signal(site), name, access)
    }

    pub(super) fn fastapi_member_write(
        &self,
        site: Object,
        name: &str,
        access: (ScopeId, Location),
    ) -> Option<MemberWriteValue> {
        self.member_write(&ReceiverKey::Fastapi(site), name, access)
    }

    pub(super) fn fastapi_base_member_changed(
        &self,
        name: &str,
        access: (ScopeId, Location),
    ) -> bool {
        self.member_write(&ReceiverKey::FastapiBase, name, access)
            .is_some()
    }

    pub(super) fn imported_module_write(
        &self,
        module: &str,
        access: (ScopeId, Location),
    ) -> Option<Value> {
        match self.write_value(self.mutations.modules.get(module)?, None, access)? {
            MemberWriteValue::Replacement(value) => Some(value),
            MemberWriteValue::Deleted => Some(Value::MissingFrameworkMember),
            MemberWriteValue::Ambiguous => Some(Value::Unknown),
        }
    }

    fn member_write(
        &self,
        receiver: &ReceiverKey,
        name: &str,
        access: (ScopeId, Location),
    ) -> Option<MemberWriteValue> {
        if self
            .mutations
            .deferred_member_writes
            .get(receiver)
            .is_some_and(|members| members.contains(name))
        {
            return Some(MemberWriteValue::Ambiguous);
        }
        let original = match receiver {
            ReceiverKey::Class(class) => Some(self.scopes[self.symbols[*class].scope].file),
            ReceiverKey::Module(module) => self.modules.get(module.as_str()).copied(),
            ReceiverKey::FastapiBase | ReceiverKey::FlaskBase(_) | ReceiverKey::McpServerBase => {
                None
            }
            ReceiverKey::Signal(site)
            | ReceiverKey::FlaskLoginManager(site)
            | ReceiverKey::FlaskApplication(site)
            | ReceiverKey::Fastapi(site)
            | ReceiverKey::McpServer(site)
            | ReceiverKey::Future(site)
            | ReceiverKey::TyperApp(site) => Some(site.0),
        };
        self.write_value(
            self.mutations.members.get(receiver)?.get(name)?,
            original,
            access,
        )
    }

    fn write_value(
        &self,
        writes: &[Write],
        original: Option<ScopeId>,
        (scope, at): (ScopeId, Location),
    ) -> Option<MemberWriteValue> {
        let reached = || {
            writes
                .iter()
                .filter(|write| self.before_flask_initializer_failure(write.file, write.at))
        };
        let reader = self.scopes[scope].file;
        let mut before = at;
        let mut deferred = false;
        let mut current = scope;
        while let Some(parent) = self.scopes[current].parent {
            if let Some(owner) = self.scopes[current].owner {
                before = self.symbols[owner].name.at;
                deferred |= !self.is_class(owner);
            }
            current = parent;
        }
        // A function can run before or after a later write in its module.
        // Its enclosing module-level declaration provides a lower bound.
        let before = if deferred { before } else { at };
        if deferred
            && reached().any(|write| write.file == reader && position(write.at) >= position(before))
        {
            return Some(MemberWriteValue::Ambiguous);
        }
        let local = reached()
            .rev()
            .find(|write| write.file == reader && position(write.at) < position(before));
        let unordered = reached().any(|write| write.file != reader && Some(write.file) != original);
        if unordered {
            return Some(MemberWriteValue::Ambiguous);
        }
        local
            .or_else(|| {
                reached()
                    .rev()
                    .find(|write| Some(write.file) == original && write.file != reader)
            })
            .map(|write| write.value.clone())
    }
}

fn is_truth_hook(member: &str) -> bool {
    matches!(member, "__bool__" | "__len__")
}

fn wildcard_literal_lambda(expr: &Expression) -> bool {
    matches!(expr.kind, ExpressionKind::NullaryConstantLambda)
        || matches!(&expr.kind, ExpressionKind::DeferredLambda(body)
            if matches!(body.kind, ExpressionKind::Scalar(_) | ExpressionKind::Text(_) | ExpressionKind::Bool(_)))
}

pub(super) fn is_wildcard_scalar(value: &Value) -> bool {
    matches!(
        value,
        Value::Bool(_) | Value::Integer(_) | Value::Text(_) | Value::None | Value::Scalar
    )
}

fn mock_start(expression: &Expression) -> Option<(&Expression, &[Expression])> {
    let ExpressionKind::Call {
        function,
        arguments,
        keywords,
    } = &expression.kind
    else {
        return None;
    };
    let ExpressionKind::Member(patch, method) = &function.kind else {
        return None;
    };
    let ExpressionKind::Call {
        function: constructor,
        arguments: target,
        keywords: patch_keywords,
    } = &patch.kind
    else {
        return None;
    };
    (method == "start" && arguments.is_empty() && keywords.is_empty() && patch_keywords.is_empty())
        .then_some((constructor, target))
}

fn flask_globals_update(expression: &Expression) -> Option<(&Expression, &str, &Expression)> {
    let ExpressionKind::Call {
        function,
        arguments,
        keywords,
    } = &expression.kind
    else {
        return None;
    };
    let ExpressionKind::Member(namespace, update) = &function.kind else {
        return None;
    };
    let [
        Expression {
            kind: ExpressionKind::Dictionary(items),
            ..
        },
    ] = arguments.as_slice()
    else {
        return None;
    };
    let [
        Expression {
            kind: ExpressionKind::Text(name),
            ..
        },
        value,
    ] = items.as_slice()
    else {
        return None;
    };
    let ExpressionKind::Call {
        function: globals,
        arguments: namespace_arguments,
        keywords: namespace_keywords,
    } = &namespace.kind
    else {
        return None;
    };
    (update == "update"
        && keywords.is_empty()
        && namespace_arguments.is_empty()
        && namespace_keywords.is_empty()
        && matches!(&globals.kind, ExpressionKind::Name(name) if name == "globals"))
    .then_some((globals, name, value))
}

fn provider_module(name: &str) -> bool {
    matches!(
        name,
        "sys"
            | "typing"
            | "unittest"
            | "logging"
            | "logging.config"
            | "unittest.case"
            | "unittest.async_case"
            | "django"
            | "django.test"
            | "django.test.testcases"
            | "django.dispatch"
            | "django.forms"
            | "django.forms.fields"
            | "django.forms.forms"
            | "django.forms.models"
            | "django.dispatch.dispatcher"
            | "django.db.models.signals"
            | "django.db.migrations"
            | "django.db.migrations.operations"
            | "django.db.migrations.operations.special"
            | "flask"
            | "flask.app"
            | "flask.blueprints"
            | "flask_login"
            | "flask_login.login_manager"
            | "mcp.server.fastmcp"
            | "mcp.server.fastmcp.server"
            | "celery"
            | "gin"
            | "gin.config"
            | "pydantic"
            | "pydantic.validate_call_decorator"
            | "tenacity"
            | "tenacity.stop"
            | "typer"
            | "typer.main"
            | "traitlets"
            | "traitlets.traitlets"
            | "click"
            | "click.decorators"
            | "django.utils.autoreload"
            | "pathlib"
            | "pathlib.Path"
            | "pathlib.PurePath"
            | "pathlib.PurePosixPath"
            | "pathlib.PureWindowsPath"
            | "pathlib.PosixPath"
            | "pathlib.WindowsPath"
    )
}
