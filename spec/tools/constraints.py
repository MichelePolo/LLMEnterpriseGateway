"""Reference reader of the `x-gateway-constraints` request header (ADR-0054).

The header is an RFC 9651 Dictionary (Structured Field Values for HTTP). This module
parses the full RFC 9651 grammar, then applies the gateway's own rules, which are stricter
than the RFC where a lax reading could drop a constraint:

  1. the combined field value is at most 1024 bytes                 -> too_long
  2. it is not empty or only spaces                                 -> empty
  3. it parses as an RFC 9651 Dictionary                            -> syntax
  4. no key appears twice (RFC 9651 would keep the last one)        -> duplicate_key
  then, member by member, in header order:
  5. the key is one of local, families, fallback, mode              -> unknown_key
  6. neither the member nor an item of its inner list has
     parameters                                                     -> parameters
  7. local and fallback are Booleans, mode is a Token, families an
     Inner List of Tokens                                           -> type
  8. mode is compatible, strict or native                           -> unknown_mode
  9. families is not empty                                          -> empty_families
 10. every family is a provider family of the snapshot schema       -> unknown_family

The first failed rule decides the reason. Any failure answers 400 with the error code
`constraints_invalid` before routing; the message names the reason. Several field lines are
combined with ", " before parsing, as RFC 9110 and RFC 9651 prescribe.

The result is normalized: every key present, families sorted and without repetitions, absent
when the header does not name it (any family is allowed).

Usage:
  python3 spec/tools/constraints.py 'local, mode=strict'
      print the normalized constraints, or the reason of the rejection
The gateway must give the same answer for every vector in
spec/fixtures/constraints/0.1/vectors.json, which spec/tools/validate_documents.py replays.
"""
import base64
import json
import string
import sys
from decimal import Decimal

MAX_BYTES = 1024
KEYS = ("local", "families", "fallback", "mode")
MODES = ("compatible", "strict", "native")
FAMILIES = ("anthropic", "openai", "xai", "google", "openai_compatible", "ollama", "vllm", "lmstudio")

DIGITS = set(string.digits)
LCALPHA = set(string.ascii_lowercase)
ALPHA = set(string.ascii_letters)
KEY_CHARS = LCALPHA | DIGITS | set("_-.*")
TCHAR = ALPHA | DIGITS | set("!#$%&'*+-.^_`|~")
TOKEN_CHARS = TCHAR | set(":/")
BASE64_CHARS = ALPHA | DIGITS | set("+/=")
HEX_LOWER = set("0123456789abcdef")


class ParseError(Exception):
    pass


class Token(str):
    """An RFC 9651 Token, kept apart from a String."""


class DisplayString(str):
    """An RFC 9651 Display String."""


class Date(int):
    """An RFC 9651 Date (seconds since the epoch)."""


class _Input:
    def __init__(self, text):
        self.text = text
        self.pos = 0

    def empty(self):
        return self.pos >= len(self.text)

    def peek(self):
        return "" if self.empty() else self.text[self.pos]

    def take(self):
        if self.empty():
            raise ParseError("unexpected end")
        char = self.text[self.pos]
        self.pos += 1
        return char

    def skip(self, chars):
        while not self.empty() and self.text[self.pos] in chars:
            self.pos += 1


def parse_dictionary(text):
    """RFC 9651 section 4.2.2. Returns the members in order, repeated keys included,
    as a list of (key, (value, parameters)); a value is a bare item or a list of items
    (an Inner List), an item is (bare item, parameters)."""
    if not text.isascii():
        raise ParseError("not ASCII")
    inp = _Input(text)
    inp.skip(" ")
    members = []
    while not inp.empty():
        key = _parse_key(inp)
        if inp.peek() == "=":
            inp.take()
            member = _parse_item_or_inner_list(inp)
        else:
            member = (True, _parse_parameters(inp))
        members.append((key, member))
        inp.skip(" \t")
        if inp.empty():
            break
        if inp.take() != ",":
            raise ParseError("expected a comma")
        inp.skip(" \t")
        if inp.empty():
            raise ParseError("trailing comma")
    inp.skip(" ")
    if not inp.empty():
        raise ParseError("trailing characters")
    return members


def _parse_item_or_inner_list(inp):
    if inp.peek() == "(":
        return _parse_inner_list(inp)
    return _parse_item(inp)


def _parse_inner_list(inp):
    inp.take()
    items = []
    while not inp.empty():
        inp.skip(" ")
        if inp.peek() == ")":
            inp.take()
            return (items, _parse_parameters(inp))
        items.append(_parse_item(inp))
        if inp.peek() not in (" ", ")"):
            raise ParseError("expected a space or ')'")
    raise ParseError("inner list not closed")


def _parse_item(inp):
    return (_parse_bare_item(inp), _parse_parameters(inp))


def _parse_bare_item(inp):
    char = inp.peek()
    if char == "-" or char in DIGITS:
        return _parse_number(inp)
    if char == '"':
        return _parse_string(inp)
    if char in ALPHA or char == "*":
        return _parse_token(inp)
    if char == ":":
        return _parse_bytes(inp)
    if char == "?":
        return _parse_boolean(inp)
    if char == "@":
        return _parse_date(inp)
    if char == "%":
        return _parse_display_string(inp)
    raise ParseError("not a bare item")


