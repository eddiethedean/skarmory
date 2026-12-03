//! Lexical unittest.mock patches over existing module imports.

use super::*;

pub(super) const MODULE_LOOKUP_MEMBERS: &[&str] = &[
    "__class__",
    "__func__",
    "__getattr__",
    "__getattribute__",
    "_is_coroutine",
];
pub(super) const MOCK_PROVIDER_MEMBERS: &[(&str, &[&str])] = &[
    ("unittest", &["mock"]),
    (
        "unittest.mock",
        &[
            "patch",
            "MagicMock",
            "_patch",
            "_get_target",
            "_is_async_obj",
            "_is_instance_mock",
            "iscoroutinefunction",
            "partial",
            "inspect",
            "pkgutil",
        ],
    ),
    ("pkgutil", &["_NAME_PATTERN", "importlib", "resolve_name"]),
    ("functools", &["partial", "update_wrapper", "wraps"]),
    ("importlib", &["import_module"]),
    ("asyncio", &["iscoroutinefunction"]),
    ("asyncio.coroutines", &["inspect", "iscoroutinefunction"]),
    (
        "inspect",
        &["_has_code_flag", "isawaitable", "iscoroutinefunction"],
    ),
    ("builtins", &["__import__"]),
];
// unittest.mock and pkgutil add these imports to the logging dependency set
// on CPython 3.11, including platform-specific asyncio imports.
const MOCK_IMPORT_NAMES: &str = "
    _ast _asyncio _contextvars _frozen_importlib _frozen_importlib_external _imp _locale
    _opcode _overlapped _posixsubprocess _ssl _typing argparse ast asyncio base64
    concurrent contextvars dataclasses difflib dis fcntl fnmatch gettext importlib inspect
    locale marshal opcode pkgutil pprint signal ssl subprocess typing unittest zipimport";

