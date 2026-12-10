// The local server URL and in-memory session change at each launch. Only persist
// display preferences here. Project content and execution settings stay out.
'use strict';
const { readFileSync, renameSync, writeFileSync } = require('node:fs');
const { join } = require('node:path');

const allowed = new Map([
  ['cutbot.theme', ['dark', 'light']],
  ['cutbot.accent', ['copper', 'blue', 'violet', 'green', 'amber', 'rose']],
  ['cutbot.locale', ['zh', 'en']],
  ['cutbot.projects.layout', ['grid', 'list']],
  ['cutbot.rail.compact', ['0', '1']],
  ['cutbot.guide.seen', ['1']],
]);

function viewPreferences(directory) {
  const file = join(directory, 'appearance.json');
  const values = {};
  try {
    const saved = JSON.parse(readFileSync(file, 'utf8'));
    for (const [name, choices] of allowed) {
      if (choices.includes(saved?.[name])) values[name] = saved[name];
    }
  } catch { /* Defaults for a new or unreadable profile. */ }
  return {
    values,
    save(name, value) {
      if (!allowed.get(name)?.includes(value) || value === values[name]) return false;
      values[name] = value;
      try {
        writeFileSync(file + '.tmp', JSON.stringify(values), { mode: 0o600 });
        renameSync(file + '.tmp', file);
      } catch { /* Appearance still applies for the current session. */ }
      return true;
    },
  };
}

function overlay(theme) {
  return theme === 'light'
    ? { height: 44, color: '#f0efea', symbolColor: '#242521' }
    : { height: 44, color: '#222321', symbolColor: '#f4f2eb' };
}

module.exports = { viewPreferences, overlay };
