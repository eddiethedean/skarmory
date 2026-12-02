use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use skarmory_python::phase02::{
    DefinitionKind, Expression, ExpressionKind, Import, Name, Statement, StatementKind,
};

use super::{AnalyzedFile, Issue, preview_source::Project};

// CPython 3.11 can supply these built-in, frozen or bootstrap modules
// before consulting the selected project's filesystem roots.
const CPYTHON_INITIAL_MODULES: &str = "
    __hello__ __hello_alias__ __hello_only__ __main__ __phello__ __phello_alias__
    _abc _ast _asyncio _bisect _blake2 _bz2 _codecs _codecs_cn _codecs_hk _codecs_iso2022
    _codecs_jp _codecs_kr _codecs_tw _collections _collections_abc _contextvars _csv _ctypes
    _curses _curses_panel _datetime _decimal _elementtree _frozen_importlib
    _frozen_importlib_external _functools _hashlib _heapq _imp _io _json _locale _lsprof
    _lzma _md5 _multibytecodec _multiprocessing _opcode _operator _overlapped _pickle
    _posixshmem _posixsubprocess _queue _random _scproxy _sha1 _sha256 _sha3 _sha512
    _signal _sitebuiltins _socket _sqlite3 _sre _ssl _stat _statistics _string _struct
    _symtable _testinternalcapi _thread _tokenize _tracemalloc _typing _uuid _virtualenv
    _warnings _weakref _winapi _xxsubinterpreters _xxtestfuzz _zoneinfo abc array atexit
    audioop binascii builtins cmath codecs collections contextlib encodings enum errno
    faulthandler fcntl functools gc genericpath grp importlib io itertools keyword marshal
    math mmap msvcrt nt ntpath operator os posix posixpath pwd pyexpat re readline reprlib
    resource runpy select site stat sys syslog termios time types unicodedata warnings
    winreg xxsubtype zipimport zlib
";

pub(super) fn cpython_initial_module(module: &str) -> bool {
    CPYTHON_INITIAL_MODULES
        .split_ascii_whitespace()
        .any(|name| name == module)
}

const MAX_DEPTH: usize = 16;
const MAX_NODES: usize = 4096;
const MAX_EXPORTS: usize = 128;

type Bindings<'a> = BTreeMap<&'a str, Pure<'a>>;
type Replacements = BTreeMap<[usize; 2], Vec<Statement>>;
pub(super) type Guards = BTreeMap<String, BTreeMap<[usize; 2], bool>>;

#[derive(Default)]
pub(super) struct Resolution {
    pub(super) issues: Vec<Issue>,
    pub(super) guards: Guards,
    pub(super) modules: BTreeSet<String>,
    #[cfg(test)]
    indexed: bool,
}

#[derive(Clone)]
enum Pure<'a> {
    Bool(bool),
    Hashable(Option<bool>),
    Sequence { list: bool },
    ExportNames(Vec<&'a str>),
    Other,
    DefaultLogging,
    Module(Rc<Bindings<'a>>),
    ChangedModule,
    OwnNamespace,
    OtherNamespace,
}

struct Resolver<'a> {
    project: &'a Project,
    files: &'a [AnalyzedFile],
    modules: BTreeMap<&'a str, Option<usize>>,
}

#[derive(Default)]
struct Expansion {
    replacements: Replacements,
    guards: BTreeMap<[usize; 2], bool>,
    issues: Vec<Issue>,
    modules: BTreeSet<String>,
}

struct ProviderProof<'a, 'work> {
    remaining: &'work mut usize,
    active: Vec<&'a str>,
    modules: BTreeSet<String>,
    wrote_module_member: bool,
}

