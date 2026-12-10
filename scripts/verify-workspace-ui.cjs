// From the repository root, after building the embedded console and the debug harness.
// Exercises only a temporary Electron profile, local generated video and disposable projects.
'use strict';
const assert = require('node:assert/strict');
const { execFileSync } = require('node:child_process');
const { mkdirSync, mkdtempSync, rmSync, readFileSync } = require('node:fs');
const { resolve, join } = require('node:path');
const { _electron: electron } = require('../desktop/node_modules/playwright-core');

function contrast(first, second) {
  const luminance = rgb => {
    const [r, g, b] = rgb.match(/\d+/g).map(value => Number(value) / 255)
      .map(c => c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4);
    return r * 0.2126 + g * 0.7152 + b * 0.0722;
  };
  const a = luminance(first), b = luminance(second);
  return (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05);
}

async function verifyAppearance(page, capture) {
  await page.waitForFunction(() => document.querySelector('.brand-link use')?.getBBox().width > 0);
  assert.equal(await page.locator('html').getAttribute('data-accent'), 'copper');
  await page.locator('a[href="#settings"]').click();
  await page.locator('#appearanceTab').click();
  const options = page.locator('#appearanceSection [role=radio][data-accent]');
  assert.equal(await options.count(), 6);
  let lowest = Infinity;
  for (const theme of ['dark', 'light']) {
    await page.locator('html[data-theme=' + theme + ']').waitFor();
    await capture('appearance-' + theme);
    const colours = new Set();
    for (const option of await options.all()) {
      await option.click();
      const value = await option.getAttribute('data-accent');
      await page.locator('html[data-accent=' + value + ']').waitFor();
      assert.equal(await option.getAttribute('aria-checked'), 'true');
      const { text, fill, active, background } = await option.evaluate(el => ({
        text: getComputedStyle(el).color,
        fill: getComputedStyle(el).backgroundColor,
        active: getComputedStyle(document.querySelector('#appearanceTab')).color,
        background: getComputedStyle(document.querySelector('.app-main')).backgroundColor,
      }));
      assert.equal(active, fill);
      colours.add(fill);
      lowest = Math.min(lowest, contrast(text, fill), contrast(fill, background));
    }
    assert.equal(colours.size, 6);
    await options.first().click();
    await page.locator('.rail-utilities button:last-child').click();
  }
  assert.ok(lowest >= 4.5, 'Minimum accent contrast ' + lowest);
  console.log('Six accents in both themes, minimum contrast ' + lowest.toFixed(2) + ':1');
  await page.locator('.brand-link').click();
}

