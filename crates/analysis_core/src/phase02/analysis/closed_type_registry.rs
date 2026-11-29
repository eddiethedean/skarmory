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

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Type {
    Bool,
    Int,
    String,
    Bytes,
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
    Type(Type),
    Module(ScopeId),
    Function(usize, Option<usize>),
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
    Getattr,
    Hasattr,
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
}

enum Flow {
    Next,
    Return(Datum),
    Break,
    Continue,
}

struct Proof<'graph, 'a> {
    graph: &'graph Graph<'a>,
    frames: Vec<Frame<'a>>,
    modules: Vec<ModuleState>,
    package_members: BTreeMap<(ScopeId, String), ScopeId>,
    functions: Vec<Function<'a>>,
    classes: BTreeMap<Type, Class>,
    dynamic_classes: usize,
    instances: Vec<Instance>,
    tables: Vec<Table>,
    steps: usize,
    depth: usize,
    read: BTreeSet<SymbolId>,
    edges: BTreeSet<(ScopeId, SymbolId, &'static str)>,
    selected: bool,
}

impl<'a> Graph<'a> {
    pub(super) fn prove_closed_type_registries(&mut self) -> bool {
        if !self.full_phase03_sources
            || !self.terminal_proofs
            || self.files.len() > 32
            || self
                .files
                .iter()
                .any(|file| file.facts.postponed_annotations)
            || !self.scopes.iter().any(|scope| {
                scope.body.iter().any(|statement| match &statement.kind {
                    StatementKind::WriteDictionaryEntry { .. } => true,
                    StatementKind::Assign {
                        value: Some(value), ..
                    } => nested_mapping(value),
                    _ => false,
                })
            })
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
        // The scanner does not choose a runtime order between independent
        // entry modules. Only one initializer may execute application code.
        if (0..self.files.len())
            .filter(|&file| {
                self.scopes[file]
                    .body
                    .iter()
                    .any(|statement| !passive_initializer(statement))
            })
            .take(2)
            .count()
            > 1
        {
            return false;
        }
        let type_context = self.scopes.iter().enumerate().find_map(|(scope, facts)| {
            facts
                .body
                .iter()
                .find_map(|statement| is_type_lookup(statement).then_some((scope, statement.at)))
        });
        let nested_context = self.nested_lookup_context();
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
        let mut proof = Proof::new(self);
        for file in 0..self.files.len() {
            if proof.module(file).is_none() || proof.steps > STEPS {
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
        }
        if (!proof.selected && !bounded_nested_loop) || !project.closed_registry_root(&packages) {
            return false;
        }
        let Proof { read, edges, .. } = proof;
        self.read.extend(read);
        for (scope, target, kind) in edges {
            self.edge(scope, target, kind, "certain");
        }
        true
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
        StatementKind::Define(definition) => {
            definition.decorators.is_empty()
                && definition.annotations.is_empty()
                && definition.defaults.iter().all(passive_value)
                && (definition.kind != DefinitionKind::Class
                    || !definition.has_class_keywords()
                        && definition.bases.iter().all(passive_value)
                        && body_without_docstring(definition).iter().all(|stmt| {
                            matches!(stmt.kind, StatementKind::Define(_))
                                && passive_initializer(stmt)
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
    fn new(graph: &'graph Graph<'a>) -> Self {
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
            functions: Vec::new(),
            classes: BTreeMap::new(),
            dynamic_classes: 0,
            instances: Vec::new(),
            tables: Vec::new(),
            steps: 0,
            depth: 0,
            read: BTreeSet::new(),
            edges: BTreeSet::new(),
            selected: false,
        }
    }

    fn charge(&mut self, amount: usize) -> Option<()> {
        self.steps += amount;
        (self.steps <= STEPS).then_some(())
    }

    fn module(&mut self, file: ScopeId) -> Option<()> {
        match self.modules[file] {
            ModuleState::Ready => return Some(()),
            ModuleState::Initializing => return None,
            ModuleState::Fresh => {}
        }
        if self.depth >= DEPTH {
            return None;
        }
        self.modules[file] = ModuleState::Initializing;
        self.depth += 1;
        let result = self.suite(file, self.graph.scopes[file].body)?;
        self.depth -= 1;
        if !matches!(result, Flow::Next) {
            return None;
        }
        self.modules[file] = ModuleState::Ready;
        Some(())
    }

    fn import(&mut self, frame: usize, import: &skarmory_python::phase02::Import) -> Option<Datum> {
        let origin = self.graph.scopes[self.frames[frame].scope].file;
        let module = match import.level {
            0 if import.module == "builtins" => return builtin(import.member.as_deref()?),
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
                    let Datum::Tuple(items) = self.expression(frame, value)? else {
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
                } => {
                    let value = self.expression(frame, value)?;
                    let Datum::Instance(instance) = self.expression(frame, receiver)? else {
                        return None;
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
                StatementKind::WriteDictionaryEntry {
                    mapping,
                    key,
                    value,
                } => {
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
                } => {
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
                    let branch =
                        self.suite(frame, if truth(&value)? { body } else { otherwise })?;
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
            let frame_scope = &self.frames[index];
            if frame_scope.slots.contains_key(name)
                || self.graph.in_function(frame_scope.scope)
                    && self.graph.scopes[frame_scope.scope]
                        .names
                        .contains_key(name)
            {
                return self.read_slot(index, name, false);
            }
            current = frame_scope.parent;
        }
        builtin(name)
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
                let mut value = self.function(frame, target, definition)?;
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
                let mut members = BTreeMap::new();
                for statement in body_without_docstring(definition) {
                    self.charge(1)?;
                    let StatementKind::Define(method) = &statement.kind else {
                        return None;
                    };
                    if !method.decorators.is_empty()
                        || (method.name.text.starts_with("__") && method.name.text != "__init__")
                    {
                        return None;
                    }
                    let member = self.binding(body, &method.name)?;
                    if members
                        .insert(
                            Rc::from(method.name.text.as_str()),
                            self.function(frame, member, method)?,
                        )
                        .is_some()
                    {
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
        frame: usize,
        target: SymbolId,
        definition: &'a Definition,
    ) -> Option<Datum> {
        if definition.kind != DefinitionKind::Function
            || definition.is_generator
            || !definition.annotations.is_empty()
            || !definition.simple_positional_parameters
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
            .map(|item| self.expression(frame, item))
            .collect::<Option<_>>()?;
        let id = self.functions.len();
        self.functions.push(Function {
            target,
            body,
            parent: frame,
            definition,
            defaults,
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
            && !matches!(callable, Datum::Function(..) | Datum::Type(Type::Source(_)))
        {
            return None;
        }
        match callable {
            Datum::Function(function, receiver) => {
                if self.depth >= DEPTH {
                    return None;
                }
                if let Some(receiver) = receiver {
                    args.insert(0, Datum::Instance(receiver));
                }
                let function = &self.functions[function];
                let parameters = &function.definition.parameters;
                if args.len() > parameters.len() {
                    return None;
                }
                let mut supplied = vec![None; parameters.len()];
                for (slot, argument) in supplied.iter_mut().zip(args) {
                    *slot = Some(argument);
                }
                for (name, value) in keywords {
                    let index = parameters.iter().position(|param| param.text == name)?;
                    if index < function.definition.positional_only_parameter_count
                        || supplied[index].replace(value).is_some()
                    {
                        return None;
                    }
                }
                let first_default = parameters.len() - function.defaults.len();
                for (slot, default) in supplied
                    .iter_mut()
                    .skip(first_default)
                    .zip(&function.defaults)
                {
                    if slot.is_none() {
                        *slot = Some(default.clone());
                    }
                }
                let Function {
                    body,
                    parent,
                    target,
                    definition,
                    ..
                } = *function;
                let scope = self.frames[frame].scope;
                self.edges.insert((scope, target, CALL));
                let child = self.frames.len();
                self.frames.push(Frame {
                    scope: body,
                    parent: Some(parent),
                    slots: BTreeMap::new(),
                });
                for (parameter, value) in parameters.iter().zip(supplied) {
                    self.bind(child, parameter, value?)?;
                }
                self.depth += 1;
                let result = self.suite(child, &definition.body)?;
                self.depth -= 1;
                match result {
                    Flow::Next => Some(Datum::None),
                    Flow::Return(value) => Some(value),
                    Flow::Break | Flow::Continue => None,
                }
            }
            Datum::Type(class @ (Type::Source(_) | Type::Dynamic(_))) => {
                if let Type::Source(class) = class {
                    self.edges.insert((self.frames[frame].scope, class, CALL));
                }
                let instance = self.instances.len();
                self.instances.push(Instance {
                    class,
                    fields: BTreeMap::new(),
                });
                if let Some(Datum::Function(function, None)) = self.class_member(class, "__init__")
                {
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
                    Datum::Instance(id) => self.instances[*id].class,
                    _ => return None,
                }))
            }
            Datum::Builtin(Builtin::Dict) => match args.as_slice() {
                [] => self.alloc_table(Table::default()),
                [Datum::Table(id)] => self.copy_table(*id),
                _ => None,
            },
            Datum::Builtin(builtin @ (Builtin::Getattr | Builtin::Hasattr)) => {
                self.module_lookup(frame, builtin, args)
            }
            Datum::Method(receiver, method) => self.builtin_method(frame, *receiver, &method, args),
            _ => None,
        }
    }

    fn module_lookup(&mut self, frame: usize, builtin: Builtin, args: Vec<Datum>) -> Option<Datum> {
        let (module, name, default) = match (builtin, args.as_slice()) {
            (_, [Datum::Module(module), name]) => (*module, name, None),
            (Builtin::Getattr, [Datum::Module(module), name, default]) => {
                (*module, name, Some(default))
            }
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
        let value = self.module_member(module, name);
        if let Some(Datum::Function(function, _)) = value {
            let kind = if registry {
                read_only_registry::MEMBER_READ
            } else {
                "type_reference"
            };
            self.edges.insert((
                self.frames[frame].scope,
                self.functions[function].target,
                kind,
            ));
        }
        self.selected |= registry;
        match builtin {
            Builtin::Getattr => value.or_else(|| default.cloned()),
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

    fn class_member(&self, mut class: Type, name: &str) -> Option<Datum> {
        for _ in 0..DEPTH {
            let source = self.classes.get(&class)?;
            if let Some(value) = source.members.get(name) {
                return Some(value.clone());
            }
            class = source.base;
        }
        None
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
            (Datum::Table(id), "update", [Datum::Table(other)]) => {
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
            (Datum::Text(text), "strip", []) if text.is_ascii() => Some(Datum::Text(
                text.trim_matches(|ch| matches!(ch, ' ' | '\t'..='\r' | '\x1c'..='\x1f'))
                    .into(),
            )),
            (Datum::Bytes, "hex", []) => Some(Datum::TextResult),
            _ => None,
        }
    }

    fn expression(&mut self, frame: usize, expr: &'a Expression) -> Option<Datum> {
        self.charge(1)?;
        let scope = self.frames[frame].scope;
        let file = self.graph.scopes[scope].file;
        let facts = &self.graph.files[file].facts.registry_syntax;
        match &expr.kind {
            ExpressionKind::Name(name) => self.lookup(frame, name),
            ExpressionKind::Text(text) if text.len() <= SCALAR_BYTES => {
                Some(Datum::Text(Rc::from(text.as_str())))
            }
            ExpressionKind::Scalar(Some(value)) => Some(Datum::Int(*value)),
            ExpressionKind::Scalar(None) if facts.bytes.contains(&position(expr.at)) => {
                Some(Datum::Bytes)
            }
            ExpressionKind::Bool(value) => Some(Datum::Bool(*value)),
            ExpressionKind::None => Some(Datum::None),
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
                Datum::Instance(id) if !member.starts_with("__") => {
                    if let Some(value) = self.instances[id].fields.get(member) {
                        return Some(value.clone());
                    }
                    match self.class_member(self.instances[id].class, member)? {
                        Datum::Function(function, None) => {
                            Some(Datum::Function(function, Some(id)))
                        }
                        value => Some(value),
                    }
                }
                Datum::Type(class) if member == "__mro__" => self.mro(class),
                Datum::Type(class) if member == "__name__" => {
                    let name = match class {
                        Type::Bool => "bool",
                        Type::Int => "int",
                        Type::String => "str",
                        Type::Bytes => "bytes",
                        Type::None => "NoneType",
                        Type::Object => "object",
                        id @ (Type::Source(_) | Type::Dynamic(_)) => &self.classes.get(&id)?.name,
                    };
                    Some(Datum::Text(Rc::from(name)))
                }
                receiver @ (Datum::Table(_) | Datum::Text(_) | Datum::Bytes)
                    if !member.starts_with("__") =>
                {
                    Some(Datum::Method(Box::new(receiver), member.clone()))
                }
                _ => None,
            },
            ExpressionKind::Subscript { value, index } => {
                let Datum::Table(table) = self.expression(frame, value)? else {
                    return None;
                };
                let key = self.expression(frame, index)?;
                self.table_lookup(frame, table, key, None)
            }
            ExpressionKind::Call {
                function,
                arguments,
                keywords,
            } => {
                let function = self.expression(frame, function)?;
                let arguments = arguments
                    .iter()
                    .map(|argument| self.expression(frame, argument))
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
                self.expression(frame, if truth(&test)? { body } else { otherwise })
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
            ExpressionKind::Operands(operands) if facts.products.contains(&position(expr.at)) => {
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
            _ => None,
        }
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
        let key = self.key(key, 0)?;
        let value = self.tables[table].entries.get(&key).cloned();
        if key.has_type() {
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
        value
            .map(|value| match value {
                Datum::Text(text) => Datum::RegistryText(text),
                other => other,
            })
            .or(default)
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
        "object" => Datum::Type(Type::Object),
        "print" => Datum::Builtin(Builtin::Print),
        "type" => Datum::Builtin(Builtin::Type),
        "repr" => Datum::Builtin(Builtin::Repr),
        "dict" => Datum::Builtin(Builtin::Dict),
        "getattr" => Datum::Builtin(Builtin::Getattr),
        "hasattr" => Datum::Builtin(Builtin::Hasattr),
        _ => return None,
    })
}
