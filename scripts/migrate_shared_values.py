#!/usr/bin/env python3
"""Rewrite code written against BRRTRouter's `String` request values for story 17.4.2.

Story 17.4.2 changed the type of a header, cookie or parameter value, and of a request's `path`,
`handler_name` and `raw_query`, from `String` to `SharedStr`, and a typed request's
`path_params` / `query_params` from `HashMap<String, String>` to `Params`. Handlers that read
values (`get_header`, `get_path_param`, `req.path_params.get("id")`) compile unchanged. Code that
builds a request or a header list from `String`s does not; almost all of it is in tests. This
script makes those edits:

    python3 scripts/migrate_shared_values.py <dir>...            # print what would change
    python3 scripts/migrate_shared_values.py --write <dir>...    # change the files

What it rewrites, in every `.rs` file under the directories (not under `target/` or `.git/`):

1. In a `HandlerRequest { .. }`, `TypedHandlerRequest { .. }` or `RouteMatch { .. }` literal:
     path: "/pets".to_string(),                  ->  path: "/pets".into(),
     handler_name: name.to_string(),             ->  handler_name: name.to_string().into(),
     raw_query: Some("a=1".to_string()),         ->  raw_query: Some("a=1".into()),
2. In a `TypedHandlerRequest { .. }` literal:
     path_params: HashMap::new(),                ->  path_params: Default::default(),
     query_params: HashMap::from([..]),          ->  query_params: HashMap::from([..]).into(),
3. A header, cookie or parameter pair, wherever it is written (`push`, `smallvec![..]`, `map`):
     headers.push((Arc::from("x"), "v".to_string()));  ->  headers.push((Arc::from("x"), "v".into()));
     smallvec![(Arc::from("x"), format!("{v}"))]       ->  smallvec![(Arc::from("x"), format!("{v}").into())]
     .map(|(k, v)| (Arc::from(*k), v.to_string()))     ->  .map(|(k, v)| (Arc::from(*k), v.to_string().into()))
     headers.push(("x".into(), format!("{v}")));       ->  headers.push(("x".into(), format!("{v}").into()));

`.into()` on a value that already has the right type does nothing, so a rewrite that was not
needed still compiles. What the script does not do, and the compiler then points at: a `String`
taken *out* of a request (`let p: String = req.path.clone()` becomes `req.path.to_string()`,
`(k.to_string(), v.clone())` becomes `(k.to_string(), v.to_string())`), a request field given to
`tracing` by value (`route = req.path` becomes `route = %req.path`), and a function signature
that names `(Arc<str>, String)`.

Run `cargo check --all-targets` afterwards; `docs/MIGRATION_17_4_2_SHARED_VALUES.md` lists every
pattern with its replacement.
"""

from __future__ import annotations

import argparse
import re
import sys
from pathlib import Path

LITERAL = re.compile(r"\b(?:(Typed)?HandlerRequest|RouteMatch)\s*(?:::\s*<[^{};]*>)?\s*\{")
NOT_A_LITERAL = re.compile(r"\b(struct|impl|fn|use|enum|trait|mod|match|for|if|while)\b[^\n]*$")
STRING_FIELDS = ("path", "handler_name")
PARAM_FIELDS = ("path_params", "query_params")
EMPTY_MAP = re.compile(
    r"^(?:std::collections::)?HashMap(?:::<[^>]*>)?::(?:new|default)\(\)$"
)
QUOTED = r'"(?:[^"\\]|\\.)*"'
LITERAL_TO_STRING = re.compile(
    rf"^({QUOTED})\s*\.\s*(?:to_string|to_owned|into)\(\)$|^String::from\(\s*({QUOTED})\s*\)$"
)
# A tuple that starts with `Arc::from(..)`: a header, cookie or parameter pair. Not a call
# (`f(Arc::from(a), b)`), whose `(` follows a name.
PAIR = re.compile(
    r"(?<![A-Za-z0-9_>!])\(\s*(?:std::sync::)?Arc::from\("
    rf"|\.push\(\s*\(\s*{QUOTED}\s*\.into\(\)"
)
OPEN, CLOSE = "([{", ")]}"


def skip_string(src: str, i: int) -> int:
    """Index just past the string or char literal that starts at `i`."""
    if src.startswith("r", i):
        m = re.match(r'r(#*)"', src[i:])
        if m:
            end = src.find('"' + m.group(1), i + len(m.group(0)))
            return len(src) if end < 0 else end + 1 + len(m.group(1))
    quote = src[i]
    j = i + 1
    while j < len(src):
        if src[j] == "\\":
            j += 2
            continue
        if src[j] == quote:
            return j + 1
        j += 1
    return len(src)