async function verify() {
  mkdirSync('.cache', { recursive: true });
  const dir = mkdtempSync(resolve('.cache', 'workspace-'));
  const profile = join(dir, 'profile');
  const file = join(dir, 'scene.mp4');
  const errors = [];
  const shots = process.argv.includes('--screenshots');
  if (shots) mkdirSync('.cache/ui-refresh', { recursive: true });
  let app;
  async function launch() {
    app = await electron.launch({
      executablePath: require('../desktop/node_modules/electron'),
      args: [resolve('desktop')],
      env: { ...process.env, CUTBOT_ROOT: process.cwd(), CUTBOT_DATA_DIR: join(dir, 'data'),
        CUTBOT_DESKTOP_PROFILE: profile, CUTBOT_PROVIDERS_CONFIG: join(dir, 'providers.toml') },
    });
    const page = await app.firstWindow();
    page.setDefaultTimeout(12000);
    page.on('pageerror', error => errors.push(error.message));
    page.on('request', req => {
      if (req.method() !== 'POST') return;
      const path = new URL(req.url()).pathname;
      if (!/^\/api\/(projects(\/[^/]+\/(media|rename))?|services\/refresh)$/.test(path)) errors.push(path);
    });
    await page.locator('#newProject:enabled').waitFor();
    return page;
  }

  try {
    execFileSync('ffmpeg', ['-loglevel', 'error', '-f', 'lavfi', '-i', 'testsrc2=s=640x360:r=30:d=1',
      '-c:v', 'libx264', '-preset', 'ultrafast', '-an', file]);
    const page = await launch();
    const sel = selector => page.locator(selector);
    const click = selector => sel(selector).first().click();
    const home = async () => { await click('a[href="#projects"]'); await sel('#newProject').waitFor(); };
    const capture = async label => {
      if (!shots) return;
      await page.mouse.move(2, 2);
      await page.screenshot({ path: resolve('.cache/ui-refresh', 'desktop-' + label + '.png') });
    };
    const checkWidth = async () => {
      const spills = await page.evaluate(() => Array.from(document.querySelectorAll(
        '.app-frame,.app-main,.topbar,.app-rail,.project-starts,#openCommands,#mediaBin,#projectView,#roughCutDialog,.cut-card-scroll,[role=dialog]',
      )).filter(e => e.clientWidth && e.scrollWidth > e.clientWidth + 1).map(e => e.id || e.className));
      assert.deepEqual(spills, []);
    };
    await sel('#guideDialog').waitFor();
    await capture('guide');
    await click('[data-close=guideDialog]');
    await sel('.first-project').waitFor();
    await capture('home');
    await verifyAppearance(page, capture);
    await click('#toggleRail');
    await sel('[data-compact=true]').waitFor();
    await click('#toggleRail');
    await sel('.first-project input').setInputFiles(file);
    assert.equal(await sel('#blankName').inputValue(), 'scene');
    await click('[data-close=newProjectDialog]');
    assert.equal(await sel('.project-item').count(), 0);
    await page.keyboard.press('Control+n');
    await sel('#blankName').fill('空白测试');
    await click('[form=newProjectForm]');
    await sel('#startWork').waitFor();
    await capture('studio');
    await home();
    await click('[data-start=script]');
    await sel('#blankName').fill('分镜测试');
    await sel('#newScript').fill('清晨的山谷。');
    await click('[form=newProjectForm]');
    await sel('#footageScript').waitFor();
    assert.equal(await sel('#footageScript').inputValue(), '清晨的山谷。');
    await home();
    await click('[data-start=cut]');
    await sel('#newMedia').setInputFiles({ name: 'wrong.jpg', mimeType: 'image/jpeg', buffer: Buffer.from('invalid') });
    assert.ok(await sel('[form=newProjectForm]').isDisabled());
    await sel('#newMedia').setInputFiles(file);
    await click('[form=newProjectForm]');
    await sel('#sourceViewer').waitFor();
    await sel('#roughCutDialog').waitFor();
    assert.equal(await sel('#roughCutAssets input:checked').count(), 1);
    await capture('rough-cut');
    const binWidth = () => sel('#mediaBin').evaluate(el => el.offsetWidth);
    const initialWidth = await binWidth();
    await sel('[data-edge=left]').press('ArrowRight');
    await page.waitForFunction(width => document.getElementById('mediaBin').offsetWidth > width, initialWidth);
    await sel('[data-edge=left]').press('Enter');
    assert.equal(await binWidth(), initialWidth);
    const taskWidth = await sel('#assistantPanel').evaluate(el => el.offsetWidth);
    await sel('[data-edge=right]').press('ArrowLeft');
    await page.waitForFunction(width => document.getElementById('assistantPanel').offsetWidth > width, taskWidth);
    await sel('[data-edge=right]').press('Enter');
    await sel('#roughCutBrief').fill('保留第一段。');
    await click('#inspectorVisibility');
    await sel('#projectInspector').waitFor();
    await click('#assistantVisibility');
    assert.equal(await sel('#roughCutBrief').inputValue(), '保留第一段。');
    for (const width of [780, 980, 1024, 1280, 1600]) {
      await page.setViewportSize({ width, height: width === 780 ? 610 : 900 });
      await checkWidth();
    }
    await home();
    await click('[data-start=dialogue]');
    await sel('#newMedia').setInputFiles(file);
    await click('[form=newProjectForm]');
    await sel('#dialogueCreate').waitFor();
    await click('[data-close=dialogueReview]');
    await home();
    await page.keyboard.press('Control+k');
    await sel('#quickOpen [role=combobox]').waitFor();
    await capture('commands');
    await page.keyboard.type('xyz');
    assert.equal(await sel('#quickResults button').count(), 0);
    await sel('#quickOpen input').fill('分镜测试');
    await page.keyboard.press('Enter');
    await sel('#footageScript').waitFor();
    assert.equal(await sel('#footageScript').inputValue(), '清晨的山谷。');
    await home();
    await click('button[data-layout=list]');
    await click('.project-tile:has([title="空白测试"]) [aria-haspopup=menu]');
    await page.getByRole('menuitem', { name: '重命名' }).click();
    await sel('#renameValue').fill('新名称');
    await click('button[form=renameForm]');
    await sel('.project-item[title="新名称"]').waitFor();
    await sel('#projectSearch').fill('新名称');
    assert.equal(await sel('.project-item').count(), 1);
    await sel('#projectSearch').fill('');
    await click('.rail-utilities button:last-child');
    await click('.rail-utilities button:first-of-type');
    await sel('html[data-theme=light]').waitFor();
    await sel('#openCommands[aria-label="Quick open"]').waitFor();
    await checkWidth();
    await capture('light');
    await page.setViewportSize({ width: 780, height: 610 });
    await checkWidth();
    assert.ok(await sel('#openCommands').evaluate(el => el.scrollHeight <= el.clientHeight));
    await click('.project-item:has(img)');
    await sel('#showRoughCut').waitFor();
    await click('#showRoughCut');
    await sel('#roughCutDialog').waitFor();
    await page.setViewportSize({ width: 980, height: 720 });
    await checkWidth();
    assert.deepEqual(errors, []);
    await app.close();
    app = null;
    const saved = JSON.parse(readFileSync(join(profile, 'appearance.json'), 'utf8'));
    assert.deepEqual(saved, { 'cutbot.theme': 'light', 'cutbot.accent': 'copper', 'cutbot.locale': 'en', 'cutbot.guide.seen': '1',
      'cutbot.rail.compact': '0', 'cutbot.projects.layout': 'list' });
    const reopened = await launch();
    await reopened.locator('#openCommands[aria-label="Quick open"]').waitFor();
    await reopened.locator('html[data-theme=light][data-accent=copper] #projectList[data-layout=list]').waitFor();
    assert.equal(await reopened.locator('#guideDialog').count(), 0);
    assert.equal(await reopened.locator('.project-item').count(), 4);
    assert.deepEqual(errors, []);
    console.log('Workspace navigation, four project starts, draft isolation, widths and restart passed');
  } finally {
    if (app) await app.close();
    rmSync(dir, { force: true, recursive: true });
  }
}
verify().catch(error => { console.error(error); process.exitCode = 1; });
