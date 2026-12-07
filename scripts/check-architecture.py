#!/usr/bin/env python3

"""Fail-closed dependency architecture check for Isolane."""

import json
import subprocess
import sys
from pathlib import Path


WORKSPACE_LAYOUT = {
    "isolane-core": "crates/isolane-core",
    "isolane-proto": "crates/isolane-proto",
    "backend-gvisor": "crates/backend-gvisor",
    "backend-conformance": "crates/backend-conformance",
    "isolaned": "crates/isolaned",
    "isolanectl": "crates/isolanectl",
    "bench": "bench",
}

WORKSPACE_ROLES = {
    "isolane-core": "core",
    "isolane-proto": "protocol",
    "backend-gvisor": "backend-implementation",
    "backend-conformance": "backend-conformance",
    "isolaned": "daemon",
    "isolanectl": "cli",
    "bench": "benchmark-client",
}

ALLOWED_WORKSPACE_EDGES = {
    "isolane-core": set(),
    "isolane-proto": set(),
    "backend-gvisor": {
        ("isolane-core", "normal"),
        ("backend-conformance", "dev"),
    },
    "backend-conformance": {
        ("isolane-core", "normal"),
    },
    "isolaned": {
        ("isolane-proto", "normal"),
        ("isolane-core", "normal"),
        ("backend-gvisor", "normal"),
    },
    "isolanectl": {
        ("isolane-proto", "normal"),
    },
    "bench": {
        ("isolane-proto", "normal"),
    },
}

# Third-party dependencies are approved only for the protocol adapter.
# `isolane-core` remains dependency-free; the checker verifies that no
# Prost/Tonic dependency is reachable from it.
ALLOWED_EXTERNAL_EDGES = {
    name: set() for name in WORKSPACE_ROLES
}

ALLOWED_EXTERNAL_EDGES["isolane-proto"] = {
    ("prost", "normal"),
    ("prost-types", "normal"),
    ("tonic", "normal"),
    ("tonic-prost", "normal"),
    ("protoc-bin-vendored", "build"),
    ("tonic-prost-build", "build"),
}

CORE_FORBIDDEN_TRANSITIVE = {
    "isolane-proto",
    "backend-gvisor",
    "backend-conformance",
    "isolaned",
    "isolanectl",
    "bench",
    "tonic",
    "prost",
    "hyper",
    "redb",
    "tokio",
}

errors = set()


def kind_name(kind):
    return kind if kind is not None else "normal"


def report(source, target, kind, reason):
    errors.add(
        f"{reason}: crate {source} -> crate {target} "
        f"(kind {kind})"
    )


def run_metadata(no_deps=False):
    command = ["cargo", "metadata", "--format-version", "1"]

    if no_deps:
        command.append("--no-deps")

    result = subprocess.run(
        command,
        capture_output=True,
        text=True,
    )

    if result.returncode != 0:
        print(
            f"ERROR: command failed: {' '.join(command)}",
            file=sys.stderr,
        )
        if result.stderr:
            print(result.stderr, file=sys.stderr)
        return None

    try:
        return json.loads(result.stdout)
    except json.JSONDecodeError as exc:
        print(f"ERROR: invalid Cargo metadata JSON: {exc}", file=sys.stderr)
        return None


def verify_workspace_identity(metadata):
    """Verify every workspace crate is at its approved manifest path."""

    root = Path(metadata["workspace_root"]).resolve()

    expected = {
        name: (root / relative_path / "Cargo.toml").resolve()
        for name, relative_path in WORKSPACE_LAYOUT.items()
    }

    workspace_ids = set(metadata["workspace_members"])
    packages = [
        package
        for package in metadata["packages"]
        if package["id"] in workspace_ids
    ]

    id_to_name = {}
    found_names = set()

    for package in packages:
        name = package["name"]
        package_id = package["id"]

        if name not in expected:
            errors.add(f"Unclassified workspace package: {name}")
            continue

        actual_manifest = Path(package["manifest_path"]).resolve()
        expected_manifest = expected[name]

        if actual_manifest != expected_manifest:
            errors.add(
                f"Wrong workspace package location for {name}: "
                f"expected {expected_manifest}, got {actual_manifest}"
            )
            continue

        if name in found_names:
            errors.add(f"Duplicate workspace package name: {name}")
            continue

        found_names.add(name)
        id_to_name[package_id] = name

    for name in sorted(set(WORKSPACE_LAYOUT) - found_names):
        errors.add(f"Missing or incorrectly located workspace package: {name}")

    return id_to_name, expected


def allowed_edge(source, target, kind, is_workspace):
    if is_workspace:
        allowed = ALLOWED_WORKSPACE_EDGES.get(source, set())
    else:
        allowed = ALLOWED_EXTERNAL_EDGES.get(source, set())

    return (target, kind) in allowed


