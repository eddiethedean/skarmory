//! Reachable `type.__subclasses__` lookups with explicit initialization order.

use super::*;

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

#[derive(Clone, Copy)]
pub(super) struct Lookup {
    scope: ScopeId,
    before: Location,
    at: Location,
    base: SymbolId,
}

#[derive(Default)]
struct Discovery {
    targets: BTreeSet<SymbolId>,
    imports: BTreeSet<SymbolId>,
}

impl Graph<'_> {
    pub(super) fn initialized_subclass_base_position(
        &self,
        extension: ScopeId,
        module: &str,
        member: &str,
        import: &Import,
    ) -> Option<Location> {
        let &base = self.modules.get(module)?;
        let extension_module = &self.files[extension].module;
        let project = self.discovery?;
        if import.level != 0
            || base == extension
            || !project.root_flat_module_unambiguous(&self.files[base].path, module)
            || !project.root_flat_module_unambiguous(&self.files[extension].path, extension_module)
        {
            return None;
        }
        let [
            Statement {
                kind: StatementKind::Import(early),
                ..
            },
            Statement {
                kind: StatementKind::Define(child),
                ..
            },
        ] = self.scopes[extension].body
        else {
            return None;
        };
        let [parent] = child.bases.as_slice() else {
            return None;
        };
        if !std::ptr::eq(import, early)
            || self
                .module_member_write("builtins", "__import__", (extension, import.local.at))
                .is_some()
            || !plain_class_header(child)
            || child.metaclass.is_some()
            || !child.body.is_empty()
            || !named(parent, &import.local.text)
        {
            return None;
        }
        let (metaclass, initializer) = match self.scopes[base].body {
            [
                Statement {
                    kind: StatementKind::Define(meta),
                    ..
                },
                Statement {
                    kind: StatementKind::Define(class),
                    ..
                },
                ..,
            ] if class
                .metaclass
                .as_ref()
                .is_some_and(|name| named(name, &meta.name.text)) =>
            {
                let [base_type] = meta.bases.as_slice() else {
                    return None;
                };
                if passive_subclass_method(meta).is_none()
                    || !plain_class_header(meta)
                    || meta.metaclass.is_some()
                    || !self.genuine_type_name(base, meta.name.at, base_type)
                {
                    return None;
                }
                (true, &self.scopes[base].body[1..])
            }
            body => (false, body),
        };
        let [
            Statement {
                kind: StatementKind::Define(class),
                ..
            },
            Statement {
                kind: StatementKind::Import(load),
                ..
            },
            tail @ ..,
        ] = initializer
        else {
            return None;
        };
        if class.name.text != member
            || !plain_class_header(class)
            || class.metaclass.is_some() != metaclass
            || !class.bases.is_empty()
            || load.level != 0
            || self
                .module_member_write("builtins", "__import__", (base, load.local.at))
                .is_some()
            || self
                .module_member_write("builtins", "classmethod", (base, class.name.at))
                .is_some()
            || self
                .module_member_write("builtins", "setattr", (base, END))
                .is_some()
            || self
                .module_member_write("builtins", "type", (base, END))
                .is_some()
            || load.member.is_some()
            || load.local.text == member
            || self.import_module(base, load).as_deref() != Some(extension_module)
            || !closed_subclass_lookup(class, tail, metaclass)
        {
            return None;
        }
        if CPYTHON_INITIAL_MODULES
            .split_ascii_whitespace()
            .any(|name| name == module || name == extension_module)
        {
            return None;
        }
        // The extension reads a class already published by the base module.
        // Entering through the extension also works because the remainder of
        // the base initializer does not inspect the unfinished extension.
        Some(load.local.at)
    }

    pub(super) fn record_subclass_lookup(
        &mut self,
        function: &Expression,
        call: CallArguments<'_>,
    ) -> bool {
        if !self.phase03
            || !self.terminal_proofs
            || !call.positional.is_empty()
            || !call.keywords.is_empty()
        {
            return false;
        }
        let ExpressionKind::Member(receiver, name) = &function.kind else {
            return false;
        };
        if name != "__subclasses__" {
            return false;
        }
        let ExpressionKind::Name(receiver_name) = &receiver.kind else {
            return false;
        };
        let LexicalBinding::Found(id) =
            self.lexical_binding(call.scope, receiver_name, call.before, true)
        else {
            return false;
        };
        if !self.stable_subclass_binding(id) {
            return false;
        }
        let Value::Callable(invocation) = self.probe_identity(call.scope, receiver, call.before)
        else {
            return false;
        };
        let base = invocation.target;
        if invocation.verified
            || !self.stable_subclass_binding(base)
            || !self.source_provider_definition_precedes(base, (call.scope, call.before))
            || !self.plain_subclass_base(base)
            || self
                .class_member_at(base, name, 0, Some((call.scope, call.before)))
                .is_some()
        {
            return false;
        }
        self.subclass_lookups.push(Lookup {
            scope: call.scope,
            before: call.before,
            at: call.at,
            base,
        });
        true
    }

    fn stable_subclass_binding(&self, id: SymbolId) -> bool {
        let binding = &self.symbols[id];
        let name = binding.name.text.as_str();
        let owner = &self.scopes[binding.scope];
        owner
            .names
            .get(name)
            .is_some_and(|names| names.as_slice() == [id])
            && !self.conditional.contains_key(&id)
            && (binding.scope != owner.file || !self.has_module_binding_write(owner.file, name))
    }

    pub(super) fn plain_subclass_base(&self, id: SymbolId) -> bool {
        matches!(self.symbols[id].binding, Binding::Definition(definition, _)
            if definition.kind == DefinitionKind::Class
                && closures::passive_definition(definition))
            && !self.has_unmodeled_class_write(id)
    }

    pub(super) fn retain_discovered_subclasses(&mut self, reach: &mut Reachability) {
        for lookup in std::mem::take(&mut self.subclass_lookups) {
            if !reach.scopes.contains(&lookup.scope) {
                continue;
            }
            let discovery = self.subclasses_at_lookup(lookup, reach);
            if let Some(discovery) = discovery {
                self.read.extend(discovery.imports);
                for target in discovery.targets {
                    reach.symbols.insert(target);
                    reach
                        .evidence
                        .insert((target, "subclass_discovery", "possible"));
                }
            } else {
                self.issues.push(
                    Issue::new(
                        "unresolved_call",
                        &self.files[self.scopes[lookup.scope].file].path,
                        "subclass lookup requires a known receiver and module initialization order",
                    )
                    .at(lookup.at),
                );
            }
        }
    }

    fn subclasses_at_lookup(&mut self, lookup: Lookup, reach: &Reachability) -> Option<Discovery> {
        let file = self.scopes[lookup.scope].file;
        if !self.plain_subclass_base(lookup.base)
            || !self
                .class_discovery_writes(lookup.base, lookup.scope)
                .is_empty()
            || self.scopes.iter().enumerate().any(|(scope, row)| {
                self.scopes[scope].file != file
                    && reach.scopes.contains(&scope)
                    && row.imports.contains(&file)
            })
        {
            return None;
        }

        self.subclass_call_boundary(lookup.scope, lookup.at)?;
        let caller_positions = if lookup.scope == file {
            vec![lookup.at]
        } else {
            let owner = self.scopes[lookup.scope].owner?;
            let Binding::Definition(definition, _) = self.symbols[owner].binding else {
                return None;
            };
            if self.symbols[owner].scope != file
                || !field_dispatch::plain_method(definition, 0)
                || reach
                    .evidence
                    .iter()
                    .any(|&(target, kind, _)| target == owner && kind != "direct_call")
            {
                return None;
            }
            let calls = self.direct_arguments.get(&owner)?;
            let callers: Vec<_> = calls
                .iter()
                .filter(|call| reach.scopes.contains(&call.caller))
                .collect();
            if callers.is_empty()
                || callers.iter().any(|call| {
                    call.caller != file
                        || call.verified
                        || call.implicit_receiver
                        || !call.arguments_bound
                })
            {
                return None;
            }
            callers.into_iter().map(|call| call.at).collect()
        };

        let mut discovery = Discovery::default();
        for before in caller_positions {
            let boundary = self.subclass_call_boundary(file, before)?;
            let mut pending = Vec::new();
            if !self.subclass_prefix_imports(file, self.scopes[file].body, boundary, &mut pending)
                || (lookup.scope != file
                    && !self.subclass_prefix_imports(
                        lookup.scope,
                        self.scopes[lookup.scope].body,
                        lookup.before,
                        &mut pending,
                    ))
            {
                return None;
            }
            let mut loaded = BTreeMap::from([(file, (boundary, None))]);
            pending.reverse();
            while let Some((scope, import, module)) = pending.pop() {
                if let std::collections::btree_map::Entry::Vacant(entry) = loaded.entry(module) {
                    entry.insert((END, Some((self.scopes[scope].file, import))));
                    let mut initializer_imports = Vec::new();
                    if !self.subclass_prefix_imports(
                        module,
                        self.scopes[module].body,
                        END,
                        &mut initializer_imports,
                    ) {
                        return None;
                    }
                    pending.extend(initializer_imports.into_iter().rev());
                }
            }

            for (&module, &(before, _)) in &loaded {
                let declarations: Vec<_> = self.scopes[module]
                    .names
                    .values()
                    .flatten()
                    .copied()
                    .filter(|&id| self.is_class(id))
                    .collect();
                for id in declarations {
                    let symbol = &self.symbols[id];
                    if position(symbol.name.at) >= position(before)
                        || self.conditional.contains_key(&id)
                    {
                        continue;
                    }
                    let Binding::Definition(definition, body) = symbol.binding else {
                        continue;
                    };
                    if definition.kind != DefinitionKind::Class || !reach.scopes.contains(&body) {
                        continue;
                    }
                    let scope = symbol.scope;
                    let inherits_base = definition.bases.iter().any(|base| {
                        matches!(self.probe_identity(scope, base, definition.name.at),
                            Value::Callable(invocation)
                                if !invocation.verified && invocation.target == lookup.base)
                    });
                    if inherits_base {
                        discovery.targets.insert(id);
                        // Removing any import on this path could change the
                        // subclass list, even if its local alias is unread.
                        let mut file = module;
                        while let Some((_, Some((caller, import)))) = loaded.get(&file) {
                            discovery.imports.insert(*import);
                            file = *caller;
                        }
                    }
                }
            }
        }
        Some(discovery)
    }

    fn subclass_call_boundary(&self, scope: ScopeId, at: Location) -> Option<Location> {
        let statement = self.scopes[scope]
            .body
            .iter()
            .rev()
            .find(|statement| position(statement.at) <= position(at))?;
        let value = match &statement.kind {
            StatementKind::Evaluate(value)
            | StatementKind::Return(Some(value))
            | StatementKind::Assign {
                value: Some(value),
                annotation: None,
                ..
            } => value,
            _ => return None,
        };
        let ExpressionKind::Call {
            function,
            arguments,
            keywords,
        } = &value.kind
        else {
            return None;
        };
        (position(value.at) == position(at)
            // A bare callable lookup cannot run before its only argument.
            || keywords.is_empty()
                && matches!(function.kind, ExpressionKind::Name(_))
                && matches!(arguments.as_slice(), [argument]
                    if matches!(argument.kind, ExpressionKind::Call { .. })
                        && position(argument.at) == position(at)))
        .then_some(statement.at)
    }

    fn subclass_prefix_imports(
        &mut self,
        scope: ScopeId,
        body: &[Statement],
        before: Location,
        pending: &mut Vec<(ScopeId, SymbolId, ScopeId)>,
    ) -> bool {
        body.iter()
            .take_while(|statement| position(statement.at) < position(before))
            .all(|statement| match &statement.kind {
                StatementKind::Import(import) => {
                    let Some(&id) = self.by_location.get(&(
                        scope,
                        import.local.at.line,
                        import.local.at.column,
                    )) else {
                        return false;
                    };
                    let mut imports = self.scopes[scope]
                        .initializer_imports
                        .iter()
                        .filter(|&&(binding, _)| binding == id)
                        .map(|&(_, target)| target)
                        .peekable();
                    if imports.peek().is_none() {
                        return false;
                    }
                    pending.extend(imports.map(|target| (scope, id, target)));
                    true
                }
                StatementKind::Define(definition) => {
                    closures::passive_definition(definition)
                        || definition.kind == DefinitionKind::Class
                            && definition.bases.iter().all(|base| {
                                matches!(base.kind, ExpressionKind::Name(_))
                                    && matches!(self.probe_identity(scope, base, definition.name.at),
                                        Value::Callable(invocation)
                                            if !invocation.verified && self.plain_subclass_base(invocation.target)
                                                && self.class_discovery_writes(invocation.target, scope).is_empty())
                            })
                            && definition.decorators.is_empty()
                            && !definition.has_class_keywords()
                            && body_without_docstring(definition).is_empty()
                }
                StatementKind::Evaluate(value) => closures::inert_default(value),
                StatementKind::If {
                    test,
                    body,
                    otherwise,
                } => {
                    let ExpressionKind::Bool(value) = test.kind else {
                        return false;
                    };
                    self.subclass_prefix_imports(
                        scope,
                        if value { body } else { otherwise },
                        before,
                        pending,
                    )
                }
                _ => false,
            })
    }
}