def is_char_literal(src: str, i: int) -> bool:
    """A `'` that starts a char literal, not a lifetime."""
    return bool(re.match(r"'(?:\\.[^']*|[^'\\])'", src[i:]))


def expression_end(src: str, start: int) -> int:
    """Index of the `,` or closing bracket that ends the expression starting at `start`."""
    depth = 0
    i = start
    while i < len(src):
        c = src[i]
        if c == '"' or (c == "r" and re.match(r'r#*"', src[i:])):
            i = skip_string(src, i)
            continue
        if c == "'" and is_char_literal(src, i):
            i = skip_string(src, i)
            continue
        if src.startswith("//", i):
            nl = src.find("\n", i)
            i = len(src) if nl < 0 else nl
            continue
        if c in OPEN:
            depth += 1
        elif c in CLOSE:
            if depth == 0:
                return i
            depth -= 1
        elif c == "," and depth == 0:
            return i
        i += 1
    return len(src)


def to_shared(expr: str) -> str:
    """`expr` as something that converts to a `SharedStr` (or stays what it is)."""
    e = expr.strip()
    m = LITERAL_TO_STRING.match(e)
    if m:
        return f"{m.group(1) or m.group(2)}.into()"
    if e.endswith(".into()") or e in ("Default::default()", "SharedStr::default()"):
        return e
    if re.fullmatch(QUOTED, e):
        return f"{e}.into()"
    needs_parens = bool(re.search(r"\s(?:\+|as|if|\|\||&&)\s", e)) and not e.startswith("(")
    return f"({e}).into()" if needs_parens else f"{e}.into()"


def to_params(expr: str) -> str:
    e = expr.strip()
    if EMPTY_MAP.match(e):
        return "Default::default()"
    if e.endswith(".into()") or e in ("Default::default()", "Params::new()", "Params::default()"):
        return e
    if re.fullmatch(r"[A-Za-z_][A-Za-z0-9_]*", e):
        return e  # a variable: field shorthand or a value the compiler will check
    return f"{e}.into()"


def to_raw_query(expr: str) -> str:
    e = expr.strip()
    m = re.fullmatch(r"Some\((.*)\)", e, re.S)
    if not m:
        return e
    return f"Some({to_shared(m.group(1))})"


def literal_edits(src: str) -> list[tuple[int, int, str]]:
    edits = []
    for m in LITERAL.finditer(src):
        line_start = src.rfind("\n", 0, m.start()) + 1
        before = src[line_start : m.start()]
        if NOT_A_LITERAL.search(before) or before.lstrip().startswith("//"):
            continue
        if re.search(r"->\s*$", before):
            continue  # a function's return type followed by its body
        typed = bool(m.group(1))
        i = m.end()
        while i < len(src):
            field = re.compile(r"\s*(?://[^\n]*\n\s*)*([a-z_][a-z0-9_]*)\s*(:)?(?!:)").match(src, i)
            if not field:
                break
            name, has_value = field.group(1), field.group(2)
            value_start = field.end()
            end = expression_end(src, value_start) if has_value else value_start
            if has_value:
                expr = src[value_start:end]
                new = None
                if name in STRING_FIELDS:
                    new = to_shared(expr)
                elif name == "raw_query":
                    new = to_raw_query(expr)
                elif typed and name in PARAM_FIELDS:
                    new = to_params(expr)
                if new is not None and new != expr.strip():
                    lead = len(expr) - len(expr.lstrip())
                    edits.append((value_start + lead, value_start + len(expr.rstrip()), new))
            if end >= len(src) or src[end] != ",":
                break
            i = end + 1
    return edits


def pair_edits(src: str) -> list[tuple[int, int, str]]:
    edits = []
    for m in PAIR.finditer(src):
        if src[m.end() - 1] == "(" and "Arc::from" in m.group(0):
            name_end = expression_end(src, m.end())  # the `)` closing `Arc::from(`
            comma = expression_end(src, name_end + 1)
        else:
            comma = expression_end(src, m.end())  # after `"name".into()`
        if comma >= len(src) or src[comma] != ",":
            continue
        value_start = comma + 1
        value_end = expression_end(src, value_start)
        expr = src[value_start:value_end]
        closing = re.compile(r",?\s*\)").match(src, value_end)
        if not expr.strip() or not closing:
            continue  # not a pair: a longer tuple, or unbalanced
        new = to_shared(expr)
        if new != expr.strip():
            lead = len(expr) - len(expr.lstrip())
            edits.append((value_start + lead, value_start + len(expr.rstrip()), new))
    return edits


