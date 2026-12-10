'use strict';
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const test = require('node:test');
const { viewPreferences, overlay } = require('../ui-preferences.cjs');

test('desktop remembers only recognized display options across sessions', t => {
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), 'cutbot-appearance-'));
  t.after(() => fs.rmSync(directory, { recursive: true, force: true }));
  const file = path.join(directory, 'appearance.json');
  fs.writeFileSync(file, '{"cutbot.theme":"light","cutbot.locale":"other","unexpected":true}');
  const prefs = viewPreferences(directory);
  assert.deepEqual(prefs.values, { 'cutbot.theme': 'light' });
  assert.equal(prefs.save('cutbot.theme', 'light'), false);
  assert.equal(prefs.save('cutbot.theme', { theme: 'light' }), false);
  assert.equal(prefs.save('cutbot.autoReview', '1'), false);
  assert.equal(prefs.save('__proto__', '1'), false);
  assert.equal(prefs.save('cutbot.accent', 'copper'), true);
  assert.equal(viewPreferences(directory).values['cutbot.accent'], 'copper');
  assert.equal(prefs.save('cutbot.accent', 'violet'), true);
  const expected = { 'cutbot.theme': 'light', 'cutbot.accent': 'violet' };
  assert.deepEqual(JSON.parse(fs.readFileSync(file, 'utf8')), expected);
  assert.deepEqual(viewPreferences(directory).values, expected);
  fs.writeFileSync(file, '{');
  assert.deepEqual(viewPreferences(directory).values, {});
  assert.notEqual(overlay('light').color, overlay('dark').color);
});
