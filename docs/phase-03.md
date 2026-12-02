# Phase 0.3 Python dead-code coverage expansion

**In development.** Phase 0.3 starts from the [Phase 0.2 profile](phase-02.md)
and ships before [quality and secrets](roadmap.md#04-quality-and-secrets).
Published 0.2.0 packages do not support the `skylos-0.3` selector. The preview
behaviors below describe source builds from `main`; the workstream and release
criteria describe the target contract. Every in-scope Python dead-code test at
the pinned [Skylos 5.7.0 revision](skylos-5.7.0-contract.md) must pass against
Skarmory for Phase 0.3 to release. The inventory covers Python
semantics, frameworks and workflows. Other language assertions and inseparable
mixed-language cases are assigned to their [own milestones](language-frontends.md).
The Phase 0.3 profile qualifies Python sources; existing non-Python preview work
must be isolated from the Python release gate and default Python scan scope.

## Required upstream test gate

Track release conformance in issue [#41](https://github.com/eddiethedean/skarmory/issues/41).

The [release gate implementation](phase-03-gate.md) checks a candidate against
the [reviewed inventory](../tests/conformance/phase03-inventory.toml). The
[inventory audit](phase-03-inventory-audit.md) records the census and open
review. The inventory remains incomplete while the case audit and ports are in progress.
The gate blocks publication until the inventory and required evidence pass.

### Discover and review cases

Audit the entire pinned checkout. Classify at the case level by what the
assertion exercises. Include positive and negative dead-code assertions,
analysis facts that determine liveness, and workflow assertions that depend
on a dead-code result or its coverage. A fixture's language or a test's filename
is a discovery hint. For example, review individual cases in
`test/test_requirements_includes_and_unused_deps.py` for `SKY-U005` versus SCA,
and classify other language cases by their owning milestone. For each mixed
case, preserve independently separable Python assertions and defer assertions
that require an unavailable language frontend. Record deferred cases without
counting them as passes or failures for the Python release. Preserve the setup,
expected results, and positive and negative controls that contribute to the
dead-code contract. If a combined Python assertion depends on another rule or
workflow, keep that dependency in the mapped case. Assign cases requiring
other language frontends to the first milestone with all required languages.
Count tests embedded in fixture projects when they independently assert analysis
or workflow behavior. Otherwise, preserve them as inputs to the analysis case.

The initial source audit found these collection paths. The commands are
starting points for discovery and reference runs at the pinned checkout.
[Pinned Skylos source](https://github.com/duriantaco/skylos/tree/87978e69adf91b3811e97b00c40aa39d7937cd94)

| Source | Discovery and environment |
| --- | --- |
| Python tests in `test/` | Start with `python -m pytest --collect-only -q test/`. Review collection against tracked test sources, then collect in each environment needed by the cases. Include the Python and `skylos_fast` reference paths where asserted. |
| Corpus and deterministic benchmarks | Review `corpus/manifest.json` with `python scripts/corpus_ci.py --manifest corpus/manifest.json --json`. Use `python scripts/dead_code_benchmark.py --manifest PATH --json` for the default and adversarial dead-code manifests. Review deterministic assertions in the other benchmark runners separately. Record each case's original assertion mode and any external fixture revision it depends on. |
| Tests outside default collection | Search tracked paths, runner configurations, and CI for additional suites. Review `rust/` with `cargo test --locked --manifest-path rust/Cargo.toml -- --list` and report-contract assertions under `editors/vscode/test/` using `npm test --prefix editors/vscode`. Record the runner and applicable cases, or the reason for excluding a reviewed suite. |

Freeze a versioned manifest containing these fields before using pass counts
to track implementation:

- **Case ID** uses the pytest node ID with its parameter ID, full native test or
  subtest name, or the benchmark manifest path and case ID. Record the pinned source path and fixture provenance.
- **Scope** records the assertion being preserved, its required workstream,
  language dependencies, owning release milestone, and whether it is required
  for Phase 0.3 or deferred. Assign inseparable mixed-language cases to the
  first milestone with all required frontends. Record the reason for any
  exclusion and preserve every independently separable Python assertion.
- **Required variants** describe each platform, toolchain, optional dependency,
  or backend that the original assertion requires, along with any fixture
  capabilities the runner must verify. Use the upstream preconditions to define
  this matrix before recording results.
- **Port mapping** identifies the Skarmory test or adapter and the fields that
  carry the asserted behavior. Use the engine for semantic facts and the native
  CLI or installed SDK for public interface assertions.
- **Reviewed runtime correction** records the original disagreement, evidence
  of the runtime behavior, and corrected assertions on the same fixture.
  Each correction must identify its case and variant and preserve unaffected
  controls and fixture prerequisites.

### Execute and account for every required variant

1. Record pinned Skylos results separately with upstream result markers intact.
   Run the original assertions against Skarmory without upstream expected-failure
   markers. Preserve the original fixture, controls, and expected results when
   porting. Thin adapters may translate entry points and fields losslessly.
   Ports must exercise the corresponding Skarmory behavior. A report-consumer
   test may use an upstream synthetic report as input to the real Skarmory
   consumer. When a case asserts analyzer or rescan behavior, run the real
   Skarmory analysis and inject fixture events at the relevant boundary. Record
   a divergent reference result under the
   [difference policy](compatibility.md#difference-policy).
   [Pinned expected-failure example](https://github.com/duriantaco/skylos/blob/87978e69adf91b3811e97b00c40aa39d7937cd94/test/test_package_local_exports.py#L60-L81)
2. Give release credit when a required case and variant executes against
   Skarmory and all applicable assertions run and pass. A named replacement
   accepted under issue #41 must retain the frozen outcome and pass its
   candidate diagnostics, scope, and independent controls. Report replacement
   passes separately from original assertion passes. Record reviewed
   runtime controls alongside the original results for the release preview.
   Check fixture prerequisites explicitly and record setup failures or early
   returns as blocking outcomes.
   For example, verify symlink creation before running the legacy trace symlink
   control. A missing prerequisite, collection error, skip, deselection, xfail,
   xpass, or absent implementation blocks that case. An upstream-only run,
   mocked analysis result, or reviewed runtime correction earns zero release
   credit on its own.
   [Pinned symlink control](https://github.com/duriantaco/skylos/blob/87978e69adf91b3811e97b00c40aa39d7937cd94/test/test_trace_file_analyzer.py#L90-L103)
3. Require the aggregated Python-scoped suite to pass before publication in
   the [release workflow](../.github/workflows/release.yml). Join expected and
   observed required results by case ID and variant. Exclude deferred cases
   from the required result set, pass counts, and blocker counts. Preserve
   their IDs, prerequisites, and owning milestones for future gates. Verify each result's release
   candidate, test inventory, and applicable artifact identity before giving
   credit. Fail on missing, unexpected, duplicate, mismatched, or nonpassing
   results and on runner errors.
   Publish the inventory, port mapping, exact commands, locked environments,
   revision and artifact identities, and per-case results. Exercise rejection
   of a missing shard, skipped case, missing backend, silent fixture setup
   failure, and result from another release candidate. Verify that a missing or
   failing deferred-language case cannot block or receive credit for Phase 0.3,
   while a missing required Python result still blocks publication.

## Scope of the Python release inventory

Freeze the Python cases and variants for Phase 0.3. Preserve the complete
reviewed inventory with owning phases for deferred non-Python cases. Future
language prerequisites (including missing TypeScript fixture sources) are
tracked in [language milestones](language-frontends.md).

The default Python-only profile must select Python sources for analysis in a
mixed repository. Compare a valid Python project with the same project plus
unsupported or incomplete JavaScript/TypeScript sources. The Python findings
and coverage must agree. An explicitly requested experimental frontend must
report its own scope and incomplete coverage where applicable. This condition
and deferred-case gate validation are tracked in [#41](https://github.com/eddiethedean/skarmory/issues/41).
The bounded JS/TS preview is available with `--experimental-javascript` or
`analyze(..., profile="skylos-0.3", experimental_javascript=True)`. Its
scope and limits are recorded in the [language plan](language-frontends.md#existing-javascript-and-typescript-preview-in-main).

## Scope and acceptance

| Workstream | Deliverable | Required controls | Issue |
| --- | --- | --- | --- |
| Python resolution | Extend bounded receiver and constructor dispatch, literal lazy exports, and statically declared plugin entry points. Resolve only targets supported by the selected sources and configuration. | Retain live definitions reached through aliases, constructors, exports, and registration. Report unused controls beside them. Retain finite possible targets with evidence. Mark coverage incomplete when custom import hooks, opaque exports, or dynamic loading leave an unbounded target set that affects non-use. | [#42](https://github.com/eddiethedean/skarmory/issues/42) |
| Python frameworks and test discovery | Extend pytest and FastAPI coverage from Phase 0.2. Model Django URL configurations and view registration, Flask routes and blueprints, and the additional framework contracts required by the inventory. The corpus already includes Django signals and management commands, Celery tasks, SQLAlchemy models and listeners, Pydantic lifecycle hooks, and unittest discovery. | Test active registrations, inactive modules and blueprints, and unrelated decorators with the same names. Surface unresolved registrations that could affect a non-use finding. | [#43](https://github.com/eddiethedean/skarmory/issues/43) |
| Unused Python dependencies | Implement `SKY-U005` for direct runtime declarations in `pyproject.toml`, requirements files, `setup.cfg`, and statically readable `setup.py`. Follow bounded requirements includes and recover declarations from supported source manifests referenced by compiled locks. Resolve usage through imports, framework and tool configuration, and statically identifiable command invocations. | Test nested includes, generated locks, and exact setuptools declaration lines. Cover import names that differ from distribution names, production, test and type-checking use, and configuration-only and command-only use. Keep build requirements, extras, constraints, and transitive pins outside the pinned runtime findings. An install command alone supplies no usage evidence. Abstain when unresolved inputs or dynamic uses prevent a reliable finding. | [#44](https://github.com/eddiethedean/skarmory/issues/44) |
| Grep verification | Search selected sources and supported configuration with a bounded verifier. Record textual matches as possible-use evidence with their locations and resolved symbol owners. Apply the profile defaults below. | Cover lookalike names, comments, strings, and supported dynamic references. Verify that a retained root reached from configuration keeps its reachable callees, including with a warm verifier cache. An empty search or an exhausted budget cannot establish non-use. | [#47](https://github.com/eddiethedean/skarmory/issues/47) |
| Runtime evidence | Import trace and coverage artifacts. Verify revision, source fingerprints, and observed locations for native evidence, and handle legacy trace inputs under the compatibility policy below. Offer explicitly requested Python collection through a separate integration. | Cover fresh, stale, malformed, mismatched, and legacy inputs. Unobserved execution cannot establish non-use. Static CLI scans remain independent of Python and execute no target code. | [#48](https://github.com/eddiethedean/skarmory/issues/48) |
| Git diff, baselines, and gates | Build findings from the full selected head snapshot before changed-line filtering. Compare complete base and head analyses for impact mode, including changes to unchanged code. Add versioned baselines and a configurable dead-code gate. | Remove a caller while leaving its callee unchanged. Check stable identity across line shifts, already-dead symbols, incomplete base and head snapshots, and stale baselines. Test strict and non-strict verdicts independently of scan coverage. | [#49](https://github.com/eddiethedean/skarmory/issues/49) |
| Dead-code cleanup | Produce a review queue and read-only patch previews for eligible findings. Implement explicitly requested edit application and rollback where required by upstream tests. Define effects and applicability per transformation and attach a source fingerprint to each preview. | Cover a safe preview, an import or definition with observable effects, and source changes after the scan. Revalidate the fingerprint before applying a patch. Exercise pinned Python cleanup assertions; defer TypeScript-specific cases to Phase 0.7. | [#50](https://github.com/eddiethedean/skarmory/issues/50) |

### Unreachable Python statements

`--quality` and the SDK's `enable_quality=True` also check for statements
that follow an explicit `return`, `raise`, `break`, or `continue` in the
same Python suite. The bounded `SKY-UC001` check reports the first such
statement at its original location. A decorated definition uses the line of
its `def`, `async def`, or `class` header, where an inline Skylos ignore also
applies. The check respects configured rule ignores.

### Project wildcard imports

The Python resolver follows selected source providers through direct,
relative, and chained imports. It expands a proven public namespace or
literal `__all__` and selects supported static guards in execution order.
Reads from reachable consumers can retain the exact original import through a
chain of re-exports. The report records that evidence as
`wildcard_binding_read`. Closed package initializers can expose their own
public functions, with each function's calls analyzed independently.

Ambiguous source identity, cyclic provider initialization, opaque exports, and
unresolved writes keep coverage incomplete. Dynamic execution of arbitrary
input through `exec` or `eval` remains unscored in the
`python-exec-namespace` corpus case.

### Rendered documentation and public API evidence

Phase 0.3 treats supported Sphinx autodoc directives, MyST Python roles and
directives, and mkdocstrings module selections as possible external API use.
The report keeps the resolved symbol identity and lists the rendered page in
`dead_code_evidence.symbols[].documentation_sources`. Only selected public
members are retained; explicit exclusions, private names, unrendered neighbors,
literal markup, and changelog references remain controls. This evidence is
separate from source declaration locations and does not imply that the callable
was executed.

### Python type parameters

The Phase 0.3 dead-code profile recognizes Python 3.12 type aliases and
generic classes and functions, and Python 3.13 type parameter defaults.
Its native parser uses the Python 3.13 source grammar on every supported
SDK interpreter and in the standalone CLI. The Phase 0.2 profile keeps
its Python 3.11 grammar.

Type parameter names belong to their declaration. Bounds, type parameter
defaults, annotations, and generic class bases use that scope. Decorators
and ordinary function defaults use the surrounding scope. The release
inventory separately qualifies a default injected into the original
CPython 3.12 AST and a default written in Python 3.13 source.

Reading a type alias's value can execute its deferred expression. Bounded
calls reached this way are attributed to the reader. Type metadata read
from another module uses the declaration module's completed bindings.
With the pinned Skylos revision, a bound name rebound after the declaration
can leave the new import marked unused even though CPython reads it. The
native profile retains the new import in this case.

### Python stubs and windowed scripts

The preview selects `.pyi` and `.pyw` files alongside `.py`, including
explicit file targets, and accounts for each selected file in coverage.
Stub declarations keep their source locations and lexical bindings. The
unused checks omit module and class declarations with annotation-only or
literal annotated values, ellipsis assignments, functions with ellipsis
bodies, and classes made up of declaration-only suites. This includes
conditional class declarations guarded by static expressions. Concrete stub
implementations and their local bindings retain the ordinary checks. Runtime
`.py` and `.pyw` sources use the same rules for placeholder bodies and
annotation-only bindings. Reads of a module binding also count for its
annotation-only declaration. Windowed scripts retain the names in their
own explicit `__all__`.

Runtime and stub siblings have distinct source identities. Runtime imports
use the implementation when present, while imports within stubs can resolve
declarations in selected stub modules. References in stub guards count as
possible uses. Normalized file facts preserve
declaration policy across cache states and worker counts, and one leading
UTF-8 byte-order mark is removed before parsing.

### Core Python reachability qualification

The core source replay runs the pinned recursion, cross-module aliases,
definition-time calls, explicit exports, wildcard reads, and parse-failure
assertions against Rust reports. The installed SDK replay includes the
original package-name controls and preserves the distinction between positive
package entry-point evidence and negative reachability evidence.
For a complete source graph, the engine records when a package call has no
reachable caller alongside any evidence that retains the declaration.
Opaque callbacks and lookups on known modules or instances retain their
finite callable targets with uncertainty evidence. An independently proven
call still establishes liveness. The ledger records live and uncertain
evidence counts separately. An unresolved call keeps its coverage diagnostic
at the source location. An opaque `__all__` keeps possible exports and their
possible callees without supplying a certain execution path.
An unresolved module `__getattr__` that returns one unshadowed source
function retains that function as a possible callback. A bounded package
initializer can export public functions declared by its own wildcard-imported submodules.
The replay checks recursive references and same-name attributes against the
source graph, including unresolved calls through shadowed or conditional aliases.

Native discovery also agrees with both pinned backends for the empty
directory, single Python source, nested exclusions, and frozen package
controls. The mixed-extension control admits the exact Python, Go,
TypeScript and TSX allowlist without invoking language analysis.
Directory scans in a Git worktree retain tracked sources and account for
ignored untracked sources as exclusions. Explicit file targets and configured
force-includes can still select an ignored Python source. The pinned source
admission replay exercises the exact byte limit, excess bytes, and symlinks
through the native snapshot reader.

Complete project scans report the number of unused parameters hidden by the
confidence filter when a signature-capped finding would otherwise be listed.
Lowering the threshold to 50 restores those findings, with the signature
confidence factor recorded separately from their findings classification.

Complete directory scans expose a static import graph summary under
`analysis_summary.static_import_graph`. The summary records conventional
entry modules, modules from static package metadata, and modules disconnected
from those roots through the selected import graph. These observations are
separate from unused-file findings and runtime reachability. The gate also
replays the original synthetic module graph inputs against the native model.
Phase 0.3 reports also group listed findings under `analysis_summary.by_directory`.
Each row counts findings and distinct files after listing and workflow filters.
Rendered reStructuredText calls on known module instances retain the resolved
public method with possible-use evidence and the admitted documentation path.

The standalone smoke replay stages the six original files and checks complete
native coverage at each original confidence threshold across cache states
and worker counts. Its findings cover basic unused code, test and magic
methods, and public functions and imports in a bounded package initializer.
The pinned
package-service-layers benchmark exercises a standard-library UUID call
and a dictionary read whose reachable callers all supply fresh literals.
The frozen Skylos
package diagnostic records coverage and findings from the accelerator and
Python fallback independently, along with hashes of the exact package
inputs. The two reference backends agreed on the original mixed-language
finding comparison and its Python projection. The frozen Linux reference
build supplies the pinned Skylos Go engine to both reference backends.
The local native replay selected all 1,065 Python sources and extracted
251. The frontend lowers bounded set literals and models a single builtin
exception handler around a bounded statement. List and tuple displays can
expand fresh builtin sequences, stable tuples, and exact strings. When an
operand or item count exceeds the model, the report locates the expansion.
The frontend also lowers explicit f-string conversions and bounded literal
format specifications. The analyzer resolves `__str__` and `__repr__`
for selected source receivers and reports formatting it cannot model at
the original operand.
The analyzer resolves bounded builtin slices with Python index ordering and
dictionary unpacking with fresh literal dictionaries and exact string keys.
Chained ordering, identity, and equality comparisons preserve operand order
and short-circuit after a proven false comparison. Unresolved operands and
dispatch retain source-located coverage errors.
Optional top-level provider imports paired with the same fallback binding preserve both
possible reads under a builtin `ImportError` handler. A reached local
fallback call contributes possible-use evidence. Selected sources and shadowed
handlers are checked before that evidence is accepted.
Python syntax failures retain the native message and source location in
`coverage.issues`. SDK scans of the full reporting scope use the Skylos syntax
error fields in `analysis_errors`, including the interpreter version and absolute source
path. Changed-file and Git diff reports keep project-relative diagnostics.
An incomplete scan records why a grade is unavailable.
A resolved standard-library `TypedDict` accepts a literal `total` flag and
retains its declared fields. A fresh annotated local dictionary preserves an
adjacent store with a literal string key and scalar value.
Unsupported constructs in the other 814 sources still block candidate
finding parity.

### Unused Python dependencies

Enable Python `SKY-U005` with `skarmory --profile skylos-0.3 --quality .`,
`--select SKY-U005`, or the CLI configuration key `quality_enabled = true`.
The SDK uses `analyze(path, profile="skylos-0.3", enable_quality=True)`.
`--quality` adds this rule to the Python dead-code scan. `--select SKY-U005`
runs the dependency rule on its own.

The declaration inventory reads PEP 621 runtime dependencies, conventional
requirements inputs, `setup.cfg` and static `setup.py`. Requirements includes
stay inside the manifest root. The scanner follows ordinary direct inputs
and recovers inputs from pip-compile or uv compiled text locks via source
annotations, a supported compiler header, or the sibling `.in` file. Compiler
headers can identify `pyproject.toml` as the direct source. Findings use the
original declaration line. Constraint roles carry through nested includes and
compiler options.
An explicit root requirements file governs its include tree. The conventional
`requirements/` directory is a fallback when neither root input exists.
Build and setup requirements, constraints, lock pins, optional extras and
dependency groups are outside the runtime inventory. A native opt-in for
optional groups remains planned.

The rule counts static Python imports, including test and type-checking use,
literal import calls, selected Django and Sphinx settings, package entry
points, and supported pytest, mypy, and flake8 configuration. It also reads
static command invocations in Procfiles, Dockerfiles, Compose files, Makefiles,
and tox configuration. An install-only command supplies no use evidence.
Distribution matching uses normalized names and a bounded table of known
import and console entry names. Static scanning uses only project inputs and
executes no target code. Mappings that would need installed package metadata
or network resolution are outside this scope.

JSON reports findings in `quality`, positive references in
`dependency_usage_evidence`, and rule coverage in
`analysis_summary.unused_dependency_analysis`. When the rule runs,
`declarations` in that summary records the normalized runtime dependency names
and the project name when available. The outcome and reasons describe coverage.
Reported findings keep their manifest line. For a declaration above the
report directory, the finding uses the report directory and line zero. SARIF
omits the location for this fallback. The rule abstains when a source, include
or dynamic import prevents a reliable absence claim. Ambiguous providers only
block the affected distributions. Explicit single-file scans and scans without
eligible Python sources record that the rule did not run. These limits
affect aggregate coverage and strict exit status. A rule ignored in project
configuration is outside the requested coverage.

The pinned reference can read installed distribution metadata and tries
additional standalone requirements files even when a root requirements file
exists. Skarmory uses the selected project snapshot and its declaration roots
for reproducible results. In the reviewed directory fallback case, Skylos
reports a pin reached only through a nested constraint. Skarmory excludes
that pin. For relative `importlib.import_module` calls, Skarmory resolves
literal packages and abstains when it cannot resolve the package. The pinned
reference can report those distributions as unused. The compatibility report
keeps the upstream `SKY-U005` shape and tool, plugin, driver, and type-stub
exemptions.
[Pinned declaration and location cases](https://github.com/duriantaco/skylos/blob/87978e69adf91b3811e97b00c40aa39d7937cd94/test/test_setuptools_declarations.py#L378-L421)
· [Pinned configuration and command evidence](https://github.com/duriantaco/skylos/blob/87978e69adf91b3811e97b00c40aa39d7937cd94/test/test_requirements_includes_and_unused_deps.py#L167-L223)
· [Pinned mapping references](https://github.com/duriantaco/skylos/blob/87978e69adf91b3811e97b00c40aa39d7937cd94/skylos/core/python_distributions.py)
· [Pinned no-location case](https://github.com/duriantaco/skylos/blob/87978e69adf91b3811e97b00c40aa39d7937cd94/test/test_vibe_rules.py#L786-L806)

Non-Python dependency and mixed npm integration assertions are assigned to Phase 0.7.

## Shared analysis and interface contracts

- Feed language-specific facts into the shared Rust analysis pipeline. Keep
  source discovery, declaration identity, reference resolution, and reachability
  explicit. When a selected frontend is unavailable or an unbounded reference
  can affect non-use, report incomplete coverage with the affected scope and
  cause. Retain finite possible targets with uncertainty and evidence.
- Store versioned file-local facts. Rebuild project resolution from the selected
  snapshot, effective configuration, and supplied evidence. Check frontend,
  grammar, and fact schema identity before reusing cached facts. Exercise an
  unchanged consumer after a provider, export, project manifest, or entry point
  changes.
- Keep native CLI and SDK options equivalent for shared analysis. Before adding a
  public option, document its default, input scope, output fields, and operational
  errors. Preserve Phase 0.2 interfaces or introduce a versioned schema or
  explicit opt-in where additional behavior requires a contract change. Keep
  stronger native semantics and reviewed compatibility differences visible.
- Preserve the source snapshot through analysis, filtering, and patch preview.
  Native gates require complete analysis of their declared scope. Filtering,
  suppressions, baselines, and runtime evidence must preserve coverage failures.
  Revalidate edit inputs and proof dependencies before applying or rolling back
  an explicitly requested change.

### Bounded Python ordering guards

The Skylos profiles analyze both branches of a single `<`, `<=`, `>`, or `>=`
guard when its operands have bounded scalar behavior. Comparisons that could
invoke a selected class hook report incomplete coverage when reached. This
supports the pinned recursive-group and caller-edit cases. [#52](https://github.com/eddiethedean/skarmory/issues/52)

The compatibility report groups an unused Python method under its already
reported unused owning class. The grouped method is still recorded as a
suppressed non-use finding, and a method of a retained class still receives
its own finding.

### Bounded Python framework discovery

The `skylos-0.3` profile uses resolved imports for the framework identities in
these models. A selected Flask app can register routes, request and context
callbacks, and error handlers directly or mount a blueprint. Blueprint callbacks
require the mount to be reached. A unique conventional CLI factory that
returns a resolved Flask app contributes possible-use evidence. Local teardown
setup helpers can receive that app through a resolved call. A bounded
zero-argument factory call can return one fresh Flask app through local aliases.
Defaulted factory parameters are supported when the factory can allocate the app
without consulting them. A closed module initializer that stops on a proven
missing binding or incompatible decorator receiver contributes no later
registrations. This includes a factory call that fails argument binding or
reaches an unbound name before any application mutation. A fresh generator
used immediately as a decorator receiver cannot register the callback.
Selected importers of a failed module retain incomplete coverage. The scanner treats
literal `g.pop(key, None)` as empty only when the selected code establishes
that the context key has no writers or opaque access. A resolved Flask-Login
manager records reached loader and error callback registrations through its
actual provider methods. A registered blueprint exported by a package can
supply callbacks through a child import when initialization order is proved.
[Flask registration APIs](https://flask.palletsprojects.com/en/stable/api/)

A regular package in a nested service resolves absolute imports against its
own source root. Services can use the same package name while retaining
only the callbacks they register. A missing local submodule keeps coverage
incomplete when the registration depends on it.

A conventional module-level `create_app` factory that returns its resolved
FastAPI instance contributes possible deployment evidence. A plain async
function used as a lifespan provider does not enter its coroutine body.
Source-owned no-op ASGI middleware receives possible-use evidence and leaves
an ignored `dispatch` option unrooted.
FastAPI activation bounds the expansion of resolved synchronous calls from
application initializers. Repeated call sites on an acyclic path consume the
call-event budget. An exhausted budget preserves declaration information,
reports incomplete coverage, and withholds activation through the affected
initializer.
[Uvicorn factory setting](https://uvicorn.dev/settings/#application)

FastAPI supports imperative endpoint registration and literal `Depends` or
`Security` dependencies in defaults, `Annotated` parameters and imported type
aliases, and route and router registration options. App-wide dependencies apply
to selected API routes. The analyzer also resolves selected HTTP middleware and
exception handlers and async context-manager lifespans for active apps and
included routers. A custom app lifespan supersedes that app's startup and
shutdown hooks. Constructor startup and shutdown callbacks on included routers
remain eligible when a merged default lifespan invokes them. FastAPI versions
before 0.137 copy routes at inclusion. Newer versions retain the router and
can expose routes added later. Set `fastapi_router_mode` under `[dead_code]`
in the Phase 0.3 configuration to `snapshot` for the older deployment or
`live` for the newer one. The analyzer uses the config for the application
construction site. The default `auto` reports incomplete coverage when the
two models can select different routes or postponed dependencies.
The selected mode resolves bounded initializer order and does not infer a
deployment version from the scanner's own environment. Unproven order stays
incomplete. In live mode, later routes can become visible while startup
callbacks still come from the lifecycle list captured at inclusion. It retains constructors of resolved class dependencies. The preview resolves bounded
leading wildcard imports from the supported FastAPI and typing export tables.
Unmodeled FastAPI wildcard names and opaque namespace inspection leave coverage
incomplete.
Router discovery bounds work across the reachable graph and visits shared
routers once before evaluating inclusion order. Unexecuted owners contribute
no inclusions. A cycle in live snapshot evaluation or exhaustion of a graph
budget leaves coverage incomplete.
When a nested regular package shadows a root package, the preview can prove
that a specific missing submodule stops a FastAPI initializer. This requires
an inert package initializer, a closed import prefix and a verified package
directory. Excluded modules, opaque extensions and consumers of the failed
initializer preserve incomplete coverage. The optional
`analysis_summary.fastapi_route_declarations` field records identified route
declaration locations separately from activation evidence.
For a mounted FastAPI WebSocket route with a capture-free path and one
required unannotated parameter, the preview can prove that a handler that
only awaits `accept()` on that query argument stops at the attribute lookup.
The handler keeps its registration evidence, and independent unused
definitions remain reportable.
[FastAPI router inclusion release notes](https://fastapi.tiangolo.com/release-notes/#01370-2026-06-14) · [Lifespan events](https://fastapi.tiangolo.com/advanced/events/)

A source-owned, inert root Django or Celery package can prove that the
initializer stops at a missing provider. This requires a checked package
directory and an import before any executable initializer work. Consumers of
the failed module retain incomplete coverage.

Django model relationship field subclasses have no class-creation callback
for rendering choices. A bounded relationship field assignment can construct
the default lazy choices with `queryset=None` and retain a public form's
label override as a protocol declaration. Rendering still needs a separate
execution path.
[Django relationship fields](https://docs.djangoproject.com/en/5.2/ref/forms/fields/#fields-which-handle-relationships)

FastMCP records possible-use evidence for tool decorators applied through a
resolved server and a bounded project wrapper. Plain identity, caching and
forwarding decorators retain their own execution evidence. Duplicate tool
names use the first reachable registration when declaration order is known.
Unresolved decorator effects and ambiguous registration order leave coverage
incomplete.

Django URL discovery follows a reachable, recognized launcher. An explicit
management `--settings` option takes precedence over the launcher's environment.
The environment starts with the scan process's `DJANGO_SETTINGS_MODULE`. A
literal assignment to the genuine `os.environ` entry overrides it, and
`setdefault` fills an unset entry. With an explicit settings module and
literal app and URL configuration, a launcher-free scan records possible
reads of closed uppercase settings declarations. The proof follows effective
named and finite wildcard imports back to their source values and respects
the selected configuration branch. Application startup and URL dispatch
require their own evidence.
Without a reachable launcher or environment
selection, one conventional `package.settings` module with literal `INSTALLED_APPS` and
`ROOT_URLCONF = 'package.urls'` can describe an externally configured project
when the sibling URL module imports the genuine Django URL API and defines
bounded `urlpatterns`. This models registration if the configuration is used.
Ambiguous configurations do not establish activation. Discovery resolves
the selected settings module's `ROOT_URLCONF`, literal `urlpatterns`,
`path` and `re_path` registrations, and literal `include` modules. Registered
class-based views reach their effective `setup()` hook. Function views can
reach a source-owned provider method when a fresh object receives a provider
selected by a literal argument. A direct path can supply a literal string
keyword or let the view use its literal string default. Captures, include
arguments, and unbounded callers keep this dispatch unresolved. Calling a generator view
creates the generator and leaves its body dormant. If a view’s defining module
cannot finish initialization, the selected registration remains incomplete.
Unresolved URL registrations in active URL modules produce coverage diagnostics.
An initializer with a proven invalid URL call cannot finish constructing
its URL table. The preview follows a final literal list's direct `clear()`
and indexed `URLPattern.callback` edits in a closed initializer. Opaque options,
escaped table edits, and selected imports of a failed URL module leave coverage
incomplete.
In a closed URL initializer, an unbound final call stops before Django can
serve the constructed table. A selected module that builds a private table
without exporting `urlpatterns` contributes no callbacks when the namespace is
closed. A source-owned function whose code is replaced by a compatible no-op
contributes no original body when its only external consumer is the closed URL
table.
Closed literal URL tables can form a finite set of possible callbacks when their
named converters are registered by the same initializer. The proof checks the
route captures and callback signature. Unknown converter names, table escapes,
and unresolved registrations retain coverage diagnostics.

In closed source modules, Django lookup follows a local metaclass that
returns a different class or installs a source method before calling
the built-in class constructor. A subclass with a proven single base can
inherit the namespace rewrite. Opaque metaclass hooks leave coverage incomplete.

For a resolved local `INSTALLED_APPS` sequence, startup also loads selected
application modules, their models modules, and the `ready()` hook of a resolved
AppConfig. It accepts explicit config class paths and resolves default selection
in a local `apps.py`. A reached `ready()` hook retains an unconditional
import that establishes a resolved signal receiver. The report records this
import-time registration separately from ordinary binding reads. A
management launcher exposes local `BaseCommand`
subclasses named `Command` in the installed apps' public
`management/commands` modules. Earlier installed apps take precedence when
command names collide. A literal argument list limits discovery to the chosen
command. An unresolved app or command export produces incomplete coverage.
Command-specific help can construct the command and run argument setup before
exiting. The built-in command listing and version paths need no local command.
A literal `call_command` after a resolved `django.setup()` in the same scope
uses programmatic dispatch through parser setup and `execute`.
The selected command follows its effective lifecycle after module initialization.
A module-level call to a resolved source installer can update the selected
command's handle or copy compatible inert code to a captured handle. The
supported installer has one parameter and one literal `setattr` operation.
Ordered writes through the command module's own globals dictionary or module
object can replace the export before Django reads it. Later ordinary assignments
can replace it again.
Loading a command honors an ordered replacement of its resolved `handle` code
with a signature-compatible inert body. Captured aliases observe the same
replacement. Reading code metadata does not execute the method.
Proven construction or argument setup failures leave later stages dormant.
Custom dispatch that may delegate through an unresolved path produces a coverage
diagnostic. An isolated command module does not establish an installed app.
An activated command can forward an autoreload callback through a resolved
bound method or captured bound alias. Argument binding accounts for the
implicit receiver. A bounded instance write preserves the original bound
method if capture happened first. Stock command dispatch can bind required
literal parser options and pass them through `handle` to an autoreload
callback. Unresolved parser or argument effects keep coverage incomplete.
An explicit call on a resolved `BaseCommand` instance can identify `handle`
parameters as part of its callback contract. Bounded zero-argument Manager
and QuerySet construction follows actual initializer hooks. ORM operations
need separate call or activation evidence.
[Django management implementation](https://github.com/django/django/tree/stable/5.2.x/django/core/management)

Django `RunPython` operations preserve possible declaration use of resolved
forward and reverse callbacks. Parameter evidence covers the two positional
arguments Django supplies. Constructing the operation does not execute the
callback. The analysis stops before registration when a closed initializer
fails while replacing the callback or evaluating a source-owned, invalid
consumer. [Django migration operations](https://docs.djangoproject.com/en/5.2/ref/migration-operations/#runpython)
An effective `Migration` class backed by Django's migration base in a regular
app's conventional `migrations` package also receives possible declaration
evidence for the class and its standard metadata. Migration execution requires
separate activation evidence. [Django migration loader](https://github.com/django/django/blob/stable/5.2.x/django/db/migrations/loader.py)

The analyzer resolves local classes and functions named by effective authentication,
storage, logging, and Django template settings. Bounded backend methods and
context processors contribute possible-use evidence. The model follows named
imports, locally defined class inheritance, and finite setting alternatives.
A unique conventional settings package with literal application and secret-key
settings can describe an externally selected configuration. Storage and logging
entries use their effective dictionary keys. Bounded literal list and
dictionary edits follow initializer order, including directly called local
helpers, reassignments, and named imports in finite conditional branches.
The authentication backend list supports literal augmentation, repetition,
and item edits in the selected settings module. Proven invalid list operations
and unbound backend replacements can stop initialization before Django consumes
the setting. A closed source
decorator can replace a backend class with another initialized class or
discard a hook without executing its body. Source importers of a mutated list
and unresolved mutations retain their coverage diagnostics. Selected Django
middleware with a plain constructor and a request method forwarding the
framework continuation contributes possible-use evidence. Middleware with
opaque constructor or request behavior retains an incomplete dispatch diagnostic.
A single selected middleware around an empty, source-resolved URL table can
normalize the built-in request path and record it under a literal metadata key
when the default error handlers and request setup remain effective.

The preview recognizes stdlib `logging.config.dictConfig` consumers with bounded
module initialization. It follows literal formatter and filter declarations,
ordered dictionary edits, aliases, and eligible one-argument mutation helpers.
For source-owned instances used only by that initializer, it follows
constructor defaults, field edits, and reached method calls. Type guards over
known values account for reached `os.PathLike.register(dict)` calls and
short-circuiting. A closed initializer that imports genuine
`logging.config` before `os` can resolve a subsequent literal dictionary
`PathLike` guard on CPython 3.11 when a passive local `os.py` lacks the
`os.path` required by logging initialization. A competing logging import
or another effectful project initializer leaves regular import resolution
in place. A proven unbound name in the initializer can prevent later
configuration from running. Effective Django logging configurations can
select source subclasses of stdlib filters and formatters with the default
constructor. Selected formatter overrides can format a standard log record
and serialize its literal string fields. An opaque configuration or consumer
leaves coverage incomplete.

Django supports zero-argument construction for a direct source model with a
literal app label and the provider's implicit primary key after selected
startup. Explicit fields, constructor arguments, and dynamic class changes
remain outside this allocation model. A call to the inherited manager
`all()` reaches a resolved source `get_queryset` override with the manager
as receiver.

Wagtail settings registration supports direct subclasses of the standard site or
generic settings base and a literal registration icon. The analyzer also
recognizes bounded Wagtail StructBlock and StreamBlock field declarations and
literal block metadata. Direct concrete Page, Orderable, and Task models
retain bounded model fields and options. Documented page preview and task
permission callbacks can receive possible-use and parameter evidence.
The Wagtail 7.2 snippet registry can retain literal list-display and sort-order
options from a direct SnippetViewSet with a resolved Django model. The report
keeps configuration use separate from view dispatch.

Resolved Celery Redis backends, Django admin list filters, and django-storages
S3 backends receive possible declaration evidence for their documented class
attributes. The declaration leaves constructor and callback execution to the
call analysis. The generic django-storages base supports a zero-argument call
when the inherited empty defaults and ordinary attribute lookup are preserved.

The selected Django `STORAGES` mapping can name a direct, uncustomized
`ManifestStaticFilesStorage` subclass. A selected DRF
`DEFAULT_PAGINATION_CLASS` can retain stock `PageNumberPagination` options
for a literal page-size query parameter and limit. Calls to a direct
`APIException` subclass retain literal defaults used by the inherited
constructor when the corresponding arguments are omitted or `None`.
Related controls cover project-local lookalikes, provider aliases, and unknown
constructor behavior.
[Celery Redis backend](https://docs.celeryq.dev/en/v5.5.3/_modules/celery/backends/redis.html) ·
[Django admin list filters](https://docs.djangoproject.com/en/5.2/ref/contrib/admin/filters/) ·
[django-storages base and S3 settings](https://github.com/jschneier/django-storages/blob/1.14.6/storages/base.py)

The native analyzer also records possible declarations for selected standard
library visitor and protocol overrides, literal integer `ctypes.Structure`
layouts, DRF field error tables and view options, and Guardian model admin
options. The DRF token-view scope declaration requires a resolved
`ScopedRateThrottle` on the class. Calls, unsupported layout expressions,
and unrelated options retain their existing evidence and coverage rules.
[DRF throttling](https://www.django-rest-framework.org/api-guide/throttling/#scopedratethrottle) ·
[Django Guardian admin](https://django-guardian.readthedocs.io/en/stable/api/admin/)

The Phase 0.3 profile can index bounded external class declarations from
dependency source. For a directory scan, the first project virtual environment
with a supported site-packages layout supplies dependency roots. Otherwise
the CLI accepts ordered `--dependency-root` site-packages or dist-packages paths,
and the SDK forwards matching entries from its interpreter search path.
Selected local packages keep precedence. Vendored directories inside the
project remain outside the dependency index.

The index follows supported imports, re-exports, aliases, and single-base
inheritance without executing package code. It records matched project
overrides as possible declarations. Ordinary inherited construction can
complete when the source metadata resolves the default lifecycle. Opaque
initializers, class creation, and constructor behavior remain incomplete.
The optional `external_dependency_roots` report field lists roots whose
source was read. Dependency files stay outside project findings.

Resolved Traitlets configurable classes support zero-argument text trait
declarations and their named default, validation, and observation hooks.
The analyzer records possible declarations when a named trait resolves.
Zero-argument construction is supported for a bounded configurable
lineage with the provider's empty config and known declarations. Construction
registers hooks. A trait operation or independent call can activate their bodies.
An ambiguous default or unmodeled setup keeps coverage incomplete.
[Traitlets callbacks](https://traitlets.readthedocs.io/en/stable/api.html)

A module-level optional import can select a plain class from an
`except ImportError` handler when source discovery proves the requested
member is absent from an inert, selected regular package. This proof
uses the verified directory snapshot, including opaque import candidates.
An unresolved package, an active initializer, or a present member keeps
coverage incomplete.

Mounted Django DetailViews with resolved model and template context retain
possible references to source model methods. The preview follows selected
Django template directories, literal inheritance and includes, and supported
template scopes. Bounded pathlib paths start at the file that defines them,
including settings imported from another module. The preview applies file
exclusions and requires resolved loader settings and context. Unsupported
markup in a selected template produces a coverage diagnostic.
Mounted class-based views follow resolved construction, setup, and request
dispatch. A source override controls its own dispatch. Default dispatch uses
the effective HTTP method list and Django's implicit GET handler for HEAD.
[Django generic views](https://docs.djangoproject.com/en/5.2/ref/class-based-views/generic-display/) · [Django template API](https://docs.djangoproject.com/en/5.2/ref/templates/api/)

A supported Django form validation call retains possible `clean` and
`clean_<field>` callbacks from its effective field table. The preview
follows supported inherited fields, `None` masks, and literal ModelForm
field selections. Plain `Form` instances use literal edits to `base_fields`
or `declared_fields` made before the instance copies its field table. A
resolved Form or ModelForm initializer can add literal fields to its own
instance after forwarding its arguments to the framework initializer.
A direct source Widget selected by an effective field table can receive
possible validation evidence for its value-from-data method and the arguments
Django supplies. Other dynamic field tables or validation dispatch produce
coverage diagnostics.
A plain source ModelForm on a known model retains literal `Meta.help_texts`
when Django's stock metaclass reads the options.

A literal CharField constructor with a direct source converter can register
the converter as part of a source model's field declaration. Its contract
retains the parameters Django supplies when adapting database results.
Declaration evidence does not imply that a query ran.

A first zero-argument Celery logging setup on a stock application can
retain an earlier same-module `@setup_logging.connect` receiver as possible.
The bounded proof accepts plain synchronous receivers with a keyword
argument collector. Receivers imported before setup require cross-module
ordering, so that path reports incomplete coverage. Custom applications and
opaque setup also keep incomplete coverage.

Selected Django startup accepts the standard auth, content types, and session
apps and their explicit default AppConfig classes. Discovery continues through
the source-owned apps in the same installed list.

A literal `get_format("DATE_FORMAT", lang=...)` call after selected Django
startup can retain the requested source format from a single literal
`FORMAT_MODULE_PATH`. The bounded lookup supports stock English and French
locales with a verified regular package path. Dynamic settings, packages and
lookups keep incomplete coverage.

Django admin discovery follows installed apps when `django.contrib.admin` or
`AdminConfig` is selected. `SimpleAdminConfig` leaves the per-app admin modules
dormant unless the selected application imports them. The analyzer resolves
the default site's `register` decorator or method and follows the registered
`ModelAdmin`'s effective literal `list_display`, `readonly_fields`, and `actions`
entries that select local callbacks. The registered list-select-related
override receives the request through its positional callback contract. A
local getter can supply a literal
display or readonly list. `@admin.display` and `@admin.action` attach
metadata to a callback. A loaded registration with opaque options or an
unresolved condition produces a coverage diagnostic.
An empty `admin.py` inside a package is treated as a convention in projects
that import genuine Django. The filename alone does not retain definitions.
[Django admin discovery and options](https://docs.djangoproject.com/en/5.2/ref/contrib/admin/#discovery-of-admin-files)

A reached Django autoreloader call retains the callback bound at the call
site. Rebinding the provider, conditional calls, and unresolved callbacks
preserve their corresponding uncertainty.

Django signal discovery follows modules loaded through the launcher or selected
project configuration, including imports in an installed app's `ready()` hook.
It resolves selected Django signal providers, direct `Signal()` instances, and subclasses that inherit
Django's `connect()` method. It accepts `@receiver`, a stored receiver
decorator, and `connect()`, including the named signal and callback arguments
and literal lists or tuples of signals. A local signal with a resolved Django
`connect()` method can establish registration. Registrations inside unresolved
branches contribute possible-use evidence. A source signal subclass can
forward a callback through a source helper that registers it with a resolved
standard signal under a literal environment guard. That registration remains
possible. A proven registration
whose module is outside the known load path of an externally configured project
contributes `django_signal_unknown_loading` possible-use evidence. Opaque
registrations in loaded modules and registrations without a selected setup produce
coverage diagnostics. If a reached entry module imports or calls a startup
helper, registrations in the entry module and its imports are considered
possible. Opaque registrations on those paths also produce coverage
diagnostics. Bound receivers contribute to method dispatch when their
registration is reached. The model does not prove which dispatches occur.
[Django signal registration](https://docs.djangoproject.com/en/5.2/topics/signals/#connecting-receiver-functions)

A reached Django system-check dispatch can retain synchronous checks registered
earlier in the same scope or in a selected module imported directly by that
scope. The bounded model accepts stock `register` decorators and calls, along
with the default `run_checks` arguments and literal tag selections. Matching
checks receive possible-use evidence and retain their framework-supplied
`app_configs` and keyword arguments. Unsupported registration or dispatch
forms and unresolved registration order produce coverage diagnostics.
A selected management `check` command or unresolved command selection reports
incomplete coverage when it can reach project checks outside the bounded
dispatch model.

The profile also recognizes selected Celery task registrations, including
reached `register_task` calls on a resolved app. Bounded Celery backend
configuration tracks the effective provider per app and honors the first
reached backend read. Bounded task routing follows per-app `task_routes`
settings from constructors and updates. Callable entries and resolved import
paths retain possible-use evidence and the supported router argument slots.
Literal routing map keys are task selectors. A configuration subscript write
uses the key resolved at that statement. An opaque key leaves both the earlier
and proposed settings possible and coverage incomplete.
[Celery task routing](https://docs.celeryq.dev/en/stable/userguide/configuration.html#task-routes)

A reached module initializer can load a literal project-root `.gin` file
through the resolved `gin.parse_config_file` API. The profile follows scalar
`selector.parameter` assignments to uniquely resolved `@gin.configurable`
functions declared before the call or initialized by earlier imports. It honors
literal parameter denylists and records possible declaration evidence without
entering the function body. A registration by itself leaves the definition
eligible for unused findings. Missing files, unsupported configuration syntax,
and unresolved or ambiguous bindings leave coverage incomplete.

The profile models passive construction of a single Tenacity decorator with a
literal `stop_after_attempt` argument and an empty `pydantic.validate_call()`
decorator on an unannotated nullary function. Applying these wrappers leaves the
function eligible for unused findings. Calls through the replaced function
require separate execution evidence.

The profile models SQLAlchemy listeners
and declared fields through a resolved SQLAlchemy or SQLModel base, including
SQLModel's literal `table` class option. It recognizes Pydantic model hooks,
unittest tests and lifecycle methods through effective class bindings, and pytest
hooks and fixtures through selected conftest modules or literal `pytest_plugins`
declarations. For an imported unittest case with runnable tests, unittest module
hooks follow the case's defining module. An explicitly overridden class
`__module__` leaves unittest module hook coverage incomplete. pytest can run
xUnit module hooks in the test file that collects an imported case.
In a conventional unselected plugin module, a bounded hook signature and a
resolved pytest import can contribute possible-use evidence.
pytest autouse fixtures also apply to unittest cases collected by pytest. A reachable eager Pydantic
model declaration can execute its core-schema hook during class creation.
A resolved model dump can invoke the selected Pydantic serializers and computed
fields, including a bounded wrapping serializer that delegates through its
handler argument. A definite instance access also reaches the selected
computed field. Ordinary formatted strings preserve operand evaluation and
resolve supported local formatting methods. Typer callbacks and supported Sanic
worker listeners use genuine application objects and reached registration.
The analyzer also records attrs field capture, Pluggy hook declarations, and
Marshmallow schema and hook metadata at their verified declaration sites.
These are bounded models under
[#43](https://github.com/eddiethedean/skarmory/issues/43). The complete pinned
suite mapping and qualification are tracked by the [upstream gate](#required-upstream-test-gate).
The expanded replay still includes unqualified cases in Django command and
signal discovery, FastAPI and Flask registration, and Celery backend selection.
Use the pinned case ledger to assess each contract before claiming parity.

DRF serializer declarations retain the bounded getter selected by a
`SerializerMethodField`, including a compatible source mixin. The getter
receives possible protocol evidence.

Resolved module-level Click `@command()` decorators retain possible callback
declaration evidence. The resulting command object requires a separate
invocation model. A short-circuited call leaves the callback body dormant.
Public Click command overrides and source-owned Celery task libraries can
contribute protocol declaration evidence. Execution evidence requires a reached command or task. A selected Celery app
uses the reached task registration as its execution root. The pinned reporting policy records
unreferenced module helper names of the form `format_*` or `*_name` as
abstentions, with their source locations and symbol names.

The pinned `django-urlpatterns` and `django-signal-receiver` corpus fixtures
omit startup and a qualifying settings/URLconf pair, leaving coverage incomplete.
The standalone `django-class-based-view`, `django-management-command`, and
`django-appconfig-ready` fixtures expect retention without a selected
registration or launcher. The pinned `starlette-add-route` fixture supplies an
`endpoint` keyword to Starlette 1.3.1's `add_route`, which takes `route`.
The installed framework raises before registering the handler. The `python-unittest-lifecycle` fixture expects hooks
to be retained without a discovered test method. These expectations remain
required differences in the reviewed inventory and do not receive pass credit.

The Phase 0.3 report places unused Python bindings in recognized test paths in
`whitelisted` with the reason `test-only path`. This includes the unrelated
helper in `python-unittest-lifecycle`. The default policy recognizes `test`,
`tests`, and `__tests__` directories and conventional test filenames such as
`test_*.py`, `*_test.py`, and `conftest.py`. Test-path policy leaves the dead-code
evidence intact and creates no call or registration evidence.
[Pinned path classification](https://github.com/duriantaco/skylos/blob/87978e69adf91b3811e97b00c40aa39d7937cd94/skylos/constants.py#L165-L211)

The Starlette preview records possible HTTP route use through the supported
`add_route` call on a resolved conventional ASGI application. A resolved
`starlette.responses.PlainTextResponse` call with known text or `None` content
and default response options stays within the analysis model. The aiohttp
preview records the callback captured by a genuine route table decorator.
Mounting and serving an aiohttp table requires a separate activation proof.
Recognized Gunicorn config files contribute possible-use evidence for supported
setting and lifecycle hook declarations.
[aiohttp route tables](https://docs.aiohttp.org/en/stable/web_reference.html#routetabledef)
· [Gunicorn settings](https://gunicorn.org/reference/settings/)

Some pinned Flask and Django lookalike cases deliberately introduce an opaque
replacement and expect a complete report. Skarmory keeps the missing evidence
visible when the replacement can affect reachability. FastAPI fixtures whose
later router registrations depend on the installed FastAPI version still need
a version-specific qualification variant. Review these differences before
claiming compatibility for the affected cases.

### Python shutdown callbacks

In the `skylos-0.3` profile, a reached call to the resolved standard-library
`atexit.register` retains a selected synchronous function or bound method
passed as its first positional argument. Import aliases, finite callback
alternatives, and bare function decorators preserve that relationship. A
declared module-level decorator can forward an unchanged callback to a
resolved shutdown registrar, with literal arguments that fit the callback's
signature. A source factory called with a known scalar can return this
decorator. A bounded identity layer underneath it preserves the original
callback. Shutdown evidence remains possible, including when
the callback reads a helper defined later in the module. A
lexically shadowed provider or callback requires a resolved local binding. The
callback and code reached only through its body carry possible-use evidence.
Forwarded values can supply possible-use evidence for known callable arguments.
Dispatch through a callback parameter needs a separately resolved call target.
An unresolved callback or a shutdown operation outside the bounded model leaves
coverage incomplete when reached. [#118](https://github.com/eddiethedean/skarmory/issues/118)

### Bounded Python receivers and lazy imports

Ordinary constructors and instance methods use the first positional
parameter as the receiver regardless of its name. An explicit
keyword receiver is resolved when the supported signature proves that the name
accepts a keyword. The analyzer retains each finite receiver selected by an
exhaustive `if`/`else` assignment or conditional expression, propagates the
selected child class through inherited methods, and follows a simple `__new__`
that returns one selected class instance. Opaque receiver sources and custom
allocation with an unbounded result still make analysis incomplete.

A literal equality branch in a module's `__getattr__` can return a selected
member through `getattr(importlib.import_module("pkg.provider"), name)`.
The analyzer resolves the loader and member through their bindings and tracks
the selected import's initialization. The bounded model requires selected
package initializers and abstains when attaching a child could replace a
package member. Shadowed loaders and other unmodeled call effects also
leave coverage incomplete. A literal module-name mapping can provide the lazy
dispatch table when the hook checks membership and subscripts that same mapping;
computed or mutated tables remain incomplete.

### Static package entry points

The `skylos-0.3` profile reads package entry-point declarations from the scan
root. It supports PEP 621 script and group tables, Poetry scripts and plugin
groups, `[options.entry_points]` in `setup.cfg`, and literal entry points
passed to a statically identified setuptools or distutils `setup()` call.
Source modules and dotted members resolve against the selected Python files.
A class target retains its public surface. A dotted class member retains the
named member and the class needed to look it up.

Metadata reads use the current snapshot even when Python facts come from the
cache. Invalid or unresolved declarations produce coverage diagnostics.
`setup.py` metadata is interpreted statically. When the script is itself
selected for dead-code analysis, its Python statements follow the ordinary
coverage rules. Statically selected entry points are also listed in
`analysis_summary.dead_code_liveness.rescued` with `package_entrypoint`
evidence. A direct, unshadowed `open(...).close()` statement is treated as an
unrelated external side effect; other unsupported setup-script effects remain
incomplete.

### Bounded Python function namespace reads

In both Skylos profiles, zero-argument calls to the built-in `locals()` and
`vars()` within a function retain the bindings that can be present at the
call site, including captured cells. A namespace that escapes can retain
possible callable targets with evidence, including coroutines and values
supplied by selected callers and executor submissions. Dictionary copies keep
the entries present after argument evaluation and apply explicit keyword
overrides. Unresolved values and escaping results of unsupported namespace
expressions, such as a dictionary union, report incomplete coverage. Length
checks and provable truth tests can read the namespace without exposing its
values. Shadowed names use ordinary call resolution.
Object-argument `vars` and module and class namespace reads remain outside this
model. [#42](https://github.com/eddiethedean/skarmory/issues/42)
In the Phase 0.3 profile, a one-argument call to the resolved built-in
`eval()` or `exec()` within a function treats the local bindings visible
at the call site as possibly read, including in dormant function bodies.
In both Skylos profiles, reachable calls still report incomplete coverage
and withhold unused findings because the text can execute outside the
bounded model. Static analysis leaves the supplied text unevaluated.
[#41](https://github.com/eddiethedean/skarmory/issues/41) ·
[#78](https://github.com/eddiethedean/skarmory/issues/78)

### Grep verification preview

The native CLI enables grep verification with `--grep-verify`. In the native
SDK, pass `grep_verify=True` to `skarmory.analyze`. The Phase 0.2 `skylos`
profile keeps verification disabled by default. Select `--profile skylos-0.3`
in the CLI or `profile="skylos-0.3"` in
`skarmory.compat.skylos.analyze` to enable verification when omitted. Disable
it with `--no-grep-verify` in the CLI or `grep_verify=False` in the SDK. The
Phase 0.3 selector is a preview for this workstream.

The verifier considers selected Python sources and UTF-8 `.yaml` and `.yml`
files in the scanned directories. It reads plain or quoted single-line block
mapping values and sequence items. A project-relative path such as
`workflow.py` can retain module-level functions. A qualified target such as
`workflow:queue_task` or `workflow.py:queue_task` names a specific function.
In Python, a literal member in a built-in `getattr` call can supply evidence
when the receiver and member resolve to a selected definition. Comments and
ordinary Python strings supply no evidence. This bounded subset covers the
pinned YAML rescue case. Skylos also searches other configuration formats and
uses additional text patterns. [Pinned configuration rescue test](https://github.com/duriantaco/skylos/blob/87978e69adf91b3811e97b00c40aa39d7937cd94/test/test_reachability_integration_qa.py#L259-L286)

Matches in `grep_verification_evidence` carry a symbol identity, definition
location, original reference location, and `possible` certainty. Reachability
propagates from the retained definition in the same scan. The Phase 0.3
compatibility report groups evidence by symbol and counts direct rescues under
`analysis_summary.grep_verify`. An empty search contributes no evidence of
non-use. The verifier bounds directory entries, configuration files and bytes,
and the number of references and evidence records. A verification limit
produces a coverage issue and an incomplete scan.

An SDK scan with `changed_files=[]` still resolves supported calls in the
selected Python sources. It skips grep verification for the empty findings
report unless a baseline needs the verified project findings.

The Phase 0.3 SDK accepts the pinned `grep_cache` flag. Skarmory uses the
explicit `cache_dir` option for persistent file-local facts, and rebuilds
verification and reachability from the current scan inputs even with a warm
cache. The pinned SDK flag creates no verification cache files.

### Runtime evidence

Select the Phase 0.3 profile to import runtime observations. By default it
looks for project-root `.skylos_trace` and `.coverage` files. In the CLI,
`--trace-file PATH` and `--coverage-file PATH` select explicit artifacts.
`--no-trace` and `--no-coverage` disable the respective inputs. The Python SDK
accepts `trace_file` and `coverage_file` with the same path behavior, or
`False` to disable either input. Relative paths start at the scan root
(or the containing directory for a file scan).

The reader accepts these formats:

- Legacy Skylos v1 JSON calls with `file`, `function`, and `line`. A call
  must match the selected file, simple function name, and definition or first
  decorator line. A positive `count` is optional.
- A standalone coverage.py SQLite database with `file` and `line_bits`
  tables. The analyzer retains a callable when a reported line matches a
  statement or expression location in its body. Coverage source paths must
  be absolute. The database does not record the base for relative paths, so
  those observations are reported as rejected. Set `relative_files = False`
  in coverage.py's `[run]` configuration to store absolute paths. Bare legacy
  bitmaps without a `context_id` column can also retain a declaration to match
  the pinned compatibility behavior. These unverified hints do not establish
  body execution or retain callees through that body.
- Version 2 JSON with a `revision`, a `fingerprints` map, and `calls` and/or
  `lines` arrays. Line observations contain `file` and a one-based `line`.
  Fingerprints are lowercase BLAKE3 hex digests of the selected file's UTF-8
  content after CRLF and bare CR normalization to LF. Keys are selected
  project-relative paths with forward slashes.

The version 2 revision is the lowercase BLAKE3 hex digest of the source
snapshot. Start the hash with the bytes `skarmory-source-snapshot-v1\0`
(including the terminating NUL). In lexicographic path order, append each
selected file's path length as an unsigned 64-bit little-endian integer,
the UTF-8 path bytes, and the file's 32 raw BLAKE3 fingerprint bytes.
Use the selected files for the same effective scan scope. Both the revision
and the observed file's fingerprint must match to earn verified provenance.

The `runtime_evidence` report field identifies the matched callable,
observed location, artifact, and provenance. It reports declaration-only
matches as `runtime_coverage_declaration`. The grouped
`dead_code_evidence` uses the compatibility event kinds `trace_hit` and
`coverage_hit`. Legacy artifacts are unverified
and contribute possible use. An observed nested callable supplies possible-use
evidence for the scopes that created it. Evidence binds to selected files and
unambiguous locations. The reader rejects symlink artifacts, caps inputs at
1 MiB and 32,768 observations per artifact, and rejects WAL-mode SQLite
databases. A source newer than a legacy artifact cannot supply a match.
Rejections appear in `runtime_evidence_issues`, independently of static scan
coverage. Absence from any artifact supplies no evidence of non-use. Each
scan reads current artifacts even when it reuses cached Python facts.

To collect an unverified call trace explicitly, use
`skarmory.runtime.collect_trace(project)` as a Python context manager around
the workload you choose to run. It records calls on the current thread and
writes `.skylos_trace` when the context exits successfully. Static scans read
artifacts through Rust and run independently of that collection step.

[Pinned trace inputs](https://github.com/duriantaco/skylos/blob/87978e69adf91b3811e97b00c40aa39d7937cd94/test/test_trace_file_analyzer.py) · [Pinned coverage database cases](https://github.com/duriantaco/skylos/blob/87978e69adf91b3811e97b00c40aa39d7937cd94/test/test_implicit_refs.py#L181-L232)

### Dead-code diff, baselines, and gates

Select `--profile skylos-0.3` in the CLI or `profile="skylos-0.3"` in
`skarmory.compat.skylos.analyze`. The CLI uses the local Git executable for
revision and tree data. Static workflows run independently of Python and
read raw Git objects without running checkout filters or repository code.

```sh
skarmory . --profile skylos-0.3 --diff HEAD --format json-ci
skarmory . --profile skylos-0.3 --diff origin/main --diff-mode impact --strict
skarmory . --profile skylos-0.3 --write-baseline .skylos/baseline.json
skarmory . --profile skylos-0.3 --baseline-ref origin/main --gate --require-complete
```

- `--diff REF` analyzes the entire selected project directory, then displays
  findings on added or modified head lines. `--diff-base REF` displays findings
  anywhere in changed files. Both compare working-tree content with the merge
  base of `REF` and `HEAD`. This covers committed, staged, unstaged, and
  non-ignored untracked sources. Omitted `REF` uses `GITHUB_BASE_REF` on
  `origin`, then the `origin/HEAD` symbolic ref, then `origin/main`.
- `--diff-mode impact` also reports newly unused symbols and newly unreachable
  `SKY-UC001` statements on unchanged lines when their rules are enabled.
  Both scans use policy from the base tree, including nested configuration, the
  same explicit operator configuration and flags, and the same expiry date.
  An unchanged symbol finding is matched by rule, relative path, and scoped
  binding identity. The statement rule matches the terminator and column on
  corresponding unchanged lines. A move to a different path can be introduced.
  Impact uses static analysis and disables implicit runtime artifacts on both
  sides. Supplying an explicit runtime artifact with impact is an invocation error.
- `analysis_summary.pr_impact` reports base and head coverage independently.
  Either incomplete snapshot prevents introduced annotations. Git paths
  must be portable, UTF-8 paths. Impact accepts internal relative symlinks
  when the platform can recreate them. External links, submodules, unavailable
  blobs, more than 20,000 entries, or a snapshot over 128 MiB make the base
  comparison incomplete. Regular blobs over 2 MiB with a recognized binary
  asset extension (`.bin`, `.bmp`, `.gif`, `.ico`, `.jpeg`, `.jpg`, `.pdf`,
  `.png`, `.tif`, `.tiff`, `.webp`, or `.zip`) are excluded from the base snapshot
  and counted in `pr_impact.omitted.oversize_non_source`. The 2 MiB limit
  continues to block other oversized inputs, including recognized configuration
  files with asset extensions. Very large changed-line comparisons report a
  work limit.
- `--write-baseline PATH` records Python dead-code findings from a complete,
  unfiltered scan using Skarmory baseline schema 1. `--baseline` reads
  `.skylos/baseline.json`. Supply a
  different path immediately after the flag to use that file. Relative
  baseline input paths are resolved from the project, and relative output
  paths from the working directory. `--baseline-ref REF` reads the default
  baseline file from that revision. The receipt reports matches and stale
  entries, including findings fixed since capture when the current scan is
  complete. An unavailable or unsupported baseline leaves findings visible
  and exits 2.
- `--gate` uses `[tool.skylos.gate]` in `pyproject.toml` or `[gate]` in a
  standalone config. A configured gate with a Git diff uses the base policy
  and any explicit operator configuration. `max_dead_code` defaults to unlimited and `max_quality`
  to 10 for the opt-in dependency rule. `--strict` or `strict = true` for the
  configured gate fails on any finding and requires complete coverage.
  `--require-complete` or `[tool.skylos.gate.coverage] require_complete = true`
  also requires complete coverage. The compatibility gate can evaluate
  selected file or grep gaps under non-strict policy. Its verdict, the actual
  scan coverage, and the unchecked files and analysis scope are separate.
  Gate exit codes are 0 for pass, 1 for failure, and 2 for incomplete analysis.
  `--gate --force` can override exit 1 and keeps the failed verdict visible.
  The native profile retains its incomplete-scan exit 2.
- `--select` accepts repeated or comma-separated IDs, case-insensitively.
  Supported IDs are `SKY-U001` through `SKY-U006` and `SKY-E002`.
  `SKY-U005` enables the opt-in dependency rule. Minimum `--severity` filters
  the listing after gate evaluation. Dead-code diagnostics default to low
  severity independently of confidence. `--format json-ci` omits the two
  top-level symbol inventories and preserves analysis errors, coverage,
  gate verdict, summary counts, findings, and individual finding evidence.

The SDK returns a JSON string. Its workflow keywords are `diff`, `diff_mode`
(`lines`, `files`, or `impact`), `baseline` (a path or `True`),
`baseline_ref`, `write_baseline`, `select`, `severity`, `gate`, `strict`,
`require_complete`, `force`, and `output_format`. The gate reports its
`exit_code` in JSON.

See the [pinned workflow assertion mapping](phase-03-workflow-reference.md)
for the native report and policy entry points and remaining release scope.
[#49](https://github.com/eddiethedean/skarmory/issues/49) · [#41](https://github.com/eddiethedean/skarmory/issues/41)

### Python cleanup preview

Run the native cleanup command from a source build:

```sh
skarmory cleanup . --format json
skarmory cleanup . --task TASK_ID --format json
skarmory cleanup . --task TASK_ID --apply --proof PREVIEW_PROOF --format json
```

The queue uses a complete static Python scan. It presents unused functions
and imports for review. A preview includes a unified diff and a proof covering
the edit, source bytes, and inputs to the analysis. A bare module-level
function must have no decorators, defaults, annotations, or type parameters.
An ordinary import must use an allowlisted standard-library module. Cleanup
checks for local providers that could shadow it or its modeled transitive
imports during initialization. Definitions and imports outside this contract
stay in the queue for manual review.

Apply requires an explicit task and a fresh preflight scan. Supply the
preview proof to bind the request to that preview. Guarded writes currently
require Unix. The optional `--test-cmd` runs an explicitly supplied command
without a shell. The CLI rescans with the same settings after applying an
edit. A deletion-only patch can be verified when tests ran and the rescan
confirms the original statement is gone and no new risk findings appeared.
Replacements remain unverified without changed-line execution evidence. A
failed command, a returned statement, or a newly introduced risk finding
triggers rollback when the edited file still has the exact bytes Skarmory
wrote and the proof dependencies agree. After a failed check, an unrelated
source save can invalidate the rescan while still allowing the target alone
to be restored. Pytest JUnit reports use a separate 64 MiB read limit.
Skarmory checks the file again
after comparing the scans. A late removal or rewrite leaves the rescan
result intact and makes the overall execution incomplete. When project
configuration enables dependency analysis, its inputs are included in the
proof and its medium-severity unused dependency findings remain review work.

Exit 0 indicates a queue, preview, or applied edit with a completed rescan.
Exit 1 indicates failed validation. Exit 2 indicates an invalid request,
an unavailable action, or incomplete validation. See the
[pinned Python assertion mapping](phase-03-cleanup-reference.md).

## Rust crate candidates

These versions record the research baseline. Select and lock dependencies after
the pinned Python test inventory establishes which capabilities are required.

| Workstream | Candidate | What to verify before adoption |
| --- | --- | --- |
| Python dependencies | Keep the Ruff AST and existing `toml` dependency. The Python rule uses `pep508_rs` `0.9.2` to parse requirement specifiers, extras, and markers. Evaluate `uv-requirements-txt` `0.0.101` if pinned fixtures warrant a fuller requirements parser. | Keep static setuptools and command interpretation, bounded requirements traversal, declaration provenance, and evidence-to-distribution mapping in Skarmory. Compare the fuller parser's dependency footprint and offline behavior. [`pep508_rs`](https://docs.rs/pep508_rs/0.9.2/pep508_rs/), [`uv-requirements-txt`](https://docs.rs/crate/uv-requirements-txt/0.0.101) |
| Grep verification | Evaluate `aho-corasick` `1.1.5`, already in the lockfile as a transitive dependency, for bounded multi-literal matching. | Verify identifier boundaries and original source offsets. Apply symbol ownership, search budgets, and possible-use classification in Skarmory. [`aho-corasick`](https://docs.rs/aho-corasick/1.1.5/aho_corasick/) |
| Git diff and gates | Use Git plumbing for merge bases, tree paths, and raw blobs. Use `similar` `3.2.1` for bounded diffs over the source text used by the analyzer. | The native CLI fixtures cover the full selected head, working-tree edits, and analyzer behavior across diverging snapshots. |
| Cleanup | Use `similar` `3.2.1` for unified diff previews. Reuse `blake3` for source fingerprints and `tempfile` for staging. | Keep edit eligibility, source revalidation, and apply and rollback behavior in Skarmory. Cover read-only previews and stale patches with the pinned fixtures. [`similar`](https://docs.rs/similar/3.2.1/similar/) |
| Runtime evidence | Start with existing `serde_json` for artifact ingestion and the Python integration for explicit collection and export. Evaluate `rusqlite` if the pinned tests require direct native reads of `.coverage` files. | Check artifact provenance and stale evidence. If SQLite is required, qualify the supported coverage database schema versions and distribution impact. [Coverage database schema](https://coverage.readthedocs.io/en/latest/dbschema.html), [`rusqlite`](https://github.com/rusqlite/rusqlite) |

### Smoke-test results and adoption checks

An isolated Cargo project passed the relevant Git, requirement-parsing, literal
match, and diff smoke tests with Rust 1.98.1 on aarch64-apple-darwin. The related
language grammar research is retained in [language milestones](language-frontends.md).

Before adoption, run the relevant pinned fixtures, verify the minimum Rust
version and builds across supported targets, and measure the native CLI and
Python package size impact. Review licenses, including those of native grammar
sources, and update third-party notices when adding locked dependencies. Verify
installed native CLI and SDK entry points, and keep static scans independent of
the Python interpreter and grammar downloads. The smoke tests provide local integration evidence. Phase 0.3 compatibility
requires the complete Python-scoped gate.

## Implementation order

| Step | Exit evidence |
| --- | --- |
| 1. Inventory and runner | Reviewed case and variant manifest, pinned reference results, and an initial Skarmory ledger that shows gaps. Prove a port at each relevant layer before scaling the harness. Freeze independent holdouts before using them to evaluate the implementations. |
| 2. Python analysis | Port the Python resolution and framework cases, then the dependency checks. Demonstrate a retained symbol, an unused counterpart, an incomplete control, and equivalence after an edit to a dependency. |
| 3. Verification and reporting | Pass grep and runtime evidence cases with distinct provenance and retention decisions. Verify changed-line filtering, snapshot comparisons, baselines, and gates once finding identity is stable across the edits the contracts support. Show that deleting the final caller exposes the unchanged callee in impact mode only after both scans complete. |
| 4. Cleanup | Pass read-only previews and the pinned apply and rollback cases after finding identity, edit eligibility, and source fingerprints are verified. Test a changed source or proof dependency and a failed explicit validation check. |
| 5. Release | Publish the reconciled upstream ledger, independent controls, reviewed differences, feature matrix, and install evidence for the native CLI, SDK wheels, and SDK rebuilt from the source distribution. |

## Release gates

- Pass every case in the [required upstream test gate](#required-upstream-test-gate).
- Run independent live, unused, and incomplete controls for every advertised
  feature. Preserve required detections and must-retain cases from the
  [Phase 0.2 comparator](../tests/conformance/check_phase02.py).
  Record differences under the [compatibility policy](compatibility.md#difference-policy).
- Run the native CLI and installed SDK with equivalent supported options. Keep
  existing Phase 0, 0.1, and 0.2 invocations and report contracts valid. Version
  any incompatible schema or policy and verify that the CLI still runs without
  a Python interpreter for static scans.
- Compare single- and multi-worker scans with caching disabled and with cold,
  warm, and edited caches. Check findings, locations, evidence, uncertainty,
  and coverage. Edits must include source changes, graph root changes, and
  changes to configuration or supplied runtime evidence.
- Check that incomplete analysis remains visible in reports and gates within
  the Python scan scope and after filtering. Check freshness for verified runtime evidence
  and explicit provenance for legacy retention in the compatibility profile.
  Verify that cleanup previews leave the analyzed sources intact.
- Record timing and memory for matched, completed workloads using the
  [benchmark protocol](../benchmarks/README.md). Capture optional verification
  and workflow costs separately. Publish evidence before making performance
  or compatibility claims.