pub(super) fn resolve(project: &Project, files: &mut [AnalyzedFile]) -> Resolution {
    if !files.iter().any(|file| contains_import(&file.facts.body)) {
        return Resolution::default();
    }
    let mut modules = BTreeMap::new();
    for (index, file) in files.iter().enumerate() {
        if !file.is_runtime_module() {
            continue;
        }
        modules
            .entry(file.module.as_str())
            .and_modify(|slot| *slot = None)
            .or_insert(Some(index));
    }
    let resolver = Resolver {
        project,
        files,
        modules,
    };
    let expansions: Vec<_> = resolver
        .files
        .iter()
        .map(|file| resolver.expand(file))
        .collect();
    let mut resolution = Resolution {
        #[cfg(test)]
        indexed: true,
        ..Resolution::default()
    };
    for (
        file,
        Expansion {
            mut replacements,
            guards,
            issues: errors,
            modules,
        },
    ) in files.iter_mut().zip(expansions)
    {
        if !replacements.is_empty() {
            apply(&mut file.facts.body, &mut replacements);
            if !guards.is_empty() {
                resolution.guards.insert(file.path.clone(), guards);
            }
        }
        resolution.issues.extend(errors);
        resolution.modules.extend(modules);
    }
    resolution
}

impl<'a> Resolver<'a> {
    fn expand(&self, file: &'a AnalyzedFile) -> Expansion {
        let mut expansion = Expansion::default();
        if !contains_import(&file.facts.body) {
            return expansion;
        }
        if !file.facts.postponed_annotations
            && (self.flat_source(&file.module).is_some()
                || package(file)
                    .is_some_and(|package| self.closed_package(package, &[&file.module])))
        {
            let mut bindings = Bindings::new();
            let mut remaining = MAX_NODES;
            self.expand_suite(
                file,
                &file.facts.body,
                &mut bindings,
                &mut remaining,
                &mut expansion,
            );
        }
        for statement in &file.facts.body {
            collect_imports(statement, &mut |star| {
                if !expansion.replacements.contains_key(&key(star)) {
                    expansion.issues.push(unresolved(file, star));
                }
            });
        }
        expansion
    }

