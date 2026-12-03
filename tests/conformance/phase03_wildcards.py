"""Verify native wildcard reads before adapting the frozen SDK assertions."""

from pathlib import Path
from tempfile import TemporaryDirectory
from types import SimpleNamespace

SOURCE = "test/test_wildcard_provider_imports.py"
SDK_PROOF = "installed-sdk-wildcard-provider-identity"
FROZEN_OPTIONS = "Generated provider/consumer package sources. original grep toggle, no cache/trace, one worker, source-count and no-errors controls."
FROZEN_CAPTURE = "Capture wildcard-provider import evidence through the original wrapper (test/test_wildcard_provider_imports.py:631-641)."
_PROOF_KIND = "wildcard_binding_read"


def native_reads(report):
    definitions = {
        (row["file"], row["line"], row["name"]): row
        for row in report["definitions"].values()
        if row["type"] == "import"
    }
    seen = {}
    for row in report["dead_code_evidence"]["symbols"]:
        if {"kind": _PROOF_KIND, "certainty": "possible"} not in row["evidence"]:
            continue
        identity = (row["file"], row["line"], row["qualified_name"])
        if identity in definitions:
            seen[identity] = definitions[identity]
    return seen


def patch_wildcard_capture(patch):
    from skylos.deadcode import wildcard_provider_imports

    def native_provider_reads(definitions, report):
        if set(definitions) != report.native_provider_reads:
            raise ValueError("Native wildcard definition identity differs from its evidence")
        return report.native_provider_reads

    # The original test may put its own capture wrapper around this function.
    patch.setattr(wildcard_provider_imports, "wildcard_provider_import_reads", native_provider_reads)


def wildcard_report(target, options, report, scan, verify_coverage, *, capture):
    if (
        options.get("conf") != 60
        or options.get("grep_cache") is not False
        or options.get("trace_file") is not False
        or options.get("workers") != 1
        or options.get("all_advice") is not False
        or type(options.get("grep_verify")) is not bool
    ):
        raise ValueError("Wildcard scan options differ from the pinned SDK case")

    reads = native_reads(report)
    if capture:
        from skylos.deadcode import wildcard_provider_imports

        # Establish that the candidate emits the actual proof independently of
        # the negative assertion whose capture can legitimately be empty.
        with TemporaryDirectory(prefix="skarmory-wildcard-proof-") as directory:
            control = Path(directory).resolve()
            (control / "config.py").write_text("VALUE = 1\n", encoding="utf-8")
            (control / "provider.py").write_text("import config\n", encoding="utf-8")
            (control / "consumer.py").write_text("from provider import *\nprint(config.VALUE)\n", encoding="utf-8")
            paired = scan(control, options)
            verify_coverage(control, paired)
            if native_reads(paired).keys() != {("provider.py", 1, "provider.config")}:
                raise ValueError("The installed SDK did not prove the positive wildcard import")

        definitions = {
            key: SimpleNamespace(filename=str(target / row["file"]), line=row["line"])
            for key, row in reads.items()
        }
        observer = wildcard_provider_imports.wildcard_provider_import_reads
        if not observer.__code__.co_filename.replace("\\", "/").endswith("/" + SOURCE):
            raise ValueError("The original wildcard evidence wrapper did not run")
        observer(
            definitions, SimpleNamespace(native_provider_reads=set(definitions)),
        )

    rows = []
    for row in report["unused_imports"]:
        if (
            row["file"] not in report["selected_paths"]
            or row["dead_code_disposition"] != "reported"
            or not any(event["kind"] == "binding_is_unread" for event in row["dead_code_evidence"])
        ):
            raise ValueError("The candidate import lacks a reported unread-binding decision")
        rows.append({**row, "file": str(target / row["file"]), "references": 0, "listing": {"listed": True}})
    return {**report, "unused_imports": rows}
