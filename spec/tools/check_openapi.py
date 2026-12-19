#!/usr/bin/env python3
"""Structural checks for the OpenAPI files in spec/openapi.

Temporary tool for the specification phase (needs PyYAML and jsonschema >= 4.18). It is
not a full OpenAPI validator: a standard linter replaces it in CI with the repository
skeleton.

Checks:
  * the document declares OpenAPI 3.1 and has info, paths, components;
  * every internal $ref resolves;
  * every schema is a valid JSON Schema 2020-12 document;
  * no mapping has duplicate keys (YAML would silently keep the last one);
  * operationIds are unique and every path parameter is declared;
  * if any operation declares `x-required-role`, every operation does;
  * every string property named `secret` or `token` carries `x-secret: true`, and no
    other property does: `lgw api` saves those fields to files instead of printing them
    (docs/spec/lgw.md);
  * optionally, the dialect fixtures of the canonical model validate against the request
    and response schemas of the inference API (--fixtures DIR).

Usage:
  check_openapi.py spec/openapi/inference.yaml [--fixtures spec/fixtures/canonical/0.2]
"""
import argparse
import json
import pathlib
import re
import sys

import yaml
from jsonschema import Draft202012Validator
from referencing import Registry, Resource

HTTP_METHODS = {"get", "put", "post", "delete", "patch", "head", "options", "trace"}

# Fixture file name -> schema in components/schemas of inference.yaml.
FIXTURE_SCHEMAS = {
    "chat_completions.request.json": "ChatCompletionRequest",
    "chat_completions.response.json": "ChatCompletion",
    "chat_completions.error.not-allowed.json": "OpenAIErrorResponse",
    "messages.request.json": "MessageRequest",
    "messages.response.json": "Message",
    "responses.request.json": "ResponseRequest",
    "responses.response.json": "ResponseObject",
    "embeddings.request.json": "EmbeddingRequest",
    "embeddings.request.tokens.json": "EmbeddingRequest",
    "embeddings.provider-request.json": "EmbeddingRequest",
    "embeddings.response.json": "EmbeddingResponse",
    "embeddings.provider-response.json": "EmbeddingResponse",
    "embeddings.error.no-embedding-deployment.json": "OpenAIErrorResponse",
}


class _StrictLoader(yaml.SafeLoader):
    duplicates = []


def _construct_mapping(loader, node, deep=False):
    keys = [k.value for k, _ in node.value]
    for k in sorted({k for k in keys if keys.count(k) > 1}):
        _StrictLoader.duplicates.append(f"line {node.start_mark.line + 1}: duplicate key '{k}'")
    return yaml.SafeLoader.construct_mapping(loader, node, deep)


_StrictLoader.add_constructor(yaml.resolver.BaseResolver.DEFAULT_MAPPING_TAG, _construct_mapping)


def resolve_pointer(doc, ref):
    node = doc
    for part in ref[2:].split("/"):
        part = part.replace("~1", "/").replace("~0", "~")
        node = node[part]
    return node


def walk(node, path=""):
    yield path, node
    if isinstance(node, dict):
        for k, v in node.items():
            yield from walk(v, f"{path}/{k}")
    elif isinstance(node, list):
        for i, v in enumerate(node):
            yield from walk(v, f"{path}/{i}")


def schema_nodes(doc):
    """Yield (location, schema) for every schema object in the document."""
    for name, schema in doc.get("components", {}).get("schemas", {}).items():
        yield f"#/components/schemas/{name}", schema
    for path, node in walk(doc):
        if path.startswith("/components/schemas"):
            continue
        if isinstance(node, dict) and isinstance(node.get("schema"), dict):
            yield f"#{path}/schema", node["schema"]


