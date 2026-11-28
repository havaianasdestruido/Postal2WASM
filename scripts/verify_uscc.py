#!/usr/bin/env python3
"""Validate that a uscc output contains one complete portable IR per source class."""
from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path


def fail(message: str) -> int:
    print(f"uscc verification error: {message}", file=sys.stderr)
    return 1


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source_root", type=Path)
    parser.add_argument("output_dir", type=Path)
    args = parser.parse_args()
    source_root = args.source_root.resolve()
    output_dir = args.output_dir.resolve()
    report_path = output_dir / "compile-report.json"
    index_path = output_dir / "scripts-index.json"
    if not report_path.is_file() or not index_path.is_file():
        return fail("compile-report.json or scripts-index.json is missing")
    try:
        report = json.loads(report_path.read_text(encoding="utf-8"))
        index = json.loads(index_path.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError) as exc:
        return fail(f"invalid compiler JSON: {exc}")

    # Include recursively nested package directories while excluding repository metadata.
    sources = sorted(p.relative_to(source_root).as_posix() for p in source_root.rglob("*") if p.is_file() and p.suffix.lower() == ".uc" and ".git" not in p.parts and "Classes" in p.parts)
    classes = report.get("classes")
    packages = report.get("packages")
    if not isinstance(classes, list) or not isinstance(packages, list):
        return fail("report does not contain class/package inventories")
    if len(classes) != len(sources) or report.get("ucFileCount") != len(sources) or report.get("classCount") != len(sources):
        return fail(f"source/class count mismatch: source={len(sources)} report={report.get('classCount')} ucFiles={report.get('ucFileCount')}")
    listed_sources = [entry.get("source") for entry in classes if isinstance(entry, dict)]
    if sorted(listed_sources) != sources:
        return fail("class inventory does not cover the exact source file set")
    sources_by_package: dict[str, list[str]] = {}
    for entry in classes:
        if isinstance(entry, dict) and isinstance(entry.get("package"), str) and isinstance(entry.get("source"), str):
            sources_by_package.setdefault(entry["package"], []).append(entry["source"])
    if report.get("outputFormat") != "postal2-uscc-ir" or index.get("outputFormat") != "postal2-uscc-ir":
        return fail("unexpected IR format identifier")
    if report.get("packageCount") != len(packages) or index.get("packageCount") != len(packages):
        return fail("package count does not match package inventory")
    if index.get("classCount") != len(classes) or index.get("ucFileCount") != len(sources):
        return fail("compact scripts-index counts do not match report")
    diagnostics = report.get("sourceDiagnostics")
    diagnostic_count = report.get("sourceDiagnosticCount")
    if not isinstance(diagnostics, list) or not isinstance(diagnostic_count, int) or diagnostic_count != len(diagnostics):
        return fail("source diagnostic count does not match diagnostic records")
    if index.get("sourceDiagnosticCount") != diagnostic_count:
        return fail("compact scripts-index diagnostic count does not match report")

    package_names = {p.get("name") for p in packages if isinstance(p, dict)}
    if len(package_names) != len(packages):
        return fail("missing or duplicate package entry")
    ir_diagnostic_count = 0
    for package in packages:
        name = package.get("name")
        filename = package.get("irFile")
        expected_count = package.get("classCount")
        if not isinstance(name, str) or not isinstance(filename, str) or not isinstance(expected_count, int):
            return fail("malformed package record")
        ir_path = output_dir / filename
        try:
            ir = json.loads(ir_path.read_text(encoding="utf-8"))
        except (OSError, json.JSONDecodeError) as exc:
            return fail(f"invalid IR for package {name}: {exc}")
        if ir.get("format") != "postal2-uscc-ir" or ir.get("package") != name:
            return fail(f"wrong IR identity for package {name}")
        if ir.get("classCount") != expected_count or len(ir.get("classes", [])) != expected_count:
            return fail(f"class count mismatch in package {name}")
        if any(not isinstance(c.get("tokens"), list) or not isinstance(c.get("source"), str) for c in ir["classes"]):
            return fail(f"incomplete source/token payload in package {name}")
        ir_sources = [c.get("sourcePath") for c in ir["classes"]]
        if sorted(ir_sources) != sorted(sources_by_package.get(name, [])):
            return fail(f"IR source inventory mismatch in package {name}")
        if any(not isinstance(c.get("diagnostics", []), list) for c in ir["classes"]):
            return fail(f"malformed diagnostic list in package {name}")
        ir_diagnostic_count += sum(len(c.get("diagnostics", [])) for c in ir["classes"])
    if ir_diagnostic_count != diagnostic_count:
        return fail(f"source diagnostic totals disagree: report={diagnostic_count}, IR={ir_diagnostic_count}")
    print(f"uscc verification OK: {len(sources)} source classes, {len(packages)} package IR files, {diagnostic_count} recovered source diagnostics")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
