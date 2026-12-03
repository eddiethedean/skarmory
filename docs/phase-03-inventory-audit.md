# Phase 0.3 Python inventory audit

The audit uses the original Skylos 5.7.0 checkout at
`87978e69adf91b3811e97b00c40aa39d7937cd94`. It records source locations,
fixture prerequisites, and observed reference outcomes for the reviewed
cases. The release runner still uses the separately reviewed derived checkout
`979a52c28b3e5df2927b8715d252db31ba49a86b` for mapped cases.
[Issue #41](https://github.com/eddiethedean/skarmory/issues/41) ·
[Frozen Skylos source](https://github.com/duriantaco/skylos/tree/87978e69adf91b3811e97b00c40aa39d7937cd94) ·
[Reviewed reference setup](phase-03-gate.md#reviewed-phase-03-reference)

| Inventory disposition | Cases | Required variants |
| --- | ---: | ---: |
| Existing mapped Python cases | 1,816 | 1,816 |
| Newly recorded unported Python cases | 1,905 | 1,906 |
| Later language milestones | 171, including 129 added in this audit | Excluded |

All newly required rows have an empty `port` and block release. The
`audit_reference` entries document observations on the platform shown there.
They do not award candidate credit. The Linux `variants` name the required
candidate layers and reference prerequisites. `audit_workstream` identifies a
Skarmory issue number. `inventory_complete` remains false because additional
source assertions still need scope review.
[Release inventory](../tests/conformance/phase03-inventory.toml)

The audit records the assertions reached by each original parametrization.
When the original test installs a failure sentinel, its prerequisite records
what the candidate must prove about the guarded operation. Synthetic inputs
to Python resolution and report consumers keep their original controls.
Independent editor edits for other languages are deferred to their owning
milestones.

## Frozen pytest collection

The census covers 1,128 tracked test-pattern Python files under `test/`. It
records exact collected counts, inventory dispositions, and the hash of each
file's sorted pytest node IDs. The 37,273 uncategorized IDs include cases
outside the Python dead-code contract as well as cases that still need review.
All 1,773 previously required Python pytest IDs appeared in the original
CPython 3.11 collection.
[Per-file census](../tests/conformance/phase03-pytest-census.tsv)

| Reference environment on macOS arm64 | Collected | Modules skipped at collection | SHA-256 of sorted IDs |
| --- | ---: | ---: | --- |
| CPython 3.11.15, Python fallback | 40,984 | 5 | `962f222e152ce937949c9ea6a99e659862b5ecdacdea3078f17393a0b6d09f59` |
| CPython 3.11.15 with `skylos_fast` | 41,054 | 4 | `1ae5021322f51c0208a29b1a0e93af24d26387a88665375878c711496321011f` |
| CPython 3.12.13, Python fallback | 40,984 | 5 | `96e1def068b27c42a62c617f985b657da98c410b59bcb5bab63d1711daf653bd` |
| CPython 3.13.16, Python fallback | 40,984 | 5 | `a4356d593a5de8d79b3846915230d30c3e94fe7e8e4308a3046a0af5fa006760` |

All collections completed without collection errors or deselections. The four
common skips need the optional Dart grammar and remain with the
[Dart milestone](language-frontends.md#phase-015). The accelerator adds 70
nodes in `test/test_fast_parity.py`. CPython 3.12 and 3.13 each replace four
interpreter-generated parameter IDs in the provider and actionable-advice
tests. Eight Python binding cases skip on 3.11 and pass in the frozen 3.12 and
3.13 environments. One PEP 695 default case requires both variants because it
injects an AST default in 3.12 and parses source syntax in 3.13. Eleven
package-local export cases keep their original strict expected-failure markers
and exact failure locations. Each requires an ordinary candidate pass.

The integrated CPython 3.11 replay of reviewed pytest IDs recorded 1,814
passes and 11 expected failures. The separate runs below cover accelerator,
manifest, and report variants and preserve the full mixed benchmark outcome.

`test/test_skylos.py` is a standalone runner outside pytest. Its four test
methods executed a total of 21 passing checks on the original fixture project.
The inventory records these as script case IDs and requires each observed
check because the standalone process can return success after a failed check.

## Benchmarks and report consumers

| Frozen source | Reference result and scope |
| --- | --- |
| `corpus/manifest.json` | All 84 entries passed. The audit counted 57 Python dead-code or SKY-U005 cases, including 15 unported cases. Twenty entries only assert quality and seven require future language frontends. |
| Default dead-code benchmark | All 24 Python-scoped entries passed, including 23 unported cases. Three other entries require Robot Framework suite semantics. The original mixed pytest wrapper reported eight non-Python failures. Its Python projection retains the original scoring assertions and the 24 contributing cases. |
| Adversarial dead-code benchmark | All 17 entries passed. Thirteen require Python ports and four require other frontends. |
| `test_fast_parity.py` | All 70 nodes passed with the original locked extension. Seven required cases check source admission or dead-code parity across the native-discovery and fallback reference paths. The remaining cases compare clone similarity, coupling, or import cycles. |
| `editors/vscode/test/` | All 83 tests passed on Node 20.20.2 with the pinned npm lock. Nine assert Python dead-code coverage, findings, fingerprints, or suppression behavior through a report consumer. |
| Locked `rust/Cargo.toml` test discovery | Cargo listed zero Rust tests or benchmarks. The optional extension's Python parity tests ran separately. |
| Jev static benchmark manifests | All eight manifests completed staging and label-admission checks. The 22 rows measure findings without a passing accuracy threshold. The static measurements supply no conformance pass. |

The external framework count monitor is a nightly or manual drift check. The
audit ran all five exact external revisions with confidence 60 and grep
verification. Each had at least one count outside its original zero tolerance.
Review these differences before treating the count monitor as a release
assertion. The counts below are expected → observed. [Original runner guide](https://github.com/duriantaco/skylos/blob/87978e69adf91b3811e97b00c40aa39d7937cd94/benchmarks/framework_corpus/README.md)

| Target and pinned revision | Count differences |
| --- | --- |
| FastAPI `5cdf820c8046edaf83c306ebd7435f038fc4a75a` | Parameters 1 → 0 |
| Starlette `70a3bd4276712f0ee11b161c8b14225a84316df1` | Functions 2 → 1, variables 0 → 6 |
| Pydantic `718ef06e1062892128907f4f28e15f76ff1a38f9` | Functions 5 → 0, imports 3 → 7, parameters 2 → 0, variables 8 → 12 |
| Typer `4e10334990db4e7e1e9a71aff363bcae7f7fc76d` | Functions 1 → 0, parameters 1 → 0, variables 26 → 31 |
| Click `8a1b1a33d739be05b7e91251e3c0dde77c5e152f` | Imports 1 → 0, parameters 1 → 0, variables 7 → 9 |

## Reproduce the reference audit

From the original Skylos checkout, create an isolated environment for each
interpreter with `uv sync --locked --extra test --no-install-project --python VERSION`.
The `uv.lock` SHA-256 is
`21dd281b15e9dc0cc872a5e7083bcf16acca0e8ae67e6a9bcb11c416efcbac41`.
The Python 3.11 run used pytest 9.0.3. Set `reference_python` and
`skarmory_checkout` to the absolute paths of the reference interpreter and the
Skarmory checkout. Run from the frozen Skylos checkout root.

```sh
export PYTEST_DISABLE_PLUGIN_AUTOLOAD=1 PYTHONDONTWRITEBYTECODE=1 PYTHONHASHSEED=0
"$reference_python" -m pytest --collect-only --continue-on-collection-errors \
  -q -p no:cacheprovider test > collection.txt
"$reference_python" "$skarmory_checkout/tests/conformance/run_phase03_audit.py" \
  --upstream "$PWD" --output-dir audit-evidence
"$reference_python" scripts/corpus_ci.py --manifest corpus/manifest.json --json
"$reference_python" scripts/dead_code_benchmark.py \
  --manifest benchmarks/dead_code/manifest.json --json
"$reference_python" scripts/dead_code_benchmark.py \
  --manifest benchmarks/dead_code/adversarial_manifest.json --json
PYTHONPATH="$PWD" "$reference_python" test/test_skylos.py
cargo test --locked --manifest-path rust/Cargo.toml -- --list
npm ci --prefix editors/vscode
npm test --prefix editors/vscode
```

The replay selects the required pytest cases with recorded passes or expected
failures on CPython 3.11 using the Python fallback. The accelerator, newer
interpreter cases, and the failing full mixed benchmark wrapper have separate
reference results in the inventory. The runner preserves upstream pytest
markers and checks completed assertion locations per case. It writes the exact
node list to `reviewed-node-ids.txt`, the original pytest report to
`reviewed-reference.xml`, and case-level assertion evidence and replay
identity to `reviewed-reference.json`. CI publishes these files in
the `phase03-python-audit` artifact.

The CPython 3.11 replay requires ripgrep on `PATH` for the grep backend
cases. CI uses ripgrep 15.2.0. The macOS arm64 archive SHA-256 is
`3750b2e93f37e0c692657da574d7019a101c0084da05a790c83fd335bad973e4`.

For the census digests, sort the emitted `test/…::…` node IDs and hash their
UTF-8 encoding with a newline after each entry.

For the accelerator variant, build from the pinned `rust/Cargo.toml` using
`maturin build --locked --manifest-path rust/Cargo.toml --interpreter "$reference_python"`.
Install the wheel into an isolated reference environment and verify that
`skylos.core.fast.FAST_AVAILABLE` is true. The upstream parity test explicitly
disables native hooks on its fallback branch. The frozen `rust/Cargo.lock`
SHA-256 is `6c0c3482dee0be096969ca17686bc27f4bc81e267268346e41b4f90db47789ff`.
The frozen VS Code `package-lock.json` SHA-256 is
`cdda5cca5aef4ef464acc05902b6051890cda437ae0c1058742977127da4fac3`.

## Remaining scope review

Reconcile assertions outside the reviewed rows in the census before setting
completeness. The CLI coverage collector, terminal and rich report consumers,
diff scope and CLI changed-path handling, baselines, cleanup, and mixed
workflow tests still need a full case-level check. Review tests outside
`test/` and independently asserted behavior in embedded fixture projects.
Finish fixture, projection, and required variant decisions for those cases
before mapping candidate ports. Use the proof and report layers specified in
the [Phase 0.3 acceptance criteria](phase-03.md#required-upstream-test-gate).
