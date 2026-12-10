// Exercise the installed Electron shell against verify-editorial.py's disposable data only.
const { _electron: electron } = require('../desktop/node_modules/playwright-core');
const { resolve, dirname, basename } = require('node:path');
const assert = require('node:assert/strict');

async function test() {
  const dir = resolve(process.argv[2]);
  assert.equal(dirname(dir),resolve('.cache'));
  assert.ok(basename(dir).startsWith('dialogue-'));
  const app = await electron.launch({
    executablePath: require('../desktop/node_modules/electron'),
    args: [resolve('desktop')],
    env: {...process.env,CUTBOT_ROOT:process.cwd(),CUTBOT_DATA_DIR:resolve(dir,'data'),
      CUTBOT_DESKTOP_PROFILE:resolve(dir,'profile'), CUTBOT_PROVIDERS_CONFIG:resolve(dir,'providers.toml')},
  });
  try {
    const page = await app.firstWindow(), sel = s => page.locator(s);
    // A fresh profile shows the first-run guide once; dismiss it before driving the UI.
    // It opens after the first settings refresh, so wait for it, then keep a
    // cheap guard in front of the first interaction in case it arrives late.
    const dismissGuide = async () => {
      const close = page.locator('[data-close=guideDialog]');
      if (await close.count()) await close.click();
    };
    await page.locator('[data-close=guideDialog]').waitFor({ state: 'visible', timeout: 15000 }).catch(() => {});
    await dismissGuide();
    const errors = [];
    page.on('pageerror', err=>errors.push(err.message));
    await dismissGuide();
    await sel('.project-item').first().click();
    await sel('#showRoughCut').click();
    await sel('#roughCutTarget').fill('9:16');
    await sel('#cutSpecs summary').click();
    await sel('#cutEncoding').selectOption('limit');
    assert.ok(await sel('#sizeCap').isVisible());
    await sel('#cutLocks summary').click();
    await sel('#exactDuration').fill('1.25');
    assert.equal(await sel('#roughCutAssets label').count(),3);
    assert.equal(await sel('#roughCutAssets input:checked').count(),2);
    await sel('#roughCutAssets input:not(:checked)').check();
    assert.equal(await sel('#roughCutAssets input:checked').count(),3);
    await sel('[data-close=roughCutDialog]').click();
    await sel('#showCutReview').click();
    await sel('#applyRoughCut').waitFor();
    assert.match(await sel('#cutOutput').innerText(),/1080 × 1920/);
    assert.match(await sel('#cutTracks').innerText(),/-26 dB/);
    assert.match(await sel('#roughCutClips').innerText(),/68%/);
    assert.match(await sel('#reviewFindings').innerText(),/RMS/);
    assert.match(await sel('#reviewFindings').innerText(),/原版成片的硬性要求/);
    assert.match(await sel('#deliveryPanel').innerText(), /测试音/);
    await sel('#applyRoughCut').click();
    assert.match(await sel('#roughCutStatus').innerText(), /试听/);
    await sel('#deliveryPanel audio').evaluate(async a => { await a.play(); a.pause(); });
    await sel('#confirmDelivery').check();
    await sel('#detailViewer summary').click();
    await sel('#detailRect').fill('50,50,500,400');
    await sel('#detailFetch').click();
    await page.waitForFunction(()=>document.querySelector('#detailImage').naturalWidth===500);
    await sel('#detailSlider').focus();
    await sel('#detailSlider').press('ArrowRight');
    assert.match(await sel('#detailInfo').innerText(), /第 1 帧/);
    for (const width of [1024,1280,1600]) {
      await page.setViewportSize({width,height:900});
      assert.ok(await sel('#roughCutDialog').evaluate(e=>e.scrollWidth<=e.clientWidth));
    }
    await page.waitForFunction(()=>document.querySelector('#reviewMovie').readyState>=1);
    await sel('#reviewFindings button').first().click();
    assert.ok(await sel('#reviewMovie').evaluate(v=>v.currentTime>=0.49));
    await sel('#newRoughCut').click();
    assert.equal(await sel('#reviewInputs').isVisible(),true);
    assert.equal(await sel('#cutInputs').isVisible(),false);
    assert.equal(await sel('#reviewMode').inputValue(),'external');
    assert.equal(await sel('#roughCutDialogue').isChecked(),false);
    assert.deepEqual(errors,[]);
    console.log('Desktop review, playback, dimensions and audio selection passed');
  } finally { await app.close(); }
}
test().catch(err=>{console.error(err);process.exitCode=1;});
