#!/usr/bin/env python3
"""Apply a plain-language pass to src/lib/copy.ts and src/lib/messages.en.plain.ts.

A "pass" is a list of (source key, plain Chinese, English). Keys are verified
against the sources first, so a typo cannot silently do nothing. Existing
glossary entries are rewritten in place; new ones are appended.

Usage from another script:

    from plain_apply import apply_pairs
    apply_pairs([('原生字幕', '工程里的字幕', 'Captions in the project')])
"""
import pathlib
import re
import sys

ROOT = pathlib.Path('src')


def ts(value: str) -> str:
    return "'" + value.replace('\\', '\\\\').replace("'", "\\'") + "'"


def sources() -> str:
    return '\n'.join(
        p.read_text()
        for p in list(ROOT.rglob('*.ts')) + list(ROOT.rglob('*.tsx'))
        if not p.name.startswith('messages.en') and p.name not in ('i18n.ts', 'copy.ts')
    )


def apply_pairs(pairs: list[tuple[str, str, str]]) -> None:
    text = sources()
    # match the raw text: JSX attributes use double quotes for the same string
    unknown = [key for key, _, _ in pairs if key not in text]
    if unknown:
        print('keys not found in sources (nothing applied):')
        for key in unknown:
            print(' ', repr(key))
        sys.exit(1)

    copy_path = ROOT / 'lib/copy.ts'
    body = copy_path.read_text()
    appended = []
    for key, plain, _ in pairs:
        pattern = re.compile(r"^  " + re.escape(ts(key)) + r":\s*\n?\s*'(?:[^'\\]|\\.)*',\n", re.M)
        entry = f'  {ts(key)}: {ts(plain)},\n'
        if pattern.search(body):
            body = pattern.sub(entry, body, count=1)
        else:
            appended.append(entry)
    if appended:
        body = body.rstrip('\n')
        assert body.endswith('};'), body[-40:]
        body = body[: -len('};')] + ''.join(appended) + '};\n'
    copy_path.write_text(body)

    en_path = ROOT / 'lib/messages.en.plain.ts'
    en = en_path.read_text()
    en_body = en[en.index('{') + 1: en.rindex('}')]
    existing = set(re.findall(r"^\s{2}'((?:[^'\\]|\\.)*)':", en_body, re.M))
    new_en = [f'  {ts(plain)}: {ts(english)},\n' for _, plain, english in pairs if plain not in existing]
    if new_en:
        en = en.rstrip('\n')
        en = en[: -len('};')] + ''.join(new_en) + '};\n'
        en_path.write_text(en)

    print(f'copy.ts: {len(pairs) - len(appended)} rewritten, {len(appended)} appended')
    print(f'messages.en.plain.ts: {len(new_en)} English entries added')
