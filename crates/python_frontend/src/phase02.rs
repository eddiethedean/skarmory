//! Serializable source facts for the bounded Python compatibility profiles.

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::{BTreeMap, BTreeSet};

use ruff_python_ast::{
    Alias, BoolOp, CmpOp, ConversionFlag, ElifElseClause, ExceptHandler, Expr, ExprContext,
    InterpolatedStringElement, Mod, Operator, Pattern, Stmt, StmtFor, StmtFunctionDef, StmtTry,
    TypeParam, TypeParams, UnaryOp,
};
use ruff_python_ast::{
    token::TokenKind,
    visitor::{self, Visitor},
};
use ruff_text_size::{Ranged, TextSize};
use serde::{Deserialize, Serialize};

use crate::{FrontendError, Lines, Location, parse_source_for_version};
pub use ruff_python_ast::PythonVersion;

mod stubs;
mod unreachable;
pub use unreachable::UnreachableTail;

// Limit recursive walks and the depth of serialized facts.
const MAX_NESTING: usize = 32;

pub fn is_private_name(name: &str) -> bool {
    name.starts_with("__") && !name.ends_with("__")
}

fn name_in_class(name: &str, class: Option<&str>) -> String {
    if let Some(class) = class
        && is_private_name(name)
    {
        format!("_{class}{name}")
    } else {
        name.to_owned()
    }
}

fn lambda_parameter(lambda: &ruff_python_ast::ExprLambda) -> Option<&str> {
    let parameters = lambda.parameters.as_ref()?;
    if parameters.len() != 1 || !parameters.kwonlyargs.is_empty() {
        return None;
    }
    let parameter = parameters.iter_non_variadic_params().next()?;
    parameter
        .default
        .is_none()
        .then(|| parameter.name().as_str())
}

fn signed_integer(expression: &Expr) -> Option<i64> {
    let (number, negative) = match expression {
        Expr::UnaryOp(unary) if matches!(unary.op, UnaryOp::UAdd | UnaryOp::USub) => {
            (unary.operand.as_ref(), unary.op == UnaryOp::USub)
        }
        number => (number, false),
    };
    let Expr::NumberLiteral(number) = number else {
        return None;
    };
    let ruff_python_ast::Number::Int(integer) = &number.value else {
        return None;
    };
    let value = i64::try_from(integer.as_u64()?).ok()?;
    Some(if negative { -value } else { value })
}

fn backend_list_name(expression: &Expr) -> bool {
    matches!(expression, Expr::Name(name) if name.id.as_str() == "AUTHENTICATION_BACKENDS")
}

fn django_settings_global_call<'a>(statement: &'a Stmt, name: &str) -> Option<&'a Expr> {
    if !matches!(
        name,
        "AUTHENTICATION_BACKENDS" | "LOGGING" | "STORAGES" | "TEMPLATES"
    ) {
        return None;
    }
    let Stmt::Expr(statement) = statement else {
        return None;
    };
    let Expr::Call(call) = statement.value.as_ref() else {
        return None;
    };
    matches!(call.func.as_ref(), Expr::Attribute(member)
        if matches!(member.value.as_ref(), Expr::Name(receiver) if receiver.id.as_str() == name))
    .then_some(statement.value.as_ref())
}

