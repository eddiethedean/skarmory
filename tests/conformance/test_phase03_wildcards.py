from phase03_wildcards import native_reads


def test_wildcard_proof_joins_on_import_identity_and_certainty():
    report = {
        "definitions": {
            "one": {"file": "provider.py", "line": 1, "name": "provider.config", "type": "import"},
            "two": {"file": "other.py", "line": 1, "name": "other.config", "type": "import"},
            "three": {"file": "provider.py", "line": 4, "name": "provider.config", "type": "variable"},
        },
        "dead_code_evidence": {"symbols": [
            {"file": "provider.py", "line": 1, "qualified_name": "provider.config",
             "evidence": [{"kind": "wildcard_binding_read", "certainty": "possible"}]},
            {"file": "provider.py", "line": 4, "qualified_name": "provider.config",
             "evidence": [{"kind": "wildcard_binding_read", "certainty": "possible"}]},
            {"file": "other.py", "line": 1, "qualified_name": "other.config",
             "evidence": [{"kind": "wildcard_binding_read", "certainty": "uncertain"}]},
            {"file": "third.py", "line": 1, "qualified_name": "provider.config",
             "evidence": [{"kind": "wildcard_binding_read", "certainty": "possible"}]},
        ]},
    }
    assert native_reads(report) == {
        ("provider.py", 1, "provider.config"): report["definitions"]["one"],
    }