    fn flat_source(&self, module: &str) -> Option<&'a AnalyzedFile> {
        let file = self.file(module)?;
        (skarmory_python::simple_name(module)
            && !file.is_package
            && !file.facts.postponed_annotations
            && file.path == format!("{module}.py")
            && self
                .project
                .root_flat_module_unambiguous(&file.path, module))
        .then_some(file)
    }

    fn expand_suite(
        &self,
        file: &'a AnalyzedFile,
        body: &'a [Statement],
        bindings: &mut Bindings<'a>,
        remaining: &mut usize,
        expansion: &mut Expansion,
    ) -> Option<()> {
        for statement in body {
            if !consume(remaining) {
                return None;
            }
            match &statement.kind {
                StatementKind::ProjectWildcardImport { .. } => {
                    let imports =
                        self.star(file, statement, bindings, remaining, &mut expansion.modules)?;
                    expansion.replacements.insert(key(statement), imports);
                }
                StatementKind::If {
                    test,
                    body,
                    otherwise,
                } if contains_import(body) || contains_import(otherwise) || file.is_package => {
                    let guard = boolean(test, bindings, 0, remaining)?;
                    expansion.guards.insert(key(statement), guard);
                    let (selected, skipped) = if guard {
                        (body, otherwise)
                    } else {
                        (otherwise, body)
                    };
                    for child in skipped {
                        collect_imports(child, &mut |star| {
                            expansion.replacements.insert(key(star), Vec::new());
                        });
                    }
                    self.expand_suite(file, selected, bindings, remaining, expansion)?;
                }
                StatementKind::Import(import)
                    if file.is_package
                        && import.level == 0
                        && import.module == "sys"
                        && import.member.is_none()
                        && import.local.text == "sys"
                        && !self.modules.contains_key("sys") =>
                {
                    // The built-in sys import executes no provider initializer.
                    bindings.insert("sys", Pure::Other);
                }
                _ => {
                    // Local statements can affect the value of a guard. The graph
                    // checks their execution and any writes to a provider separately.
                    if file.is_package {
                        assignment(statement, bindings, remaining)?;
                    } else if assignment(statement, bindings, remaining).is_none() {
                        bindings.clear();
                    }
                }
            }
        }
        Some(())
    }

    fn closed_package(&self, mut package: &str, active: &[&str]) -> bool {
        loop {
            let Some(initializer) = self.file(package) else {
                return false;
            };
            if !initializer.is_package
                || initializer.path != format!("{}/__init__.py", package.replace('.', "/"))
                || initializer.facts.postponed_annotations
                || (!active.contains(&initializer.module.as_str())
                    && !initializer.facts.body.iter().all(inert_expression))
            {
                return false;
            }
            let Some((parent, _)) = package.rsplit_once('.') else {
                return true;
            };
            package = parent;
        }
    }

    fn file(&self, module: &str) -> Option<&'a AnalyzedFile> {
        Some(&self.files[(*self.modules.get(module)?)?])
    }

    fn star(
        &self,
        importer: &'a AnalyzedFile,
        statement: &Statement,
        bindings: &mut Bindings<'a>,
        remaining: &mut usize,
        modules: &mut BTreeSet<String>,
    ) -> Option<Vec<Statement>> {
        let StatementKind::ProjectWildcardImport {
            module,
            level,
            optional,
        } = &statement.kind
        else {
            return None;
        };
        let absolute = absolute_module(importer, module, *level)?;
        if absolute == importer.module {
            return None;
        }
        if *optional {
            let package = package(importer)?;
            return (importer.is_package
                && *level == 1
                && !bindings.contains_key("ImportError")
                && self
                    .project
                    .package_source_unambiguous(package, module, None))
            .then(Vec::new);
        }

        let provider = self.source(&absolute, &[&importer.module])?;
        let mut proof = ProviderProof {
            remaining,
            active: vec![&importer.module],
            modules: BTreeSet::new(),
            wrote_module_member: false,
        };
        let environment = self.provider(provider, &mut proof)?;
        let imports = star_imports(statement, &absolute, bindings, environment)?;
        modules.insert(importer.module.clone());
        modules.extend(proof.modules);
        Some(imports)
    }

    fn source(&self, absolute: &str, active: &[&str]) -> Option<&'a AnalyzedFile> {
        if cpython_initial_module(absolute.split('.').next()?) {
            return None;
        }
        let provider = self.file(absolute)?;
        if provider.is_package {
            if provider.facts.postponed_annotations
                || absolute
                    .rsplit_once('.')
                    .is_some_and(|(parent, _)| !self.closed_package(parent, active))
            {
                return None;
            }
            return self
                .project
                .package_source_unambiguous(absolute, "__init__", Some(&provider.path))
                .then_some(provider);
        }
        let Some((parent, member)) = absolute.rsplit_once('.') else {
            return self.flat_source(absolute);
        };
        (!provider.facts.postponed_annotations
            && self.closed_package(parent, active)
            && self
                .project
                .package_source_unambiguous(parent, member, Some(&provider.path)))
        .then_some(provider)
    }

    fn provider(
        &self,
        file: &'a AnalyzedFile,
        proof: &mut ProviderProof<'a, '_>,
    ) -> Option<Bindings<'a>> {
        if proof.active.len() >= MAX_DEPTH || proof.active.contains(&file.module.as_str()) {
            return None;
        }
        proof.active.push(&file.module);
        let mut bindings = Bindings::new();
        let result = self.provider_suite(&file.facts.body, file, &mut bindings, proof);
        proof.active.pop();
        result?;
        proof.modules.insert(file.module.clone());
        Some(bindings)
    }

    fn provider_suite(
        &self,
        body: &'a [Statement],
        file: &'a AnalyzedFile,
        bindings: &mut Bindings<'a>,
        proof: &mut ProviderProof<'a, '_>,
    ) -> Option<()> {
        for statement in body {
            if !consume(proof.remaining) {
                return None;
            }
            match &statement.kind {
                StatementKind::Import(import)
                    if ordinary_flat_import(import)
                        && import.module == "logging"
                        && self.project.top_level_module_absent("logging") =>
                {
                    bindings.insert(&import.local.text, Pure::DefaultLogging);
                }
                StatementKind::Import(import)
                    if !import.exposes_top_level && !import.local.text.starts_with("__") =>
                {
                    if proof.wrote_module_member {
                        return None;
                    }
                    let value = self.provider_import_value(file, import, bindings, proof)?;
                    if proof.wrote_module_member {
                        invalidate_modules(bindings);
                    }
                    bindings.insert(&import.local.text, value);
                }
                StatementKind::ProjectWildcardImport {
                    module,
                    level,
                    optional: false,
                } => {
                    let absolute = absolute_module(file, module, *level)?;
                    if proof.wrote_module_member {
                        return None;
                    }
                    let source = self.source(&absolute, &proof.active)?;
                    let namespace = self.provider(source, proof)?;
                    bindings.extend(exports(namespace)?);
                    if proof.wrote_module_member {
                        invalidate_modules(bindings);
                    }
                }
                StatementKind::If {
                    test,
                    body,
                    otherwise,
                } => {
                    let selected = if boolean(test, bindings, 0, proof.remaining)? {
                        body
                    } else {
                        otherwise
                    };
                    self.provider_suite(selected, file, bindings, proof)?;
                }
                StatementKind::Assign {
                    names,
                    value: Some(value),
                    annotation: None,
                } if matches!(names.as_slice(), [name] if !name.text.starts_with("__"))
                    && is_default_logger(value, bindings) =>
                {
                    bindings.insert(&names[0].text, Pure::Other);
                }
                StatementKind::Define(definition)
                    if !definition.name.text.starts_with("__") && inert_definition(definition) =>
                {
                    bindings.insert(&definition.name.text, Pure::Other);
                }
                _ if let Some(names) = literal_export_names(statement) => {
                    bindings.insert("__all__", Pure::ExportNames(names));
                }
                _ => provider_assignment(statement, bindings, proof)?,
            }
        }
        Some(())
    }

    fn provider_import_value(
        &self,
        file: &'a AnalyzedFile,
        import: &'a Import,
        bindings: &mut Bindings<'a>,
        proof: &mut ProviderProof<'a, '_>,
    ) -> Option<Pure<'a>> {
        let absolute = if import.module.is_empty() && import.level > 0 {
            relative_package(file, import.level)?.to_owned()
        } else {
            absolute_module(file, &import.module, import.level)?
        };
        let source = self.source(&absolute, &proof.active)?;
        let own_package = source.is_package && source.module == file.module;
        let namespace = if own_package && import.member.is_some() {
            // A package initializer can read its own bindings established so far.
            None
        } else {
            Some(self.provider(source, proof)?)
        };
        let (namespace, attached) = match import.member.as_deref() {
            Some(member) => {
                if let Some(value) = namespace.as_ref().unwrap_or(bindings).get(member) {
                    return Some(value.clone());
                }
                if !source.is_package || member.starts_with("__") || proof.wrote_module_member {
                    return None;
                }
                // Only an absent package attribute can load the selected child.
                let child = self.source(&format!("{absolute}.{member}"), &proof.active)?;
                (self.provider(child, proof)?, own_package.then_some(member))
            }
            None => (namespace?, None),
        };
        let value = if proof.wrote_module_member {
            Pure::ChangedModule
        } else {
            Pure::Module(Rc::new(namespace))
        };
        if let Some(member) = attached
            && member != import.local.text
        {
            // Importing the child also attaches it to the parent under its
            // original name, even when the explicit local binding is renamed.
            bindings.insert(member, value.clone());
        }
        Some(value)
    }
}

