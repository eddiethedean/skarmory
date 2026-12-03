//! Optional calls from Cog's injected output module to source-owned leaf helpers.

use super::*;

pub(super) const OUTPUT: &str = "grep_cog_output";

// Pinned CPython 3.11's sys.stdlib_module_names. Cog appends a document's
// directory to sys.path, so a standard-library provider can resolve first
// even when the module has not yet been imported.
pub(super) const CPYTHON_3_11_STDLIB: &str = "
    __future__ _abc _aix_support _ast _asyncio _bisect _blake2 _bootsubprocess _bz2
    _codecs _codecs_cn _codecs_hk _codecs_iso2022 _codecs_jp _codecs_kr _codecs_tw
    _collections _collections_abc _compat_pickle _compression _contextvars _crypt _csv
    _ctypes _curses _curses_panel _datetime _dbm _decimal _elementtree _frozen_importlib
    _frozen_importlib_external _functools _gdbm _hashlib _heapq _imp _io _json _locale
    _lsprof _lzma _markupbase _md5 _msi _multibytecodec _multiprocessing _opcode _operator
    _osx_support _overlapped _pickle _posixshmem _posixsubprocess _py_abc _pydecimal _pyio
    _queue _random _scproxy _sha1 _sha256 _sha3 _sha512 _signal _sitebuiltins _socket
    _sqlite3 _sre _ssl _stat _statistics _string _strptime _struct _symtable _thread
    _threading_local _tkinter _tokenize _tracemalloc _typing _uuid _warnings _weakref
    _weakrefset _winapi _zoneinfo abc aifc antigravity argparse array ast asynchat asyncio
    asyncore atexit audioop base64 bdb binascii bisect builtins bz2 cProfile calendar cgi
    cgitb chunk cmath cmd code codecs codeop collections colorsys compileall concurrent
    configparser contextlib contextvars copy copyreg crypt csv ctypes curses dataclasses
    datetime dbm decimal difflib dis distutils doctest email encodings ensurepip enum
    errno faulthandler fcntl filecmp fileinput fnmatch fractions ftplib functools gc
    genericpath getopt getpass gettext glob graphlib grp gzip hashlib heapq hmac html http
    idlelib imaplib imghdr imp importlib inspect io ipaddress itertools json keyword
    lib2to3 linecache locale logging lzma mailbox mailcap marshal math mimetypes mmap
    modulefinder msilib msvcrt multiprocessing netrc nis nntplib nt ntpath nturl2path
    numbers opcode operator optparse os ossaudiodev pathlib pdb pickle pickletools pipes
    pkgutil platform plistlib poplib posix posixpath pprint profile pstats pty pwd
    py_compile pyclbr pydoc pydoc_data pyexpat queue quopri random re readline reprlib
    resource rlcompleter runpy sched secrets select selectors shelve shlex shutil signal
    site smtpd smtplib sndhdr socket socketserver spwd sqlite3 sre_compile sre_constants
    sre_parse ssl stat statistics string stringprep struct subprocess sunau symtable sys
    sysconfig syslog tabnanny tarfile telnetlib tempfile termios textwrap this threading
    time timeit tkinter token tokenize tomllib trace traceback tracemalloc tty turtle
    turtledemo types typing unicodedata unittest urllib uu uuid venv warnings wave weakref
    webbrowser winreg winsound wsgiref xdrlib xml xmlrpc zipapp zipfile zipimport zlib
    zoneinfo
";

impl Graph<'_> {
    pub(super) fn collect_cog_roots(
        &mut self,
        snapshot: &grep_verification::Snapshot,
        verification: &mut Verification,
    ) -> bool {
        for call in snapshot.cog_calls() {
            let reference = &call.reference;
            let Some(target) = self.cog_output_target(call) else {
                self.issues.push(
                    Issue::new(
                        "unresolved_cog_call",
                        &reference.path,
                        "Cog call requires a stable local helper that writes literal text",
                    )
                    .at(reference.at),
                );
                continue;
            };
            if verification.evidence.len() + self.dynamic_references.len()
                >= grep_verification::MAX_EVIDENCE
            {
                return false;
            }
            verification.cog_roots.insert(target);
            verification.evidence.push(self.verification_evidence(
                target,
                &reference.path,
                reference.at,
                reference.kind,
            ));
        }
        true
    }

    fn cog_output_target(&self, call: &grep_verification::CogCall) -> Option<SymbolId> {
        // Cog initializes its own package and injects the output module.
        if matches!(call.module.as_str(), "cog" | "cogapp")
            || super::super::wildcards::cpython_initial_module(&call.module)
            || CPYTHON_3_11_STDLIB
                .split_ascii_whitespace()
                .any(|module| module == call.module)
        {
            return None;
        }
        let file = self
            .files
            .iter()
            .position(|source| source.path == call.source)?;
        let target = self.local(file, &call.member, END)?;
        let Binding::Definition(definition, _) = self.symbols[target].binding else {
            return None;
        };
        if !self.terminal_proofs
            || self.binding_depends_on_branch(target, END)
            || self.has_module_binding_write(file, &call.member)
            || self
                .imported_module_write(&call.module, (file, END))
                .is_some()
            || !self.scopes[file].body.iter().all(passive_cog_initializer)
            || !field_dispatch::plain_method(definition, 1)
        {
            return None;
        }
        let [
            Statement {
                kind:
                    StatementKind::Evaluate(Expression {
                        kind:
                            ExpressionKind::Call {
                                function,
                                arguments,
                                keywords,
                            },
                        ..
                    }),
                ..
            },
        ] = body_without_docstring(definition)
        else {
            return None;
        };
        let ExpressionKind::Member(receiver, method) = &function.kind else {
            return None;
        };
        (matches!(&receiver.kind, ExpressionKind::Name(name) if name == &definition.parameters[0].text)
            && matches!(method.as_str(), "out" | "outl")
            && matches!(arguments.as_slice(), [Expression { kind: ExpressionKind::Text(_), .. }])
            && keywords.is_empty())
        .then_some(target)
    }
}

fn passive_cog_initializer(statement: &Statement) -> bool {
    matches!(&statement.kind, StatementKind::Define(definition)
        if definition.kind == DefinitionKind::Function && closures::passive_definition(definition))
        || matches!(
            statement.kind,
            StatementKind::Evaluate(Expression {
                kind: ExpressionKind::Text(_),
                ..
            })
        )
}
