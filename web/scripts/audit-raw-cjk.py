#!/usr/bin/env python3
"""List Chinese string literals that never pass through t().

The plain-language glossary and the English dictionary only apply to text that
goes through `t()`. A literal rendered raw (a prop, a table value, a constant)
silently keeps the internal wording and stays untranslated, so this reports
every CJK literal that is not an argument of `t(`.
"""
import pathlib
import re
import sys

CJK = re.compile(r'[\u4e00-\u9fff]')
SKIP_FILES = ('messages.en', 'i18n.ts', 'copy.ts')


def literals(source: str):
    """Yield (offset, value) for single/double quoted literals."""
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
            yield i, ''.join(buf)
            i = j + 1
            continue
        if ch == '`':
            j = i + 1
            buf = []
            span = j
            while j < n:
                c = source[j]
                if c == '\\':
                    buf.append(source[j:j + 2])
                    j += 2
                    continue
                if c == '$' and source[j + 1:j + 2] == '{':
                    yield span, ''.join(buf)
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
                    for inner_offset, inner_value in literals(source[code_start:j - 1]):
                        yield code_start + inner_offset, inner_value
                    span = j
                    continue
                if c == '`':
                    break
                buf.append(c)
                j += 1
            yield span, ''.join(buf)
            i = j + 1
            continue
        i += 1


def inside_t_call(source: str, offset: int) -> bool:
    """True when the literal sits in the argument list of a `t(...)` call.

    Handles `t(cond ? 'a' : 'b')` and `t(TABLE[key])`, which a plain prefix check
    would misreport as untranslated.
    """
    depth = 0
    i = offset - 1
    while i >= 0:
        ch = source[i]
        if ch in ')]}':
            depth += 1
        elif ch in '([{':
            if depth == 0:
                return source[max(0, i - 1):i] == 't'
            depth -= 1
        elif ch in '\'"`':
            quote = ch
            i -= 1
            while i >= 0 and source[i] != quote:
                if source[i] == '\\':
                    i -= 1
                i -= 1
        i -= 1
    return False


def main() -> None:
    root = pathlib.Path('src')
    total = 0
    for path in sorted(list(root.rglob('*.ts')) + list(root.rglob('*.tsx'))):
        if any(path.name.startswith(skip) or path.name == skip for skip in SKIP_FILES):
            continue
        source = path.read_text()
        for offset, value in literals(source):
            if not CJK.search(value):
                continue
            if inside_t_call(source, offset):
                continue
            line = source.count('\n', 0, offset) + 1
            total += 1
            print(f'{path}:{line}  {value[:90]!r}')
    print('CJK literals outside t():', total)


if __name__ == '__main__':
    sys.exit(main())