def check_declared_edges(metadata, id_to_name, expected):
    """Check declarations using their actual local dependency paths."""

    workspace_ids = set(id_to_name)
    packages = [
        package
        for package in metadata["packages"]
        if package["id"] in workspace_ids
    ]

    expected_dirs = {
        (path.parent).resolve(): name
        for name, path in expected.items()
    }

    declared_edges = set()

    for package in packages:
        source = id_to_name[package["id"]]

        for dep in package["dependencies"]:
            target_name = dep["name"]
            kind = kind_name(dep["kind"])
            dep_path = dep.get("path")

            is_workspace = False
            target = target_name

            if dep_path is not None:
                actual_dir = Path(dep_path).resolve()
                approved_name = expected_dirs.get(actual_dir)

                if approved_name == target_name:
                    is_workspace = True
                    target = approved_name
                else:
                    target = f"{target_name} [unapproved path: {actual_dir}]"
            else:
                target = target_name

            if not allowed_edge(source, target, kind, is_workspace):
                report(
                    source,
                    target,
                    kind,
                    "Unexpected declared dependency",
                )

            declared_edges.add((source, target, kind))

    all_allowed = set()

    for source, edges in ALLOWED_WORKSPACE_EDGES.items():
        for target, kind in edges:
            all_allowed.add((source, target, kind))

    for source, edges in ALLOWED_EXTERNAL_EDGES.items():
        for target, kind in edges:
            all_allowed.add((source, target, kind))

    for source, target, kind in sorted(all_allowed - declared_edges):
        errors.add(
            f"Policy lists nonexistent dependency: "
            f"crate {source} -> crate {target} (kind {kind})"
        )


def check_resolved_edges(metadata, id_to_name):
    """Check resolved edges using Cargo package IDs."""

    workspace_ids = set(id_to_name)

    package_by_id = {
        package["id"]: package
        for package in metadata["packages"]
    }

    for node in metadata["resolve"]["nodes"]:
        source_id = node["id"]

        if source_id not in workspace_ids:
            continue

        source = id_to_name[source_id]

        for dep in node["deps"]:
            target_id = dep["pkg"]
            target_package = package_by_id.get(target_id)

            if target_id in workspace_ids:
                target = id_to_name[target_id]
                is_workspace = True
            else:
                target = (
                    target_package["name"]
                    if target_package is not None
                    else target_id
                )
                is_workspace = False

            for dep_kind in dep["dep_kinds"]:
                kind = kind_name(dep_kind["kind"])

                if not allowed_edge(
                    source, target, kind, is_workspace
                ):
                    report(
                        source,
                        target,
                        kind,
                        "Unexpected resolved dependency",
                    )

    # Check every package reachable from the approved core package.
    core_ids = [
        package_id
        for package_id, name in id_to_name.items()
        if name == "isolane-core"
    ]

    nodes = {
        node["id"]: node
        for node in metadata["resolve"]["nodes"]
    }

    if len(core_ids) != 1:
        errors.add("Expected exactly one approved isolane-core package")
        return

    pending = [(core_ids[0], ["isolane-core"])]
    visited = set()

    while pending:
        current_id, path = pending.pop()

        if current_id in visited:
            continue

        visited.add(current_id)
        node = nodes.get(current_id)

        if node is None:
            continue

        source_package = package_by_id.get(current_id)
        source = (
            source_package["name"]
            if source_package is not None
            else current_id
        )

        for dep in node["deps"]:
            target_id = dep["pkg"]
            target_package = package_by_id.get(target_id)
            target = (
                target_package["name"]
                if target_package is not None
                else target_id
            )

            for dep_kind in dep["dep_kinds"]:
                kind = kind_name(dep_kind["kind"])

                if target in CORE_FORBIDDEN_TRANSITIVE:
                    report(
                        source,
                        target,
                        kind,
                        "Forbidden transitive dependency reachable from core "
                        f"(path: {' -> '.join(path + [target])})",
                    )

            if target_id in nodes:
                pending.append((target_id, path + [target]))


def main():
    declared = run_metadata(no_deps=True)
    resolved = run_metadata()

    if declared is None or resolved is None:
        return 2

    declared_ids, expected = verify_workspace_identity(declared)
    resolved_ids, _ = verify_workspace_identity(resolved)

    if declared_ids != resolved_ids:
        errors.add(
            "Workspace package identities differ between "
            "declared and resolved Cargo metadata"
        )

    check_declared_edges(declared, declared_ids, expected)
    check_resolved_edges(resolved, resolved_ids)

    if errors:
        for error in sorted(errors):
            print(error, file=sys.stderr)
        return 1

    print("Architecture check passed.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
