//! Calls to standard-library providers whose arguments and dispatch are bounded.

use super::*;

// CPython 3.11 import roots reached while initializing json, including its
// optional C accelerator and the pure-Python encoder and decoder.
const JSON_IMPORT_NAMES: &str = "
    _collections _collections_abc _functools _json _operator _sre codecs collections
    copyreg enum functools itertools json keyword operator re reprlib types
";

// CookieJar loads HTTP and urllib providers, the default policy, and locking.
// Include the supported platform alternatives for these stdlib initializers.
const COOKIEJAR_IMPORT_NAMES: &str = "
    _bisect _blake2 _bz2 _collections _collections_abc _compression _datetime _functools
    _hashlib _locale _lzma _operator _random _scproxy _sha512 _socket _sre _ssl _stat
    _string _struct _thread _weakrefset _winapi array base64 binascii bisect bz2 calendar
    collections contextlib copy copyreg datetime email enum errno fnmatch functools
    genericpath hashlib http ipaddress itertools keyword locale lzma math msvcrt
    ntpath operator os posixpath quopri random re reprlib select selectors shutil socket
    ssl stat string struct tempfile threading time types urllib warnings weakref winreg zlib
";

pub(super) const COOKIEJAR_MEMBERS: &[(&str, &[&str])] = &[
    ("http", &["cookiejar"]),
    (
        "http.cookiejar",
        &[
            "CookieJar",
            "DefaultCookiePolicy",
            "_threading",
            "deepvalues",
        ],
    ),
    (
        "http.cookiejar.CookieJar",
        &[
            "__init__",
            "__new__",
            "__setattr__",
            "__repr__",
            "__str__",
            "__iter__",
            "__getattribute__",
        ],
    ),
    (
        "http.cookiejar.DefaultCookiePolicy",
        &["__init__", "__new__", "__setattr__"],
    ),
    ("http.cookiejar.CookiePolicy", &["__new__", "__setattr__"]),
    (
        "threading",
        &["RLock", "_CRLock", "_PyRLock", "_allocate_lock"],
    ),
    (
        "threading._PyRLock",
        &["__init__", "__new__", "__setattr__"],
    ),
    ("threading._RLock", &["__init__", "__new__", "__setattr__"]),
];

pub(super) const PATH_JOIN_MEMBERS: &[(&str, &[&str])] = &[
    ("os", &["path", "fspath"]),
    ("os.path", &["join", "_get_sep", "os"]),
    ("posixpath", &["join", "_get_sep", "os"]),
    ("ntpath", &["join", "_get_sep", "os", "splitdrive"]),
];

#[derive(Default)]
pub(super) struct Wrappers {
    bodies: BTreeMap<SymbolId, (ScopeId, Location)>,
    calls: BTreeMap<SymbolId, Vec<(ScopeId, bool)>>,
}

#[derive(Clone, Copy)]
enum Wrapper {
    PathJoin,
    JsonKeywords,
}

impl Wrapper {
    fn bounded_call(self, call: CallArguments<'_>) -> bool {
        match self {
            Self::PathJoin => {
                call.keywords.is_empty()
                    && matches!(call.positional, [name] if matches!(name.kind, ExpressionKind::Text(_)))
            }
            Self::JsonKeywords => {
                let mut keys = BTreeSet::new();
                call.positional.is_empty()
                    && call
                        .keywords
                        .iter()
                        .all(|(key, value)| keys.insert(key) && literal_json_value(value, 0))
            }
        }
    }
}

fn literal_stdlib_wrapper(definition: &Definition) -> Option<(Wrapper, &Expression)> {
    let [parameter] = definition.parameters.as_slice() else {
        return None;
    };
    let [
        Statement {
            kind: StatementKind::Import(import),
            ..
        },
        Statement {
            kind: StatementKind::Return(Some(result)),
            ..
        },
    ] = body_without_docstring(definition)
    else {
        return None;
    };
    let ExpressionKind::Call {
        function,
        arguments,
        keywords,
    } = &result.kind
    else {
        return None;
    };
    if import.level != 0
        || import.wildcard_member
        || import.local.text == parameter.text
        || !keywords.is_empty()
        || !definition.annotations.is_empty()
    {
        return None;
    }
    let imported = |expr: &Expression| matches!(&expr.kind, ExpressionKind::Name(name) if name == &import.local.text);
    let passes_parameter = |expr: &Expression| matches!(&expr.kind, ExpressionKind::Name(name) if name == &parameter.text);
    let wrapper = match (
        import.module.as_str(),
        import.member.as_deref(),
        arguments.as_slice(),
    ) {
        ("os", Some("path"), [directory, suffix])
            if field_dispatch::plain_method(definition, 1)
                && definition.positional_parameter_count == 1
                && matches!(&function.kind, ExpressionKind::Member(base, name)
                    if name == "join" && imported(base))
                && passes_parameter(directory)
                && matches!(suffix.kind, ExpressionKind::Text(_)) =>
        {
            Wrapper::PathJoin
        }
        ("json", Some("dumps"), [value])
            if definition.kind == DefinitionKind::Function
                && !definition.is_generator
                && definition.decorators.is_empty()
                && definition.defaults.is_empty()
                && definition.positional_parameter_count == 0
                && !definition.has_variadic_positional_parameter
                && definition.has_variadic_keyword_parameter
                && imported(function)
                && passes_parameter(value) =>
        {
            Wrapper::JsonKeywords
        }
        _ => return None,
    };
    Some((wrapper, result))
}

