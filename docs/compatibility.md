# Skylos compatibility plan

Status: specification. See the [Phase 0 inventory](skylos-5.7.0-contract.md) and
[prototype comparisons](../benchmarks/phase0.md) for recorded evidence.
The [Phase 0.2 scope](phase-02.md) defines the implemented subset,
compatibility entry points, and release evidence. The [Phase 0.3 plan](phase-03.md)
extends dead-code coverage and adds verification and reporting workflows.
Passing the [full pinned Python dead-code test suite](phase-03.md#required-upstream-test-gate)
against Skarmory is mandatory for that release.

## Frozen reference

| Field | Initial reference |
| --- | --- |
| Project | [Skylos](https://github.com/duriantaco/skylos) |
| Release | [5.7.0](https://github.com/duriantaco/skylos/releases/tag/v5.7.0) |
| Source revision | `87978e69adf91b3811e97b00c40aa39d7937cd94` |
| Release date | November 19, 2026 |
| Initial scope | Explicitly inventoried local static Python dead-code behavior |
| Later scope | Expanded Python dead-code analysis, declared quality, secrets, security and workflows, followed by dedicated language frontend milestones |

The source revision is the reference for reproducible tests. Website documentation
can describe newer or unreleased features; disagreements must be resolved through
the pinned implementation and reviewed fixtures. The [baseline manifest](../tests/conformance/baselines/skylos-5.7.0.toml)
records the artifact, interpreter, dependencies, platform, settings, and backends.

Skylos already has an experimental native extension. Its documented accelerated
operations are discovery, clone similarity, class coupling, and import cycles;
its AST visitor is not wired into the main analyzer, and some native results can
differ from Python results. Treat the backend as part of the baseline identity.
[Source](https://github.com/duriantaco/skylos/blob/87978e69adf91b3811e97b00c40aa39d7937cd94/rust/README.md).

## Meaning of compatibility

Compatibility is an observable contract for a named reference version, feature
set, configuration, source snapshot, and environment. It is not similarity of a
few screenshots or an equal count of findings.

The conformance matrix must include the following surfaces:

| Surface | Contract to capture | Planned milestone |
| --- | --- | --- |
| Source discovery | Paths, exclusions, generated files, package roots, encoding and failure behavior | Phase 0 / 0.2 |
| Python dead-code findings | Categories, resolved symbol identity, locations, dispositions, evidence | 0.2 for the initial subset and 0.3 for expanded resolution and unused dependencies |
| JavaScript and TypeScript dead code | Declared module resolution, entry points, unused files and symbols, unnecessary exports, unused npm dependencies, and coverage | 0.7 |
| Other upstream-tested frontends | Dead-code behavior asserted by the pinned suite, including mixed-language cases and required backends | [0.8–0.18](language-frontends.md) |
| Confidence | Scoring order, caps, thresholds, category-specific visibility | 0.2 |
| Framework use | Identity, registration, activation, lifecycle and callback contracts | 0.2 for initial pytest and FastAPI models and 0.3 for expanded framework coverage |
| Configuration | Discovery, inheritance, explicit configuration, environment inputs, precedence | 0.2 |
| Suppressions | Rule ignores, inline directives, whitelists, path overrides, custom entry points | 0.2 |
| Python API | Supported arguments, return type, validation, errors, callbacks | 0.2, with explicit gaps |
| Machine output | JSON field semantics, SARIF, absence/null distinctions, escaping and locations | 0.2, with pinned dead-code JSON-CI behavior in 0.3 |
| CLI | Supported invocations, stdout/stderr separation, command-specific exit behavior | 0.2 |
| Dead-code verification | Grep defaults by profile, trace and coverage import, explicitly requested collection, and separate verified and legacy evidence | 0.3 |
| Diff, baselines, and gates | Reporting scope, complete base and head comparisons, finding identity, baseline policy, and gate verdict distinct from coverage | 0.3 for dead code and 0.6 for general integrations |
| Cleanup | Review queue, patch eligibility, source fingerprints, edit applicability, and rollback | 0.3 for pinned dead-code cases and 0.6 for broader transformations |
| Quality and secrets | Declared rules, file universe, severity and evidence | 0.4 |
| Security | Declared rules, source/sink/sanitizer models, propagation and limits | 0.5 |
| Additional languages and external services | Separate feature and environment contracts | Future scope |

Until a row has an implementation and evidence, its state is **planned**. A
feature matrix in a release must distinguish supported, experimental,
unsupported, and unavailable-in-this-run behavior.

## Compatibility adapters and native interfaces

Skarmory owns its stable native configuration, result objects, and analysis
representation. An adapter translates supported Skylos options and output shapes
without maintaining a second analysis implementation in Python.

The default SDK wheel and native CLI are separate artifacts. The prototype API
and CLI expose the same native report and describe incomplete work in the
coverage field. See the [Phase 0 contract](phase-0.md) for exit behavior and
packaging evidence.

The pinned `skylos.analyze(...)` API takes `conf=60` by default and returns a JSON
string. A compatibility adapter must preserve that string return contract; a
separate native API may return typed report objects.
[Source](https://github.com/duriantaco/skylos/blob/87978e69adf91b3811e97b00c40aa39d7937cd94/skylos/analyzer.py).

Required adapter rules:

- Preserve legacy rule identifiers where promised; do not relabel new rules as
  existing Skylos rules with different semantics.
- Preserve meaningful missing, empty, null, and false values.
- Translate confidence and severity independently.
- Keep findings, retained candidates, abstentions, suppressions, analysis errors,
  coverage, and gate outcomes distinct.
- Reject unsupported arguments and configuration keys clearly. Never accept an
  option that is silently ineffective.
- Treat arbitrary Python AST visitors as a separate integration contract. They
  are not native plugins and do not inherit the native latency target.
- Define progress callback frequency, exceptions, cancellation, and interpreter
  interaction before claiming callback compatibility.
- Keep user-facing package and command names `skarmory`; importing or installing
  Skarmory does not replace the `skylos` package or its executable.

The shipped preview exposes the native interfaces. The
[Phase 0.2 selectors](phase-02.md#profiles-and-interfaces) make the
Skylos profile explicit.

## Configuration is observable behavior

Capture the full resolution algorithm, including ancestor traversal, stopping
boundaries, per-directory file precedence, list replacement, nested-table merge,
explicit config paths, environment overrides, and path-relative matching.
Configuration differences can alter the analyzed source universe and graph roots,
so they belong in both the compatibility corpus and cache fingerprints.

Exercise at least:

- `.skylos.toml`, `skylos.toml`, and `[tool.skylos]` in `pyproject.toml`.
- Multiple nested configurations and an explicit inheritance boundary.
- Explicit configuration and environment selection.
- Inline and rule-specific ignores versus broad name exclusions.
- Documented and expiring whitelist entries with a fixed test clock.
- Entry-point selectors combining symbol, path, decorator, base, and parent facts.
- Native and legacy config files present together, with deliberate selection
  rather than an undocumented merge.

The [Skylos configuration reference](https://docs.skylos.dev/configuration) is a
guide to inventory; tests must bind behavior to the frozen source revision.

## Semantic boundaries

### Roots and references

References are graph edges. A group of functions referencing one another is not
automatically reachable. Distinguish application roots, external library API,
framework entry points, test use, data/config references, and positive runtime
evidence. Keep symbol identity scoped through modules, lexical bindings, and
owners.

The source implementation already has conservative reachability and uncertain-use
handling. The Rust plan preserves those protections rather than reducing the
reference tool to a global name counter.
[Source](https://github.com/duriantaco/skylos/blob/87978e69adf91b3811e97b00c40aa39d7937cd94/skylos/deadcode/reachability.py).

### Framework activation and callbacks

Model known framework identities and activation. A decorator's spelling is
insufficient; a registering module or router can itself be inactive. Callback
values, closures, async scheduling, process targets, executor submissions, and
plugin exports can create use without a direct call at the definition site.

### Incomplete and uncertain analysis

Maintain separate facts for unsupported syntax, parse/read errors, missing
source, unresolved dynamic use, analysis limits, and cancellation. Preserve any
valid local findings, but do not turn incomplete project analysis into a negative
reachability proof or a complete clean result. In strict compatibility scope,
match the reference's abstention behavior. Improvements to limits or partial
proofs require an explicitly reviewed policy difference.

### Tests, typing, and runtime evidence

Retain edge kinds for production execution, tests, type references, exports, and
possible dynamic calls. Test-only use and type-only use are not interchangeable
with ordinary runtime reachability. Runtime observations establish observed use;
absence from a trace does not establish non-use. Trace provenance and freshness
must be represented before using recorded evidence to suppress a finding.

### Findings and edits

An unused binding may still have import, decorator, default-argument, class-body,
or registration effects. Finding compatibility does not establish safe deletion.
Cleanup needs its own versioned transformation contract and explicit failure
reporting.

## Output and exit behavior

Normalize only fields that are intentionally non-semantic, such as temporary
root paths and elapsed time. Compare rule/category, symbol identity, location,
confidence policy, severity, disposition, evidence, coverage, and exit outcome.
Maintain byte-level or structural format fixtures where exact serialization is
part of the declared interface.

Do not assign one universal exit rule to every Skylos command. Capture command
and mode behavior, including report-only modes, gates, forced success behavior,
invalid invocation, unavailable analysis, interrupted work, and output failure.
Machine output must remain parseable when progress or warnings are emitted.

Diff filtering is an output decision over sufficiently contextual analysis.
Changed-line reports and impact reports for unchanged affected code are distinct
products; the adapter must reproduce whichever contract is selected.

## Difference policy

Every disagreement receives a reviewed record containing the reference identity,
fixture or repository revision, settings, expected and actual evidence, source
truth where known, classification, owner, and intended resolution.

| Classification | Treatment |
| --- | --- |
| Skarmory defect | Fix before claiming the affected compatibility surface |
| Upstream defect | Preserve the repro and source evidence; make any divergence explicit |
| Intentional improvement | Document the native behavior and compatibility implications |
| Unsupported capability | Report the gap; exclude it from parity and equivalent-speed claims |
| Unknown ground truth | Leave accuracy unscored pending review; still record behavioral difference |

Do not blindly preserve upstream bugs in the native policy. Do not silently
change the contract of a strict compatibility profile. Keep a documented
distinction where those goals diverge.

Phase 0.3 receipts can include reviewed runtime controls for a pinned case.
The release preview reports those controls alongside the original test
outcomes. A named replacement accepted under issue #41 can earn release
credit by passing its independently verified expectations. Its frozen
assertions and their outcomes remain in the receipt, and it counts separately
from original assertion passes. A runtime preview control alone carries no
release credit.

## Acceptance gates

For each declared surface:

1. All mandatory conformance fixtures pass, or each intentional difference is
   approved and published as an exception to exact compatibility.
2. No unexplained behavioral differences remain.
3. Independent live/dead controls show no new false positives in the must-retain
   set and no loss of required detections.
4. Cached, clean, single-worker, and multi-worker runs agree on normalized output
   and completion status.
5. Benchmarks use matched supported work and report any incomplete run separately.
6. User documentation names the unsupported and experimental cases.

Phase 0.3 adds the [Python-scoped upstream dead-code test gate](phase-03.md#required-upstream-test-gate)
to these requirements. Differences that have no accepted replacement stay
blocking for that release.

See [conformance methodology](../tests/conformance/README.md),
[benchmark methodology](../benchmarks/README.md), and the [roadmap](roadmap.md).