fn absolute_module(file: &AnalyzedFile, module: &str, level: u32) -> Option<String> {
    if level == 0 {
        return Some(module.to_owned());
    }
    let scope = relative_package(file, level)?;
    (!module.is_empty()).then(|| format!("{scope}.{module}"))
}

fn relative_package(file: &AnalyzedFile, level: u32) -> Option<&str> {
    let mut scope = package(file)?;
    for _ in 1..level {
        scope = scope.rsplit_once('.')?.0;
    }
    Some(scope)
}

fn inert_definition(definition: &skarmory_python::phase02::Definition) -> bool {
    definition.decorators.is_empty()
        && definition.annotations.is_empty()
        && definition.defaults.is_empty()
        && definition.bases.is_empty()
        && !definition.has_class_keywords()
        && (definition.kind != DefinitionKind::Class
            || definition.body.iter().all(|statement| {
                inert_expression(statement)
                    || matches!(&statement.kind, StatementKind::Define(method)
                        if method.kind != DefinitionKind::Class && inert_definition(method))
            }))
}

fn ordinary_flat_import(import: &Import) -> bool {
    import.level == 0
        && import.member.is_none()
        && !import.exposes_top_level
        && !import.local.text.starts_with("__")
}

fn provider_assignment<'a>(
    statement: &'a Statement,
    bindings: &mut Bindings<'a>,
    proof: &mut ProviderProof<'a, '_>,
) -> Option<()> {
    let (receiver, member, value, namespace) = match &statement.kind {
        StatementKind::WriteAttribute {
            receiver,
            member,
            value: Some(value),
        } => (receiver, member.as_str(), value, false),
        StatementKind::WriteModuleEntry {
            mapping,
            module,
            value: Some(value),
        } => (mapping, module.as_str(), value, true),
        StatementKind::Evaluate(Expression {
            kind:
                ExpressionKind::Call {
                    function,
                    arguments,
                    keywords,
                },
            ..
        }) if matches!(&function.kind, ExpressionKind::Name(name) if name == "setattr" && !bindings.contains_key(name.as_str()))
            && keywords.is_empty()
            && let [
                receiver,
                Expression {
                    kind: ExpressionKind::Text(name),
                    ..
                },
                value,
            ] = arguments.as_slice() =>
        {
            (receiver, name.as_str(), value, false)
        }
        _ => return assignment(statement, bindings, proof.remaining),
    };
    if member.starts_with("__") {
        return None;
    }
    let receiver = pure(receiver, bindings, 0, proof.remaining)?;
    let value = pure(value, bindings, 0, proof.remaining)?;
    match receiver {
        Pure::OwnNamespace if namespace => {
            // This is the selected provider's actual dictionary.
            bindings.insert(member, value);
        }
        Pure::OtherNamespace if namespace => {
            invalidate_modules(bindings);
            proof.wrote_module_member = true;
        }
        Pure::Module(_) | Pure::ChangedModule if !namespace => {
            invalidate_modules(bindings);
            proof.wrote_module_member = true;
        }
        _ => return None,
    }
    Some(())
}