fn bounded_cell_value(value: &Expr) -> bool {
    matches!(
        value,
        Expr::Name(_)
            | Expr::BooleanLiteral(_)
            | Expr::NoneLiteral(_)
            | Expr::NumberLiteral(_)
            | Expr::StringLiteral(_)
    ) || matches!(value, Expr::Call(call)
            if matches!(call.func.as_ref(), Expr::Name(_))
                && call.arguments.args.is_empty()
                && call.arguments.keywords.is_empty())
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ModuleFacts {
    pub body: Vec<Statement>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub stub_declarations: BTreeSet<[usize; 2]>,
    pub empty: bool,
    pub inline_ignores: Vec<InlineIgnore>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub noqa_f401_imports: BTreeSet<[usize; 2]>,
    pub postponed_annotations: bool,
    #[serde(default)]
    pub explicit_lazy_table_access: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_named_condition: Option<Location>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub named_export_edit: Option<NamedExportEdit>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unreachable_tails: Vec<UnreachableTail>,
    #[serde(default, skip_serializing_if = "RegistrySyntax::is_empty")]
    pub registry_syntax: Box<RegistrySyntax>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct RegistrySyntax {
    pub bytes: BTreeSet<([usize; 2], Vec<u8>)>,
    pub source_dispatch: bool,
    pub format_fragments: Vec<([usize; 2], Vec<String>)>,
    pub literal_table_annotations: BTreeSet<[usize; 2]>,
}

impl RegistrySyntax {
    pub fn bytes_at(&self, at: Location) -> Option<&[u8]> {
        let position = [at.line, at.column];
        let (found, value) = self.bytes.range((position, Vec::new())..).next()?;
        (*found == position).then_some(value.as_slice())
    }

    fn is_empty(&self) -> bool {
        self.bytes.is_empty()
            && !self.source_dispatch
            && self.format_fragments.is_empty()
            && self.literal_table_annotations.is_empty()
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct NamedExportEdit {
    pub binding: Location,
    pub read: Location,
    pub first_added: usize,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct InlineIgnore {
    pub line: usize,
    /// An empty list means the whole line is ignored.
    pub rules: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Statement {
    pub at: Location,
    pub kind: StatementKind,
}

#[derive(Debug, Serialize, Deserialize)]
pub enum StatementKind {
    Define(Definition),
    TypeAlias {
        name: Name,
        type_parameters: Vec<TypeParameter>,
        value: Expression,
    },
    Import(Import),
    ProviderWildcardImport(Vec<Import>),
    ProjectWildcardImport {
        module: String,
        level: u32,
        optional: bool,
    },
    OptionalProjectClassFallback {
        package: String,
        missing_member: String,
        fallback: Vec<Statement>,
    },
    GuardedProjectImport {
        import: Box<Statement>,
        raises_import_error: bool,
        fallback: Vec<Statement>,
        otherwise: Vec<Statement>,
    },
    TryImportError {
        body: Vec<Statement>,
        handler: Vec<Statement>,
        otherwise: Vec<Statement>,
        body_may_raise: bool,
        optional_matcher: Option<Box<Expression>>,
    },
    GuardedEventLoopRun {
        run: Expression,
        handler: Expression,
    },
    Assign {
        names: Vec<Name>,
        value: Option<Expression>,
        annotation: Option<Expression>,
    },
    AssignUnpack {
        names: Vec<Name>,
        value: Expression,
    },
    GuardedLazyUnpack {
        names: Vec<Name>,
        value: Expression,
        key_error_at: Location,
        attribute_error_at: Location,
    },
    AssignDjangoSettings {
        environment: Expression,
        value: Expression,
    },
    SetGlobalName {
        name: Name,
        value: Expression,
    },
    SetClassGlobal {
        name: Name,
        value: Expression,
    },
    SetNonlocalName {
        name: Name,
        value: Expression,
    },
    DjangoSettingsGlobalCall(Expression),
    EditDjangoBackendList {
        receiver: Expression,
        edit: DjangoBackendListEdit,
    },
    DiscardedComprehension(Expression),
    DeleteName(Name),
    LiteralRouteLoop {
        path: Name,
        last: Expression,
        registration: Expression,
    },
    LiteralReceiverLoop {
        target: Name,
        values: Vec<Expression>,
        call: Expression,
    },
    CallbackRegistryLoop {
        target: Name,
        registry: Expression,
        call: Expression,
    },
    DeferredRecordMutationLoop {
        names: Vec<Name>,
        receiver: Expression,
        mapping: Expression,
        setter: Expression,
    },
    ModuleSubclassLoop {
        target: Name,
        module: Expression,
        class_test: Expression,
        subclass_test: Expression,
        base: Expression,
        result: Expression,
    },
    ModuleSubclassYield {
        targets: [Name; 2],
        module: Expression,
        base: Expression,
        builtins: Vec<Expression>,
    },
    DirectorySuffixYield {
        target: Name,
        receiver: Expression,
        directory: Expression,
        prefix: Expression,
        starts_at: usize,
    },
    WriteAttribute {
        receiver: Expression,
        member: String,
        value: Option<Expression>,
    },
    WriteModuleEntry {
        mapping: Expression,
        module: String,
        value: Option<Expression>,
    },
    WriteCeleryConfigEntry {
        mapping: Expression,
        key: Expression,
        value: Option<Expression>,
    },
    ForwardSuperInit {
        super_name: Expression,
        positional: Expression,
        keywords: Expression,
    },
    If {
        test: Expression,
        body: Vec<Statement>,
        otherwise: Vec<Statement>,
    },
    With {
        items: Vec<(Expression, Option<Name>)>,
        body: Vec<Statement>,
    },
    Return(Option<Expression>),
    Raise(Option<Expression>),
    Assert(Expression),
    Evaluate(Expression),
    WriteDictionaryEntry {
        mapping: Expression,
        key: Expression,
        value: Option<Expression>,
    },
    RegistryLoop {
        targets: Vec<Name>,
        sequence: Expression,
        body: Vec<Statement>,
    },
    While {
        test: Expression,
        body: Vec<Statement>,
        otherwise: Vec<Statement>,
    },
    RegistryBreak,
    RegistryContinue,
    AugmentRegistryAttribute {
        receiver: Expression,
        member: String,
        addend: i64,
    },
}

#[derive(Debug, Serialize, Deserialize)]
pub enum DjangoBackendListEdit {
    Extend(Expression),
    Repeat(i64),
    Item {
        index: i64,
        value: Option<Expression>,
    },
}

impl DjangoBackendListEdit {
    pub fn value(&self) -> Option<&Expression> {
        match self {
            Self::Extend(value) => Some(value),
            Self::Item { value, .. } => value.as_ref(),
            Self::Repeat(_) => None,
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Definition {
    pub name: Name,
    pub kind: DefinitionKind,
    pub table_keyword: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub typed_dictionary_total: Option<bool>,
    pub metaclass: Option<Expression>,
    pub is_generator: bool,
    pub body: Vec<Statement>,
    pub body_coverage_lines: Vec<usize>,
    #[serde(default)]
    pub global_reads: Vec<String>,
    pub decorators: Vec<Expression>,
    pub parameters: Vec<Name>,
    pub positional_only_parameter_count: usize,
    pub positional_parameter_count: usize,
    pub required_positional_parameter_count: usize,
    pub required_keyword_only_parameters: Vec<usize>,
    pub has_positional_parameter: bool,
    pub has_variadic_positional_parameter: bool,
    pub has_variadic_keyword_parameter: bool,
    pub simple_positional_parameters: bool,
    pub defaults: Vec<Expression>,
    #[serde(default)]
    pub default_binding: Option<Name>,
    pub annotations: Vec<Expression>,
    pub parameter_annotation_count: usize,
    pub bases: Vec<Expression>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub type_parameters: Vec<TypeParameter>,
}

impl Definition {
    pub fn has_class_keywords(&self) -> bool {
        self.table_keyword.is_some()
            || self.typed_dictionary_total.is_some()
            || self.metaclass.is_some()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum DefinitionKind {
    Function,
    Coroutine,
    Class,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Name {
    pub text: String,
    pub at: Location,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct TypeParameter {
    pub name: Name,
    pub bound: Option<Expression>,
    #[serde(default)]
    pub has_constraints: bool,
    pub default: Option<Expression>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Import {
    pub local: Name,
    pub level: u32,
    pub module: String,
    pub member: Option<String>,
    pub declares_export: bool,
    pub exposes_top_level: bool,
    pub wildcard_member: bool,
}

// CPython 3.11 typing.__all__ and the documented FastAPI top-level re-exports.
fn provider_wildcard_members(module: &str) -> Option<&'static str> {
    match module {
        "builtins" => Some(
            "ArithmeticError AssertionError AttributeError BaseException BaseExceptionGroup BlockingIOError \
             BrokenPipeError BufferError BytesWarning ChildProcessError ConnectionAbortedError \
             ConnectionError ConnectionRefusedError ConnectionResetError DeprecationWarning EOFError \
             Ellipsis EncodingWarning EnvironmentError Exception ExceptionGroup False FileExistsError \
             FileNotFoundError FloatingPointError FutureWarning GeneratorExit IOError ImportError \
             ImportWarning IndentationError IndexError InterruptedError IsADirectoryError KeyError \
             KeyboardInterrupt LookupError MemoryError ModuleNotFoundError NameError None NotADirectoryError \
             NotImplemented NotImplementedError OSError OverflowError PendingDeprecationWarning \
             PermissionError ProcessLookupError RecursionError ReferenceError ResourceWarning RuntimeError \
             RuntimeWarning StopAsyncIteration StopIteration SyntaxError SyntaxWarning SystemError \
             SystemExit TabError TimeoutError True TypeError UnboundLocalError UnicodeDecodeError \
             UnicodeEncodeError UnicodeError UnicodeTranslateError UnicodeWarning UserWarning ValueError \
             Warning ZeroDivisionError abs aiter all anext any ascii bin bool breakpoint bytearray bytes \
             callable chr classmethod compile complex delattr dict dir divmod enumerate eval exec filter \
             float format frozenset getattr globals hasattr hash hex id input int isinstance issubclass iter \
             len list locals map max memoryview min next object oct open ord pow print property range repr \
             reversed round set setattr slice sorted staticmethod str sum super tuple type vars zip",
        ),
        "fastapi" => Some(
            "APIRouter BackgroundTasks Body Cookie Depends FastAPI File Form HTTPException Header \
             Path Query Request Response Security UploadFile WebSocket WebSocketDisconnect \
             WebSocketException status",
        ),
        "typing" => Some(
            "AbstractSet Annotated Any AnyStr AsyncContextManager AsyncGenerator AsyncIterable \
             AsyncIterator Awaitable BinaryIO ByteString Callable ChainMap ClassVar Collection \
             Concatenate Container ContextManager Coroutine Counter DefaultDict Deque Dict Final \
             ForwardRef FrozenSet Generator Generic Hashable IO ItemsView Iterable Iterator KeysView \
             List Literal LiteralString Mapping MappingView Match MutableMapping MutableSequence \
             MutableSet NamedTuple Never NewType NoReturn NotRequired Optional OrderedDict ParamSpec \
             ParamSpecArgs ParamSpecKwargs Pattern Protocol Required Reversible Self Sequence Set \
             Sized SupportsAbs SupportsBytes SupportsComplex SupportsFloat SupportsIndex SupportsInt \
             SupportsRound TYPE_CHECKING Text TextIO Tuple Type TypeAlias TypeGuard TypeVar \
             TypeVarTuple TypedDict Union Unpack ValuesView assert_never assert_type cast \
             clear_overloads dataclass_transform final get_args get_origin get_overloads \
             get_type_hints is_typeddict no_type_check no_type_check_decorator overload reveal_type \
             runtime_checkable",
        ),
        _ => None,
    }
}

fn guarded_lazy_unpack(node: &StmtTry) -> Option<(&[Expr], &Expr, &Expr, &Expr)> {
    let [Stmt::Assign(assignment)] = node.body.as_ref() else {
        return None;
    };
    let [Expr::Tuple(targets)] = assignment.targets.as_slice() else {
        return None;
    };
    let [Expr::Name(module), Expr::Name(attribute)] = targets.elts.as_slice() else {
        return None;
    };
    let Expr::Subscript(lookup) = assignment.value.as_ref() else {
        return None;
    };
    let (Expr::Name(table), Expr::Name(selector)) = (lookup.value.as_ref(), lookup.slice.as_ref())
    else {
        return None;
    };
    let [ExceptHandler::ExceptHandler(handler)] = node.handlers.as_slice() else {
        return None;
    };
    let key_error = handler.type_.as_deref()?;
    let [Stmt::Raise(raise)] = handler.body.as_ref() else {
        return None;
    };
    let Expr::Call(exception) = raise.exc.as_deref()? else {
        return None;
    };
    (!node.is_star
        && node.orelse.is_empty()
        && node.finalbody.is_empty()
        && table.id.as_str() == "_LAZY"
        && module.id != attribute.id
        && matches!(key_error, Expr::Name(name) if name.id.as_str() == "KeyError")
        && handler.name.is_none()
        && raise.cause.as_deref().is_none_or(|cause| matches!(cause, Expr::NoneLiteral(_)))
        && matches!(exception.func.as_ref(), Expr::Name(name) if name.id.as_str() == "AttributeError")
        && matches!(exception.arguments.args.as_ref(), [Expr::Name(name)] if name.id == selector.id)
        && exception.arguments.keywords.is_empty())
    .then_some((&targets.elts, &assignment.value, key_error, &exception.func))
}

fn literal_public_all_try_assignment(node: &StmtTry) -> Option<&Expr> {
    let [Stmt::Assign(assignment)] = node.body.as_ref() else {
        return None;
    };
    let [Expr::Name(target)] = assignment.targets.as_slice() else {
        return None;
    };
    let literal_names: &[Expr] = match assignment.value.as_ref() {
        Expr::List(list) => list.elts.as_ref(),
        Expr::Tuple(tuple) => tuple.elts.as_ref(),
        _ => return None,
    };
    let [ExceptHandler::ExceptHandler(handler)] = node.handlers.as_slice() else {
        return None;
    };
    (target.id.as_str() == "__all__"
        && literal_names
            .iter()
            .all(|name| matches!(name, Expr::StringLiteral(_)))
        && !node.is_star
        && node.orelse.is_empty()
        && node.finalbody.is_empty()
        && handler.name.is_none()
        && matches!(handler.type_.as_deref(), Some(Expr::Name(name)) if name.id.as_str() == "Exception")
        && matches!(handler.body.as_ref(), [Stmt::Pass(_)])
    )
    .then_some(assignment.value.as_ref())
}

fn literal_public_all_loop(node: &StmtFor) -> Option<&Expr> {
    let Expr::Name(target) = node.target.as_ref() else {
        return None;
    };
    let Expr::List(outer) = node.iter.as_ref() else {
        return None;
    };
    let [value @ Expr::List(_)] = outer.elts.as_slice() else {
        return None;
    };
    let Expr::List(values) = value else {
        unreachable!();
    };
    (target.id.as_str() == "__all__"
        && values
            .elts
            .iter()
            .all(|item| matches!(item, Expr::StringLiteral(_)))
        && !node.is_async
        && node.orelse.is_empty()
        && matches!(node.body.as_slice(), [Stmt::Pass(_)]))
    .then_some(value)
}

fn public_all_exception_alias(node: &StmtTry) -> bool {
    let [Stmt::Raise(raise)] = node.body.as_ref() else {
        return false;
    };
    let [ExceptHandler::ExceptHandler(handler)] = node.handlers.as_slice() else {
        return false;
    };
    !node.is_star
        && node.orelse.is_empty()
        && node.finalbody.is_empty()
        && matches!(raise.exc.as_deref(), Some(Expr::Call(call))
            if matches!(call.func.as_ref(), Expr::Name(name) if name.id.as_str() == "RuntimeError"))
        && matches!(handler.type_.as_deref(), Some(Expr::Name(name)) if name.id.as_str() == "RuntimeError")
        && handler
            .name
            .as_ref()
            .is_some_and(|name| name.as_str() == "__all__")
        && matches!(handler.body.as_ref(), [Stmt::Pass(_)])
}

fn optional_project_wildcard(node: &StmtTry) -> Option<&str> {
    let [Stmt::ImportFrom(import)] = node.body.as_ref() else {
        return None;
    };
    let [ExceptHandler::ExceptHandler(handler)] = node.handlers.as_slice() else {
        return None;
    };
    let module = import.module.as_ref()?.as_str();
    (!node.is_star
        && !import.is_lazy
        && import.level == 1
        && !module.contains('.')
        && matches!(import.names.as_slice(), [alias] if alias.name.as_str() == "*" && alias.asname.is_none())
        && node.orelse.is_empty()
        && node.finalbody.is_empty()
        && matches!(handler.type_.as_deref(), Some(Expr::Name(name)) if name.id.as_str() == "ImportError")
        && handler.name.is_none()
        && matches!(handler.body.as_ref(), [Stmt::Pass(_)]))
    .then_some(module)
}

fn optional_project_class_fallback(node: &StmtTry) -> Option<(&str, &str, &[Stmt])> {
    let [Stmt::ImportFrom(import)] = node.body.as_ref() else {
        return None;
    };
    let [alias] = import.names.as_slice() else {
        return None;
    };
    let [ExceptHandler::ExceptHandler(handler)] = node.handlers.as_slice() else {
        return None;
    };
    let [Stmt::ClassDef(fallback)] = handler.body.as_ref() else {
        return None;
    };
    let module = import.module.as_ref()?.as_str();
    let mut components = module.split('.');
    let package = components.next()?;
    let missing_member = components.next().unwrap_or(alias.name.as_str());
    (!node.is_star
        && !import.is_lazy
        && import.level == 0
        && alias.name.as_str() != "*"
        && node.orelse.is_empty()
        && node.finalbody.is_empty()
        && matches!(handler.type_.as_deref(), Some(Expr::Name(name)) if name.id.as_str() == "ImportError")
        && handler.name.is_none()
        && fallback.name.as_str() == alias.asname.as_ref().unwrap_or(&alias.name).as_str()
        && fallback.arguments.is_none()
        && fallback.decorator_list.is_empty()
        && fallback.type_params.is_none()
        && matches!(fallback.body.as_ref(), [Stmt::Pass(_)]))
    .then_some((package, missing_member, handler.body.as_ref()))
}

/// A single from-import with a named ImportError handler. Resolve the
/// source and decide which body can run after project discovery.
fn guarded_project_import(node: &StmtTry) -> Option<(&Stmt, bool, &[Stmt])> {
    let [statement @ Stmt::ImportFrom(import), tail @ ..] = node.body.as_slice() else {
        return None;
    };
    let [ExceptHandler::ExceptHandler(handler)] = node.handlers.as_slice() else {
        return None;
    };
    if node.is_star
        || !node.finalbody.is_empty()
        || import.is_lazy
        || !matches!(import.names.as_slice(), [alias] if alias.name.as_str() != "*")
        || handler.name.is_some()
        || !matches!(handler.type_.as_deref(), Some(Expr::Name(name)) if name.id.as_str() == "ImportError")
    {
        return None;
    }
    let raises = match tail {
        [] => false,
        [Stmt::Raise(raise)]
            if raise.cause.is_none()
                && matches!(raise.exc.as_deref(), Some(Expr::Call(call))
                    if matches!(call.func.as_ref(), Expr::Name(name) if name.id.as_str() == "ImportError")
                        && matches!(call.arguments.args.as_ref(), [Expr::StringLiteral(_)])
                        && call.arguments.keywords.is_empty()) =>
        {
            true
        }
        _ => return None,
    };
    Some((statement, raises, &handler.body))
}

fn import_error_try(node: &StmtTry) -> Option<(&[Stmt], &[Stmt], &[Stmt])> {
    let [ExceptHandler::ExceptHandler(handler)] = node.handlers.as_slice() else {
        return None;
    };
    (!node.is_star
        && node.finalbody.is_empty()
        && handler.name.is_none()
        && matches!(handler.type_.as_deref(), Some(Expr::Name(name)) if name.id.as_str() == "ImportError"))
    .then_some((&node.body, &handler.body, &node.orelse))
}

fn optional_import_matcher(node: &StmtTry) -> Option<&Expr> {
    let [Stmt::ImportFrom(primary)] = node.body.as_ref() else {
        return None;
    };
    let [ExceptHandler::ExceptHandler(handler)] = node.handlers.as_slice() else {
        return None;
    };
    let [alternative] = handler.body.as_ref() else {
        return None;
    };
    if node.is_star
        || primary.is_lazy
        || primary.level != 0
        || primary.module.as_ref()?.as_str().contains('.')
        || !node.orelse.is_empty()
        || !node.finalbody.is_empty()
        || handler.name.is_some()
        || primary.names.iter().any(|name| name.name.as_str() == "*")
    {
        return None;
    }
    fn binding(alias: &Alias) -> &str {
        alias.asname.as_ref().unwrap_or(&alias.name).as_str()
    }
    let defines_same_name = match alternative {
        Stmt::FunctionDef(function) => {
            matches!(primary.names.as_slice(), [alias] if binding(alias) == function.name.as_str())
        }
        Stmt::ImportFrom(fallback) => {
            !fallback.is_lazy
                && fallback.level == 0
                && !fallback.module.as_ref()?.as_str().contains('.')
                && primary.module != fallback.module
                && primary
                    .names
                    .iter()
                    .map(binding)
                    .eq(fallback.names.iter().map(binding))
        }
        _ => false,
    };
    let matcher = handler.type_.as_deref()?;
    let import_error =
        |matcher: &Expr| matches!(matcher, Expr::Name(name) if name.id.as_str() == "ImportError");
    let module_not_found = |matcher: &Expr| matches!(matcher, Expr::Name(name) if name.id.as_str() == "ModuleNotFoundError");
    (defines_same_name
        && (import_error(matcher)
            || matches!(matcher, Expr::Tuple(tuple)
            if tuple.elts.iter().any(import_error)
                && tuple.elts.iter().all(|item| import_error(item) || module_not_found(item)))))
    .then_some(matcher)
}

fn exception_matcher_is_path(expression: &Expr) -> bool {
    let mut value = expression;
    while let Expr::Attribute(attribute) = value {
        value = &attribute.value;
    }
    matches!(value, Expr::Name(_))
}

struct SimpleExceptionHandler<'a> {
    prefix: &'a [Stmt],
    operation: &'a Stmt,
    matcher: Option<&'a Expr>,
    body: &'a [Stmt],
    guaranteed_success: bool,
}

fn simple_exception_handler(node: &StmtTry, local: bool) -> Option<SimpleExceptionHandler<'_>> {
    let [ExceptHandler::ExceptHandler(handler)] = node.handlers.as_slice() else {
        return None;
    };
    if node.is_star
        || handler.name.is_some()
        || !node.orelse.is_empty()
        || !node.finalbody.is_empty()
    {
        return None;
    }
    let exception = handler.type_.as_deref();
    if let Some(exception) = exception
        && !exception_matcher_is_path(exception)
        && !matches!(exception, Expr::Tuple(tuple) if !tuple.elts.is_empty()
                    && tuple.elts.iter().all(exception_matcher_is_path))
    {
        return None;
    }
    let (operation, prefix) = node.body.split_last()?;
    if !prefix.iter().all(|statement| {
        matches!(statement, Stmt::Pass(_)) || local && literal_local_store(statement)
    }) {
        return None;
    }
    let value = match operation {
        Stmt::Pass(_) => None,
        Stmt::Return(statement) => statement.value.as_deref(),
        Stmt::Expr(statement) => Some(statement.value.as_ref()),
        Stmt::Assign(statement)
            if local && matches!(statement.targets.as_slice(), [Expr::Name(_)]) =>
        {
            Some(statement.value.as_ref())
        }
        _ => return None,
    };
    struct NamedAssignment(bool);
    impl<'ast> Visitor<'ast> for NamedAssignment {
        fn visit_expr(&mut self, expression: &'ast Expr) {
            if matches!(expression, Expr::Named(_)) {
                self.0 = true;
            } else if !self.0 {
                visitor::walk_expr(self, expression);
            }
        }
    }
    let mut has_assignment = NamedAssignment(false);
    if let Some(value) = value {
        has_assignment.visit_expr(value);
    }
    if has_assignment.0 {
        // Evaluation can fail after this binding has already taken effect.
        return None;
    }
    let guaranteed_success = value.is_none_or(|value| {
        matches!(
            value,
            Expr::NoneLiteral(_)
                | Expr::BooleanLiteral(_)
                | Expr::NumberLiteral(_)
                | Expr::StringLiteral(_)
                | Expr::BytesLiteral(_)
                | Expr::EllipsisLiteral(_)
        )
    });
    Some(SimpleExceptionHandler {
        prefix,
        operation,
        matcher: exception,
        body: &handler.body,
        guaranteed_success,
    })
}

fn literal_local_store(statement: &Stmt) -> bool {
    matches!(statement, Stmt::Assign(assign)
        if matches!(assign.targets.as_slice(), [Expr::Name(_)])
            && matches!(assign.value.as_ref(), Expr::NoneLiteral(_) | Expr::BooleanLiteral(_)
                | Expr::NumberLiteral(_) | Expr::StringLiteral(_)))
}

fn try_body_may_raise_import_error(body: &[Stmt]) -> bool {
    body.iter().any(|statement| match statement {
        Stmt::Assign(node) => !matches!(
            node.value.as_ref(),
            Expr::NoneLiteral(_)
                | Expr::BooleanLiteral(_)
                | Expr::NumberLiteral(_)
                | Expr::StringLiteral(_)
                | Expr::BytesLiteral(_)
        ),
        _ => true,
    })
}

fn guarded_stdlib_frame_import(node: &StmtTry) -> Option<&Stmt> {
    let [statement @ Stmt::ImportFrom(import)] = node.body.as_slice() else {
        return None;
    };
    let [ExceptHandler::ExceptHandler(handler)] = node.handlers.as_slice() else {
        return None;
    };
    let [Stmt::ImportFrom(fallback)] = handler.body.as_slice() else {
        return None;
    };
    let (module, provider) = match (
        import.module.as_ref().map(|module| module.as_str()),
        import.names.as_slice(),
    ) {
        (Some("inspect"), [alias]) if alias.name.as_str() == "currentframe" => {
            ("inspect", "currentframe")
        }
        (Some("sys"), [alias]) if alias.name.as_str() == "_getframe" => ("sys", "_getframe"),
        _ => return None,
    };
    let alias = &import.names[0];
    let local = alias.asname.as_ref().unwrap_or(&alias.name).as_str();
    let [fallback_alias] = fallback.names.as_slice() else {
        return None;
    };
    (module == import.module.as_ref()?.as_str()
        && provider == alias.name.as_str()
        && import.level == 0
        && !import.is_lazy
        && fallback.module.as_ref().is_some_and(|module| module.as_str() == "types")
        && fallback.level == 0
        && !fallback.is_lazy
        && fallback_alias.name.as_str() == "SimpleNamespace"
        && fallback_alias.asname.as_ref().unwrap_or(&fallback_alias.name).as_str() == local
        && !node.is_star
        && node.orelse.is_empty()
        && node.finalbody.is_empty()
        && handler.name.is_none()
        && matches!(handler.type_.as_deref(), Some(Expr::Name(name)) if name.id.as_str() == "ImportError"))
    .then_some(statement)
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Expression {
    pub at: Location,
    pub kind: ExpressionKind,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct SequenceElement {
    pub value: Expression,
    pub spread_at: Option<Location>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct DictionaryElement {
    pub key: Option<Expression>,
    pub value: Expression,
}

impl DictionaryElement {
    pub fn expressions(&self) -> impl Iterator<Item = &Expression> {
        self.key.iter().chain(std::iter::once(&self.value))
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct SliceBounds {
    pub start: Option<Expression>,
    pub stop: Option<Expression>,
    pub step: Option<Expression>,
}

impl SliceBounds {
    pub fn parts(&self) -> [Option<&Expression>; 3] {
        [self.start.as_ref(), self.stop.as_ref(), self.step.as_ref()]
    }

    pub fn expressions(&self) -> impl Iterator<Item = &Expression> {
        self.parts().into_iter().flatten()
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub enum StringConversion {
    Str,
    Repr,
}

#[derive(Debug, Serialize, Deserialize)]
pub enum Comparison {
    Equal,
    NotEqual,
    Is,
    IsNot,
    Less,
    LessOrEqual,
    Greater,
    GreaterOrEqual,
}

impl Comparison {
    fn from_ast(operator: CmpOp) -> Option<Self> {
        Some(match operator {
            CmpOp::Eq => Self::Equal,
            CmpOp::NotEq => Self::NotEqual,
            CmpOp::Is => Self::Is,
            CmpOp::IsNot => Self::IsNot,
            CmpOp::Lt => Self::Less,
            CmpOp::LtE => Self::LessOrEqual,
            CmpOp::Gt => Self::Greater,
            CmpOp::GtE => Self::GreaterOrEqual,
            CmpOp::In | CmpOp::NotIn => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub enum AugmentedOperator {
    Add,
    Subtract,
    BitwiseOr,
}

impl AugmentedOperator {
    fn from_ast(operator: Operator) -> Option<Self> {
        Some(match operator {
            Operator::Add => Self::Add,
            Operator::Sub => Self::Subtract,
            Operator::BitOr => Self::BitwiseOr,
            _ => return None,
        })
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub enum ExpressionKind {
    Name(String),
    NamedAssignment {
        name: Name,
        value: Box<Expression>,
    },
    IterationVariable(Location),
    Member(Box<Expression>, String),
    Call {
        function: Box<Expression>,
        arguments: Vec<Expression>,
        keywords: Vec<(String, Expression)>,
    },
    SingleArgumentExpansion {
        function: Box<Expression>,
        arguments: Vec<Expression>,
        keywords: Vec<(String, Expression)>,
    },
    ForwardingCall {
        function: Box<Expression>,
        positional: Box<Expression>,
        keywords: Box<Expression>,
    },
    KeywordMappingCall {
        function: Box<Expression>,
        arguments: Vec<Expression>,
        mapping: Box<Expression>,
    },
    RepeatedKeywordCall {
        function: Box<Expression>,
        arguments: Vec<Expression>,
    },
    Text(String),
    FormattedString(Vec<Expression>),
    StringConversion {
        value: Box<Expression>,
        conversion: StringConversion,
    },
    StaticStringFormat {
        value: Box<Expression>,
        specification: String,
    },
    IntegerHexFormat {
        value: Box<Expression>,
        width: usize,
    },
    Bool(bool),
    None,
    Scalar(Option<i64>),
    ConstantLambda,
    NullaryConstantLambda,
    IdentityLambda,
    SecondArgumentIdentityLambda,
    VariadicIdentityFactoryLambda,
    IdentityDefaultLambda(Box<Expression>),
    IdentityDecoratorLambda,
    DeferredLambda(Box<Expression>),
    DeferredBoolLambda,
    DeferredCallbackLambda,
    EmptyListComprehension,
    Sequence {
        items: Vec<Expression>,
        list: bool,
    },
    Dictionary(Vec<Expression>),
    ExpandedDictionary(Vec<DictionaryElement>),
    Comprehension {
        form: ComprehensionForm,
        iterators: Vec<ComprehensionIterator>,
        elements: Vec<Expression>,
    },
    Subscript {
        value: Box<Expression>,
        index: Box<Expression>,
    },
    SliceRead {
        receiver: Box<Expression>,
        bounds: Box<SliceBounds>,
    },
    Conditional {
        test: Box<Expression>,
        body: Box<Expression>,
        otherwise: Box<Expression>,
    },
    Membership {
        element: Box<Expression>,
        container: Box<Expression>,
        contains: bool,
    },
    Compare {
        left: Box<Expression>,
        right: Box<Expression>,
        equal: bool,
        identity: bool,
    },
    OrderingComparison {
        operator: Comparison,
        left: Box<Expression>,
        right: Box<Expression>,
    },
    ComparisonChain {
        first: Box<Expression>,
        rest: Vec<(Comparison, Expression)>,
    },
    Boolean {
        and: bool,
        values: Vec<Expression>,
    },
    Not(Box<Expression>),
    Await(Box<Expression>),
    Addition(Vec<Expression>),
    AugmentedAssignment {
        operator: AugmentedOperator,
        left: Box<Expression>,
        right: Box<Expression>,
    },
    Divide(Vec<Expression>),
    RegistryProduct(Vec<Expression>),
    BitwiseUnion(Vec<Expression>),
    PercentFormat(Vec<Expression>),
    SuffixSlice(Vec<Expression>),
    PrefixSlice(Vec<Expression>),
    Operands(Vec<Expression>),
    RegistryDeferredLambda,
    LiteralTextSet(Vec<String>),
    SetLiteral(Vec<Expression>),
    ExpandedSequence(Vec<SequenceElement>),
    OpaquePublicExportUpdate(Vec<Expression>),
    TryOutcome,
    ExceptionMatcher(Box<Expression>),
}

/// Parse the non-executable subset of a quoted type annotation.
pub fn quoted_annotation(source: &str, at: Location) -> Option<Expression> {
    fn lower(node: &Expr, at: Location, depth: usize) -> Option<Expression> {
        if depth >= MAX_NESTING {
            return None;
        }
        let next = |node: &Expr| lower(node, at, depth + 1);
        let kind = match node {
            Expr::Name(node) => ExpressionKind::Name(node.id.to_string()),
            Expr::Attribute(node) => {
                ExpressionKind::Member(Box::new(next(&node.value)?), node.attr.to_string())
            }
            Expr::Subscript(node) => ExpressionKind::Subscript {
                value: Box::new(next(&node.value)?),
                index: Box::new(next(&node.slice)?),
            },
            Expr::BinOp(node) if node.op == Operator::BitOr => {
                ExpressionKind::Operands(vec![next(&node.left)?, next(&node.right)?])
            }
            Expr::Tuple(node) => {
                // Keep the positions of opaque operands so the analyzer can
                // skip metadata without dropping a recognized type argument.
                ExpressionKind::Operands(
                    node.elts
                        .iter()
                        .map(|item| {
                            next(item).unwrap_or_else(|| Expression {
                                at,
                                kind: ExpressionKind::Operands(Vec::new()),
                            })
                        })
                        .collect(),
                )
            }
            Expr::List(node) => {
                ExpressionKind::Operands(node.elts.iter().map(next).collect::<Option<_>>()?)
            }
            Expr::StringLiteral(node) => ExpressionKind::Text(node.value.to_str().into()),
            Expr::NoneLiteral(_) => ExpressionKind::None,
            Expr::EllipsisLiteral(_) => ExpressionKind::Scalar(None),
            _ => return None,
        };
        Some(Expression { at, kind })
    }

    if source.len() > 4096 {
        return None;
    }
    let options = crate::ParseOptions::from(crate::Mode::Expression)
        .with_target_version(ruff_python_ast::PythonVersion::PY311);
    let parsed = crate::parse_unchecked(source.trim(), options);
    if !parsed.errors().is_empty() || !parsed.unsupported_syntax_errors().is_empty() {
        return None;
    }
    let Mod::Expression(expression) = parsed.syntax() else {
        return None;
    };
    lower(&expression.body, at, 0)
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub enum ComprehensionForm {
    Generator,
    List,
    Set,
    Dictionary,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ComprehensionIterator {
    pub target: Location,
    pub unpacked_targets: Vec<Location>,
    pub iterable: Expression,
    pub filters: Vec<Expression>,
}

/// Extract Rust-owned facts and comment locations from the same parsed snapshot.
pub fn extract(source: &str) -> Result<ModuleFacts, FrontendError> {
    extract_module(source, false, PythonVersion::PY311, false)
}

/// Preserve a top-level project wildcard for finite source resolution.
pub fn extract_with_project_wildcards(source: &str) -> Result<ModuleFacts, FrontendError> {
    extract_phase03_for_version(source, PythonVersion::PY313)
}

/// Extract Phase 0.3 facts using a specified source grammar for conformance.
pub fn extract_phase03_for_version(
    source: &str,
    target: PythonVersion,
) -> Result<ModuleFacts, FrontendError> {
    extract_module(source, true, target, false)
}

/// Extract Phase 0.3 facts from a .pyi file, preserving declaration locations.
pub fn extract_stub(source: &str) -> Result<ModuleFacts, FrontendError> {
    extract_module(source, true, PythonVersion::PY313, true)
}

fn extract_module(
    source: &str,
    project_wildcards: bool,
    target: PythonVersion,
    stub: bool,
) -> Result<ModuleFacts, FrontendError> {
    let (parsed, lines) = parse_source_for_version(source, target)?;
    let Mod::Module(syntax) = parsed.syntax() else {
        unreachable!("module mode always produces a module AST");
    };
    let mut inline_ignores = Vec::new();
    let mut noqa_lines = BTreeMap::new();
    let mut block_start = None;
    for token in parsed
        .tokens()
        .iter()
        .filter(|token| token.kind() == TokenKind::Comment)
    {
        let range = token.range();
        let comment = &source[usize::from(range.start())..usize::from(range.end())];
        let line = lines.locate(range.start()).line;
        let marker = comment.trim_start_matches('#').trim().to_ascii_lowercase();
        if project_wildcards && let Some(suppresses) = noqa_import_code(&marker) {
            noqa_lines.insert(line, suppresses);
        }
        let directive = marker.strip_prefix("skylos:").map(str::trim);
        match directive {
            Some("ignore-start") => {
                block_start.get_or_insert(line);
            }
            Some("ignore-end") => {
                let start = block_start.take().unwrap_or(line);
                append_block(&mut inline_ignores, start, line)?;
            }
            _ => {
                if let Some(rules) = ignore_rules(&marker) {
                    let before_comment = source[..usize::from(range.start())]
                        .rsplit('\n')
                        .next()
                        .unwrap_or("");
                    if before_comment.trim_start().starts_with('@') {
                        inline_ignores.push(InlineIgnore {
                            line: line + 1,
                            rules: rules.clone(),
                        });
                    }
                    inline_ignores.push(InlineIgnore { line, rules });
                }
            }
        }
    }
    if let Some(start) = block_start {
        append_block(&mut inline_ignores, start, lines.locate(source.len()).line)?;
    }
    let empty = syntax.body.is_empty()
        || (syntax.body.len() == 1
            && matches!(&syntax.body[0], Stmt::Expr(node) if node.value.is_string_literal_expr()));
    let named_condition = Cell::new(None);
    let named_export_edit = RefCell::new(None);
    let body = Lowering(
        &lines,
        SyntaxScope::Module,
        BTreeMap::new(),
        &named_condition,
        project_wildcards,
        None,
        None,
        &named_export_edit,
    )
    .suite(&syntax.body, 0, false)?;
    let mut noqa = NoqaImportAliases {
        lines: &lines,
        codes: &noqa_lines,
        aliases: BTreeSet::new(),
    };
    if noqa_lines.values().any(|&suppresses| suppresses) {
        noqa.visit_body(&syntax.body);
    }
    let mut table_references = LazyTableReferences::default();
    if project_wildcards {
        table_references.visit_body(&syntax.body);
    }
    let mut registry_syntax = RegistrySyntaxVisitor(&lines, RegistrySyntax::default());
    if project_wildcards {
        registry_syntax.visit_body(&syntax.body);
        registry_syntax
            .1
            .format_fragments
            .sort_unstable_by_key(|entry| entry.0);
    }
    Ok(ModuleFacts {
        body,
        stub_declarations: if stub {
            stubs::declarations(&syntax.body, &lines)
        } else {
            BTreeSet::new()
        },
        explicit_lazy_table_access: table_references.0,
        first_named_condition: named_condition.get(),
        named_export_edit: named_export_edit.into_inner(),
        unreachable_tails: if project_wildcards {
            unreachable::extract(&syntax.body, &lines, parsed.tokens())
        } else {
            Vec::new()
        },
        empty,
        inline_ignores,
        noqa_f401_imports: noqa.aliases,
        registry_syntax: Box::new(registry_syntax.1),
        postponed_annotations: syntax.body.iter().any(|statement|
            matches!(statement, Stmt::ImportFrom(node)
                if node.level == 0 && node.module.as_ref().is_some_and(|name| name.as_str() == "__future__")
                    && node.names.iter().any(|alias| alias.name.as_str() == "annotations"))
        ),
    })
}

struct RegistrySyntaxVisitor<'a>(&'a Lines, RegistrySyntax);

struct AnnotationScopeSyntax<'a> {
    lines: &'a Lines,
    depth: usize,
    error: Option<FrontendError>,
}

impl Visitor<'_> for AnnotationScopeSyntax<'_> {
    fn visit_expr(&mut self, expression: &Expr) {
        if self.error.is_some() {
            return;
        }
        if self.depth >= MAX_NESTING {
            self.error = Some(self.lines.error(
                "analysis_limit",
                expression,
                "annotation scope nesting limit exceeded",
            ));
            return;
        }
        let prohibited = match expression {
            Expr::Named(_) => Some("named expression"),
            Expr::Yield(_) | Expr::YieldFrom(_) => Some("yield expression"),
            Expr::Await(_) => Some("await expression"),
            _ => None,
        };
        if let Some(prohibited) = prohibited {
            self.error = Some(self.lines.error(
                "parse_error",
                expression,
                &format!("{prohibited} cannot be used within an annotation scope"),
            ));
            return;
        }
        self.depth += 1;
        if let Expr::Lambda(lambda) = expression {
            // Lambda defaults are evaluated here, while the body has its own scope.
            if let Some(parameters) = &lambda.parameters {
                for parameter in parameters.iter_non_variadic_params() {
                    if let Some(default) = &parameter.default {
                        self.visit_expr(default);
                    }
                }
            }
        } else {
            visitor::walk_expr(self, expression);
        }
        self.depth -= 1;
    }
}

impl<'ast> Visitor<'ast> for RegistrySyntaxVisitor<'_> {
    fn visit_stmt(&mut self, statement: &'ast Stmt) {
        if let Stmt::ImportFrom(node) = statement
            && node.level == 0
            && node
                .module
                .as_ref()
                .is_some_and(|name| name.as_str() == "builtins")
            && node
                .names
                .iter()
                .any(|alias| matches!(alias.name.as_str(), "getattr" | "globals"))
        {
            self.1.source_dispatch = true;
        }
        if let Stmt::AnnAssign(node) = statement
            && matches!(node.value.as_deref(), Some(Expr::Dict(_)))
            && builtin_table_annotation(&node.annotation, 0)
        {
            let at = self.0.locate(node.annotation.start());
            self.1
                .literal_table_annotations
                .insert([at.line, at.column]);
        }
        visitor::walk_stmt(self, statement);
    }

    fn visit_expr(&mut self, expression: &'ast Expr) {
        let position = || {
            let at = self.0.locate(expression.start());
            [at.line, at.column]
        };
        match expression {
            Expr::BytesLiteral(literal) if usize::from(expression.range().len()) <= 8_192 => {
                let value = literal
                    .value
                    .iter()
                    .flat_map(|part| part.value.iter().copied())
                    .collect();
                self.1.bytes.insert((position(), value));
            }
            Expr::Name(name)
                if matches!(
                    name.id.as_str(),
                    "dir" | "getattr" | "globals" | "locals" | "vars"
                ) =>
            {
                self.1.source_dispatch = true;
            }
            Expr::Attribute(attribute)
                if matches!(attribute.attr.as_str(), "getattr" | "__dict__") =>
            {
                self.1.source_dispatch = true;
            }
            Expr::FString(node)
                if node.value.iter().count() == 1
                    && usize::from(expression.range().len()) <= 8_192 =>
            {
                let mut fragments = vec![String::new()];
                for element in node.value.elements() {
                    match element {
                        InterpolatedStringElement::Literal(literal) => {
                            fragments.last_mut().unwrap().push_str(&literal.value);
                        }
                        InterpolatedStringElement::Interpolation(_) => {
                            fragments.push(String::new())
                        }
                    }
                }
                self.1.format_fragments.push((position(), fragments));
            }
            _ => {}
        }
        visitor::walk_expr(self, expression);
    }
}

fn builtin_table_annotation(expression: &Expr, depth: usize) -> bool {
    if depth >= 8 {
        return false;
    }
    match expression {
        Expr::Name(name) => matches!(name.id.as_str(), "dict" | "tuple" | "str" | "int"),
        Expr::Subscript(node) => {
            matches!(node.value.as_ref(), Expr::Name(name) if matches!(name.id.as_str(), "dict" | "tuple"))
                && builtin_table_annotation(&node.slice, depth + 1)
        }
        Expr::Tuple(node) if node.elts.len() <= 8 => node
            .elts
            .iter()
            .all(|item| builtin_table_annotation(item, depth + 1)),
        _ => false,
    }
}

#[derive(Default)]
struct LazyTableReferences(bool);

impl<'ast> Visitor<'ast> for LazyTableReferences {
    fn visit_expr(&mut self, expression: &'ast Expr) {
        match expression {
            Expr::Attribute(node) if node.attr.as_str() == "_LAZY" => self.0 = true,
            Expr::StringLiteral(node) if node.value.to_str() == "_LAZY" => self.0 = true,
            _ if !self.0 => visitor::walk_expr(self, expression),
            _ => {}
        }
    }
}

fn append_block(
    ignores: &mut Vec<InlineIgnore>,
    start: usize,
    end: usize,
) -> Result<(), FrontendError> {
    if end.saturating_sub(start) + ignores.len() > 16_384 {
        return Err(FrontendError {
            kind: "analysis_limit",
            message: "inline ignore block exceeds the supported line budget".into(),
            location: Location {
                line: start,
                column: 1,
            },
        });
    }
    ignores.extend((start..=end).map(|line| InlineIgnore {
        line,
        rules: Vec::new(),
    }));
    Ok(())
}

fn ignore_rules(lower: &str) -> Option<Vec<String>> {
    if lower == "noqa: skylos" || lower.starts_with("pragma: no skylos") {
        return Some(Vec::new());
    }
    let rest = if let Some(rest) = lower.strip_prefix("noqa") {
        rest
    } else {
        lower
            .strip_prefix("skylos:")?
            .trim_start()
            .strip_prefix("ignore")?
    };
    let rest = rest.trim();
    if rest.is_empty() {
        return Some(Vec::new());
    }
    let rules: Vec<_> = rest
        .strip_prefix([':', '['])?
        .split(|c: char| c.is_whitespace() || matches!(c, ',' | ']'))
        .filter(|rule| rule.starts_with("sky-"))
        .map(str::to_ascii_uppercase)
        .collect();
    (!rules.is_empty()).then_some(rules)
}

fn noqa_import_code(lower: &str) -> Option<bool> {
    let codes = lower
        .split('#')
        .find_map(|segment| segment.trim_start().strip_prefix("noqa:"))?;
    let mut has_code = false;
    for word in codes.split(|c: char| !c.is_alphanumeric() && c != '_') {
        if word == "f401" {
            return Some(true);
        }
        if let Some(digits) = word.find(|c: char| c.is_ascii_digit())
            && digits > 0
            && word[..digits].bytes().all(|b| b.is_ascii_alphabetic())
            && word[digits..].bytes().all(|b| b.is_ascii_digit())
        {
            has_code = true;
        }
    }
    has_code.then_some(false)
}

struct NoqaImportAliases<'a> {
    lines: &'a Lines,
    codes: &'a BTreeMap<usize, bool>,
    aliases: BTreeSet<[usize; 2]>,
}

impl<'ast> Visitor<'ast> for NoqaImportAliases<'_> {
    fn visit_stmt(&mut self, statement: &'ast Stmt) {
        let aliases = match statement {
            Stmt::Import(node) => &node.names,
            Stmt::ImportFrom(node) => &node.names,
            _ => return visitor::walk_stmt(self, statement),
        };
        let start = self.lines.locate(statement.start()).line;
        let end = self.lines.locate(statement.end()).line;
        for alias in aliases.iter().filter(|alias| alias.name.as_str() != "*") {
            let line = self.lines.locate(alias.start()).line;
            // The pinned baseline uses the first directive on these three lines.
            if [start, line, end]
                .into_iter()
                .find_map(|line| self.codes.get(&line))
                == Some(&true)
            {
                let identifier = alias.asname.as_ref().unwrap_or(&alias.name);
                let at = self.lines.locate(identifier.start());
                self.aliases.insert([at.line, at.column]);
            }
        }
    }

    fn visit_expr(&mut self, _: &'ast Expr) {}
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum SyntaxScope {
    Module,
    Class,
    Function,
    AsyncFunction,
}

struct Lowering<'a>(
    &'a Lines,
    SyntaxScope,
    BTreeMap<String, Location>,
    &'a Cell<Option<Location>>,
    bool,
    Option<&'a str>,
    Option<&'a FunctionBindings<'a>>,
    &'a RefCell<Option<NamedExportEdit>>,
);

struct FunctionBindings<'a> {
    node: &'a StmtFunctionDef,
    overwrites: OnceCell<BTreeSet<TextSize>>,
}

struct LocalBindings<'a> {
    class: Option<&'a str>,
    first: BTreeMap<String, TextSize>,
    overwrites: BTreeSet<TextSize>,
    nested_body: Option<Option<&'a str>>,
    depth: usize,
}

impl LocalBindings<'_> {
    fn record(&mut self, name: &str, node: &impl Ranged) {
        let at = node.start();
        self.first
            .entry(name_in_class(name, self.class))
            .and_modify(|first| {
                self.overwrites.insert((*first).max(at));
                *first = (*first).min(at);
            })
            .or_insert(at);
    }

    fn record_imports(&mut self, aliases: &[Alias], from: bool) {
        for alias in aliases {
            let name = alias.name.as_str();
            let local = alias.asname.as_ref().map_or_else(
                || {
                    if from {
                        name
                    } else {
                        name.split('.').next().unwrap_or(name)
                    }
                },
                |name| name.as_str(),
            );
            self.record(local, alias);
        }
    }
}

fn literal_public_export_edit(statement: &Stmt) -> Option<&[Expr]> {
    let (value, append) = match statement {
        Stmt::AugAssign(node)
            if node.op == Operator::Add
                && matches!(node.target.as_ref(), Expr::Name(name) if name.id.as_str() == "__all__") =>
        {
            (node.value.as_ref(), false)
        }
        Stmt::Expr(node)
            if let Expr::Call(call) = node.value.as_ref()
                && let Expr::Attribute(attribute) = call.func.as_ref()
                && matches!(attribute.value.as_ref(), Expr::Name(name) if name.id.as_str() == "__all__")
                && matches!(attribute.attr.as_str(), "append" | "extend")
                && call.arguments.keywords.is_empty()
                && let [value] = call.arguments.args.as_ref() =>
        {
            (value, attribute.attr.as_str() == "append")
        }
        _ => return None,
    };
    let values = if append {
        std::slice::from_ref(value)
    } else {
        match value {
            Expr::List(list) => &list.elts,
            Expr::Tuple(tuple) => &tuple.elts,
            _ => return None,
        }
    };
    values
        .iter()
        .all(Expr::is_string_literal_expr)
        .then_some(values)
}

fn inert_export_prefix(statement: &Statement) -> bool {
    match &statement.kind {
        StatementKind::Evaluate(value) => matches!(value.kind, ExpressionKind::Text(_)),
        StatementKind::Assign {
            value: Some(value),
            annotation: None,
            ..
        } => inert_export_value(value),
        StatementKind::Define(definition) => {
            definition.decorators.is_empty()
                && definition.defaults.is_empty()
                && definition.annotations.is_empty()
                && (definition.kind != DefinitionKind::Class
                    || definition.bases.is_empty()
                        && !definition.has_class_keywords()
                        && definition.body.iter().all(inert_export_prefix))
        }
        _ => false,
    }
}

fn inert_export_value(value: &Expression) -> bool {
    match &value.kind {
        ExpressionKind::Text(_)
        | ExpressionKind::Scalar(_)
        | ExpressionKind::Bool(_)
        | ExpressionKind::None => true,
        ExpressionKind::Sequence { items, .. } => items.iter().all(inert_export_value),
        _ => false,
    }
}

impl<'a, 'ast: 'a> Visitor<'ast> for LocalBindings<'a> {
    fn visit_stmt(&mut self, statement: &'ast Stmt) {
        if let Stmt::Nonlocal(node) = statement {
            // A nested setter can initialize a cell before its first local assignment.
            for name in &node.names {
                self.record(name.as_str(), name);
            }
        }
        if self.depth == 0 {
            match statement {
                Stmt::FunctionDef(node) => self.record(node.name.as_str(), &node.name),
                Stmt::ClassDef(node) => self.record(node.name.as_str(), &node.name),
                Stmt::Import(node) => self.record_imports(&node.names, false),
                Stmt::ImportFrom(node) => self.record_imports(&node.names, true),
                _ => {}
            }
        }
        let nested = match statement {
            Stmt::FunctionDef(_) => Some(self.class),
            Stmt::ClassDef(node) => {
                let class = node.name.as_str().trim_start_matches('_');
                Some((!class.is_empty()).then_some(class))
            }
            _ => None,
        };
        let previous = std::mem::replace(&mut self.nested_body, nested);
        visitor::walk_stmt(self, statement);
        self.nested_body = previous;
    }

    fn visit_body(&mut self, statements: &'ast [Stmt]) {
        let depth = self.depth;
        let class = self.class;
        if let Some(body_class) = self.nested_body {
            self.class = body_class;
            self.depth += 1;
        }
        visitor::walk_body(self, statements);
        self.depth = depth;
        self.class = class;
    }

    fn visit_expr(&mut self, expression: &'ast Expr) {
        if self.depth == 0
            && let Expr::Name(name) = expression
        {
            match name.ctx {
                ExprContext::Store => self.record(name.id.as_str(), name),
                ExprContext::Del => {
                    self.overwrites.insert(name.start());
                }
                _ => {}
            }
        }
        visitor::walk_expr(self, expression);
    }
}

struct BodyCoverage<'a> {
    source: &'a Lines,
    lines: BTreeSet<usize>,
    visit_suite: bool,
    is_generator: bool,
}

impl BodyCoverage<'_> {
    fn record(&mut self, node: &impl Ranged) {
        self.lines.insert(self.source.locate(node.start()).line);
    }
}

impl<'ast> Visitor<'ast> for BodyCoverage<'_> {
    fn visit_stmt(&mut self, statement: &'ast Stmt) {
        self.record(statement);
        // Nested declarations can execute header expressions in this scope.
        // Their suites belong to a separate scope.
        let visit_suite = !matches!(statement, Stmt::FunctionDef(_) | Stmt::ClassDef(_));
        let previous = std::mem::replace(&mut self.visit_suite, visit_suite);
        visitor::walk_stmt(self, statement);
        self.visit_suite = previous;
    }

    fn visit_body(&mut self, statements: &'ast [Stmt]) {
        if self.visit_suite {
            visitor::walk_body(self, statements);
        }
    }

    fn visit_elif_else_clause(&mut self, clause: &'ast ElifElseClause) {
        if clause.test.is_some() {
            self.record(clause);
        }
        visitor::walk_elif_else_clause(self, clause);
    }

    fn visit_expr(&mut self, expression: &'ast Expr) {
        self.record(expression);
        if matches!(expression, Expr::Yield(_) | Expr::YieldFrom(_)) {
            self.is_generator = true;
        }
        if let Expr::Attribute(attribute) = expression {
            self.record(&attribute.attr);
        }
        visitor::walk_expr(self, expression);
    }
}

impl Lowering<'_> {
    fn function_has_local_store(body: &[Stmt], name: &str) -> bool {
        let mut bindings = LocalBindings {
            class: None,
            first: BTreeMap::new(),
            overwrites: BTreeSet::new(),
            nested_body: None,
            depth: 0,
        };
        bindings.visit_body(body);
        bindings.first.contains_key(name)
    }

    fn finally_initializes_fresh_locals(&self, node: &StmtTry) -> bool {
        if !node
            .body
            .iter()
            .all(|statement| matches!(statement, Stmt::Pass(_)) || literal_local_store(statement))
        {
            return false;
        }
        self.local_overwrites()
            .is_some_and(|overwrites| overwrites.range(node.start()..node.end()).next().is_none())
    }

    fn local_overwrites(&self) -> Option<&BTreeSet<TextSize>> {
        let function = self.6?;
        Some(function.overwrites.get_or_init(|| {
            let mut bindings = LocalBindings {
                class: self.5,
                first: BTreeMap::new(),
                overwrites: BTreeSet::new(),
                nested_body: None,
                depth: 0,
            };
            for parameter in function.node.parameters.iter() {
                let name = parameter.name();
                bindings.record(name.as_str(), name);
            }
            bindings.visit_body(&function.node.body);
            bindings.overwrites
        }))
    }

    fn repeated_keyword_arguments(call: &ruff_python_ast::ExprCall) -> Option<Vec<&Expr>> {
        let (expansion, explicit) = call.arguments.keywords.split_last()?;
        if expansion.arg.is_some() || explicit.is_empty() {
            return None;
        }
        let names: BTreeSet<_> = explicit
            .iter()
            .map(|keyword| keyword.arg.as_ref().map(|name| name.as_str()))
            .collect::<Option<_>>()?;
        if names.len() != explicit.len() {
            return None;
        }
        let Expr::Dict(mapping) = &expansion.value else {
            return None;
        };
        let mut keys = BTreeSet::new();
        let mut repeated = false;
        for item in &mapping.items {
            let Some(Expr::StringLiteral(key)) = item.key.as_ref() else {
                return None;
            };
            let name = key.value.to_str();
            if !keys.insert(name) {
                return None;
            }
            repeated |= names.contains(name);
        }
        repeated.then(|| {
            call.arguments
                .args
                .iter()
                .chain(explicit.iter().map(|keyword| &keyword.value))
                .chain(mapping.items.iter().map(|item| &item.value))
                .collect()
        })
    }

    fn check(&self, node: &impl Ranged, depth: usize) -> Result<(), FrontendError> {
        if depth >= MAX_NESTING {
            return Err(self
                .0
                .error("analysis_limit", node, "Python fact nesting exceeded"));
        }
        Ok(())
    }

    fn binding_name(&self, text: &str, node: &impl Ranged) -> Result<Name, FrontendError> {
        if text == "__debug__" {
            return Err(self
                .0
                .error("parse_error", node, "cannot assign to __debug__"));
        }
        Ok(Name {
            text: text.into(),
            at: self.0.locate(node.start()),
        })
    }

    fn target(&self, target: &Expr) -> Result<Name, FrontendError> {
        match target {
            Expr::Name(name) => self.binding_name(name.id.as_str(), name),
            _ => Err(self
                .0
                .unsupported(target, "assignment target must be a simple name")),
        }
    }

    fn attribute_name(&self, name: &str) -> String {
        // Syntactic attribute names use the enclosing class, even when the
        // receiver is unrelated to that class. Literal strings stay unchanged.
        name_in_class(name, self.5)
    }

    fn write_target(
        &self,
        target: &Expr,
        value: Option<Expression>,
        depth: usize,
    ) -> Result<StatementKind, FrontendError> {
        match target {
            Expr::Attribute(node) => Ok(StatementKind::WriteAttribute {
                receiver: self.expression(&node.value, depth)?,
                member: self.attribute_name(node.attr.as_str()),
                value,
            }),
            Expr::Subscript(node) => {
                if self.4
                    && matches!(node.value.as_ref(), Expr::Name(name) if name.id.as_str() == "__all__")
                    && matches!(node.slice.as_ref(), Expr::Slice(_))
                {
                    return Ok(StatementKind::WriteDictionaryEntry {
                        mapping: self.expression(&node.value, depth)?,
                        key: Expression {
                            at: self.0.locate(node.slice.start()),
                            kind: ExpressionKind::Scalar(None),
                        },
                        value,
                    });
                }
                if depth == 1
                    && backend_list_name(&node.value)
                    && let Some(index) = signed_integer(&node.slice)
                {
                    return Ok(StatementKind::EditDjangoBackendList {
                        receiver: self.expression(&node.value, depth)?,
                        edit: DjangoBackendListEdit::Item { index, value },
                    });
                }
                let Expr::StringLiteral(module) = node.slice.as_ref() else {
                    if matches!(node.value.as_ref(), Expr::Attribute(member) if member.attr.as_str() == "conf")
                    {
                        return Ok(StatementKind::WriteCeleryConfigEntry {
                            mapping: self.expression(&node.value, depth)?,
                            key: self.expression(&node.slice, depth)?,
                            value,
                        });
                    }
                    if self.4 {
                        return Ok(StatementKind::WriteDictionaryEntry {
                            mapping: self.expression(&node.value, depth)?,
                            key: self.expression(&node.slice, depth)?,
                            value,
                        });
                    }
                    return Err(self.0.unsupported(target, "mutation key must be literal"));
                };
                Ok(StatementKind::WriteModuleEntry {
                    mapping: self.expression(&node.value, depth)?,
                    module: module.value.to_str().into(),
                    value,
                })
            }
            _ => Err(self
                .0
                .unsupported(target, "assignment target must be a simple name")),
        }
    }

    fn conditional_statements(
        &self,
        start: Location,
        test: &Expr,
        body: Vec<Statement>,
        otherwise: Vec<Statement>,
        depth: usize,
    ) -> Result<Vec<Statement>, FrontendError> {
        if self.4 {
            let (prefix, tail) = if let Expr::BoolOp(condition) = test
                && condition.op == BoolOp::And
                && otherwise.is_empty()
                && let [leading @ .., tail] = condition.values.as_slice()
                && !leading.is_empty()
            {
                (leading, tail)
            } else {
                (&[][..], test)
            };
            if let Expr::Compare(comparison) = tail
                && let [op @ (CmpOp::Is | CmpOp::IsNot)] = comparison.ops.as_ref()
                && let Expr::Named(named) = comparison.left.as_ref()
                && let [right @ Expr::NoneLiteral(_)] = comparison.comparators.as_ref()
            {
                let mut statements = Vec::new();
                let left = self.definition_header_assignment(named, &mut statements, depth)?;
                let at = left.at;
                statements.push(Statement {
                    at,
                    kind: StatementKind::If {
                        test: Expression {
                            at,
                            kind: ExpressionKind::Compare {
                                left: Box::new(left),
                                right: Box::new(self.expression(right, depth)?),
                                equal: *op == CmpOp::Is,
                                identity: true,
                            },
                        },
                        body,
                        otherwise,
                    },
                });
                if prefix.is_empty() {
                    return Ok(statements);
                }
                // The assignment must not execute if a preceding operand is false.
                return Ok(vec![Statement {
                    at: start,
                    kind: StatementKind::If {
                        test: Expression {
                            at: start,
                            kind: ExpressionKind::Boolean {
                                and: true,
                                values: self.expressions(prefix, depth)?,
                            },
                        },
                        body: statements,
                        otherwise: Vec::new(),
                    },
                }]);
            }
        }
        let (at, prefix, test) = if let Expr::Named(named) = test {
            let name = self.target(&named.target)?;
            let prefix_at = self.0.locate(named.start());
            if self.3.get().is_none_or(|previous| {
                (prefix_at.line, prefix_at.column) < (previous.line, previous.column)
            }) {
                self.3.set(Some(prefix_at));
            }
            let at = self.0.locate(named.end());
            let test = Expression {
                at,
                kind: ExpressionKind::Name(name.text.clone()),
            };
            let prefix = Statement {
                at: prefix_at,
                kind: StatementKind::Assign {
                    names: vec![name],
                    value: Some(self.expression(&named.value, depth)?),
                    annotation: None,
                },
            };
            (at, Some(prefix), test)
        } else {
            (start, None, self.expression(test, depth)?)
        };
        Ok(prefix
            .into_iter()
            .chain([Statement {
                at,
                kind: StatementKind::If {
                    test,
                    body,
                    otherwise,
                },
            }])
            .collect())
    }

    fn expressions(
        &self,
        expressions: &[Expr],
        depth: usize,
    ) -> Result<Vec<Expression>, FrontendError> {
        expressions
            .iter()
            .map(|expr| self.expression(expr, depth))
            .collect()
    }

    fn sequence(
        &self,
        items: &[Expr],
        list: bool,
        depth: usize,
    ) -> Result<ExpressionKind, FrontendError> {
        if self.4 && items.iter().any(|item| matches!(item, Expr::Starred(_))) {
            let items = items
                .iter()
                .map(|item| {
                    let (value, spread_at) = match item {
                        Expr::Starred(starred) => {
                            (starred.value.as_ref(), Some(self.0.locate(starred.start())))
                        }
                        _ => (item, None),
                    };
                    Ok(SequenceElement {
                        value: self.expression(value, depth)?,
                        spread_at,
                    })
                })
                .collect::<Result<_, FrontendError>>()?;
            Ok(ExpressionKind::ExpandedSequence(items))
        } else {
            Ok(ExpressionKind::Sequence {
                items: self.expressions(items, depth)?,
                list,
            })
        }
    }

    fn definition_decorators(
        &self,
        decorators: &[ruff_python_ast::Decorator],
        simple_header: bool,
        output: &mut Vec<Statement>,
        depth: usize,
    ) -> Result<Vec<Expression>, FrontendError> {
        if self.4
            && matches!(self.1, SyntaxScope::Function | SyntaxScope::AsyncFunction)
            && simple_header
            && let [decorator] = decorators
            && let Expr::BoolOp(test) = &decorator.expression
            && test.op == BoolOp::And
            && let [Expr::Named(assignment), right @ Expr::Name(_)] = test.values.as_slice()
        {
            let guard = self.definition_header_assignment(assignment, output, depth)?;
            return Ok(vec![Expression {
                at: self.0.locate(test.start()),
                kind: ExpressionKind::Boolean {
                    and: true,
                    values: vec![guard, self.expression(right, depth)?],
                },
            }]);
        }
        decorators
            .iter()
            .map(|decorator| self.expression(&decorator.expression, depth))
            .collect()
    }

    fn definition_header_assignment(
        &self,
        assignment: &ruff_python_ast::ExprNamed,
        output: &mut Vec<Statement>,
        depth: usize,
    ) -> Result<Expression, FrontendError> {
        let name = self.target(&assignment.target)?;
        let read = Expression {
            at: self.0.locate(assignment.end()),
            kind: ExpressionKind::Name(name.text.clone()),
        };
        output.push(Statement {
            at: self.0.locate(assignment.start()),
            kind: StatementKind::Assign {
                names: vec![name],
                value: Some(self.expression(&assignment.value, depth)?),
                annotation: None,
            },
        });
        Ok(read)
    }

    fn imports(
        &self,
        output: &mut Vec<Statement>,
        names: &[Alias],
        module: &str,
        level: u32,
        from: bool,
    ) -> Result<(), FrontendError> {
        for alias in names {
            let name = alias.name.as_str();
            if name == "*" {
                if from
                    && level == 0
                    && (self.4 || module != "builtins")
                    && let Some(members) = provider_wildcard_members(module)
                {
                    let at = self.0.locate(alias.start());
                    let imports = members
                        .split_ascii_whitespace()
                        .map(|member| Import {
                            local: Name {
                                text: member.into(),
                                at,
                            },
                            level: 0,
                            module: module.into(),
                            member: Some(member.into()),
                            declares_export: false,
                            exposes_top_level: false,
                            wildcard_member: true,
                        })
                        .collect();
                    output.push(Statement {
                        at,
                        kind: StatementKind::ProviderWildcardImport(imports),
                    });
                    continue;
                }
                if self.4 && self.1 == SyntaxScope::Module && from {
                    output.push(Statement {
                        at: self.0.locate(alias.start()),
                        kind: StatementKind::ProjectWildcardImport {
                            module: module.into(),
                            level,
                            optional: false,
                        },
                    });
                    continue;
                }
                return Err(self
                    .0
                    .unsupported(alias, "star imports cannot resolve finite bindings"));
            }
            let identifier = alias.asname.as_ref().unwrap_or(&alias.name);
            let (local_name, exposes_top_level) = if let Some((root, _)) = name.split_once('.')
                && !from
                && alias.asname.is_none()
            {
                (root, true)
            } else {
                (identifier.as_str(), false)
            };
            let local = self.binding_name(local_name, identifier)?;
            output.push(Statement {
                at: self.0.locate(alias.start()),
                kind: StatementKind::Import(Import {
                    local,
                    level,
                    module: if from { module.into() } else { name.into() },
                    member: from.then(|| name.into()),
                    declares_export: alias.asname.as_ref().is_some_and(|alias| {
                        alias.as_str() == name && (from || !name.contains('.'))
                    }),
                    exposes_top_level,
                    wildcard_member: false,
                }),
            });
        }
        Ok(())
    }

    fn fold_public_export_edit(
        &self,
        result: &mut [Statement],
        statement: &Stmt,
        depth: usize,
        already_folded: bool,
    ) -> Result<bool, FrontendError> {
        // Consecutive literal edits of a fresh built-in list have no
        // intervening observer. Keep one binding for every later use.
        let Some(values) = literal_public_export_edit(statement) else {
            return Ok(false);
        };
        let Some((previous, prefix)) = result.split_last_mut() else {
            return Ok(false);
        };
        let StatementKind::Assign {
            names,
            value: Some(value),
            annotation,
        } = &mut previous.kind
        else {
            return Ok(false);
        };
        let builtin_annotation = matches!(annotation,
            Some(Expression { kind: ExpressionKind::Subscript { value, index }, .. })
            if matches!(&value.kind, ExpressionKind::Name(name) if name == "list")
                && matches!(&index.kind, ExpressionKind::Name(name) if name == "str"))
            && matches!(
                prefix,
                [] | [Statement {
                    kind: StatementKind::Evaluate(Expression {
                        kind: ExpressionKind::Text(_),
                        ..
                    }),
                    ..
                }]
            );
        if !matches!(names.as_slice(), [name] if name.text == "__all__")
            || (annotation.is_some() && !builtin_annotation)
        {
            return Ok(false);
        }
        let ExpressionKind::Sequence { items, list: true } = &mut value.kind else {
            return Ok(false);
        };
        if !already_folded
            && !items
                .iter()
                .all(|item| matches!(item.kind, ExpressionKind::Text(_)))
        {
            return Ok(false);
        }
        items.extend(
            values
                .iter()
                .map(|value| self.expression(value, depth))
                .collect::<Result<Vec<_>, _>>()?,
        );
        Ok(true)
    }

    fn fold_named_public_export_edit(
        &self,
        result: &mut Vec<Statement>,
        statement: &Stmt,
        depth: usize,
    ) -> Result<bool, FrontendError> {
        let Stmt::Expr(node) = statement else {
            return Ok(false);
        };
        let Expr::Call(call) = node.value.as_ref() else {
            return Ok(false);
        };
        let Expr::Attribute(attribute) = call.func.as_ref() else {
            return Ok(false);
        };
        let [argument @ Expr::Name(name)] = call.arguments.args.as_ref() else {
            return Ok(false);
        };
        if !call.arguments.keywords.is_empty()
            || !matches!(attribute.value.as_ref(), Expr::Name(target) if target.id.as_str() == "__all__")
            || name.id.as_str() == "__all__"
            || self.7.borrow().is_some()
        {
            return Ok(false);
        }
        let [prefix @ .., source, export] = result.as_mut_slice() else {
            return Ok(false);
        };
        let StatementKind::Assign {
            names: source_names,
            value: Some(value),
            annotation: None,
        } = &source.kind
        else {
            return Ok(false);
        };
        if !matches!(source_names.as_slice(), [binding] if binding.text == name.id.as_str()) {
            return Ok(false);
        }
        let names = match (&value.kind, attribute.attr.as_str()) {
            (ExpressionKind::Text(text), "append") => vec![text.clone()],
            (ExpressionKind::Sequence { items, .. }, "extend") => {
                let Some(names) = items
                    .iter()
                    .map(|item| match &item.kind {
                        ExpressionKind::Text(text) => Some(text.clone()),
                        _ => None,
                    })
                    .collect::<Option<Vec<_>>>()
                else {
                    return Ok(false);
                };
                names
            }
            _ => return Ok(false),
        };
        let StatementKind::Assign {
            names: targets,
            value:
                Some(Expression {
                    kind: ExpressionKind::Sequence { items, list: true },
                    ..
                }),
            annotation: None,
        } = &mut export.kind
        else {
            return Ok(false);
        };
        let [target] = targets.as_slice() else {
            return Ok(false);
        };
        if target.text != "__all__"
            || !items
                .iter()
                .all(|item| matches!(item.kind, ExpressionKind::Text(_)))
            // Either assignment could release an earlier value. Its finalizer
            // could change either operand before the edit runs.
            || !prefix.iter().all(inert_export_prefix)
        {
            return Ok(false);
        }
        let read = self.expression(argument, depth)?;
        let at = self.0.locate(statement.start());
        let first_added = items.len();
        items.extend(names.into_iter().map(|name| Expression {
            at: read.at,
            kind: ExpressionKind::Text(name),
        }));
        self.7.replace(Some(NamedExportEdit {
            binding: target.at,
            read: at,
            first_added,
        }));
        result.push(Statement {
            at,
            kind: StatementKind::Evaluate(read),
        });
        Ok(true)
    }

    fn fold_fresh_dictionary_write(
        &self,
        result: &mut Vec<Statement>,
        previous: Option<&Stmt>,
        statement: &Stmt,
        depth: usize,
    ) -> Result<bool, FrontendError> {
        let Some(Stmt::AnnAssign(previous)) = previous else {
            return Ok(false);
        };
        let (Expr::Name(name), Stmt::Assign(write)) = (previous.target.as_ref(), statement) else {
            return Ok(false);
        };
        let [Expr::Subscript(target)] = write.targets.as_slice() else {
            return Ok(false);
        };
        if !matches!(target.value.as_ref(), Expr::Name(receiver) if receiver.id == name.id)
            || !matches!(target.slice.as_ref(), Expr::StringLiteral(_))
            || !matches!(
                write.value.as_ref(),
                Expr::NoneLiteral(_)
                    | Expr::BooleanLiteral(_)
                    | Expr::NumberLiteral(_)
                    | Expr::StringLiteral(_)
            )
            || !self
                .local_overwrites()
                .is_some_and(|writes| !writes.contains(&name.start()))
        {
            return Ok(false);
        }
        let Some(Statement {
            at: assignment,
            kind:
                StatementKind::Assign {
                    value:
                        Some(Expression {
                            kind: ExpressionKind::Dictionary(items),
                            ..
                        }),
                    ..
                },
        }) = result.last_mut()
        else {
            return Ok(false);
        };
        let previous_at = self.0.locate(previous.start());
        if !items.is_empty()
            || (assignment.line, assignment.column) != (previous_at.line, previous_at.column)
        {
            return Ok(false);
        }
        // The adjacent store uses only literals and has the sole reference to
        // a fresh dictionary. Keep the receiver read at the original site.
        items.push(self.expression(&target.slice, depth)?);
        items.push(self.expression(&write.value, depth)?);
        result.push(Statement {
            at: self.0.locate(write.start()),
            kind: StatementKind::Evaluate(self.expression(&target.value, depth)?),
        });
        Ok(true)
    }

    fn lower_optional_import(
        &self,
        node: &StmtTry,
        matcher: &Expr,
        depth: usize,
        in_loop: bool,
    ) -> Result<StatementKind, FrontendError> {
        let [ExceptHandler::ExceptHandler(handler)] = node.handlers.as_slice() else {
            unreachable!("one optional import handler");
        };
        Ok(StatementKind::TryImportError {
            body: self.suite(&node.body, depth, in_loop)?,
            handler: self.suite(&handler.body, depth, in_loop)?,
            otherwise: Vec::new(),
            body_may_raise: true,
            optional_matcher: Some(Box::new(self.expression(matcher, depth)?)),
        })
    }

    fn suite(
        &self,
        statements: &[Stmt],
        depth: usize,
        in_loop: bool,
    ) -> Result<Vec<Statement>, FrontendError> {
        let mut result: Vec<Statement> = Vec::new();
        let mut allows_future_import = depth == 0;
        let mut folded_export_position = None;
        for (index, statement) in statements.iter().enumerate() {
            self.check(statement, depth)?;
            if let Stmt::ImportFrom(node) = statement
                && !node.is_lazy
                && node.level == 0
                && node
                    .module
                    .as_ref()
                    .is_some_and(|module| module.as_str() == "__future__")
            {
                if !allows_future_import {
                    return Err(self.0.error(
                        "parse_error",
                        node,
                        "from __future__ imports must occur at the beginning of the file",
                    ));
                }
                if node
                    .names
                    .iter()
                    .all(|alias| alias.name.as_str() == "annotations" && alias.asname.is_none())
                {
                    continue;
                }
                return Err(self.0.unsupported(node, "unsupported future directive"));
            }
            // Only a leading module docstring can precede future imports.
            allows_future_import &= index == 0
                && matches!(statement, Stmt::Expr(node) if node.value.is_string_literal_expr());

            let next = depth + 1;
            if self.4
                && matches!(self.1, SyntaxScope::Function | SyntaxScope::AsyncFunction)
                && self.fold_fresh_dictionary_write(
                    &mut result,
                    index.checked_sub(1).and_then(|index| statements.get(index)),
                    statement,
                    next,
                )?
            {
                continue;
            }
            if self.4
                && depth == 0
                && self.1 == SyntaxScope::Module
                && let Stmt::Try(node) = statement
                && let Some(import) = guarded_stdlib_frame_import(node)
            {
                // inspect and sys are required Python standard-library
                // providers. Their ImportError fallback is unreachable in the
                // supported interpreter, so retain only the actual provider.
                result.extend(self.suite(std::slice::from_ref(import), next, in_loop)?);
                continue;
            }
            let expression = |expr: &Expr| self.expression(expr, next);
            let folded = folded_export_position == Some(result.len());
            if self.4
                && depth == 0
                && self.1 == SyntaxScope::Module
                && (self.fold_public_export_edit(&mut result, statement, next, folded)?
                    || self.fold_named_public_export_edit(&mut result, statement, next)?)
            {
                folded_export_position = Some(result.len());
                continue;
            }
            let kind = match statement {
                Stmt::Pass(_) => continue,
                Stmt::Global(node)
                    if self.4
                        && matches!(self.1, SyntaxScope::Function | SyntaxScope::AsyncFunction)
                        && self.6.is_some_and(|bindings| {
                            node.names.iter().all(|name| {
                                !Self::function_has_local_store(&bindings.node.body, name.as_str())
                            })
                        }) =>
                {
                    // A read-only global declaration has no runtime effect;
                    // lexical lookup already resolves the name in the module.
                    continue;
                }
                Stmt::Import(node) if !node.is_lazy => {
                    self.imports(&mut result, &node.names, "", 0, false)?;
                    continue;
                }
                Stmt::ImportFrom(node) if !node.is_lazy => {
                    let module = node.module.as_ref().map_or("", |module| module.as_str());
                    self.imports(&mut result, &node.names, module, node.level, true)?;
                    continue;
                }
                Stmt::FunctionDef(node) => {
                    let mut annotations = Vec::new();
                    let mut parameters = Vec::new();
                    let mut parameter_names = BTreeSet::new();
                    for parameter in node.parameters.iter() {
                        let name = parameter.name();
                        if !parameter_names.insert(name.as_str()) {
                            return Err(self.0.error(
                                "parse_error",
                                name,
                                &format!(
                                    "duplicate argument '{}' in function definition",
                                    name.as_str()
                                ),
                            ));
                        }
                        parameters.push(self.binding_name(name.as_str(), name)?);
                        if let Some(annotation) = parameter.annotation() {
                            if node.type_params.is_some() {
                                self.validate_annotation_scope(annotation, next)?;
                            }
                            annotations.push(self.annotation(annotation, next)?);
                        }
                    }
                    let parameter_annotation_count = annotations.len();
                    if let Some(returns) = &node.returns {
                        if node.type_params.is_some() {
                            self.validate_annotation_scope(returns, next)?;
                        }
                        annotations.push(self.annotation(returns, next)?);
                    }
                    let name = self.binding_name(node.name.as_str(), &node.name)?;
                    let is_async = node.is_async;
                    let bindings = FunctionBindings {
                        node,
                        overwrites: OnceCell::new(),
                    };
                    let lowering = Lowering(
                        self.0,
                        if is_async {
                            SyntaxScope::AsyncFunction
                        } else {
                            SyntaxScope::Function
                        },
                        BTreeMap::new(),
                        self.3,
                        self.4,
                        self.5,
                        Some(&bindings),
                        self.7,
                    );
                    let mut global_reads = Vec::new();
                    let body = if !is_async
                        && parameters.is_empty()
                        && node.decorator_list.is_empty()
                        && let [Stmt::Global(declare), Stmt::Assign(assign), tail @ ..] =
                            node.body.as_slice()
                        && let [name] = declare.names.as_slice()
                        && let [Expr::Name(target)] = assign.targets.as_slice()
                        && target.id.as_str() == name.as_str()
                        && (matches!(assign.value.as_ref(), Expr::Name(_))
                            || self.4
                                && name.as_str() == "property"
                                && matches!(assign.value.as_ref(), Expr::Lambda(lambda)
                                    if matches!(lambda.body.as_ref(), Expr::NumberLiteral(_) | Expr::StringLiteral(_) | Expr::NoneLiteral(_))
                                        && lambda.parameters.as_ref().is_none_or(|parameters|
                                            parameters.iter_non_variadic_params().all(|param| param.default.is_none())))
                            || self.4
                                && matches!(
                                    self.1,
                                    SyntaxScope::Function | SyntaxScope::AsyncFunction
                                )
                                && bounded_cell_value(&assign.value)
                            || self.4
                                && matches!(
                                    assign.value.as_ref(),
                                    Expr::BooleanLiteral(_)
                                        | Expr::NoneLiteral(_)
                                        | Expr::NumberLiteral(_)
                                        | Expr::StringLiteral(_)
                                ))
                    {
                        let mut body = vec![Statement {
                            at: self.0.locate(declare.start()),
                            kind: StatementKind::SetGlobalName {
                                name: self.binding_name(name.as_str(), target)?,
                                value: lowering.expression(&assign.value, next + 1)?,
                            },
                        }];
                        body.extend(lowering.suite(tail, next, false)?);
                        body
                    } else if depth == 0
                        && !is_async
                        && let [Stmt::Global(declare), statement] = node.body.as_slice()
                        && let [global] = declare.names.as_slice()
                        && !parameter_names.contains(global.as_str())
                        && let Some(call) = django_settings_global_call(statement, global.as_str())
                    {
                        // This top-level function only reads the declared
                        // name. There are no enclosing function locals.
                        vec![Statement {
                            at: self.0.locate(call.start()),
                            kind: StatementKind::DjangoSettingsGlobalCall(
                                lowering.expression(call, next + 1)?,
                            ),
                        }]
                    } else if self.4
                        && !is_async
                        && parameters.is_empty()
                        && node.decorator_list.is_empty()
                        && matches!(self.1, SyntaxScope::Function | SyntaxScope::AsyncFunction)
                        && let [Stmt::Nonlocal(declare), Stmt::Assign(assign), tail @ ..] =
                            node.body.as_slice()
                        && let [name] = declare.names.as_slice()
                        && let [Expr::Name(target)] = assign.targets.as_slice()
                        && target.id.as_str() == name.as_str()
                        && bounded_cell_value(&assign.value)
                        && (tail.is_empty()
                            || matches!(tail, [Stmt::Return(ret)]
                                if matches!(ret.value.as_deref(), Some(Expr::Name(_)))))
                    {
                        let mut statements = vec![Statement {
                            at: self.0.locate(declare.start()),
                            kind: StatementKind::SetNonlocalName {
                                name: self.binding_name(name.as_str(), target)?,
                                value: lowering.expression(&assign.value, next + 1)?,
                            },
                        }];
                        statements.extend(lowering.suite(tail, next, false)?);
                        statements
                    } else if self.4
                        && !is_async
                        && parameters.is_empty()
                        && node.decorator_list.is_empty()
                        && matches!(self.1, SyntaxScope::Function | SyntaxScope::AsyncFunction)
                        && let [Stmt::Nonlocal(declare), Stmt::AugAssign(assign), tail @ ..] =
                            node.body.as_slice()
                        && let [name] = declare.names.as_slice()
                        && matches!(assign.target.as_ref(), Expr::Name(target)
                            if target.id.as_str() == name.as_str())
                        && assign.op == Operator::Add
                        && matches!(assign.value.as_ref(), Expr::NumberLiteral(_))
                        && (tail.is_empty()
                            || matches!(tail, [Stmt::Return(ret)]
                                if matches!(ret.value.as_deref(), Some(Expr::Name(target))
                                    if target.id.as_str() == name.as_str())))
                    {
                        // An augmented nonlocal read keeps its captured cell
                        // live even when the nested function is never called.
                        let value = Expression {
                            at: self.0.locate(assign.start()),
                            kind: ExpressionKind::Addition(vec![
                                lowering.expression(&assign.target, next + 1)?,
                                lowering.expression(&assign.value, next + 1)?,
                            ]),
                        };
                        let mut statements = vec![Statement {
                            at: self.0.locate(assign.start()),
                            kind: StatementKind::Evaluate(value),
                        }];
                        statements.extend(lowering.suite(tail, next, false)?);
                        statements
                    } else if self.4
                        && let [Stmt::Global(declare), statement @ Stmt::Return(_)] =
                            node.body.as_slice()
                        && declare
                            .names
                            .iter()
                            .all(|name| !parameter_names.contains(name.as_str()))
                    {
                        // A lone return cannot rebind the declared module names
                        // in the supported expression subset.
                        global_reads.extend(declare.names.iter().map(ToString::to_string));
                        lowering.suite(std::slice::from_ref(statement), next, false)?
                    } else {
                        lowering.suite(&node.body, next, false)?
                    };
                    let mut coverage = BodyCoverage {
                        source: self.0,
                        lines: BTreeSet::new(),
                        visit_suite: true,
                        is_generator: false,
                    };
                    coverage.visit_body(&node.body);
                    let defaults: Vec<_> = node
                        .parameters
                        .iter_non_variadic_params()
                        .filter_map(|parameter| parameter.default.as_deref())
                        .collect();
                    let (defaults, default_binding) = if self.4
                        && node.decorator_list.is_empty()
                        && annotations.is_empty()
                        && let [Expr::Named(named)] = defaults.as_slice()
                        && let Expr::Name(target) = named.target.as_ref()
                    {
                        (
                            vec![expression(&named.value)?],
                            Some(self.binding_name(target.id.as_str(), target)?),
                        )
                    } else {
                        (
                            defaults
                                .into_iter()
                                .map(expression)
                                .collect::<Result<_, _>>()?,
                            None,
                        )
                    };
                    let decorators = self.definition_decorators(
                        &node.decorator_list,
                        defaults.is_empty() && annotations.is_empty(),
                        &mut result,
                        next,
                    )?;
                    StatementKind::Define(Definition {
                        name,
                        kind: if is_async {
                            DefinitionKind::Coroutine
                        } else {
                            DefinitionKind::Function
                        },
                        table_keyword: None,
                        typed_dictionary_total: None,
                        metaclass: None,
                        is_generator: coverage.is_generator,
                        body,
                        body_coverage_lines: coverage.lines.into_iter().collect(),
                        global_reads,
                        decorators,
                        parameters,
                        positional_only_parameter_count: node.parameters.posonlyargs.len(),
                        positional_parameter_count: node.parameters.posonlyargs.len()
                            + node.parameters.args.len(),
                        required_positional_parameter_count: node
                            .parameters
                            .posonlyargs
                            .iter()
                            .chain(&node.parameters.args)
                            .filter(|parameter| parameter.default.is_none())
                            .count(),
                        required_keyword_only_parameters: node
                            .parameters
                            .kwonlyargs
                            .iter()
                            .enumerate()
                            .filter_map(|(index, parameter)| {
                                parameter.default.is_none().then_some(index)
                            })
                            .collect(),
                        has_positional_parameter: !(node.parameters.posonlyargs.is_empty()
                            && node.parameters.args.is_empty()),
                        has_variadic_positional_parameter: node.parameters.vararg.is_some(),
                        has_variadic_keyword_parameter: node.parameters.kwarg.is_some(),
                        simple_positional_parameters: (node.parameters.posonlyargs.is_empty()
                            && node.parameters.kwonlyargs.is_empty()
                            && node.parameters.vararg.is_none()
                            && node.parameters.kwarg.is_none()),
                        defaults,
                        default_binding,
                        annotations,
                        parameter_annotation_count,
                        bases: Vec::new(),
                        type_parameters: self.type_parameters(node.type_params.as_deref(), next)?,
                    })
                }
                Stmt::ClassDef(node)
                    if node.arguments.as_ref().is_none_or(|args| {
                        args.keywords.is_empty()
                            || matches!(args.keywords.as_slice(), [keyword]
                            if keyword.arg.as_ref().is_some_and(|name| match name.as_str() {
                                "table" => matches!(keyword.value, Expr::BooleanLiteral(_)),
                                "total" => self.4 && matches!(keyword.value, Expr::BooleanLiteral(_)),
                                "metaclass" => true,
                                _ => false,
                            }))
                    }) =>
                {
                    if node.type_params.is_some()
                        && let Some(arguments) = &node.arguments
                    {
                        for expression in arguments
                            .args
                            .iter()
                            .chain(arguments.keywords.iter().map(|keyword| &keyword.value))
                        {
                            self.validate_annotation_scope(expression, next)?;
                        }
                    }
                    let class = node.name.as_str().trim_start_matches('_');
                    let class_lowering = Lowering(
                        self.0,
                        SyntaxScope::Class,
                        BTreeMap::new(),
                        self.3,
                        self.4,
                        (self.4 && !class.is_empty()).then_some(class),
                        None,
                        self.7,
                    );
                    let (body, global_reads) = if self.4
                        && let [Stmt::Global(declare), Stmt::Assign(assign)] = node.body.as_slice()
                        && let [name] = declare.names.as_slice()
                        && let [Expr::Name(target)] = assign.targets.as_slice()
                        && target.id.as_str() == name.as_str()
                        && !name.as_str().starts_with("__")
                    {
                        (
                            vec![Statement {
                                at: self.0.locate(assign.start()),
                                kind: StatementKind::SetClassGlobal {
                                    name: class_lowering.binding_name(name.as_str(), target)?,
                                    value: class_lowering.expression(&assign.value, next + 1)?,
                                },
                            }],
                            vec![name.to_string()],
                        )
                    } else {
                        (class_lowering.suite(&node.body, next, false)?, Vec::new())
                    };
                    StatementKind::Define(Definition {
                        name: self.binding_name(node.name.as_str(), &node.name)?,
                        kind: DefinitionKind::Class,
                        table_keyword: node.arguments.as_ref().and_then(|args| {
                            if let [keyword] = args.keywords.as_slice()
                                && keyword
                                    .arg
                                    .as_ref()
                                    .is_some_and(|name| name.as_str() == "table")
                                && let Expr::BooleanLiteral(value) = &keyword.value
                            {
                                Some(value.value)
                            } else {
                                None
                            }
                        }),
                        typed_dictionary_total: node.arguments.as_ref().and_then(|args| {
                            let [keyword] = args.keywords.as_slice() else { return None };
                            let Expr::BooleanLiteral(value) = &keyword.value else { return None };
                            keyword.arg.as_ref().is_some_and(|name| name.as_str() == "total")
                                .then_some(value.value)
                        }),
                        metaclass: node
                            .arguments
                            .as_ref()
                            .and_then(|args| args.keywords.first())
                            .filter(|keyword| {
                                keyword
                                    .arg
                                    .as_ref()
                                    .is_some_and(|name| name.as_str() == "metaclass")
                            })
                            .map(|keyword| expression(&keyword.value))
                            .transpose()?,
                        is_generator: false,
                        body,
                        body_coverage_lines: Vec::new(),
                        global_reads,
                        decorators: self.definition_decorators(
                            &node.decorator_list,
                            node.arguments.as_ref().is_none_or(|arguments| {
                                arguments.args.is_empty() && arguments.keywords.is_empty()
                            }),
                            &mut result,
                            next,
                        )?,
                        parameters: Vec::new(),
                        positional_only_parameter_count: 0,
                        positional_parameter_count: 0,
                        required_positional_parameter_count: 0,
                        required_keyword_only_parameters: Vec::new(),
                        has_positional_parameter: false,
                        has_variadic_positional_parameter: false,
                        has_variadic_keyword_parameter: false,
                        simple_positional_parameters: false,
                        defaults: Vec::new(),
                        default_binding: None,
                        annotations: Vec::new(),
                        parameter_annotation_count: 0,
                        bases: node
                            .arguments
                            .as_ref()
                            .map(|args| self.expressions(&args.args, next))
                            .transpose()?
                            .unwrap_or_default(),
                        type_parameters: self.type_parameters(node.type_params.as_deref(), next)?,
                    })
                }
                Stmt::TypeAlias(node) if self.4 => {
                    let Expr::Name(name) = node.name.as_ref() else {
                        return Err(self
                            .0
                            .unsupported(statement, "type alias requires a source name"));
                    };
                    self.validate_annotation_scope(&node.value, next)?;
                    StatementKind::TypeAlias {
                        name: self.binding_name(name.id.as_str(), name)?,
                        type_parameters: self.type_parameters(node.type_params.as_deref(), next)?,
                        value: self.annotation(&node.value, next)?,
                    }
                }
                Stmt::Assign(node) => {
                    if self.4
                        && matches!(self.1, SyntaxScope::Function | SyntaxScope::AsyncFunction)
                        && let [Expr::Name(target)] = node.targets.as_slice()
                        && let Expr::Lambda(lambda) = node.value.as_ref()
                        && let Some(parameters) = &lambda.parameters
                        && parameters.len() == 1
                        && parameters.kwonlyargs.is_empty()
                        && let Some(parameter) = parameters.iter_non_variadic_params().next()
                        && let Some(Expr::Named(assignment)) = parameter.default.as_deref()
                        && let Expr::Name(default_name) = assignment.target.as_ref()
                        && self.attribute_name(target.id.as_str())
                            != self.attribute_name(default_name.id.as_str())
                        && matches!(lambda.body.as_ref(), Expr::Name(name)
                            if self.attribute_name(name.id.as_str())
                                == self.attribute_name(parameter.name().as_str()))
                    {
                        let default =
                            self.definition_header_assignment(assignment, &mut result, next)?;
                        StatementKind::Assign {
                            names: vec![self.target(&node.targets[0])?],
                            value: Some(Expression {
                                at: self.0.locate(lambda.start()),
                                kind: ExpressionKind::IdentityDefaultLambda(Box::new(default)),
                            }),
                            annotation: None,
                        }
                    } else if let [Expr::Subscript(target)] = node.targets.as_slice()
                        && matches!(target.slice.as_ref(), Expr::StringLiteral(key)
                            if key.value.to_str() == "DJANGO_SETTINGS_MODULE")
                    {
                        StatementKind::AssignDjangoSettings {
                            environment: expression(&target.value)?,
                            value: expression(&node.value)?,
                        }
                    } else if let [target] = node.targets.as_slice()
                        && let Some(targets) = match target {
                            Expr::Tuple(tuple) => Some(&tuple.elts),
                            Expr::List(list) => Some(&list.elts),
                            _ => None,
                        }
                    {
                        StatementKind::AssignUnpack {
                            names: targets
                                .iter()
                                .map(|target| self.target(target))
                                .collect::<Result<_, _>>()?,
                            value: expression(&node.value)?,
                        }
                    } else if let [target] = node.targets.as_slice()
                        && matches!(target, Expr::Attribute(_) | Expr::Subscript(_))
                    {
                        self.write_target(target, Some(expression(&node.value)?), next)?
                    } else {
                        StatementKind::Assign {
                            names: node
                                .targets
                                .iter()
                                .map(|target| self.target(target))
                                .collect::<Result<_, _>>()?,
                            value: Some(expression(&node.value)?),
                            annotation: None,
                        }
                    }
                }
                Stmt::AnnAssign(node)
                    if self.4
                        && matches!(self.1, SyntaxScope::Function | SyntaxScope::AsyncFunction)
                        && matches!(node.target.as_ref(), Expr::Attribute(_))
                        && let Some(value) = node.value.as_deref() =>
                {
                    // An attribute annotation inside a function is never evaluated.
                    self.write_target(&node.target, Some(expression(value)?), next)?
                }
                Stmt::AnnAssign(node) => StatementKind::Assign {
                    names: vec![self.target(&node.target)?],
                    value: node.value.as_deref().map(expression).transpose()?,
                    annotation: Some(self.annotation(&node.annotation, next)?),
                },
                Stmt::AugAssign(node) if depth == 0 && backend_list_name(&node.target) => {
                    let edit = match node.op {
                        Operator::Add => DjangoBackendListEdit::Extend(expression(&node.value)?),
                        Operator::Mult => DjangoBackendListEdit::Repeat(
                            signed_integer(&node.value).ok_or_else(|| {
                                self.0.unsupported(
                                    node.value.as_ref(),
                                    "list repetition requires a literal integer",
                                )
                            })?,
                        ),
                        _ => {
                            return Err(self
                                .0
                                .unsupported(statement, "unsupported list assignment"));
                        }
                    };
                    StatementKind::EditDjangoBackendList {
                        receiver: expression(&node.target)?,
                        edit,
                    }
                }
                Stmt::AugAssign(node)
                    if self.4
                        && depth == 0
                        && self.1 == SyntaxScope::Module
                        && node.op == Operator::Add
                        && matches!(node.target.as_ref(), Expr::Name(name) if name.id.as_str() == "__all__") =>
                {
                    StatementKind::Assign {
                        names: vec![self.target(&node.target)?],
                        value: Some(Expression {
                            at: self.0.locate(node.start()),
                            kind: ExpressionKind::OpaquePublicExportUpdate(vec![
                                expression(&node.target)?,
                                expression(&node.value)?,
                            ]),
                        }),
                        annotation: None,
                    }
                }
                Stmt::AugAssign(node)
                    if self.4
                        && node.op == Operator::Add
                        && let Expr::Attribute(target) = node.target.as_ref()
                        && let Some(addend) = signed_integer(&node.value) =>
                {
                    StatementKind::AugmentRegistryAttribute {
                        receiver: expression(&target.value)?,
                        member: self.attribute_name(target.attr.as_str()),
                        addend,
                    }
                }
                Stmt::AugAssign(node)
                    if self.4
                        && matches!(node.target.as_ref(), Expr::Name(_))
                        && let Some(operator) = AugmentedOperator::from_ast(node.op) =>
                {
                    StatementKind::Assign {
                        names: vec![self.target(&node.target)?],
                        value: Some(Expression {
                            at: self.0.locate(node.start()),
                            kind: ExpressionKind::AugmentedAssignment {
                                operator,
                                left: Box::new(expression(&node.target)?),
                                right: Box::new(expression(&node.value)?),
                            },
                        }),
                        annotation: None,
                    }
                }
                Stmt::Delete(node) if node.targets.len() == 1 => match &node.targets[0] {
                    Expr::Name(name) => {
                        StatementKind::DeleteName(self.binding_name(name.id.as_str(), name)?)
                    }
                    target => self.write_target(target, None, next)?,
                },
                Stmt::If(node) => {
                    self.check(node, depth.saturating_add(node.elif_else_clauses.len()))?;
                    let mut otherwise = Vec::new();
                    for clause in node.elif_else_clauses.iter().rev() {
                        let body = self.suite(&clause.body, next, in_loop)?;
                        otherwise = match &clause.test {
                            Some(test) => self.conditional_statements(
                                self.0.locate(clause.start()),
                                test,
                                body,
                                otherwise,
                                next,
                            )?,
                            None => body,
                        };
                    }
                    result.extend(self.conditional_statements(
                        self.0.locate(node.start()),
                        &node.test,
                        self.suite(&node.body, next, in_loop)?,
                        otherwise,
                        next,
                    )?);
                    continue;
                }
                Stmt::For(node)
                    if self.4
                        && self.1 == SyntaxScope::Function
                        && let Some((receiver, directory, prefix, starts_at)) =
                            directory_suffix_yield(node) =>
                {
                    StatementKind::DirectorySuffixYield {
                        target: self.target(&node.target)?,
                        receiver: expression(receiver)?,
                        directory: expression(directory)?,
                        prefix: expression(prefix)?,
                        starts_at,
                    }
                }
                Stmt::For(node)
                    if self.4
                        && matches!(self.1, SyntaxScope::Function | SyntaxScope::AsyncFunction)
                        && let Expr::Name(target) = node.target.as_ref()
                        && let Some((selected, unreachable)) = terminating_literal_loop(node)
                        && self
                            .local_overwrites()
                            .is_some_and(|writes| !writes.contains(&target.start())) =>
                {
                    // Only the loop assignment runs. Validate the dormant
                    // expressions without emitting executable facts for them.
                    for statement in unreachable {
                        if let Stmt::Expr(statement) = statement {
                            self.expression(&statement.value, next + 1)?;
                        }
                    }
                    StatementKind::Assign {
                        names: vec![self.target(&node.target)?],
                        value: Some(expression(selected)?),
                        annotation: None,
                    }
                }
                Stmt::For(node)
                    if self.4
                        && self.1 == SyntaxScope::Module
                        && let Some((target, values, call)) = literal_receiver_loop(node) =>
                {
                    let target = self.binding_name(target.id.as_str(), target)?;
                    let mut locals = self.2.clone();
                    locals.insert(target.text.clone(), target.at);
                    let body = Self(
                        self.0, self.1, locals, self.3, self.4, self.5, self.6, self.7,
                    );
                    StatementKind::LiteralReceiverLoop {
                        target,
                        values: values.iter().map(expression).collect::<Result<_, _>>()?,
                        call: body.expression(call, next)?,
                    }
                }
                Stmt::For(node)
                    if self.4
                        && self.1 == SyntaxScope::Function
                        && let Some((object, module, base, builtins)) =
                            module_subclass_yield(node) =>
                {
                    StatementKind::ModuleSubclassYield {
                        targets: [self.target(&node.target)?, self.target(object)?],
                        module: expression(module)?,
                        base: expression(base)?,
                        builtins: builtins
                            .into_iter()
                            .map(expression)
                            .collect::<Result<_, _>>()?,
                    }
                }
                Stmt::For(node)
                    if self.4
                        && self.1 == SyntaxScope::Function
                        && let Some(filter) = module_subclass_loop(node) =>
                {
                    StatementKind::ModuleSubclassLoop {
                        target: self.target(&node.target)?,
                        module: expression(filter.module)?,
                        class_test: expression(filter.class_test)?,
                        subclass_test: expression(filter.subclass_test)?,
                        base: expression(filter.base)?,
                        result: expression(filter.result)?,
                    }
                }
                Stmt::For(node)
                    if self.4
                        && self.1 == SyntaxScope::Function
                        && !node.is_async
                        && node.orelse.is_empty()
                        && matches!(node.iter.as_ref(), Expr::Attribute(mro)
                            if mro.attr.as_str() == "__mro__"
                                && matches!(mro.value.as_ref(), Expr::Call(call)
                                    if matches!(call.func.as_ref(), Expr::Name(name) if name.id.as_str() == "type")
                                        && call.arguments.args.len() == 1 && call.arguments.keywords.is_empty())) =>
                {
                    StatementKind::RegistryLoop {
                        targets: vec![self.target(&node.target)?],
                        sequence: expression(&node.iter)?,
                        body: self.suite(&node.body, next, true)?,
                    }
                }
                Stmt::For(node)
                    if self.4
                        && self.1 == SyntaxScope::Function
                        && let Some((target, call)) = callback_registry_loop(node) =>
                {
                    let target = self.binding_name(target.id.as_str(), target)?;
                    let mut locals = self.2.clone();
                    locals.insert(target.text.clone(), target.at);
                    let body = Self(
                        self.0, self.1, locals, self.3, self.4, self.5, self.6, self.7,
                    );
                    StatementKind::CallbackRegistryLoop {
                        target,
                        registry: expression(&node.iter)?,
                        call: body.expression(call, next)?,
                    }
                }
                Stmt::For(node)
                    if self.4
                        && matches!(self.1, SyntaxScope::Function | SyntaxScope::AsyncFunction)
                        && let Some((targets, receiver, mapping, setter)) =
                            record_mutation_loop(node) =>
                {
                    StatementKind::DeferredRecordMutationLoop {
                        names: targets
                            .iter()
                            .map(|target| self.target(target))
                            .collect::<Result<_, _>>()?,
                        receiver: expression(receiver)?,
                        mapping: expression(mapping)?,
                        setter: expression(setter)?,
                    }
                }
                Stmt::For(node)
                    if self.4
                        && depth == 0
                        && self.1 == SyntaxScope::Module
                        && let Some(value) = literal_public_all_loop(node) =>
                {
                    StatementKind::Assign {
                        names: vec![self.target(&node.target)?],
                        value: Some(expression(value)?),
                        annotation: None,
                    }
                }
                Stmt::For(node) => {
                    if let Some((last, registration)) = literal_route_loop(node) {
                        StatementKind::LiteralRouteLoop {
                            path: self.target(&node.target)?,
                            last: expression(last)?,
                            registration: expression(registration)?,
                        }
                    } else if self.4 && !node.is_async && node.orelse.is_empty() {
                        let targets = match node.target.as_ref() {
                            Expr::Tuple(targets) if targets.elts.len() > 1 => targets
                                .elts
                                .iter()
                                .map(|target| self.target(target))
                                .collect::<Result<_, _>>()?,
                            target => vec![self.target(target)?],
                        };
                        StatementKind::RegistryLoop {
                            targets,
                            sequence: expression(&node.iter)?,
                            body: self.suite(&node.body, next, true)?,
                        }
                    } else {
                        return Err(self
                            .0
                            .unsupported(node, "statement is outside the compatibility subset"));
                    }
                }
                Stmt::While(node) if self.4 => StatementKind::While {
                    test: expression(&node.test)?,
                    body: self.suite(&node.body, next, true)?,
                    otherwise: self.suite(&node.orelse, next, in_loop)?,
                },
                Stmt::Break(node) if self.4 => {
                    if !in_loop {
                        return Err(self.0.error("parse_error", node, "break outside a loop"));
                    }
                    StatementKind::RegistryBreak
                }
                Stmt::Continue(node) if self.4 => {
                    if !in_loop {
                        return Err(self.0.error("parse_error", node, "continue outside a loop"));
                    }
                    StatementKind::RegistryContinue
                }
                Stmt::With(node) if !node.is_async => StatementKind::With {
                    items: node
                        .items
                        .iter()
                        .map(|item| {
                            Ok((
                                expression(&item.context_expr)?,
                                item.optional_vars
                                    .as_deref()
                                    .map(|target| self.target(target))
                                    .transpose()?,
                            ))
                        })
                        .collect::<Result<_, FrontendError>>()?,
                    body: self.suite(&node.body, next, in_loop)?,
                },
                Stmt::Try(node)
                    if self.4
                        && self.1 == SyntaxScope::Module
                        && let Some(module) = optional_project_wildcard(node) =>
                {
                    StatementKind::ProjectWildcardImport {
                        module: module.into(),
                        level: 1,
                        optional: true,
                    }
                }
                Stmt::Try(node)
                    if self.4
                        && self.1 == SyntaxScope::Module
                        && !node.is_star
                        && node.orelse.is_empty()
                        && node.finalbody.is_empty()
                        && let [Stmt::Expr(run)] = node.body.as_slice()
                        && matches!(run.value.as_ref(), Expr::Call(call)
                            if matches!(call.func.as_ref(), Expr::Attribute(method)
                                if method.attr.as_str() == "run_until_complete"))
                        && let [ExceptHandler::ExceptHandler(handler)] =
                            node.handlers.as_slice()
                        && handler.name.is_none()
                        && matches!(handler.body.as_slice(), [Stmt::Pass(_)])
                        && let Some(handler) = handler.type_.as_deref() =>
                {
                    StatementKind::GuardedEventLoopRun {
                        run: expression(&run.value)?,
                        handler: expression(handler)?,
                    }
                }
                Stmt::Try(node)
                    if self.4
                        && self.1 == SyntaxScope::Module
                        && let Some((package, missing_member, fallback)) =
                            optional_project_class_fallback(node) =>
                {
                    StatementKind::OptionalProjectClassFallback {
                        package: package.into(),
                        missing_member: missing_member.into(),
                        fallback: self.suite(fallback, next, in_loop)?,
                    }
                }
                Stmt::Try(node)
                    if self.4
                        && let Some(matcher) = optional_import_matcher(node) =>
                {
                    self.lower_optional_import(node, matcher, next, in_loop)?
                }
                Stmt::Try(node)
                    if self.4
                        && depth == 0
                        && self.1 == SyntaxScope::Module
                        && let Some((import, raises_import_error, fallback)) =
                            guarded_project_import(node) =>
                {
                    let [import]: [Statement; 1] = self
                        .suite(std::slice::from_ref(import), next, in_loop)?
                        .try_into()
                        .expect("one bounded from-import");
                    StatementKind::GuardedProjectImport {
                        import: Box::new(import),
                        raises_import_error,
                        fallback: self.suite(fallback, next, in_loop)?,
                        otherwise: self.suite(&node.orelse, next, in_loop)?,
                    }
                }
                Stmt::Try(node)
                    if self.4
                        && self.1 == SyntaxScope::Function
                        && self.6.is_some_and(|bindings| {
                            bindings.node.name.as_str() == "__getattr__"
                        })
                        && let Some((names, lookup, key_error, attribute_error)) =
                            guarded_lazy_unpack(node) =>
                {
                    StatementKind::GuardedLazyUnpack {
                        names: names
                            .iter()
                            .map(|name| self.target(name))
                            .collect::<Result<_, _>>()?,
                        value: expression(lookup)?,
                        key_error_at: self.0.locate(key_error.start()),
                        attribute_error_at: self.0.locate(attribute_error.start()),
                    }
                }
                Stmt::Try(node)
                    if self.4
                        && let Some((body, handler, otherwise)) = import_error_try(node) =>
                {
                    StatementKind::TryImportError {
                        body: self.suite(body, next, in_loop)?,
                        handler: self.suite(handler, next, in_loop)?,
                        otherwise: self.suite(otherwise, next, in_loop)?,
                        body_may_raise: try_body_may_raise_import_error(body),
                        optional_matcher: None,
                    }
                }
                Stmt::Try(node)
                    if self.4
                        && matches!(self.1, SyntaxScope::Function | SyntaxScope::AsyncFunction)
                        && !node.is_star
                        && node.handlers.is_empty()
                        && node.orelse.is_empty()
                        && !node.finalbody.is_empty()
                        && self.finally_initializes_fresh_locals(node) =>
                {
                    // Fresh local bindings cannot release an earlier value
                    // and invoke its finalizer before the following suite.
                    result.extend(self.suite(&node.body, next, in_loop)?);
                    result.extend(self.suite(&node.finalbody, next, in_loop)?);
                    continue;
                }
                Stmt::Try(node)
                    if self.4
                        && self.1 == SyntaxScope::Module
                        && depth == 0
                        && let Some(value) = literal_public_all_try_assignment(node) =>
                {
                    StatementKind::Assign {
                        names: vec![self.binding_name("__all__", node)?],
                        value: Some(expression(value)?),
                        annotation: None,
                    }
                }
                Stmt::Try(node)
                    if self.4
                        && self.1 == SyntaxScope::Module
                        && depth == 0
                        && public_all_exception_alias(node) =>
                {
                    // The exception alias temporarily overwrites and then
                    // deletes the export binding. Preserve an opaque boundary
                    // so older literal names cannot widen the public surface.
                    StatementKind::Assign {
                        names: vec![self.binding_name("__all__", node)?],
                        value: Some(Expression {
                            at: self.0.locate(node.start()),
                            kind: ExpressionKind::None,
                        }),
                        annotation: None,
                    }
                }
                Stmt::Try(node)
                    if self.4
                        && let Some(handler) =
                            simple_exception_handler(
                                node,
                                matches!(
                                    self.1,
                                    SyntaxScope::Function | SyntaxScope::AsyncFunction
                                ),
                            )
                        && handler.prefix.iter().all(|statement| {
                            matches!(statement, Stmt::Pass(_)) || self.local_overwrites().is_some_and(
                                |overwrites| overwrites.range(statement.start()..statement.end()).next().is_none(),
                            )
                        }) =>
                {
                    // The fresh local stores happen before the operation on either path.
                    result.extend(self.suite(handler.prefix, next, in_loop)?);
                    let mut otherwise = Vec::new();
                    if let Some(exception) = handler.matcher {
                        let matcher = expression(exception)?;
                        otherwise.push(Statement {
                            at: matcher.at,
                            kind: StatementKind::Evaluate(Expression {
                                at: matcher.at,
                                kind: ExpressionKind::ExceptionMatcher(Box::new(matcher)),
                            }),
                        });
                    }
                    otherwise.extend(self.suite(handler.body, next, in_loop)?);
                    let at = self.0.locate(handler.operation.start());
                    result.push(Statement {
                        at,
                        kind: StatementKind::If {
                            test: Expression {
                                at,
                                kind: if handler.guaranteed_success {
                                    ExpressionKind::Bool(true)
                                } else {
                                    ExpressionKind::TryOutcome
                                },
                            },
                            body: self.suite(std::slice::from_ref(handler.operation), next, in_loop)?,
                            otherwise,
                        },
                    });
                    continue;
                }
                Stmt::Match(node)
                    if self.4
                        && self.1 == SyntaxScope::Module
                        && depth == 0
                        && let [case] = node.cases.as_slice()
                        && case.guard.is_none()
                        && matches!(&case.pattern, Pattern::MatchAs(pattern)
                            if pattern.pattern.is_none()
                                && pattern.name.as_ref().is_some_and(|name| name.as_str() == "__all__"))
                        && matches!(node.subject.as_ref(), Expr::List(list) if list.elts.is_empty())
                        && matches!(case.body.as_slice(), [Stmt::Pass(_)]) =>
                {
                    // A single irrefutable capture binds the subject directly.
                    StatementKind::Assign {
                        names: vec![self.binding_name("__all__", node)?],
                        value: Some(expression(&node.subject)?),
                        annotation: None,
                    }
                }
                Stmt::Return(node) => {
                    if matches!(self.1, SyntaxScope::Module | SyntaxScope::Class) {
                        return Err(self
                            .0
                            .error("parse_error", node, "return outside a function"));
                    }
                    StatementKind::Return(node.value.as_deref().map(expression).transpose()?)
                }
                Stmt::Raise(node)
                    if node.cause.is_none()
                        || self.4
                            && matches!(node.cause.as_deref(), Some(Expr::NoneLiteral(_))) =>
                {
                    StatementKind::Raise(node.exc.as_deref().map(expression).transpose()?)
                }
                Stmt::Assert(node) => {
                    if node
                        .msg
                        .as_deref()
                        .is_some_and(|message| !message.is_string_literal_expr())
                    {
                        return Err(self.0.unsupported(
                            node,
                            "dynamic assertion messages are outside the compatibility subset",
                        ));
                    }
                    StatementKind::Assert(expression(&node.test)?)
                }
                Stmt::Expr(node)
                    if self.4
                        && self.1 == SyntaxScope::Module
                        && depth == 0
                        && let Expr::Named(named) = node.value.as_ref()
                        && let Expr::Name(target) = named.target.as_ref()
                        && target.id.as_str() == "__all__" =>
                {
                    StatementKind::Assign {
                        names: vec![self.binding_name("__all__", target)?],
                        value: Some(expression(&named.value)?),
                        annotation: None,
                    }
                }
                Stmt::Expr(node) => {
                    if let Expr::Call(call) = node.value.as_ref()
                        && let Expr::Attribute(method) = call.func.as_ref()
                        && method.attr.as_str() == "__init__"
                        && let Expr::Call(super_call) = method.value.as_ref()
                        && matches!(super_call.func.as_ref(), Expr::Name(name) if name.id.as_str() == "super")
                        && super_call.arguments.args.is_empty()
                        && super_call.arguments.keywords.is_empty()
                        && let [Expr::Starred(args)] = call.arguments.args.as_ref()
                        && matches!(args.value.as_ref(), Expr::Name(_))
                        && let [kwargs] = call.arguments.keywords.as_slice()
                        && kwargs.arg.is_none()
                        && matches!(kwargs.value, Expr::Name(_))
                    {
                        StatementKind::ForwardSuperInit {
                            super_name: expression(&super_call.func)?,
                            positional: expression(&args.value)?,
                            keywords: expression(&kwargs.value)?,
                        }
                    } else if let Some(iterable) = discarded_comprehension_iterable(&node.value) {
                        StatementKind::DiscardedComprehension(expression(iterable)?)
                    } else if let Expr::Yield(yielded) = &*node.value
                        && matches!(self.1, SyntaxScope::Function | SyntaxScope::AsyncFunction)
                    {
                        let Some(value) = &yielded.value else {
                            continue;
                        };
                        StatementKind::Evaluate(expression(value)?)
                    } else if let Expr::YieldFrom(yielded) = &*node.value
                        && self.1 == SyntaxScope::Function
                        && match &*yielded.value {
                            Expr::List(list) => list.elts.is_empty(),
                            Expr::Tuple(tuple) => tuple.elts.is_empty(),
                            _ => false,
                        }
                    {
                        // Delegation to an empty built-in literal has no
                        // effects. The function remains a generator.
                        continue;
                    } else {
                        StatementKind::Evaluate(expression(&node.value)?)
                    }
                }
                _ => {
                    return Err(self
                        .0
                        .unsupported(statement, "statement is outside the compatibility subset"));
                }
            };
            result.push(Statement {
                at: self.0.locate(statement.start()),
                kind,
            });
        }
        Ok(result)
    }

    fn type_parameters(
        &self,
        parameters: Option<&TypeParams>,
        depth: usize,
    ) -> Result<Vec<TypeParameter>, FrontendError> {
        let mut names = BTreeSet::new();
        let mut seen_default = false;
        parameters
            .into_iter()
            .flat_map(|parameters| parameters.iter())
            .map(|parameter| {
                let (name, bound, default) = match parameter {
                    TypeParam::TypeVar(node) => {
                        (&node.name, node.bound.as_deref(), node.default.as_deref())
                    }
                    TypeParam::TypeVarTuple(node) => (&node.name, None, node.default.as_deref()),
                    TypeParam::ParamSpec(node) => (&node.name, None, node.default.as_deref()),
                };
                if !names.insert(name.as_str()) {
                    return Err(self
                        .0
                        .error("parse_error", name, "duplicate type parameter name"));
                }
                if seen_default && default.is_none() {
                    return Err(self.0.error(
                        "parse_error",
                        name,
                        &format!(
                            "non-default type parameter '{}' follows default type parameter",
                            name.as_str()
                        ),
                    ));
                }
                seen_default |= default.is_some();
                for expression in bound.into_iter().chain(default) {
                    self.validate_annotation_scope(expression, depth)?;
                }
                Ok(TypeParameter {
                    name: self.binding_name(name.as_str(), name)?,
                    bound: bound
                        .map(|value| self.annotation(value, depth))
                        .transpose()?,
                    has_constraints: bound.is_some_and(|value| matches!(value, Expr::Tuple(_))),
                    default: default
                        .map(|value| self.annotation(value, depth))
                        .transpose()?,
                })
            })
            .collect()
    }

    fn validate_annotation_scope(
        &self,
        expression: &Expr,
        depth: usize,
    ) -> Result<(), FrontendError> {
        let mut check = AnnotationScopeSyntax {
            lines: self.0,
            depth,
            error: None,
        };
        check.visit_expr(expression);
        check.error.map_or(Ok(()), Err)
    }

    fn annotation(&self, expression: &Expr, depth: usize) -> Result<Expression, FrontendError> {
        self.check(expression, depth)?;
        let descend = |node: &Expr| self.annotation(node, depth + 1);
        let references = match expression {
            Expr::Subscript(node) if self.4 => {
                return Ok(Expression {
                    at: self.0.locate(expression.start()),
                    kind: ExpressionKind::Subscript {
                        value: Box::new(descend(&node.value)?),
                        index: Box::new(descend(&node.slice)?),
                    },
                });
            }
            Expr::Subscript(node) => vec![descend(&node.value)?, descend(&node.slice)?],
            Expr::BinOp(node) if self.4 && node.op == ruff_python_ast::Operator::BitOr => {
                return Ok(Expression {
                    at: self.0.locate(expression.start()),
                    kind: ExpressionKind::BitwiseUnion(vec![
                        descend(&node.left)?,
                        descend(&node.right)?,
                    ]),
                });
            }
            Expr::BinOp(node) if node.op == ruff_python_ast::Operator::BitOr => {
                vec![descend(&node.left)?, descend(&node.right)?]
            }
            Expr::Tuple(node) => node.elts.iter().map(descend).collect::<Result<_, _>>()?,
            Expr::List(node) => node.elts.iter().map(descend).collect::<Result<_, _>>()?,
            Expr::Starred(node) if self.4 => vec![descend(&node.value)?],
            _ => return self.expression(expression, depth),
        };
        Ok(Expression {
            at: self.0.locate(expression.start()),
            kind: ExpressionKind::Operands(references),
        })
    }

    fn expression(&self, expression: &Expr, depth: usize) -> Result<Expression, FrontendError> {
        self.check(expression, depth)?;
        let next = depth + 1;
        let lower = |expr: &Expr| self.expression(expr, next);
        let kind = match expression {
            Expr::Name(node) => self.2.get(node.id.as_str()).map_or_else(
                || ExpressionKind::Name(node.id.to_string()),
                |&target| ExpressionKind::IterationVariable(target),
            ),
            Expr::Named(node) if self.4 => {
                let Expr::Name(target) = node.target.as_ref() else {
                    return Err(self
                        .0
                        .unsupported(node, "assignment expression target must be a simple name"));
                };
                ExpressionKind::NamedAssignment {
                    name: self.binding_name(target.id.as_str(), target)?,
                    value: Box::new(lower(&node.value)?),
                }
            }
            Expr::Attribute(node) => {
                ExpressionKind::Member(
                    Box::new(lower(&node.value)?),
                    self.attribute_name(node.attr.as_str()),
                )
            }
            Expr::Call(node)
                if self.4
                    && matches!(node.func.as_ref(), Expr::Name(_))
                    && let ([Expr::Starred(expansion)], []) =
                        (node.arguments.args.as_ref(), node.arguments.keywords.as_slice())
                    && let Expr::Tuple(tuple) = expansion.value.as_ref()
                    && let [value] = tuple.elts.as_slice()
                    && !matches!(value, Expr::Starred(_)) =>
            {
                ExpressionKind::SingleArgumentExpansion {
                    function: Box::new(lower(&node.func)?),
                    arguments: vec![self.expression(value, next + 2)?],
                    keywords: Vec::new(),
                }
            }
            Expr::Call(node)
                if self.4
                    && matches!(node.func.as_ref(), Expr::Name(_))
                    && node.arguments.args.is_empty()
                    && let [expansion] = node.arguments.keywords.as_slice()
                    && expansion.arg.is_none()
                    && let Expr::Dict(mapping) = &expansion.value
                    && let [item] = mapping.items.as_slice()
                    && let Some(Expr::StringLiteral(key)) = &item.key =>
            {
                ExpressionKind::SingleArgumentExpansion {
                    function: Box::new(lower(&node.func)?),
                    arguments: Vec::new(),
                    keywords: vec![(key.value.to_str().into(), self.expression(&item.value, next + 1)?)],
                }
            }
            Expr::Call(node)
                if let [Expr::Starred(positional)] = node.arguments.args.as_ref()
                    && matches!(positional.value.as_ref(), Expr::Name(_))
                    && let [keywords] = node.arguments.keywords.as_slice()
                    && keywords.arg.is_none()
                    && matches!(&keywords.value, Expr::Name(_)) =>
            {
                ExpressionKind::ForwardingCall {
                    function: Box::new(lower(&node.func)?),
                    positional: Box::new(lower(&positional.value)?),
                    keywords: Box::new(lower(&keywords.value)?),
                }
            }
            Expr::Call(node)
                if matches!(node.arguments.keywords.as_slice(), [keyword] if keyword.arg.is_none()) =>
            {
                ExpressionKind::KeywordMappingCall {
                    function: Box::new(lower(&node.func)?),
                    arguments: self.expressions(&node.arguments.args, next)?,
                    mapping: Box::new(lower(&node.arguments.keywords[0].value)?),
                }
            }
            Expr::Call(node) if let Some(arguments) = Self::repeated_keyword_arguments(node) => {
                ExpressionKind::RepeatedKeywordCall {
                    function: Box::new(lower(&node.func)?),
                    arguments: arguments.into_iter().map(lower).collect::<Result<_, _>>()?,
                }
            }
            Expr::Call(node) => {
                let mut keyword_names = BTreeSet::new();
                ExpressionKind::Call {
                    function: Box::new(lower(&node.func)?),
                    arguments: self.expressions(&node.arguments.args, next)?,
                    keywords: node
                        .arguments
                        .keywords
                        .iter()
                        .map(|keyword| {
                            let name = keyword.arg.as_ref().ok_or_else(|| {
                                self.0.unsupported(keyword, "unbounded keyword expansion")
                            })?;
                            if !keyword_names.insert(name.as_str()) {
                                return Err(self.0.error(
                                    "parse_error",
                                    keyword,
                                    &format!("keyword argument repeated: {name}"),
                                ));
                            }
                            Ok((name.to_string(), lower(&keyword.value)?))
                        })
                        .collect::<Result<_, FrontendError>>()?,
                }
            }
            Expr::StringLiteral(node) => ExpressionKind::Text(node.value.to_str().into()),
            Expr::FString(node) => {
                let mut expressions = Vec::new();
                for part in node.value.elements() {
                    if let InterpolatedStringElement::Interpolation(part) = part {
                        if part.debug_text.is_some()
                            || !part.conversion.is_none() && (!self.4 || part.format_spec.is_some())
                        {
                            return Err(self.0.unsupported(part, "formatted string has an unbounded conversion or format specification"));
                        }
                        let value = lower(&part.expression)?;
                        if let Some(spec) = &part.format_spec {
                            if !self.4 {
                                return Err(self.0.unsupported(part, "formatted string has an unbounded conversion or format specification"));
                            }
                            let at = value.at;
                            if let Some(width) = hex_format_width(spec) {
                                expressions.push(Expression { at, kind: ExpressionKind::IntegerHexFormat { value: Box::new(value), width } });
                            } else if let [InterpolatedStringElement::Literal(format)] = &*spec.elements
                                && format.value.len() <= 64
                            {
                                expressions.push(Expression { at, kind: ExpressionKind::StaticStringFormat {
                                    value: Box::new(value), specification: format.value.to_string(),
                                } });
                            } else if spec.elements.is_empty() {
                                expressions.push(value);
                            } else {
                                return Err(self.0.unsupported(part, "formatted string has an unbounded conversion or format specification"));
                            }
                        } else if part.conversion.is_none() {
                            expressions.push(value);
                        } else {
                            expressions.push(Expression {
                                at: value.at,
                                kind: ExpressionKind::StringConversion {
                                    value: Box::new(value),
                                    conversion: match part.conversion {
                                        ConversionFlag::Str => StringConversion::Str,
                                        ConversionFlag::Ascii | ConversionFlag::Repr => {
                                            StringConversion::Repr
                                        }
                                        ConversionFlag::None => unreachable!("unconverted field"),
                                    },
                                },
                            });
                        }
                    }
                }
                ExpressionKind::FormattedString(expressions)
            }
            Expr::BooleanLiteral(node) => ExpressionKind::Bool(node.value),
            Expr::Lambda(node)
                if self.4
                    && let Some(parameters) = &node.parameters
                    && parameters.len() == 1
                    && parameters.kwonlyargs.is_empty()
                    && let Some(parameter) = parameters.iter_non_variadic_params().next()
                    && let Some(default) = parameter.default.as_deref()
                    && matches!(node.body.as_ref(), Expr::Name(name)
                        if self.attribute_name(name.id.as_str())
                            == self.attribute_name(parameter.name().as_str())) =>
            {
                self.binding_name(parameter.name().as_str(), parameter.name())?;
                ExpressionKind::IdentityDefaultLambda(Box::new(lower(default)?))
            }
            Expr::Lambda(node)
                if lambda_parameter(node).is_some()
                    && matches!(node.body.as_ref(), Expr::Lambda(inner)
                        if lambda_parameter(inner).is_some_and(|parameter|
                            matches!(inner.body.as_ref(), Expr::Name(name) if name.id.as_str() == parameter))) =>
            {
                ExpressionKind::IdentityDecoratorLambda
            }
            Expr::Lambda(node)
                if self.4
                    && let Some(parameters) = &node.parameters
                    && parameters.len() == 1
                    && parameters.vararg.as_ref().is_some_and(|parameter| parameter.name.as_str() != "__debug__")
                    && matches!(node.body.as_ref(), Expr::Lambda(inner)
                        if lambda_parameter(inner).is_some_and(|parameter|
                            parameter != "__debug__"
                            && matches!(inner.body.as_ref(), Expr::Name(name) if name.id.as_str() == parameter))) =>
            {
                ExpressionKind::VariadicIdentityFactoryLambda
            }
            Expr::Lambda(node)
                if lambda_parameter(node).is_some_and(|parameter|
                    matches!(node.body.as_ref(), Expr::Name(name) if name.id.as_str() == parameter)) =>
            {
                ExpressionKind::IdentityLambda
            }
            Expr::Lambda(node)
                if self.4
                    && let Some(parameters) = &node.parameters
                    && let [first, second] = parameters.args.as_slice()
                    && parameters.len() == 2
                    && first.name() != second.name()
                    && first.name().as_str() != "__debug__"
                    && second.name().as_str() != "__debug__"
                    && first.default.is_none() && second.default.is_none()
                    && matches!(node.body.as_ref(), Expr::Name(name) if name.id.as_str() == second.name().as_str()) =>
            {
                ExpressionKind::SecondArgumentIdentityLambda
            }
            Expr::Lambda(node)
                if (matches!(node.body.as_ref(), Expr::NoneLiteral(_)) || self.4
                    && matches!(node.body.as_ref(), Expr::NumberLiteral(_) | Expr::StringLiteral(_)))
                    && node.parameters.as_ref().is_none_or(|parameters| parameters.is_empty()) =>
            {
                ExpressionKind::NullaryConstantLambda
            }
            Expr::Lambda(node)
                if (matches!(node.body.as_ref(), Expr::NoneLiteral(_)) || self.4
                    && matches!(node.body.as_ref(), Expr::NumberLiteral(_) | Expr::StringLiteral(_)))
                    && node.parameters.as_ref().is_none_or(|parameters| {
                        parameters
                            .iter_non_variadic_params()
                            .all(|parameter| parameter.default.is_none())
                    }) =>
            {
                ExpressionKind::ConstantLambda
            }
            Expr::Lambda(node)
                if self.4
                    && node.parameters.as_ref().is_none_or(|parameters| parameters.is_empty())
                    && let Expr::Named(assignment) = node.body.as_ref()
                    && let Expr::Name(target) = assignment.target.as_ref()
                    && matches!(assignment.value.as_ref(), Expr::NumberLiteral(_) | Expr::StringLiteral(_)) =>
            {
                self.binding_name(target.id.as_str(), target)?;
                // This store is local to the lambda and produces its literal.
                ExpressionKind::NullaryConstantLambda
            }
            Expr::Lambda(node) if node.parameters.as_ref().is_none_or(|parameters| parameters.is_empty()) => {
                ExpressionKind::DeferredLambda(Box::new(lower(&node.body)?))
            }
            Expr::Lambda(node)
                if lambda_parameter(node).is_some()
                    && matches!(node.body.as_ref(), Expr::BooleanLiteral(_)) =>
            {
                ExpressionKind::DeferredBoolLambda
            }
            Expr::Lambda(node) if self.4 && lambda_parameter(node).is_some()
                && matches!(node.body.as_ref(), Expr::Name(name)
                    if matches!(name.id.as_str(), "bool" | "bytes" | "int" | "str" | "object" | "type")) =>
            {
                ExpressionKind::RegistryDeferredLambda
            }
            Expr::Lambda(node)
                if self.4
                    && let Some(parameter) = lambda_parameter(node)
                    && parameter != "__debug__"
                    && let Expr::Call(call) = node.body.as_ref()
                    && call.arguments.args.is_empty()
                    && call.arguments.keywords.is_empty()
                    && matches!(&*call.func, Expr::Name(name)
                        if self.attribute_name(name.id.as_str()) == self.attribute_name(parameter)) =>
            {
                ExpressionKind::DeferredCallbackLambda
            }
            Expr::NoneLiteral(_) => ExpressionKind::None,
            Expr::ListComp(node)
                if node.generators.first().is_some_and(|first| {
                    match &first.iter {
                        Expr::List(iterable) => iterable.elts.is_empty(),
                        Expr::Tuple(iterable) => iterable.elts.is_empty(),
                        _ => false,
                    }
                }) && node.generators.iter().all(|generator| !generator.is_async) =>
            {
                // A literal empty outer iterator never evaluates the body or
                // any subsequent iterator or filter.
                ExpressionKind::EmptyListComprehension
            }
            Expr::NumberLiteral(node) => ExpressionKind::Scalar(match &node.value {
                ruff_python_ast::Number::Int(value) => value.as_u64().and_then(|v| i64::try_from(v).ok()),
                _ => None,
            }),
            Expr::BytesLiteral(_) | Expr::EllipsisLiteral(_) => ExpressionKind::Scalar(None),
            Expr::Tuple(node) => self.sequence(&node.elts, false, next)?,
            Expr::List(node) => self.sequence(&node.elts, true, next)?,
            Expr::Set(node) if self.4 && node.elts.len() <= 256
                && node.elts.iter().all(|item| matches!(item, Expr::StringLiteral(_))) => {
                ExpressionKind::LiteralTextSet(node.elts.iter().map(|item| {
                    let Expr::StringLiteral(item) = item else {
                        unreachable!("the set contains only string literals");
                    };
                    item.value.to_str().to_owned()
                }).collect())
            }
            Expr::Set(node) if self.4 && node.elts.len() <= 256 => {
                ExpressionKind::SetLiteral(self.expressions(&node.elts, next)?)
            }
            Expr::Dict(node) if node.items.iter().all(|item| item.key.is_some()) => {
                let values = node
                    .items
                    .iter()
                    .flat_map(|item| item.key.iter().chain(std::iter::once(&item.value)));
                ExpressionKind::Dictionary(values.map(lower).collect::<Result<_, _>>()?)
            }
            Expr::Dict(node) if self.4 => ExpressionKind::ExpandedDictionary(
                node.items.iter().map(|item| Ok(DictionaryElement {
                    key: item.key.as_ref().map(lower).transpose()?,
                    value: lower(&item.value)?,
                })).collect::<Result<_, FrontendError>>()?,
            ),
            Expr::Generator(node) => self.comprehension(
                &node.generators,
                &[&node.elt],
                ComprehensionForm::Generator,
                next,
            )?,
            Expr::ListComp(node) => self.comprehension(
                &node.generators,
                &[&node.elt],
                ComprehensionForm::List,
                next,
            )?,
            Expr::SetComp(node) => {
                self.comprehension(&node.generators, &[&node.elt], ComprehensionForm::Set, next)?
            }
            Expr::DictComp(node) if let Some(key) = node.key.as_deref() => self.comprehension(
                &node.generators,
                &[key, &node.value],
                ComprehensionForm::Dictionary,
                next,
            )?,
            Expr::Subscript(node)
                if self.4
                    && let Expr::Slice(slice) = node.slice.as_ref()
                    && slice.upper.is_none() && slice.step.is_none()
                    && let Some(lower_bound) = slice.lower.as_deref() =>
            {
                ExpressionKind::SuffixSlice(vec![lower(&node.value)?, self.slice_bound(lower_bound, next)?])
            }
            Expr::Subscript(node)
                if self.4
                    && let Expr::Slice(slice) = node.slice.as_ref()
                    && slice.lower.is_none() && slice.step.is_none()
                    && let Some(upper_bound) = slice.upper.as_deref() =>
            {
                ExpressionKind::PrefixSlice(vec![lower(&node.value)?, self.slice_bound(upper_bound, next)?])
            }
            Expr::Subscript(node) if self.4 && let Expr::Slice(slice) = node.slice.as_ref() => {
                ExpressionKind::SliceRead {
                    receiver: Box::new(lower(&node.value)?),
                    bounds: Box::new(SliceBounds {
                        start: slice.lower.as_deref().map(|value| self.slice_bound(value, next)).transpose()?,
                        stop: slice.upper.as_deref().map(|value| self.slice_bound(value, next)).transpose()?,
                        step: slice.step.as_deref().map(|value| self.slice_bound(value, next)).transpose()?,
                    }),
                }
            }
            Expr::Subscript(node) => ExpressionKind::Subscript {
                value: Box::new(lower(&node.value)?),
                index: Box::new(lower(&node.slice)?),
            },
            Expr::If(node) => ExpressionKind::Conditional {
                test: Box::new(lower(&node.test)?),
                body: Box::new(lower(&node.body)?),
                otherwise: Box::new(lower(&node.orelse)?),
            },
            Expr::Compare(node)
                if node.ops.len() == 1 && matches!(node.ops[0], CmpOp::In | CmpOp::NotIn) =>
            {
                ExpressionKind::Membership {
                    element: Box::new(lower(&node.left)?),
                    container: Box::new(lower(&node.comparators[0])?),
                    contains: node.ops[0] == CmpOp::In,
                }
            }
            Expr::Compare(node)
                if node.ops.len() == 1
                    && matches!(
                        node.ops[0],
                        CmpOp::Eq | CmpOp::NotEq | CmpOp::Is | CmpOp::IsNot
                    ) =>
            {
                ExpressionKind::Compare {
                    left: Box::new(lower(&node.left)?),
                    right: Box::new(lower(&node.comparators[0])?),
                    equal: matches!(node.ops[0], CmpOp::Eq | CmpOp::Is),
                    identity: matches!(node.ops[0], CmpOp::Is | CmpOp::IsNot),
                }
            }
            Expr::Compare(node)
                if node.ops.len() == 1
                    && matches!(node.ops[0], CmpOp::Lt | CmpOp::LtE | CmpOp::Gt | CmpOp::GtE) =>
            {
                ExpressionKind::OrderingComparison {
                    operator: Comparison::from_ast(node.ops[0]).expect("ordering comparison"),
                    left: Box::new(lower(&node.left)?),
                    right: Box::new(lower(&node.comparators[0])?),
                }
            }
            Expr::Compare(node) if self.4 && (2..=32).contains(&node.ops.len()) => {
                ExpressionKind::ComparisonChain {
                    first: Box::new(self.slice_bound(&node.left, next)?),
                    rest: node.ops.iter().zip(&node.comparators).map(|(&operator, operand)| {
                        let operator = Comparison::from_ast(operator).ok_or_else(|| {
                            self.0.unsupported(operand, "chained membership comparison is outside the compatibility subset")
                        })?;
                        Ok((operator, self.slice_bound(operand, next)?))
                    }).collect::<Result<_, FrontendError>>()?,
                }
            }
            Expr::BoolOp(node) => ExpressionKind::Boolean {
                and: node.op == BoolOp::And,
                values: self.expressions(&node.values, next)?,
            },
            Expr::UnaryOp(node) if node.op == UnaryOp::Not => {
                ExpressionKind::Not(Box::new(lower(&node.operand)?))
            }
            Expr::UnaryOp(node) => ExpressionKind::Operands(vec![lower(&node.operand)?]),
            Expr::BinOp(node) if node.op == ruff_python_ast::Operator::Add => {
                ExpressionKind::Addition(vec![lower(&node.left)?, lower(&node.right)?])
            }
            Expr::BinOp(node)
                if node.op == Operator::Div && matches!(node.right.as_ref(), Expr::StringLiteral(_)) =>
            {
                ExpressionKind::Divide(vec![lower(&node.left)?, lower(&node.right)?])
            }
            Expr::BinOp(node) if self.4 && node.op == Operator::Mult => {
                ExpressionKind::RegistryProduct(vec![lower(&node.left)?, lower(&node.right)?])
            }
            Expr::BinOp(node) if self.4 && node.op == Operator::BitOr => {
                ExpressionKind::BitwiseUnion(vec![lower(&node.left)?, lower(&node.right)?])
            }
            Expr::BinOp(node)
                if self.4 && node.op == Operator::Mod && matches!(node.left.as_ref(), Expr::StringLiteral(_)) =>
            {
                ExpressionKind::PercentFormat(vec![lower(&node.left)?, lower(&node.right)?])
            }
            Expr::BinOp(node) => {
                ExpressionKind::Operands(vec![lower(&node.left)?, lower(&node.right)?])
            }
            Expr::Await(node) => {
                if self.1 != SyntaxScope::AsyncFunction {
                    return Err(self.0.error(
                        "parse_error",
                        node,
                        "await outside an async function",
                    ));
                }
                ExpressionKind::Await(Box::new(lower(&node.value)?))
            }
            _ => {
                return Err(self
                    .0
                    .unsupported(expression, "expression is outside the compatibility subset"));
            }
        };
        Ok(Expression {
            at: self.0.locate(expression.start()),
            kind,
        })
    }

    fn slice_bound(&self, value: &Expr, depth: usize) -> Result<Expression, FrontendError> {
        self.check(value, depth)?;
        if let Expr::UnaryOp(signed) = value
            && matches!(signed.op, UnaryOp::UAdd | UnaryOp::USub)
            && let Expr::NumberLiteral(number) = signed.operand.as_ref()
            && let ruff_python_ast::Number::Int(integer) = &number.value
            && let Some(unsigned) = integer.as_u64()
        {
            let magnitude = i128::from(unsigned);
            let signed = if signed.op == UnaryOp::USub {
                -magnitude
            } else {
                magnitude
            };
            if let Ok(integer) = i64::try_from(signed) {
                return Ok(Expression {
                    at: self.0.locate(value.start()),
                    kind: ExpressionKind::Scalar(Some(integer)),
                });
            }
        }
        self.expression(value, depth)
    }

    fn comprehension(
        &self,
        generators: &[ruff_python_ast::Comprehension],
        elements: &[&Expr],
        form: ComprehensionForm,
        depth: usize,
    ) -> Result<ExpressionKind, FrontendError> {
        let mut local_targets = BTreeMap::new();
        let mut targets = Vec::new();
        for (index, generator) in generators.iter().enumerate() {
            let depth = depth + index;
            self.check(generator, depth)?;
            let binding_names = match &generator.target {
                Expr::Name(target) => vec![target],
                Expr::Tuple(targets) if self.4 && (2..=8).contains(&targets.elts.len()) => targets
                    .elts
                    .iter()
                    .map(|target| target.as_name_expr())
                    .collect::<Option<Vec<_>>>()
                    .ok_or_else(|| {
                        self.0
                            .unsupported(generator, "comprehension unpacking requires simple names")
                    })?,
                _ => {
                    return Err(self
                        .0
                        .unsupported(generator, "comprehension iterator target is not bounded"));
                }
            };
            if generator.is_async {
                return Err(self.0.unsupported(
                    generator,
                    "asynchronous comprehension is outside the compatibility subset",
                ));
            }
            targets.push(
                binding_names
                    .into_iter()
                    .map(|target| {
                        *local_targets
                            .entry(target.id.to_string())
                            .or_insert_with(|| self.0.locate(target.start()))
                    })
                    .collect::<Vec<_>>(),
            );
        }
        let mut child = Self(
            self.0,
            self.1,
            self.2.clone(),
            self.3,
            self.4,
            self.5,
            self.6,
            self.7,
        );
        child.2.extend(local_targets);
        let iterators = generators
            .iter()
            .zip(targets)
            .enumerate()
            .map(|(index, (generator, mut targets))| {
                let depth = depth + index;
                // Only the first iterable is evaluated in the enclosing scope.
                let enclosing = if index == 0 { self } else { &child };
                let target = targets[0];
                if targets.len() == 1 {
                    targets.clear();
                }
                Ok(ComprehensionIterator {
                    target,
                    unpacked_targets: targets,
                    iterable: enclosing.expression(&generator.iter, depth)?,
                    filters: child.expressions(&generator.ifs, depth)?,
                })
            })
            .collect::<Result<_, FrontendError>>()?;
        Ok(ExpressionKind::Comprehension {
            form,
            iterators,
            elements: elements
                .iter()
                .map(|element| child.expression(element, depth + generators.len()))
                .collect::<Result<_, _>>()?,
        })
    }
}

fn discarded_comprehension_iterable(expression: &Expr) -> Option<&Expr> {
    let (generator, must_be_empty) = match expression {
        Expr::Generator(node) => (node.generators.first()?, false),
        Expr::ListComp(node) => (node.generators.first()?, true),
        _ => return None,
    };
    let elements = match &generator.iter {
        Expr::List(list) => &list.elts,
        Expr::Tuple(tuple) => &tuple.elts,
        _ => return None,
    };
    (!generator.is_async && (!must_be_empty || elements.is_empty())).then_some(&generator.iter)
}

fn hex_format_width(spec: &ruff_python_ast::InterpolatedStringFormatSpec) -> Option<usize> {
    let [InterpolatedStringElement::Literal(format)] = &*spec.elements else {
        return None;
    };
    let digits = format.value.strip_prefix('0')?.strip_suffix('x')?;
    if digits.is_empty() || digits.len() > 2 || !digits.bytes().all(|digit| digit.is_ascii_digit())
    {
        return None;
    }
    digits.parse().ok().filter(|width| (1..=32).contains(width))
}

fn terminating_literal_loop(node: &ruff_python_ast::StmtFor) -> Option<(&Expr, &[Stmt])> {
    if node.is_async || !node.orelse.is_empty() {
        return None;
    }
    let values = match node.iter.as_ref() {
        Expr::Tuple(tuple) => &tuple.elts,
        Expr::List(list) => &list.elts,
        _ => return None,
    };
    let (terminal, unreachable) = node.body.split_first()?;
    let selected = match terminal {
        Stmt::Break(_) => values.first()?,
        Stmt::Continue(_) => values.last()?,
        _ => return None,
    };
    (values.iter().all(|value| {
        matches!(
            value,
            Expr::NoneLiteral(_)
                | Expr::BooleanLiteral(_)
                | Expr::NumberLiteral(_)
                | Expr::StringLiteral(_)
        )
    }) && unreachable
        .iter()
        .all(|statement| matches!(statement, Stmt::Expr(_) | Stmt::Pass(_))))
    .then_some((selected, unreachable))
}

fn literal_receiver_loop(
    node: &ruff_python_ast::StmtFor,
) -> Option<(&ruff_python_ast::ExprName, &[Expr], &Expr)> {
    if node.is_async || !node.orelse.is_empty() {
        return None;
    }
    let Expr::Name(target) = node.target.as_ref() else {
        return None;
    };
    let values = match node.iter.as_ref() {
        Expr::Tuple(tuple) => &tuple.elts,
        Expr::List(list) => &list.elts,
        _ => return None,
    };
    let [Stmt::Expr(body)] = node.body.as_slice() else {
        return None;
    };
    let Expr::Call(call) = body.value.as_ref() else {
        return None;
    };
    let Expr::Attribute(method) = call.func.as_ref() else {
        return None;
    };
    (!values.is_empty()
        && values.len() <= 64
        && !values.iter().any(|value| matches!(value, Expr::Starred(_)))
        && call.arguments.args.is_empty()
        && call.arguments.keywords.is_empty()
        && matches!(method.value.as_ref(), Expr::Name(receiver) if receiver.id == target.id))
    .then_some((target, values, &body.value))
}

fn callback_registry_loop(
    node: &ruff_python_ast::StmtFor,
) -> Option<(&ruff_python_ast::ExprName, &Expr)> {
    if node.is_async || !node.orelse.is_empty() || !matches!(node.iter.as_ref(), Expr::Name(_)) {
        return None;
    }
    let Expr::Name(target) = node.target.as_ref() else {
        return None;
    };
    let [Stmt::Expr(body)] = node.body.as_slice() else {
        return None;
    };
    let Expr::Call(call) = body.value.as_ref() else {
        return None;
    };
    (matches!(call.func.as_ref(), Expr::Name(callee) if callee.id == target.id)
        && call.arguments.keywords.is_empty()
        && !call
            .arguments
            .args
            .iter()
            .any(|arg| matches!(arg, Expr::Starred(_))))
    .then_some((target, &body.value))
}

struct ModuleSubclassFilter<'a> {
    module: &'a Expr,
    class_test: &'a Expr,
    subclass_test: &'a Expr,
    base: &'a Expr,
    result: &'a Expr,
}

fn module_subclass_loop(node: &ruff_python_ast::StmtFor) -> Option<ModuleSubclassFilter<'_>> {
    let Expr::Name(target) = node.target.as_ref() else {
        return None;
    };
    let Expr::Call(values) = node.iter.as_ref() else {
        return None;
    };
    let Expr::Attribute(method) = values.func.as_ref() else {
        return None;
    };
    let Expr::Attribute(dictionary) = method.value.as_ref() else {
        return None;
    };
    let [Stmt::If(row)] = node.body.as_slice() else {
        return None;
    };
    let Expr::BoolOp(condition) = row.test.as_ref() else {
        return None;
    };
    let [Expr::Call(class), Expr::Call(subclass)] = condition.values.as_slice() else {
        return None;
    };
    let [Expr::Name(class_arg)] = class.arguments.args.as_ref() else {
        return None;
    };
    let [Expr::Name(subclass_arg), base @ Expr::Name(_)] = subclass.arguments.args.as_ref() else {
        return None;
    };
    let [Stmt::Expr(collect)] = row.body.as_slice() else {
        return None;
    };
    let result = match collect.value.as_ref() {
        Expr::Call(append)
            if matches!(append.func.as_ref(), Expr::Attribute(method) if method.attr.as_str() == "append")
                && append.arguments.args.len() == 1
                && matches!(append.arguments.args.first(), Some(Expr::Name(appended)) if appended.id == target.id)
                && append.arguments.keywords.is_empty() =>
        {
            let Expr::Attribute(method) = append.func.as_ref() else {
                unreachable!("append was checked above")
            };
            Some(method.value.as_ref())
        }
        Expr::Call(call)
            if call.arguments.args.len() == 1
                && matches!(call.arguments.args.first(), Some(Expr::Name(argument)) if argument.id == target.id)
                && call.arguments.keywords.is_empty() =>
        {
            Some(collect.value.as_ref())
        }
        _ => None,
    }?;
    (!node.is_async
        && node.orelse.is_empty()
        && row.elif_else_clauses.is_empty()
        && method.attr.as_str() == "values"
        && dictionary.attr.as_str() == "__dict__"
        && matches!(dictionary.value.as_ref(), Expr::Name(_))
        && values.arguments.args.is_empty()
        && values.arguments.keywords.is_empty()
        && condition.op == BoolOp::And
        && class_arg.id == target.id
        && subclass_arg.id == target.id
        && class.arguments.keywords.is_empty()
        && subclass.arguments.keywords.is_empty())
    .then_some(ModuleSubclassFilter {
        module: &dictionary.value,
        class_test: &class.func,
        subclass_test: &subclass.func,
        base,
        result,
    })
}

fn module_subclass_yield(
    node: &ruff_python_ast::StmtFor,
) -> Option<(&Expr, &Expr, &Expr, [&Expr; 5])> {
    let (Expr::Name(name), Expr::Call(dir)) = (node.target.as_ref(), node.iter.as_ref()) else {
        return None;
    };
    let [module @ Expr::Name(_)] = dir.arguments.args.as_ref() else {
        return None;
    };
    let [Stmt::Assign(assign), Stmt::If(skip), Stmt::If(check)] = node.body.as_slice() else {
        return None;
    };
    let [target @ Expr::Name(object)] = assign.targets.as_slice() else {
        return None;
    };
    let (Expr::Call(read), Expr::Compare(identity), Expr::BoolOp(filter)) = (
        assign.value.as_ref(),
        skip.test.as_ref(),
        check.test.as_ref(),
    ) else {
        return None;
    };
    let [base @ Expr::Name(base_name)] = identity.comparators.as_ref() else {
        return None;
    };
    let [Expr::Call(instance), Expr::Call(subclass)] = filter.values.as_slice() else {
        return None;
    };
    let [Stmt::Expr(yielded)] = check.body.as_slice() else {
        return None;
    };
    let Expr::Yield(yielded) = yielded.value.as_ref() else {
        return None;
    };
    let same_name = |expr: &Expr, expected: &str| matches!(expr, Expr::Name(name) if name.id.as_str() == expected);
    let Expr::Name(module_name) = module else {
        unreachable!()
    };
    let [read_module, read_name] = read.arguments.args.as_ref() else {
        return None;
    };
    let [instance_object, class_type @ Expr::Name(_)] = instance.arguments.args.as_ref() else {
        return None;
    };
    let [subclass_object, subclass_base] = subclass.arguments.args.as_ref() else {
        return None;
    };
    (!node.is_async
        && node.orelse.is_empty()
        && [
            &dir.arguments,
            &read.arguments,
            &instance.arguments,
            &subclass.arguments,
        ]
        .iter()
        .all(|arguments| arguments.keywords.is_empty())
        && [&dir.func, &read.func, &instance.func, &subclass.func]
            .iter()
            .all(|func| matches!(func.as_ref(), Expr::Name(_)))
        && skip.elif_else_clauses.is_empty()
        && check.elif_else_clauses.is_empty()
        && matches!(skip.body.as_slice(), [Stmt::Continue(_)])
        && identity.ops.as_ref() == [ruff_python_ast::CmpOp::Is]
        && filter.op == BoolOp::And
        && name.id != object.id
        && [module_name, base_name]
            .iter()
            .all(|binding| binding.id != name.id && binding.id != object.id)
        && same_name(read_module, module_name.id.as_str())
        && same_name(read_name, name.id.as_str())
        && same_name(&identity.left, object.id.as_str())
        && same_name(instance_object, object.id.as_str())
        && same_name(subclass_object, object.id.as_str())
        && same_name(subclass_base, base_name.id.as_str())
        && yielded
            .value
            .as_deref()
            .is_some_and(|expr| same_name(expr, object.id.as_str())))
    .then_some((
        target,
        module,
        base,
        [
            &dir.func,
            &read.func,
            &instance.func,
            class_type,
            &subclass.func,
        ],
    ))
}

fn directory_suffix_yield(node: &ruff_python_ast::StmtFor) -> Option<(&Expr, &Expr, &Expr, usize)> {
    let (Expr::Name(target), Expr::Call(iterator)) = (node.target.as_ref(), node.iter.as_ref())
    else {
        return None;
    };
    let [receiver] = iterator.arguments.args.as_ref() else {
        return None;
    };
    let [Stmt::If(skip), Stmt::Expr(yielded)] = node.body.as_slice() else {
        return None;
    };
    let Expr::UnaryOp(condition) = skip.test.as_ref() else {
        return None;
    };
    let Expr::Call(check) = condition.operand.as_ref() else {
        return None;
    };
    let Expr::Attribute(startswith) = check.func.as_ref() else {
        return None;
    };
    let [prefix] = check.arguments.args.as_ref() else {
        return None;
    };
    let Expr::Yield(yielded) = yielded.value.as_ref() else {
        return None;
    };
    let Some(Expr::Subscript(suffix)) = yielded.value.as_deref() else {
        return None;
    };
    let Expr::Slice(slice) = suffix.slice.as_ref() else {
        return None;
    };
    let Some(Expr::NumberLiteral(start)) = slice.lower.as_deref() else {
        return None;
    };
    let ruff_python_ast::Number::Int(start) = &start.value else {
        return None;
    };
    let start = usize::try_from(start.as_u64()?).ok()?;
    let named_target = |expr: &Expr| matches!(expr, Expr::Name(name) if name.id == target.id);
    (!node.is_async
        && node.orelse.is_empty()
        && iterator.arguments.keywords.is_empty()
        && check.arguments.keywords.is_empty()
        && condition.op == UnaryOp::Not
        && startswith.attr.as_str() == "startswith"
        && named_target(&startswith.value)
        && named_target(&suffix.value)
        && !named_target(receiver)
        && !named_target(&iterator.func)
        && !named_target(prefix)
        && matches!(receiver, Expr::Name(_))
        && matches!(iterator.func.as_ref(), Expr::Name(_))
        && matches!(prefix, Expr::Name(_) | Expr::StringLiteral(_))
        && skip.elif_else_clauses.is_empty()
        && matches!(skip.body.as_slice(), [Stmt::Continue(_)])
        && slice.upper.is_none()
        && slice.step.is_none())
    .then_some((receiver, iterator.func.as_ref(), prefix, start))
}

fn record_mutation_loop(node: &ruff_python_ast::StmtFor) -> Option<(&[Expr], &Expr, &Expr, &Expr)> {
    let Expr::Tuple(targets) = node.target.as_ref() else {
        return None;
    };
    let [Expr::Name(name), Expr::Name(value)] = targets.elts.as_slice() else {
        return None;
    };
    let Expr::Call(iteration) = node.iter.as_ref() else {
        return None;
    };
    let Expr::Attribute(items) = iteration.func.as_ref() else {
        return None;
    };
    let [Stmt::Expr(statement)] = node.body.as_ref() else {
        return None;
    };
    let Expr::Call(write) = statement.value.as_ref() else {
        return None;
    };
    let [receiver @ Expr::Name(_), Expr::Name(key), Expr::Name(item)] =
        write.arguments.args.as_ref()
    else {
        return None;
    };
    (!node.is_async
        && node.orelse.is_empty()
        && items.attr.as_str() == "items"
        && matches!(items.value.as_ref(), Expr::Name(_))
        && iteration.arguments.args.is_empty()
        && iteration.arguments.keywords.is_empty()
        && write.arguments.keywords.is_empty()
        && matches!(write.func.as_ref(), Expr::Name(setter) if setter.id.as_str() == "setattr")
        && key.id == name.id
        && item.id == value.id
        && key.id != item.id)
        .then_some((
            targets.elts.as_slice(),
            receiver,
            items.value.as_ref(),
            write.func.as_ref(),
        ))
}

fn literal_route_loop(node: &ruff_python_ast::StmtFor) -> Option<(&Expr, &Expr)> {
    if node.is_async || !node.orelse.is_empty() {
        return None;
    }
    let Expr::Name(path) = node.target.as_ref() else {
        return None;
    };
    let values = match node.iter.as_ref() {
        Expr::Tuple(tuple) => &tuple.elts,
        Expr::List(list) => &list.elts,
        _ => return None,
    };
    let [Stmt::Expr(statement)] = node.body.as_slice() else {
        return None;
    };
    let Expr::Call(call) = statement.value.as_ref() else {
        return None;
    };
    let Expr::Attribute(method) = call.func.as_ref() else {
        return None;
    };
    let [Expr::Name(argument), Expr::Name(endpoint)] = &*call.arguments.args else {
        return None;
    };
    let last = values.last()?;
    (method.attr.as_str() == "add_api_route"
        && matches!(method.value.as_ref(), Expr::Name(owner) if owner.id != path.id)
        && argument.id == path.id
        && endpoint.id != path.id
        && call.arguments.keywords.is_empty()
        && values.iter().all(|value| {
            matches!(value, Expr::StringLiteral(path)
            if path.value.to_str().starts_with('/') && !path.value.to_str().contains('{'))
        }))
    .then_some((last, statement.value.as_ref()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comment_directives_do_not_match_literal_text() {
        let facts = extract("text = '# noqa'\nfrom lib import f  # noqa: SKY-U002\n").unwrap();
        assert_eq!(facts.inline_ignores.len(), 1);
        assert_eq!(facts.inline_ignores[0].line, 2);
        assert_eq!(facts.inline_ignores[0].rules, ["SKY-U002"]);
    }

    #[test]
    fn unsupported_scope_operations_report_a_location() {
        let error = extract("def helper():\n    global name\n").unwrap_err();
        assert_eq!(error.kind, "unsupported_construct");
        assert_eq!(error.location.line, 2);
    }

    #[test]
    fn rejects_compiler_invalid_contexts_and_duplicate_parameters() {
        for (source, line) in [
            ("return 1\n", 1),
            ("async def job(): return 1\nawait job()\n", 2),
            ("def foo(a, a): return a\n", 1),
            ("async def job():\n    class Bad:\n        await job()\n", 3),
            ("async def job():\n    def bad():\n        await job()\n", 3),
        ] {
            let error = extract(source).unwrap_err();
            assert_eq!(error.kind, "parse_error", "{source}");
            assert_eq!(error.location.line, line, "{source}");
        }
        assert!(extract("async def job(x):\n    return await x()\n").is_ok());
    }

    #[test]
    fn lowers_assertions_and_rejects_dynamic_messages() {
        let facts =
            extract("def test_app(resource):\n    assert resource, 'missing resource'\n").unwrap();
        assert!(
            matches!(&facts.body[0].kind, StatementKind::Define(definition)
            if matches!(&definition.body[0].kind, StatementKind::Assert(Expression {
                kind: ExpressionKind::Name(name), ..
            }) if name == "resource"))
        );
        let error =
            extract("def test_app(resource):\n    assert resource, build_failure()\n").unwrap_err();
        assert_eq!(error.kind, "unsupported_construct");
        assert_eq!(error.location.line, 2);
    }
}
