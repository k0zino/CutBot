import { readFileSync, readdirSync, statSync } from 'node:fs';
import { join } from 'node:path';

const root = 'src';
function walk(dir) {
  const out = [];
  for (const entry of readdirSync(dir)) {
    const path = join(dir, entry);
    if (statSync(path).isDirectory()) out.push(...walk(path));
    else if (/\.(ts|tsx)$/.test(entry)) out.push(path);
  }
  return out;
}

const STRICT = /(?<![\w$.])t\('((?:[^'\\]|\\.)*)'\)/g;
const keys = new Set();
for (const file of walk(root)) {
  if (file.includes('messages.en') || file.endsWith('i18n.ts')) continue;
  const src = readFileSync(file, 'utf8');
  for (const m of src.matchAll(STRICT)) {
    const key = new Function(`return '${m[1]}'`)();
    if (key.trim()) keys.add(key);
  }
}
// harness error catalogue
const api = readFileSync('src/lib/api.ts', 'utf8');
const block = api.slice(api.indexOf('const errorMessages'), api.indexOf('};', api.indexOf('const errorMessages')));
for (const m of block.matchAll(/^\s{2}[a-z_]+: '([^']+)',/gm)) keys.add(m[1]);

// values translated at their use sites (t(TABLE[key]))
const TABLE_FILES = {
  'src/components/AppShell.tsx': ['LINKS'],
  'src/features/covers/CoverDialog.tsx': ['TITLE_MESSAGE', 'PROMPT_MESSAGE', 'CONFLICT_MESSAGE'],
  'src/features/dialogue/DialogueDialog.tsx': ['QUALITY_SPANS'],
  'src/features/library/LibraryPage.tsx': ['KINDS'],
  'src/features/projects/ComposeDialog.tsx': ['ASSET_NAMES'],
  'src/features/projects/ProjectsPage.tsx': ['STATE_LABELS', 'FILTERS'],
  'src/features/projects/actions.ts': ['STARTS'],
  'src/features/prompts/PromptsPage.tsx': ['PURPOSES'],
  'src/features/roughcut/CutSummary.tsx': ['POSITIONS'],
  'src/features/settings/HealthList.tsx': ['ROWS', 'STATUS_LABELS', 'SOURCE_LABELS'],
  'src/features/settings/SettingsPage.tsx': ['SECTIONS'],
  'src/features/settings/ModelConsole.tsx': ['DEFAULT_PROMPT'],
  'src/features/settings/ServiceDialog.tsx': ['PRESET_OPTIONS'],
  'src/features/studio/HandoffDialog.tsx': ['HINTS'],
  'src/features/studio/Inspector.tsx': ['ACTOR_NAMES'],
  'src/features/studio/binItems.ts': ['KIND_LABELS'],
  'src/features/subtitles/SubtitlesPage.tsx': ['LANGUAGES'],
  'src/store/assistant.ts': ['ACTION_NAMES'],
  'src/store/theme.ts': ['ACCENTS'],
};
for (const [file, names] of Object.entries(TABLE_FILES)) {
  const src = readFileSync(file, 'utf8');
  for (const name of names) {
    const m = src.match(new RegExp(`^(?:export )?const ${name}\\b[\\s\\S]*?;$`, 'm'));
    if (!m) continue;
    for (const lit of m[0].matchAll(/'((?:[^'\\\\]|\\\\.)*)'/g)) {
      const value = new Function(`return '${lit[1]}'`)();
      if (/[\u4e00-\u9fff]/.test(value)) keys.add(value);
    }
  }
}

const en = {};
for (const name of ['core', 'studio', 'pages', 'flows', 'tables', 'extra', 'extra2', 'extra3', 'plain', 'guide']) {
  const src = readFileSync(`src/lib/messages.en.${name}.ts`, 'utf8');
  const body = src.slice(src.indexOf('{') + 1, src.lastIndexOf('}'));
  const fn = new Function(`return ({${body}});`);
  Object.assign(en, fn());
}
// The glossary (copy.ts) rewrites internal wording into plain language before
// translation, so English must exist for the plain text, not only the source key.
const copySrc = readFileSync('src/lib/copy.ts', 'utf8');
const copyBody = copySrc.slice(copySrc.indexOf('{') + 1, copySrc.lastIndexOf('}'));
const plain = new Function(`return ({${copyBody}});`)();
const plainValues = new Set(Object.values(plain));
const required = new Set([...keys, ...plainValues]);
// A source key with no English at all would leak Chinese into the English UI.
const missing = [...keys].filter(k => !(k in en)).sort();
// Plain text without its own English falls back to the source entry's English,
// which still reads correctly but keeps the older wording.
const fallback = [...plainValues].filter(v => !(v in en)).sort();
const unused = Object.keys(en).filter(k => !required.has(k)).sort();
console.log('keys', keys.size, 'dictionary', Object.keys(en).length,
  'missing', missing.length, 'plain-fallback', fallback.length, 'unused', unused.length);
console.log('--- missing');
console.log(missing.join('\n'));
console.log('--- plain text falling back to the source English');
console.log(fallback.slice(0, 40).join('\n'));
console.log('--- unused');
console.log(unused.slice(0, 40).join('\n'));