def check(doc):
    errors = []
    if not str(doc.get("openapi", "")).startswith("3.1"):
        errors.append("openapi must be 3.1.x")
    for key in ("info", "paths", "components"):
        if key not in doc:
            errors.append(f"missing top-level '{key}'")

    for path, node in walk(doc):
        if isinstance(node, dict) and isinstance(node.get("$ref"), str):
            ref = node["$ref"]
            if not ref.startswith("#/"):
                errors.append(f"{path}: external $ref not allowed: {ref}")
                continue
            try:
                resolve_pointer(doc, ref)
            except (KeyError, IndexError, TypeError):
                errors.append(f"{path}: unresolved $ref {ref}")

    for loc, schema in schema_nodes(doc):
        try:
            Draft202012Validator.check_schema(schema)
        except Exception as exc:  # jsonschema.SchemaError
            errors.append(f"{loc}: invalid JSON Schema: {exc.message}")

    ops = [(p, m, op) for p, item in doc.get("paths", {}).items()
           for m, op in item.items() if m in HTTP_METHODS]
    if any("x-required-role" in op for _, _, op in ops):
        for p, m, op in ops:
            if "x-required-role" not in op:
                errors.append(f"{m.upper()} {p}: missing x-required-role")

    errors += check_secret_fields(doc)

    seen_ids = {}
    for p, item in doc.get("paths", {}).items():
        declared = set(re.findall(r"{([^}]+)}", p))
        for method, op in item.items():
            if method not in HTTP_METHODS:
                continue
            op_id = op.get("operationId")
            if not op_id:
                errors.append(f"{method.upper()} {p}: missing operationId")
            elif op_id in seen_ids:
                errors.append(f"{method.upper()} {p}: duplicate operationId {op_id}")
            else:
                seen_ids[op_id] = p
            if not op.get("responses"):
                errors.append(f"{method.upper()} {p}: no responses")
            params = []
            for prm in op.get("parameters", []) + item.get("parameters", []):
                if "$ref" in prm:
                    prm = resolve_pointer(doc, prm["$ref"])
                params.append(prm)
            in_path = {prm["name"] for prm in params if prm.get("in") == "path"}
            if declared != in_path:
                errors.append(f"{method.upper()} {p}: path params {declared} != declared {in_path}")
    return errors


SECRET_FIELDS = {"secret", "token"}


def check_secret_fields(doc):
    """A string field named `secret` or `token` is a secret shown once, and only those are."""
    errors = []
    for path, node in walk(doc):
        props = node.get("properties") if isinstance(node, dict) else None
        if not isinstance(props, dict):
            continue
        for name, prop in props.items():
            if not isinstance(prop, dict):
                continue
            is_string = prop.get("type") == "string"
            marked = prop.get("x-secret") is True
            if name in SECRET_FIELDS and is_string and not marked:
                errors.append(f"{path}/properties/{name}: string field named {name!r} without x-secret: true")
            if marked and not (name in SECRET_FIELDS and is_string):
                errors.append(f"{path}/properties/{name}: x-secret only on string fields named secret or token")
    return errors


def check_fixtures(doc, fixtures_dir):
    errors, count = [], 0
    # Expose components/schemas as a resource so that '#/components/schemas/X' refs work.
    resource = Resource.from_contents({"$schema": "https://json-schema.org/draft/2020-12/schema", **doc})
    registry = Registry().with_resource("urn:inference", resource)
    for file in sorted(pathlib.Path(fixtures_dir).glob("*/*.json")):
        name = FIXTURE_SCHEMAS.get(file.name)
        if not name:
            continue
        validator = Draft202012Validator(
            {"$ref": f"urn:inference#/components/schemas/{name}"}, registry=registry
        )
        instance = json.loads(file.read_text())
        for err in validator.iter_errors(instance):
            errors.append(f"{file}: {'/'.join(map(str, err.absolute_path))}: {err.message}")
        count += 1
    return errors, count


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("openapi")
    ap.add_argument("--fixtures")
    args = ap.parse_args()
    doc = yaml.load(pathlib.Path(args.openapi).read_text(), Loader=_StrictLoader)
    errors = [f"YAML {d}" for d in _StrictLoader.duplicates] + check(doc)
    fixture_count = 0
    if args.fixtures and not errors:
        fx_errors, fixture_count = check_fixtures(doc, args.fixtures)
        errors += fx_errors
    for e in errors:
        print(f"ERROR {e}")
    ops = sum(1 for item in doc.get("paths", {}).values() for m in item if m in HTTP_METHODS)
    print(f"{args.openapi}: {ops} operations, {len(doc.get('components', {}).get('schemas', {}))} schemas, "
          f"{fixture_count} fixtures checked, {len(errors)} errors")
    sys.exit(1 if errors else 0)


if __name__ == "__main__":
    main()
