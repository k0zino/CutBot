// Optional Electron regression, launched only on verify-dialogue.py's disposable project.
const { _electron: electron } = require('../desktop/node_modules/playwright-core');
const { resolve, dirname, basename } = require('node:path');
const assert = require('node:assert/strict');

async function verify() {
  const dir = resolve(process.argv[2]);
  assert.equal(dirname(dir), resolve('.cache'));
  assert.ok(basename(dir).startsWith('dialogue-'));
  const app = await electron.launch({
    executablePath: require('../desktop/node_modules/electron'),
    args: [resolve('desktop')],
    env: { ...process.env, CUTBOT_ROOT:process.cwd(), CUTBOT_DATA_DIR:resolve(dir, 'data'),
      CUTBOT_DESKTOP_PROFILE:resolve(dir, 'profile'), CUTBOT_PROVIDERS_CONFIG:resolve(dir,'providers.toml') },
  });
  try {
    const page = await app.firstWindow();
    // A fresh profile shows the first-run guide once; dismiss it before driving the UI.
    // It opens after the first settings refresh, so wait for it, then keep a
    // cheap guard in front of the first interaction in case it arrives late.
    const dismissGuide = async () => {
      const close = page.locator('[data-close=guideDialog]');
      if (await close.count()) await close.click();
    };
    await page.locator('[data-close=guideDialog]').waitFor({ state: 'visible', timeout: 15000 }).catch(() => {});
    await dismissGuide();
    const id = name => page.locator('#dialogue' + name);
    const errors = [];
    page.on('pageerror', err => errors.push(err.message));
    const rows = page.locator('.project-item');
    await rows.first().waitFor();
    await dismissGuide();
    assert.equal(await rows.count(), 1);
    assert.equal(await rows.first().getAttribute('title'), '口播验收');
    await page.locator('[data-filter=draft]').click();
    assert.equal(await rows.count(), 0);
    await page.locator('[data-filter=all]').click();
    for (const layout of ['list', 'grid']) {
      await page.locator(`button[data-layout=${layout}]`).click();
      for (const width of [1024, 1280, 1600]) {
        await page.setViewportSize({width, height:930});
        assert.ok(await page.evaluate(() => document.body.scrollWidth <= innerWidth));
      }
    }
    await rows.first().click();
    await page.locator('#showDialogue').click();
    await id('Prepare').click();
    await id('Pause').selectOption('0');
    assert.ok(await page.locator('#dialogueWave path.envelope').getAttribute('d'));
    await id('Seek').focus();
    for (const [frame,key,field] of [['65','i','Start'],['80','o','End']]) {
      await id('Seek').fill(frame);
      await page.keyboard.press(key);
      assert.equal(await id(field).inputValue(), frame);
    }
    await page.locator('#dialogueFrames [type=submit]').click();
    await id('Result').waitFor({timeout:60000});
    assert.ok(await id('Apply').isDisabled());
    for (const [key,seconds] of [['1',6],['2',5.5]]) {
      await id('Seek').focus();
      await page.keyboard.press(key);
      await page.waitForFunction(duration => {
        const player = document.getElementById('dialoguePlayer');
        return !player.paused && player.currentTime > 1 && Math.abs(player.duration - duration) < .08;
      }, seconds);
    }
    for (const width of [1024, 1280, 1600]) {
      await page.setViewportSize({width,height:720});
      assert.ok(await id('Review').evaluate(e => e.clientWidth >= e.scrollWidth));
      assert.ok(await page.evaluate(() => document.body.scrollWidth <= innerWidth));
    }
    await id('Checked').check();
    await id('Apply').click();
    await id('Srt').waitFor();
    await id('Undo').click();
    await page.locator('#confirmAccept').click();
    await id('Undo').waitFor({state:'hidden'});
    assert.deepEqual(errors, []);
  } finally {
    await app.close();
  }
}

verify().catch(error => { console.error(error); process.exitCode = 1; });