impl Graph<'_> {
    pub(super) fn bounded_defaultdict(&mut self, call: CallArguments<'_>) -> bool {
        call.keywords.is_empty()
            && self.unshadowed_stdlib_imports("collections")
            && self.unmodified_stdlib_members(
                &[("collections", &["defaultdict"])],
                (call.scope, call.before),
            )
            && match call.positional {
                [] => true,
                [factory] => match self.probe_identity(call.scope, factory, call.before) {
                    Value::None => true,
                    Value::Provider(ref name) if name == "builtins.list" => self
                        .module_member_write("builtins", "list", (call.scope, call.before))
                        .is_none(),
                    _ => false,
                },
                _ => false,
            }
    }

    pub(super) fn passive_stdlib_json_import(&mut self, call: CallArguments<'_>) -> bool {
        self.full_phase03_sources
            && call.keywords.is_empty()
            && matches!(call.positional, [module] if matches!(
                self.probe_identity(call.scope, module, call.before),
                Value::Text(name) if name == "json"
            ))
            && self.unshadowed_stdlib_imports("importlib")
            && self.unshadowed_json_imports()
            && self.unmodified_stdlib_members(
                &[("importlib", &["import_module"]), ("json", &[])],
                (call.scope, call.before),
            )
            && self.symbols.iter().all(|symbol| {
                let Binding::Import(import) = symbol.binding else {
                    return true;
                };
                import.level != 0 || import.module != "sys"
                    || self.scopes[symbol.scope].body.iter().all(|statement| {
                        matches!(&statement.kind, StatementKind::Import(candidate) if std::ptr::eq(candidate, import))
                            || !public_api::statement_mentions_name(statement, &symbol.name.text)
                    }) && self.symbols.iter().all(|other| {
                        let Binding::Import(other_import) = other.binding else {
                            return true;
                        };
                        let file = self.scopes[symbol.scope].file;
                        self.scopes[other.scope].file == file
                            || self.import_module(self.scopes[other.scope].file, other_import)
                                .is_none_or(|module| module != self.files[file].module)
                    })
            })
    }

    pub(super) fn fresh_json_value(
        &mut self,
        scope: ScopeId,
        value: &Expression,
        before: Location,
        depth: usize,
    ) -> bool {
        if depth >= MAX_BINDING_CHAIN {
            return false;
        }
        match &value.kind {
            ExpressionKind::Name(name) => {
                matches!(
                    self.probe_identity(scope, value, before),
                    Value::None
                        | Value::Bool(_)
                        | Value::Integer(_)
                        | Value::Text(_)
                        | Value::UnknownText
                ) || self.local_json_scalar_return(scope, name, before)
            }
            ExpressionKind::Dictionary(items) => {
                let (pairs, rest) = items.as_chunks::<2>();
                rest.is_empty()
                    && pairs.iter().all(|[key, value]| {
                        matches!(key.kind, ExpressionKind::Text(_))
                            && self.fresh_json_value(scope, value, before, depth + 1)
                    })
            }
            ExpressionKind::Sequence { items, .. } => items
                .iter()
                .all(|value| self.fresh_json_value(scope, value, before, depth + 1)),
            _ => literal_json_value(value, depth),
        }
    }

    fn local_json_scalar_return(&mut self, scope: ScopeId, name: &str, before: Location) -> bool {
        let LexicalBinding::Found(value) = self.lexical_binding(scope, name, before, true) else {
            return false;
        };
        let Binding::Variable(
            Some(Expression {
                kind:
                    ExpressionKind::Call {
                        function,
                        arguments,
                        keywords,
                    },
                ..
            }),
            at,
        ) = self.symbols[value].binding
        else {
            return false;
        };
        if self.symbols[value].scope != scope
            || self.binding_depends_on_branch(value, before)
            || !arguments.is_empty()
            || !keywords.is_empty()
        {
            return false;
        }
        let Value::Callable(target) = self.probe_identity(scope, function, at) else {
            return false;
        };
        !target.verified
            && matches!(target.receiver, Receiver::Ordinary)
            && matches!(self.symbols[target.target].binding, Binding::Definition(definition, _)
                if definition.kind == DefinitionKind::Function && !definition.is_generator
                    && definition.decorators.is_empty() && definition.parameters.is_empty()
                    && matches!(body_without_docstring(definition),
                        [Statement { kind: StatementKind::Return(Some(Expression {
                            kind: ExpressionKind::None | ExpressionKind::Bool(_)
                                | ExpressionKind::Scalar(Some(_)) | ExpressionKind::Text(_), ..
                        })), .. }]))
    }

    pub(super) fn unmodified_cookiejar(&self, access: (ScopeId, Location)) -> bool {
        // With no supplied policy, CookieJar initializes a DefaultCookiePolicy,
        // an RLock, and an empty dictionary. None receives objects from the caller.
        self.terminal_proofs
            && self.unshadowed_stdlib_imports(COOKIEJAR_IMPORT_NAMES)
            && self.unmodified_stdlib_members(COOKIEJAR_MEMBERS, access)
    }

    pub(super) fn unshadowed_json_imports(&self) -> bool {
        self.unshadowed_stdlib_imports(JSON_IMPORT_NAMES)
    }

    fn unshadowed_stdlib_imports(&self, modules: &str) -> bool {
        self.discovery.is_some_and(|project| {
            modules.split_ascii_whitespace().all(|module| {
                !self.modules.contains_key(module) && project.top_level_module_absent(module)
            })
        })
    }

    fn unmodified_stdlib_members(
        &self,
        members: &[(&str, &[&str])],
        access: (ScopeId, Location),
    ) -> bool {
        members.iter().all(|(module, members)| {
            self.imported_module_write(module, access).is_none()
                && members
                    .iter()
                    .all(|member| self.module_member_write(module, member, access).is_none())
        })
    }

    pub(super) fn defer_literal_stdlib_wrapper(
        &mut self,
        provider: &str,
        scope: ScopeId,
        expr: &Expression,
        before: Location,
    ) -> bool {
        if !self.terminal_proofs || !matches!(provider, "os.path.join" | "json.dumps") {
            return false;
        }
        let Some(owner) = self.scopes[scope].owner else {
            return false;
        };
        let Binding::Definition(definition, _) = self.symbols[owner].binding else {
            return false;
        };
        let Some((wrapper, result)) = literal_stdlib_wrapper(definition) else {
            return false;
        };
        if self.symbols[owner].scope != self.scopes[scope].file || !std::ptr::eq(expr, result) {
            return false;
        }
        let access = (scope, before);
        let unmodified = match wrapper {
            Wrapper::PathJoin => {
                provider == "os.path.join"
                    && self.unshadowed_stdlib_imports("os posixpath ntpath")
                    && self.unmodified_stdlib_members(PATH_JOIN_MEMBERS, access)
            }
            Wrapper::JsonKeywords => {
                provider == "json.dumps"
                    && self.unshadowed_json_imports()
                    && self.unmodified_json_encoder(access)
                    && self.unmodified_stdlib_members(&[("json", &["dumps"])], access)
            }
        };
        if unmodified {
            self.local_stdlib_wrappers
                .bodies
                .insert(owner, (scope, expr.at));
        }
        unmodified
    }

    pub(super) fn record_literal_stdlib_wrapper_call(
        &mut self,
        invocation: Invocation,
        call: CallArguments<'_>,
        certainty: &str,
    ) {
        let target = invocation.target;
        let Binding::Definition(definition, _) = self.symbols[target].binding else {
            return;
        };
        if self.phase03
            && let Some((wrapper, _)) = literal_stdlib_wrapper(definition)
        {
            let proven = !invocation.verified
                && !invocation.implicit_descriptor_receiver
                && self.symbols[target].scope == call.scope
                && certainty == "certain"
                && wrapper.bounded_call(call);
            self.local_stdlib_wrappers
                .calls
                .entry(target)
                .or_default()
                .push((call.scope, proven));
        }
    }

    pub(super) fn check_literal_stdlib_wrapper_calls(&mut self, reach: &Reachability) {
        for (target, (scope, at)) in std::mem::take(&mut self.local_stdlib_wrappers.bodies) {
            if !reach.scopes.contains(&scope) {
                continue;
            }
            let exact = self
                .local_stdlib_wrappers
                .calls
                .get(&target)
                .is_some_and(|calls| {
                    let mut callers = calls
                        .iter()
                        .filter(|(caller, _)| reach.scopes.contains(caller))
                        .peekable();
                    callers.peek().is_some() && callers.all(|(_, proven)| *proven)
                })
                && reach.evidence.iter().all(|&(id, kind, _)| {
                    id != target
                        || matches!(
                            kind,
                            "direct_call" | local_namespaces::GLOBAL_NAMESPACE_REFERENCE
                        )
                });
            if !exact {
                self.scope_issue(scope, at, "unresolved_call",
                    "standard-library wrapper requires known literal arguments at each direct module call");
            }
        }
    }
}