fn invalidate_modules(bindings: &mut Bindings<'_>) {
    for value in bindings.values_mut() {
        if matches!(value, Pure::Module(_)) {
            *value = Pure::ChangedModule;
        }
    }
}

fn is_default_logger(value: &Expression, bindings: &Bindings<'_>) -> bool {
    matches!(&value.kind, ExpressionKind::Call {function, arguments, keywords}
        if matches!(&function.kind, ExpressionKind::Member(value, name)
            if name == "getLogger"
                && matches!(&value.kind, ExpressionKind::Name(name) if matches!(bindings.get(name.as_str()), Some(Pure::DefaultLogging))))
            && matches!(arguments.as_slice(), [name] if matches!(&name.kind,
                ExpressionKind::Name(name) if name == "__name__"))
            && keywords.is_empty())
}

fn star_imports<'a>(
    statement: &Statement,
    module: &str,
    bindings: &mut Bindings<'a>,
    environment: Bindings<'a>,
) -> Option<Vec<Statement>> {
    let exports = exports(environment)?;
    if exports.is_empty() || exports.len() > MAX_EXPORTS {
        return None;
    }
    Some(
        exports
            .into_iter()
            .map(|(name, value)| {
                bindings.insert(name, value);
                Statement {
                    at: statement.at,
                    kind: StatementKind::Import(Import {
                        local: Name {
                            text: name.to_owned(),
                            at: statement.at,
                        },
                        level: 0,
                        module: module.to_owned(),
                        member: Some(name.to_owned()),
                        declares_export: false,
                        exposes_top_level: false,
                        wildcard_member: true,
                    }),
                }
            })
            .collect(),
    )
}

