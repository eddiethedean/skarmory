//! Calls to standard-library providers whose arguments and dispatch are bounded.

use super::*;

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
    pub(super) fn unmodified_cookiejar(&self, access: (ScopeId, Location)) -> bool {
        // With no supplied policy, CookieJar initializes a DefaultCookiePolicy,
        // an RLock, and an empty dictionary. None receives objects from the caller.
        self.terminal_proofs
            && self.discovery.is_some_and(|project| {
                ["http", "threading", "_thread"].iter().all(|module| {
                    !self.modules.contains_key(*module) && project.top_level_module_absent(module)
                })
            })
            && self.unmodified_stdlib_members(COOKIEJAR_MEMBERS, access)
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
                    && self.discovery.is_some_and(|project| {
                        ["os", "posixpath", "ntpath"]
                            .iter()
                            .all(|root| project.top_level_module_absent(root))
                    })
                    && self.unmodified_stdlib_members(PATH_JOIN_MEMBERS, access)
            }
            Wrapper::JsonKeywords => {
                provider == "json.dumps"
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
                && reach
                    .evidence
                    .iter()
                    .all(|&(id, kind, _)| id != target || kind == "direct_call");
            if !exact {
                self.scope_issue(scope, at, "unresolved_call",
                    "standard-library wrapper requires known literal arguments at each direct module call");
            }
        }
    }
}