impl Graph<'_> {
    pub(super) fn walk_stdlib_import_patch(
        &mut self,
        scope: ScopeId,
        items: &[(Expression, Option<Name>)],
        body: &[Statement],
        at: Location,
    ) -> bool {
        let [(expression, None)] = items else {
            return false;
        };
        let ExpressionKind::Call {
            function,
            arguments,
            keywords,
        } = &expression.kind
        else {
            return false;
        };
        let [
            Expression {
                kind: ExpressionKind::Text(target),
                ..
            },
        ] = arguments.as_slice()
        else {
            return false;
        };
        let Some((module, member)) = target.rsplit_once('.') else {
            return false;
        };
        let root = module.split('.').next().unwrap_or(module);
        if super::super::wildcards::cpython_initial_module(root) {
            return false;
        }
        let Some(&file) = self.modules.get(module) else {
            return false;
        };
        let before = if file == scope { at } else { END };
        let Some(imported) = self.local(file, member, before) else {
            return false;
        };
        let Binding::Import(import) = self.symbols[imported].binding else {
            return false;
        };
        let access = (scope, at);
        if !self.terminal_proofs
            || !keywords.is_empty()
            || !matches!(self.probe_identity(scope, function, at),
                Value::Provider(provider) if provider == "unittest.mock.patch")
            || !self.unshadowed_mock_imports()
            || MOCK_PROVIDER_MEMBERS.iter().any(|(module, members)| {
                self.imported_module_write(module, access).is_some()
                    || members
                        .iter()
                        .any(|name| self.module_member_write(module, name, access).is_some())
            })
            || self.has_module_binding_write(file, member)
            || ["__class__", "__getattr__", "__getattribute__"]
                .iter()
                .any(|name| self.has_module_binding_write(file, name))
            || !passive_module(&import.module)
            || !self.initializes_passive_patch_import(file, import)
            || self.imported_module_write(&import.module, access).is_some()
            || MODULE_LOOKUP_MEMBERS.iter().any(|name| {
                self.module_member_write(&import.module, name, access)
                    .is_some()
            })
            || file != self.scopes[scope].file && !self.closed_patch_target(module, file)
            || !self.source_provider_definition_precedes(imported, access)
            || self.binding_depends_on_branch(imported, before)
            || !matches!(self.binding(imported, before, 0), Value::Provider(name) if name == import.module)
        {
            return false;
        }
        // The suite may read already bound modules. Calls, dynamic lookups,
        // assignments, and escapes could observe or change the replacement.
        if !body.iter().all(|statement| {
            matches!(&statement.kind, StatementKind::Assert(test)
                if matches!(test.kind, ExpressionKind::Name(_))
                    && matches!(self.probe_identity(scope, test, statement.at),
                        Value::Provider(name) if passive_module(&name)))
        }) {
            return false;
        }
        self.walk(scope, function, at);
        self.read.insert(imported);
        if file != self.scopes[scope].file {
            self.scopes[scope].imports.push(file);
        }
        true
    }

    pub(super) fn unshadowed_mock_imports(&self) -> bool {
        // pkgutil resolves the patch target. It initializes its import helpers
        // before importlib can load the target module.
        self.discovery.is_some_and(|project| {
            MOCK_IMPORT_NAMES
                .split_ascii_whitespace()
                .chain(logging_config::LOGGING_IMPORT_NAMES.split_ascii_whitespace())
                .all(|module| project.top_level_module_absent(module))
        })
    }

    fn initializes_passive_patch_import(&self, file: ScopeId, import: &Import) -> bool {
        import.level == 0
            && import.member.is_none()
            && !import.wildcard_member
            && matches!(import.module.as_str(), "json" | "logging" | "os" | "time")
            && self.import_module(file, import).as_deref() == Some(import.module.as_str())
            && self
                .discovery
                .is_some_and(|project| project.top_level_module_absent(&import.module))
            && match import.module.as_str() {
                "json" => self.unshadowed_json_imports(),
                "logging" => self.discovery.is_some_and(|project| {
                    logging_config::LOGGING_IMPORT_NAMES
                        .split_ascii_whitespace()
                        .all(|module| project.top_level_module_absent(module))
                }),
                _ => true,
            }
    }

    fn closed_patch_target(&self, module: &str, file: ScopeId) -> bool {
        let Some(project) = self.discovery else {
            return false;
        };
        let target = &self.files[file];
        let source_selected = if target.is_package {
            project.package_source_unambiguous(module, "__init__", Some(&target.path))
        } else if let Some((package, leaf)) = module.rsplit_once('.') {
            project.package_source_unambiguous(package, leaf, Some(&target.path))
        } else {
            project.root_flat_module_unambiguous(&target.path, module)
        };
        // Importing the target finishes the entire initializer. Knowing the
        // last lexical import binding cannot prove an import that raises.
        source_selected
            && self.passive_patch_initializer(file)
            && module.match_indices('.').all(|(end, _)| {
                self.modules.get(&module[..end]).is_some_and(|&parent| {
                    self.files[parent].is_package && self.passive_patch_initializer(parent)
                })
            })
    }

    fn passive_patch_initializer(&self, file: ScopeId) -> bool {
        ["__builtins__", "__class__", "__getattr__", "__getattribute__", "__path__"]
            .iter()
            .all(|name| {
                !self.scopes[file].names.contains_key(*name)
                    && !self.has_module_binding_write(file, name)
            })
            && self.scopes[file].body.iter().all(|statement| match &statement.kind {
                StatementKind::Import(import) => self.initializes_passive_patch_import(file, import),
                StatementKind::Assign { names, value: Some(value), annotation: None } => {
                    names.len() == 1
                        && !names[0].text.starts_with("__")
                        && closures::inert_default(value)
                }
                StatementKind::Evaluate(Expression {
                    kind: ExpressionKind::Call { function, arguments, keywords }, ..
                }) if arguments.is_empty() && keywords.is_empty() => {
                    let ExpressionKind::Name(name) = &function.kind else {
                        return false;
                    };
                    !self.has_module_binding_write(file, name)
                        && self.local(file, name, statement.at).is_some_and(|binding| {
                            matches!(self.symbols[binding].binding, Binding::Definition(definition, _)
                                if field_dispatch::plain_method(definition, 0)
                                    && definition.annotations.is_empty()
                                    && module_import_timing::quiet_initializer_return(definition))
                        })
                }
                _ => module_import_timing::passive_module_statement(statement),
            })
    }
}

fn passive_module(name: &str) -> bool {
    matches!(name, "json" | "os" | "time")
}