fn exports(mut environment: Bindings<'_>) -> Option<Vec<(&str, Pure<'_>)>> {
    match environment.remove("__all__") {
        Some(Pure::ExportNames(names)) => names
            .into_iter()
            .map(|name| environment.remove(name).map(|value| (name, value)))
            .collect(),
        Some(_) => None,
        None => Some(
            environment
                .into_iter()
                .filter(|(name, _)| !name.starts_with('_'))
                .collect(),
        ),
    }
}

pub(super) fn literal_export_names(statement: &Statement) -> Option<Vec<&str>> {
    let StatementKind::Assign {
        names,
        value:
            Some(Expression {
                kind: ExpressionKind::Sequence { items, .. },
                ..
            }),
        annotation: None,
    } = &statement.kind
    else {
        return None;
    };
    if !matches!(names.as_slice(), [name] if name.text == "__all__") || items.len() > MAX_EXPORTS {
        return None;
    }
    let mut names = Vec::new();
    for item in items {
        let ExpressionKind::Text(name) = &item.kind else {
            return None;
        };
        if !skarmory_python::simple_name(name)
            || name.starts_with("__")
            || names.contains(&name.as_str())
        {
            return None;
        }
        names.push(name.as_str());
    }
    Some(names)
}

fn assignment<'a>(
    statement: &'a Statement,
    bindings: &mut Bindings<'a>,
    remaining: &mut usize,
) -> Option<()> {
    if inert_expression(statement) {
        return Some(());
    }
    let StatementKind::Assign {
        names,
        value: Some(value),
        annotation: None,
    } = &statement.kind
    else {
        return None;
    };
    let [name] = names.as_slice() else {
        return None;
    };
    if name.text.starts_with("__") {
        return None;
    }
    let value = pure(value, bindings, 0, remaining)?;
    bindings.insert(&name.text, value);
    Some(())
}

fn pure<'a>(
    expression: &Expression,
    bindings: &Bindings<'a>,
    depth: usize,
    remaining: &mut usize,
) -> Option<Pure<'a>> {
    if depth >= MAX_DEPTH || !consume(remaining) {
        return None;
    }
    match &expression.kind {
        ExpressionKind::Name(name) => bindings.get(name.as_str()).cloned(),
        ExpressionKind::Member(receiver, member) => {
            let ExpressionKind::Name(receiver) = &receiver.kind else {
                return None;
            };
            match bindings.get(receiver.as_str())? {
                Pure::Module(_) | Pure::ChangedModule if member == "__dict__" => {
                    Some(Pure::OtherNamespace)
                }
                Pure::Module(namespace) => namespace.get(member.as_str()).cloned(),
                _ => None,
            }
        }
        ExpressionKind::Call {
            function,
            arguments,
            keywords,
        } if arguments.is_empty()
            && keywords.is_empty()
            && matches!(&function.kind, ExpressionKind::Name(name) if name == "globals" && !bindings.contains_key(name.as_str())) =>
        {
            Some(Pure::OwnNamespace)
        }
        ExpressionKind::Text(value) => Some(Pure::Hashable(Some(!value.is_empty()))),
        ExpressionKind::None => Some(Pure::Hashable(Some(false))),
        ExpressionKind::Scalar(value) => Some(Pure::Hashable(value.map(|value| value != 0))),
        ExpressionKind::Bool(value) => Some(Pure::Bool(*value)),
        ExpressionKind::ConstantLambda
        | ExpressionKind::NullaryConstantLambda
        | ExpressionKind::DeferredBoolLambda => Some(Pure::Other),
        ExpressionKind::Sequence { items, list } => {
            for item in items {
                pure(item, bindings, depth + 1, remaining)?;
            }
            Some(Pure::Sequence { list: *list })
        }
        ExpressionKind::Addition(items) => {
            let [left, right] = items.as_slice() else {
                return None;
            };
            let Pure::Sequence { list } = pure(left, bindings, depth + 1, remaining)? else {
                return None;
            };
            matches!(pure(right, bindings, depth + 1, remaining)?, Pure::Sequence { list: other } if list == other)
                .then_some(Pure::Sequence { list })
        }
        ExpressionKind::Dictionary(items) => {
            let (pairs, []) = items.as_chunks::<2>() else {
                return None;
            };
            for [key, value] in pairs {
                if !matches!(
                    pure(key, bindings, depth + 1, remaining)?,
                    Pure::Hashable(_) | Pure::Bool(_)
                ) {
                    return None;
                }
                pure(value, bindings, depth + 1, remaining)?;
            }
            Some(Pure::Other)
        }
        _ => None,
    }
}