def migrate(src: str) -> tuple[str, int]:
    edits = sorted(set(literal_edits(src) + pair_edits(src)))
    kept, last_end = [], -1
    for start, end, new in edits:
        if start >= last_end:  # an edit inside another (a push inside a literal's field) waits
            kept.append((start, end, new))
            last_end = end
    for start, end, new in reversed(kept):
        src = src[:start] + new + src[end:]
    return src, len(kept)


def rust_files(roots: list[Path]):
    for root in roots:
        if root.is_file():
            yield root
            continue
        for path in sorted(root.rglob("*.rs")):
            if not {"target", ".git", "node_modules"} & set(path.parts):
                yield path


SELF_TEST = (
    """
fn f() -> TypedHandlerRequest<Req> {
    let a = TypedHandlerRequest {
        method: Method::GET,
        path: "/pets/{id}".to_string(),
        handler_name: name.to_string(),
        path_params: std::collections::HashMap::new(),
        query_params: HashMap::from([("q".to_string(), q.to_string())]),
        data,
        jwt_claims: None,
    };
    let b = HandlerRequest {
        path: format!("/pets/{}", id),
        handler_name: String::from("get_pet"),
        path_params: ParamVec::new(),
        raw_query: Some("a=1, b".to_string()),
        headers,
        ..other
    };
    headers.push((Arc::from("x-a"), "v".to_string()));
    headers.push((Arc::from(k), format!("Bearer {}", token(1, 2))));
    headers.push((Arc::from("x-b"), value));
    let v: HeaderVec = smallvec![(Arc::from("a"), "1".to_string()), (
        Arc::from("b"),
        two.clone()
    )];
    call(Arc::from("n"), other);
    headers.push((
        Arc::from("x-c"),
        "w".to_string(),
    ));
    let m = RouteMatch { route, handler_name: handler.to_string(), path_params };
    headers.push(("authorization".into(), format!("Bearer {token}")));
    a
}
impl TryFrom<HandlerRequest> for Req {}
""",
    """
fn f() -> TypedHandlerRequest<Req> {
    let a = TypedHandlerRequest {
        method: Method::GET,
        path: "/pets/{id}".into(),
        handler_name: name.to_string().into(),
        path_params: Default::default(),
        query_params: HashMap::from([("q".to_string(), q.to_string())]).into(),
        data,
        jwt_claims: None,
    };
    let b = HandlerRequest {
        path: format!("/pets/{}", id).into(),
        handler_name: "get_pet".into(),
        path_params: ParamVec::new(),
        raw_query: Some("a=1, b".into()),
        headers,
        ..other
    };
    headers.push((Arc::from("x-a"), "v".into()));
    headers.push((Arc::from(k), format!("Bearer {}", token(1, 2)).into()));
    headers.push((Arc::from("x-b"), value.into()));
    let v: HeaderVec = smallvec![(Arc::from("a"), "1".into()), (
        Arc::from("b"),
        two.clone().into()
    )];
    call(Arc::from("n"), other);
    headers.push((
        Arc::from("x-c"),
        "w".into(),
    ));
    let m = RouteMatch { route, handler_name: handler.to_string().into(), path_params };
    headers.push(("authorization".into(), format!("Bearer {token}").into()));
    a
}
impl TryFrom<HandlerRequest> for Req {}
""",
)


def self_test() -> int:
    got, count = migrate(SELF_TEST[0])
    if got != SELF_TEST[1]:
        sys.stderr.write("self-test FAILED; got:\n" + got)
        return 1
    again, more = migrate(got)
    if more or again != got:
        sys.stderr.write("self-test FAILED: a second run changed the result\n")
        return 1
    print(f"self-test ok ({count} edits; a second run changes nothing)")
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("paths", nargs="*", type=Path, help="directories or .rs files")
    parser.add_argument("--write", action="store_true", help="change the files (default: report)")
    parser.add_argument("--self-test", action="store_true", help="check the script's own rules")
    args = parser.parse_args()
    if args.self_test:
        return self_test()
    if not args.paths:
        parser.error("give at least one directory or file")
    files = edits = 0
    for path in rust_files(args.paths):
        try:
            src = path.read_text(encoding="utf-8")
        except (OSError, UnicodeDecodeError):
            continue
        new, count = migrate(src)
        if count:
            files += 1
            edits += count
            print(f"{count:4d}  {path}")
            if args.write:
                path.write_text(new, encoding="utf-8")
    verb = "changed" if args.write else "would change"
    print(f"{verb} {edits} places in {files} files")
    return 0


if __name__ == "__main__":
    sys.exit(main())
