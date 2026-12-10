#!/usr/bin/env python3
"""Audit string literals for corruption left by the automated i18n wrapping.

The wrapper inserted `t(` / `)` fragments; when a regex mis-fired it could land
inside a literal. TypeScript cannot see that, so this walks the source with a
small lexer and reports literals that look damaged.

Template literals are checked span by span: the text between `${…}` is content,
the interpolations are code and legitimately contain `t('…')`.
"""
import pathlib
import re

MARKERS = [
    ('contains t(', lambda v: 't(' in v),
    ('starts with )', lambda v: v.startswith(')')),
    ('ends with (', lambda v: v.endswith('(')),
    ('unbalanced parens', lambda v: v.count('(') != v.count(')')),
]


def scan(source: str):
    """Yield (offset, quote, value) for string and template text spans."""
    i, n = 0, len(source)
    while i < n:
        ch = source[i]
        if ch == '/' and source[i + 1:i + 2] == '/':
            end = source.find('\n', i)
            i = n if end < 0 else end
            continue
        if ch == '/' and source[i + 1:i + 2] == '*':
            end = source.find('*/', i + 2)
            i = n if end < 0 else end + 2
            continue
        if ch in '\'"':
            quote = ch
            j = i + 1
            buf = []
            while j < n:
                c = source[j]
                if c == '\\':
                    buf.append(source[j:j + 2])
                    j += 2
                    continue
                if c == quote:
                    break
                buf.append(c)
                j += 1
            yield i, quote, ''.join(buf)
            i = j + 1
            continue
        if ch == '`':
            j = i + 1
            buf = []
            span_start = j
            while j < n:
                c = source[j]
                if c == '\\':
                    buf.append(source[j:j + 2])
                    j += 2
                    continue
                if c == '$' and source[j + 1:j + 2] == '{':
                    yield span_start, '`', ''.join(buf)
                    buf = []
                    depth = 1
                    code_start = j + 2
                    j += 2
                    while j < n and depth:
                        if source[j] == '{':
                            depth += 1
                        elif source[j] == '}':
                            depth -= 1
                        elif source[j] in '\'"`':
                            q = source[j]
                            j += 1
                            while j < n and source[j] != q:
                                if source[j] == '\\':
                                    j += 1
                                j += 1
                        j += 1
                    # literals inside the interpolation are real literals too
                    for inner_offset, inner_quote, inner_value in scan(source[code_start:j - 1]):
                        yield code_start + inner_offset, inner_quote, inner_value
                    span_start = j
                    continue
                if c == '`':
                    break
                buf.append(c)
                j += 1
            yield span_start, '`', ''.join(buf)
            i = j + 1
            continue
        i += 1


def main() -> None:
    root = pathlib.Path('src')
    total = 0
    for path in sorted(list(root.rglob('*.ts')) + list(root.rglob('*.tsx'))):
        if path.name.startswith('messages.en') or path.name in ('i18n.ts', 'copy.ts'):
            continue
        source = path.read_text()
        for offset, quote, value in scan(source):
            hits = [label for label, test in MARKERS if test(value)]
            if not hits:
                continue
            line = source.count('\n', 0, offset) + 1
            total += 1
            print(f'{path}:{line}  [{", ".join(hits)}]  {value[:80]!r}')
    print('suspicious literals:', total)


main()