fn boolean(
    expression: &Expression,
    bindings: &Bindings<'_>,
    depth: usize,
    remaining: &mut usize,
) -> Option<bool> {
    if depth >= MAX_DEPTH || !consume(remaining) {
        return None;
    }
    match &expression.kind {
        ExpressionKind::Bool(value) => Some(*value),
        ExpressionKind::Name(name) => match bindings.get(name.as_str())? {
            Pure::Bool(value) => Some(*value),
            Pure::Hashable(value) => *value,
            _ => None,
        },
        ExpressionKind::Not(value) => Some(!boolean(value, bindings, depth + 1, remaining)?),
        ExpressionKind::Boolean { and, values } => {
            for value in values {
                if boolean(value, bindings, depth + 1, remaining)? != *and {
                    return Some(!and);
                }
            }
            Some(*and)
        }
        _ => None,
    }
}

fn consume(remaining: &mut usize) -> bool {
    if *remaining == 0 {
        return false;
    }
    *remaining -= 1;
    true
}

fn collect_imports(statement: &Statement, visit: &mut impl FnMut(&Statement)) {
    match &statement.kind {
        StatementKind::If {
            body, otherwise, ..
        } => {
            for child in body.iter().chain(otherwise) {
                collect_imports(child, visit);
            }
        }
        StatementKind::With { body, .. } => {
            for child in body {
                collect_imports(child, visit);
            }
        }
        StatementKind::ProjectWildcardImport { .. } => visit(statement),
        _ => {}
    }
}

fn apply(body: &mut Vec<Statement>, replacements: &mut Replacements) {
    for position in (0..body.len()).rev() {
        let statement = &mut body[position];
        match &mut statement.kind {
            StatementKind::If {
                body, otherwise, ..
            } => {
                apply(body, replacements);
                apply(otherwise, replacements);
            }
            StatementKind::With { body, .. } => apply(body, replacements),
            StatementKind::ProjectWildcardImport { .. } => {
                if let Some(imports) = replacements.remove(&key(statement)) {
                    body.splice(position..=position, imports);
                }
            }
            _ => {}
        }
    }
}

fn contains_import(body: &[Statement]) -> bool {
    let mut found = false;
    for statement in body {
        collect_imports(statement, &mut |_| found = true);
        if found {
            return true;
        }
    }
    false
}

fn key(statement: &Statement) -> [usize; 2] {
    [statement.at.line, statement.at.column]
}

fn unresolved(file: &AnalyzedFile, statement: &Statement) -> Issue {
    Issue::new(
        "unsupported_construct",
        &file.path,
        "star imports cannot resolve finite bindings",
    )
    .at(statement.at)
}

fn package(file: &AnalyzedFile) -> Option<&str> {
    if file.is_package {
        Some(&file.module)
    } else {
        file.module.rsplit_once('.').map(|(package, _)| package)
    }
}