fn plain_class_header(definition: &Definition) -> bool {
    definition.kind == DefinitionKind::Class
        && definition.decorators.is_empty()
        && definition.table_keyword.is_none()
}

fn named(expression: &Expression, name: &str) -> bool {
    matches!(&expression.kind, ExpressionKind::Name(actual) if actual == name)
}

fn closed_subclass_lookup(class: &Definition, tail: &[Statement], metaclass: bool) -> bool {
    let member = "__subclasses__";
    let Some((call, changes)) = tail.split_last() else {
        return false;
    };
    if !matches!(&call.kind, StatementKind::Evaluate(Expression {
        kind: ExpressionKind::Call { function, arguments, keywords }, ..
    }) if arguments.is_empty() && keywords.is_empty()
        && matches!(&function.kind, ExpressionKind::Member(receiver, name)
            if name == member && named(receiver, &class.name.text)))
    {
        return false;
    }
    if metaclass {
        return class.body.is_empty() && changes.is_empty();
    }
    if class.body.is_empty() {
        let [change] = changes else {
            return false;
        };
        return match &change.kind {
            StatementKind::WriteAttribute {
                receiver,
                member: name,
                value: Some(value),
            } => name == member && named(receiver, &class.name.text) && empty_list_lambda(value),
            StatementKind::Evaluate(Expression {
                kind:
                    ExpressionKind::Call {
                        function,
                        arguments,
                        keywords,
                    },
                ..
            }) if named(function, "setattr") && keywords.is_empty() => {
                matches!(arguments.as_slice(), [receiver, name, value]
                    if named(receiver, &class.name.text)
                        && matches!(&name.kind, ExpressionKind::Text(name) if name == member)
                        && empty_list_lambda(value))
            }
            _ => false,
        };
    }
    let [
        Statement {
            kind: StatementKind::Define(method),
            ..
        },
    ] = class.body.as_slice()
    else {
        return false;
    };
    changes.is_empty()
        && matches!(method.decorators.as_slice(), [decorator] if named(decorator, "classmethod"))
        && empty_subclass_method(method)
}

pub(super) fn passive_subclass_method(meta: &Definition) -> Option<&Definition> {
    let [
        Statement {
            kind: StatementKind::Define(method),
            ..
        },
    ] = meta.body.as_slice()
    else {
        return None;
    };
    (method.decorators.is_empty() && empty_subclass_method(method)).then_some(method)
}

fn empty_subclass_method(method: &Definition) -> bool {
    method.kind == DefinitionKind::Function
        && method.name.text == "__subclasses__"
        && !method.is_generator
        && method.simple_positional_parameters
        && method.parameters.len() == 1
        && method.defaults.is_empty()
        && method.annotations.is_empty()
        && matches!(method.body.as_slice(), [Statement {
            kind: StatementKind::Return(Some(value)), ..
        }] if matches!(&value.kind, ExpressionKind::Sequence { items, list: true } if items.is_empty()))
}

pub(super) fn empty_list_lambda(value: &Expression) -> bool {
    matches!(&value.kind, ExpressionKind::DeferredLambda(result)
        if matches!(&result.kind, ExpressionKind::Sequence { items, list: true } if items.is_empty()))
}