def _parse_parameters(inp):
    params = []
    while inp.peek() == ";":
        inp.take()
        inp.skip(" ")
        key = _parse_key(inp)
        value = True
        if inp.peek() == "=":
            inp.take()
            value = _parse_bare_item(inp)
        params.append((key, value))
    return params


def _parse_key(inp):
    char = inp.peek()
    if not (char in LCALPHA or char == "*"):
        raise ParseError("a key starts with a lowercase letter or '*'")
    out = ""
    while not inp.empty() and inp.peek() in KEY_CHARS:
        out += inp.take()
    return out


def _parse_number(inp):
    sign, digits, decimal = 1, "", False
    if inp.peek() == "-":
        inp.take()
        sign = -1
    if inp.peek() not in DIGITS or inp.empty():
        raise ParseError("a number needs a digit")
    while not inp.empty():
        char = inp.peek()
        if char in DIGITS:
            digits += inp.take()
        elif not decimal and char == ".":
            if len(digits) > 12:
                raise ParseError("integer part too long")
            digits += inp.take()
            decimal = True
        else:
            break
        if not decimal and len(digits) > 15:
            raise ParseError("integer too long")
        if decimal and len(digits) > 16:
            raise ParseError("decimal too long")
    if not decimal:
        return sign * int(digits)
    if digits.endswith(".") or len(digits.split(".")[1]) > 3:
        raise ParseError("bad fraction")
    return sign * Decimal(digits)


def _parse_string(inp):
    inp.take()
    out = ""
    while True:
        char = inp.take()
        if char == "\\":
            nxt = inp.take()
            if nxt not in ('"', "\\"):
                raise ParseError("bad escape")
            out += nxt
        elif char == '"':
            return out
        elif not (0x20 <= ord(char) <= 0x7E):
            raise ParseError("bad character in a string")
        else:
            out += char


def _parse_token(inp):
    out = inp.take()
    while not inp.empty() and inp.peek() in TOKEN_CHARS:
        out += inp.take()
    return Token(out)


def _parse_bytes(inp):
    inp.take()
    end = inp.text.find(":", inp.pos)
    if end < 0:
        raise ParseError("byte sequence not closed")
    chunk = inp.text[inp.pos:end]
    if any(c not in BASE64_CHARS for c in chunk):
        raise ParseError("bad base64")
    # RFC 4648 with the padding synthesized when missing (RFC 9651 section 4.2.7): "="
    # only at the end and never more than the last group needs, and no lone character
    # in the last group. Spelled out instead of left to a decoder, whose leniency
    # changes between libraries: the gateway applies the same rule.
    data = chunk.rstrip("=")
    if "=" in data or len(data) % 4 == 1 or len(chunk) - len(data) > -len(data) % 4:
        raise ParseError("bad base64")
    inp.pos = end + 1
    return base64.b64decode(data + "=" * (-len(data) % 4))


def _parse_boolean(inp):
    inp.take()
    char = inp.take()
    if char == "1":
        return True
    if char == "0":
        return False
    raise ParseError("a boolean is ?0 or ?1")


def _parse_date(inp):
    inp.take()
    value = _parse_number(inp)
    if isinstance(value, Decimal):
        raise ParseError("a date is an integer")
    return Date(value)


def _parse_display_string(inp):
    inp.take()
    if inp.take() != '"':
        raise ParseError("a display string starts with %\"")
    raw = bytearray()
    while True:
        char = inp.take()
        if char == "%":
            pair = inp.take() + inp.take()
            if any(c not in HEX_LOWER for c in pair):
                raise ParseError("bad percent escape")
            raw.append(int(pair, 16))
        elif char == '"':
            try:
                return DisplayString(raw.decode("utf-8"))
            except UnicodeDecodeError as e:
                raise ParseError("bad UTF-8") from e
        elif not (0x20 <= ord(char) <= 0x7E):
            raise ParseError("bad character in a display string")
        else:
            raw.append(ord(char))


def read(field_lines):
    """Read the header from its field lines. Returns (constraints, None) when accepted,
    (None, reason) when rejected."""
    value = ", ".join(field_lines)
    if len(value.encode("utf-8")) > MAX_BYTES:
        return None, "too_long"
    if value.strip(" \t") == "":
        return None, "empty"
    try:
        members = parse_dictionary(value)
    except ParseError:
        return None, "syntax"
    keys = [k for k, _ in members]
    if len(set(keys)) != len(keys):
        return None, "duplicate_key"
    out = {"local": False, "fallback": True, "mode": "compatible"}
    for key, (val, params) in members:
        if key not in KEYS:
            return None, "unknown_key"
        if params or (isinstance(val, list) and any(p for _, p in val)):
            return None, "parameters"
        if key in ("local", "fallback"):
            if not isinstance(val, bool):
                return None, "type"
            out[key] = val
        elif key == "mode":
            if not isinstance(val, Token):
                return None, "type"
            if val not in MODES:
                return None, "unknown_mode"
            out["mode"] = str(val)
        else:
            if not isinstance(val, list) or any(not isinstance(item, Token) for item, _ in val):
                return None, "type"
            if not val:
                return None, "empty_families"
            if any(item not in FAMILIES for item, _ in val):
                return None, "unknown_family"
            out["families"] = sorted({str(item) for item, _ in val})
    return out, None


if __name__ == "__main__":
    if len(sys.argv) < 2:
        sys.exit(__doc__)
    constraints, reason = read(sys.argv[1:])
    print(json.dumps(constraints) if reason is None else f"constraints_invalid: {reason}")
    sys.exit(0 if reason is None else 1)