fn inert_expression(statement: &Statement) -> bool {
    matches!(
        &statement.kind,
        StatementKind::Evaluate(Expression {
            kind: ExpressionKind::Text(_),
            ..
        })
    )
}

#[cfg(test)]
mod tests {
    use std::{fs, path::PathBuf};

    use skarmory_python::phase02::extract_with_project_wildcards;

    use super::*;
    use crate::preview_source::{FileEntry, discover_sources};

    #[test]
    #[ignore = "requires the pinned wildcard index fixture"]
    fn pinned_no_star_elides_index() {
        let root = PathBuf::from(std::env::var_os("SKARMORY_PHASE03_WILDCARD_FIXTURE").unwrap());
        let fixture = fs::read_to_string(root.join("loads.py")).unwrap();
        let project = discover_sources(&root, &[], FileEntry::None, None, false, true);
        let file = |module: &str, source: &str| AnalyzedFile {
            path: format!("{module}.py"),
            module: module.to_owned(),
            is_package: false,
            fastapi_router_mode: Default::default(),
            facts: extract_with_project_wildcards(source).unwrap(),
        };
        let baseline = resolve(&project, &mut [file("loads", &fixture)]);
        assert!(!baseline.indexed);
        assert!(baseline.issues.is_empty() && baseline.modules.is_empty());
        let active = resolve(
            &project,
            &mut [
                file("loads", &format!("from provider import *\n{fixture}")),
                file("provider", "VALUE = 1\n"),
            ],
        );
        assert!(active.indexed);
        assert!(active.issues.is_empty());
        assert_eq!(
            active.modules,
            BTreeSet::from(["loads".into(), "provider".into()])
        );
    }

    #[test]
    #[ignore = "requires the pinned wildcard caller fixture"]
    fn pinned_retained_caller_proves_provider_binding() {
        let root = PathBuf::from(std::env::var_os("SKARMORY_PHASE03_WILDCARD_FIXTURE").unwrap());
        let project = discover_sources(&root, &[], FileEntry::None, None, false, true);
        let mut files: Vec<_> = ["app", "config", "consumer", "provider"]
            .into_iter()
            .map(|module| {
                let path = format!("{module}.py");
                let source = fs::read_to_string(root.join(&path)).unwrap();
                AnalyzedFile {
                    path,
                    module: module.to_owned(),
                    is_package: false,
                    fastapi_router_mode: Default::default(),
                    facts: extract_with_project_wildcards(&source).unwrap(),
                }
            })
            .collect();
        let proof = resolve(&project, &mut files);
        assert!(
            proof.indexed && proof.issues.is_empty(),
            "{:?}",
            proof.issues
        );
        assert!(proof.modules.contains("consumer") && proof.modules.contains("provider"));
        let native = super::super::analysis::analyze_with_verification(
            &files,
            &[],
            None,
            None,
            None,
            true,
            super::super::analysis::FrameworkInputs {
                discovery: Some(&project),
                wildcard_guards: Some(&proof.guards),
                wildcard_modules: Some(&proof.modules),
                ..Default::default()
            },
        );
        let binding = native
            .definitions
            .values()
            .find(|item| item.name == "provider.config")
            .unwrap();
        assert_eq!(
            (&*binding.file, binding.line, binding.kind),
            ("provider.py", 1, "import")
        );
        let reads: Vec<_> = native
            .evidence
            .iter()
            .filter(|event| event.kind == "wildcard_binding_read" && event.file == "provider.py")
            .map(|event| (&*event.full_name, event.line, event.certainty))
            .collect();
        assert!(reads.is_empty() || reads == [("provider.config", 1, "possible")]);
        let reached = native
            .evidence
            .iter()
            .any(|event| event.full_name == "consumer.run" && event.kind == "direct_call");
        fs::write(
            root.join("native-wildcard.json"),
            serde_json::to_vec(&serde_json::json!({
                "caller_reached": reached,
                "provider_reads": reads,
                "issues": native.issues,
            }))
            .unwrap(),
        )
        .unwrap();
    }
}
