// Compile the real Svelte controls, without loading Vite configuration or WASM.
// Native pointer, touch and keyboard events must reach the actual change handler.
import assert from 'node:assert/strict';
import { mkdir, writeFile } from 'node:fs/promises';
import { createRequire } from 'node:module';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { compileControlsFixture } from './svelte-controls-fixture.mjs';

const root = resolve(dirname(fileURLToPath(import.meta.url)), '../..');
assert.ok(process.env.CLEARRA_BROWSER_TOOLS_ROOT, 'pinned browser tooling is required');
const require = createRequire(resolve(process.env.CLEARRA_BROWSER_TOOLS_ROOT, 'package.json'));
const { chromium } = require('playwright');
const reportRoot = resolve(process.env.RUNNER_TEMP || resolve(root, 'build'), 'clearra-recovery-editor-acceptance');
await mkdir(reportRoot, { recursive: true });
const fixture = `<script>
  import RecoveryBuildFields from './packages/clearra-ui/src/lib/workspace/RecoveryBuildFields.svelte';
  import RecoveryBuildControls from './packages/clearra-ui/src/lib/workspace/RecoveryBuildControls.svelte';
  import { createRecoveryBuildRequest, recoveryBuildArguments, validateRecoveryBuildRequest } from './packages/clearra-ui/src/lib/workspace/recoveryBuildModel.ts';
  import { recoveryBuildMessage } from './packages/clearra-ui/src/lib/workspace/recoveryBuildI18n.ts';
  import { workspaceMessage } from './packages/clearra-ui/src/lib/workspace/workspaceI18n.ts';

  let request = { ...createRecoveryBuildRequest(), height: 4 };
  $: validation = validateRecoveryBuildRequest(request);
  const language = new URLSearchParams(location.search).get('language') || 'en';
  const names = Object.fromEntries([
    ...['undo', 'redo', 'rule', 'spinProfile', 'hold', 'useAllThreads', 'preserveB2B', 'minimumSolutions']
      .map(key => [key, workspaceMessage(language, key)]),
    ...['early', 'exchange', 'addMiddle', 'removeMiddle', 'perSolutionProbability', 'pngRender']
      .map(key => [key, recoveryBuildMessage(language, key)])
  ]);
</script>
<main style="padding:12px;max-width:860px;margin:auto">
  <fieldset style="border:0;padding:0;margin:0;min-width:0">
    <RecoveryBuildFields {request} {language} on:change={event => request=event.detail} />
    <RecoveryBuildControls {request} {language} on:change={event => request=event.detail} />
  </fieldset>
  <output hidden data-testid="request">{JSON.stringify({
    names, validation, masks: [request.startMask, request.middleMask, request.resultMask].map(String),
    maxEarly: request.maxEarly, pngRender: request.pngRender, perSolutionProbability: request.solutionProbabilities,
    args: validation.length ? [] : recoveryBuildArguments(request)
  })}</output>
</main>`;
const controls = await compileControlsFixture(fixture);
// Intercept both resources in the browser. The real module gets an origin
// without reserving a loopback port or sharing a server with the WASM gate.
const origin = 'http://recovery.test';
const cases = [
  { language: 'en', width: 1440, touch: false, fields: ['Start', 'Middle', 'Result'] },
  { language: 'en', width: 320, touch: true, fields: ['Start', 'Middle', 'Result'] },
  { language: 'ko', width: 390, touch: true, fields: ['시작', '중간', '결과'] },
];
function values(args, flag) {
  return args.flatMap((item, index) => item === flag ? [args[index + 1]] : []);
}
async function options(select) {
  return select.locator('option').evaluateAll(items => items.map(option => option.value));
}
async function state(page) { return JSON.parse(await page.getByTestId('request').textContent()); }
async function flush(page) { await page.evaluate(() => new Promise(requestAnimationFrame)); }
async function click(page, locator, touch) { if (touch) await locator.tap(); else await locator.click(); await flush(page); }
const results = [];
let browser;
try {
  browser = await chromium.launch({ headless: true });
  for (const spec of cases) {
    const context = await browser.newContext({ viewport: { width: spec.width, height: 1100 }, hasTouch: spec.touch, isMobile: spec.touch });
    const page = await context.newPage();
    page.setDefaultTimeout(10000);
    const errors = [];
    page.on('pageerror', error => errors.push(String(error)));
    try {
      await page.route(origin + '/**', route => {
        const { pathname } = new URL(route.request().url());
        if (pathname === '/controls.js') return route.fulfill({
          contentType: 'text/javascript', body: controls
        });
        if (pathname !== '/') return route.abort();
        return route.fulfill({ contentType: 'text/html; charset=utf-8',
          body: '<!doctype html><meta name="viewport" content="width=device-width, initial-scale=1"><div id="app"></div><script type="module" src="/controls.js"></script>' });
      });
      await page.goto(origin + '/?language=' + spec.language);
      assert.deepEqual(errors, []);
      const { names, maxEarly } = await state(page);
      const byName = (role, name) => page.getByRole(role, { name, exact: true });
      const button = name => byName('button', name);
      const activate = locator => click(page, locator, spec.touch);
      const cell = (index, x, y = 1) => button(`${spec.fields[index]} ${x}, ${y}`);
      const supplies = page.locator('.recovery-supplies').getByRole('textbox');
      const early = byName('combobox', names.early);
      const rules = byName('combobox', names.rule);
      const warning = page.locator('.workspace-validation, [role="alert"]');
      assert.equal(await page.locator('.recovery-field-editor .board').count(), 1);
      assert.equal(await supplies.count(), 2);
      assert.ok((await state(page)).validation.includes('supply'));
      assert.equal(await warning.count(), 0);
      assert.equal(await button(names.removeMiddle).isDisabled(), true);
      assert.equal(maxEarly, 'auto');
      assert.deepEqual(await options(early), ['auto', '0']);
      assert.deepEqual(await rules.locator('option').allTextContents(), ['SRS+', 'SRS', 'SRS-X', 'Jstris 180']);
      await rules.selectOption('srs');
      await byName('combobox', names.spinProfile).selectOption('t-spins');
      await activate(page.locator('.pattern-help summary'));
      assert.equal(await page.locator('.pattern-help dl').isVisible(), true);
      await activate(page.locator('.pattern-help summary'));
      await supplies.first().fill('[it]');
      await supplies.last().fill('i');

      // Painting a reference transfers that cell to the selected layer.
      const colors = [];
      for (const [index, x] of [1, 1, 5].entries()) {
        await activate(button(spec.fields[index]));
        const target = cell(index, x);
        if (index === 1) {
          assert.equal(await target.getAttribute('aria-pressed'), 'false');
          assert.match(await target.getAttribute('class'), /reference/);
        }
        await activate(target);
        colors.push(await target.evaluate(el => getComputedStyle(el).backgroundColor));
        if (index === 0) assert.deepEqual((await state(page)).masks, ['1', '0', '0']);
        if (index === 1) assert.deepEqual((await state(page)).masks, ['0', '1', '0']);
        if (index > 0) for (let offset = 1; offset < 4; offset++) await activate(cell(index, x + offset));
      }
      assert.deepEqual(colors, ['rgb(96, 96, 96)', 'rgb(160, 160, 160)', 'rgb(222, 222, 222)']);
      const initial = await state(page);
      assert.deepEqual(initial.masks, ['0', '15', '240']);
      assert.deepEqual(initial.validation, []);
      assert.equal(await warning.count(), 0);
      assert.deepEqual(initial.args.slice(0, 3), ['clearra', 'recovery', 'build']);
      for (const [flag, value] of [['--rule', 'srs'], ['--spin-profile', 't-spins'], ['--max-early', 'auto'],
        ['--first-supply', '[IT]'], ['--second-supply', 'I']]) {
        assert.deepEqual(values(initial.args, flag), [value]);
      }
      for (const [index, flag] of ['--start-mask', '--middle-mask', '--result-mask'].entries()) {
        assert.deepEqual(values(initial.args, flag).map(BigInt), [BigInt(initial.masks[index])]);
      }
      assert.ok(initial.args.includes('--all-solutions'));
      assert.ok(!initial.args.some(arg => /^--(?:borrow-|role-mask|max-(?:pattern-evaluations|states|total-states))/.test(arg)));

      // Quotas follow the target area. Undo must preserve a numeric draft.
      assert.deepEqual(await options(early), ['auto', '0', '1']);
      await early.selectOption('1');
      await activate(button(names.undo));
      assert.deepEqual((await state(page)).masks, ['0', '15', '112']);
      assert.equal((await state(page)).maxEarly, 1);
      assert.equal(await early.inputValue(), '1');
      assert.ok((await state(page)).validation.includes('target-area'));
      assert.equal(await warning.count(), 0);
      await activate(button(names.redo));
      assert.deepEqual((await state(page)).masks, initial.masks);
      for (const count of ['1', '0', 'auto']) {
        await early.selectOption(count);
        await flush(page);
        assert.deepEqual(values((await state(page)).args, '--max-early'), [count]);
      }
      for (const [key, enabled, disabled] of [
        ['hold', '--no-hold', '--hold'], ['preserveB2B', '--preserve-b2b', '--no-preserve-b2b'],
        ['exchange', '--allow-piece-exchange', '--no-piece-exchange'],
        ['useAllThreads', '--use-all-cpu-threads'], ['minimumSolutions', '--minimum-solutions']
      ]) {
        const toggle = byName('checkbox', names[key]);
        await activate(toggle);
        const { args } = await state(page);
        assert.ok(args.includes(enabled), key);
        if (disabled) assert.ok(!args.includes(disabled), key);
        assert.ok(args.includes('--all-solutions'));
        assert.ok(!args.some(arg => arg.startsWith('--preserve-b2b-')));
        await activate(toggle);
        assert.deepEqual((await state(page)).args, initial.args);
      }
      for (const key of ['perSolutionProbability', 'pngRender']) {
        const toggle = byName('checkbox', names[key]);
        for (const expected of [true, false]) {
          await toggle.press('Space');
          await flush(page);
          const current = await state(page);
          assert.equal(current[key], expected);
          assert.deepEqual(current.args, initial.args);
        }
      }

      // A populated extra middle is promoted with its own supply on removal.
      await activate(button(names.addMiddle));
      assert.equal(await supplies.count(), 3);
      assert.ok((await state(page)).validation.includes('supply'));
      assert.equal(await warning.count(), 0);
      assert.equal(await button(spec.fields[1] + ' 2').getAttribute('aria-pressed'), 'true');
      await supplies.nth(1).fill('[ij]');
      for (let x = 1; x <= 4; x++) await activate(cell(1, x, 2));
      assert.deepEqual(await options(early), ['auto', '0', '1', '2']);
      await early.selectOption('2');
      await flush(page);
      const multi = await state(page);
      assert.deepEqual(multi.validation, []);
      assert.deepEqual(values(multi.args, '--stage-target').map(BigInt), [15n, 15360n, 240n]);
      assert.deepEqual(values(multi.args, '--stage-supply'), ['[IT]', '[IJ]', 'I']);
      assert.deepEqual(values(multi.args, '--max-early'), ['2']);
      for (const flag of ['--middle-mask', '--result-mask', '--first-supply', '--second-supply']) {
        assert.ok(!multi.args.includes(flag));
      }
      await early.selectOption('auto');
      await activate(button(names.removeMiddle));
      assert.equal(await supplies.count(), 2);
      const reduced = await state(page);
      assert.deepEqual(reduced.masks, ['0', '15', '15360']);
      assert.deepEqual(values(reduced.args, '--second-supply'), ['[IJ]']);
      assert.ok(!reduced.args.includes('--stage-target'));
      assert.equal(await button(names.removeMiddle).isDisabled(), true);
      const overflow = await page.evaluate(() => document.documentElement.scrollWidth > innerWidth);
      assert.equal(overflow, false, 'narrow recovery view must not scroll horizontally');
      if (spec.touch) {
        for (const label of spec.fields) {
          const box = await page.getByRole('button',{name:label,exact:true}).boundingBox();
          assert.ok(box && box.height >= 44);
        }
      }
      assert.deepEqual(errors, []);
      await page.screenshot({ path: resolve(reportRoot, `${spec.language}-${spec.width}.png`), fullPage: true });
      results.push({ ...spec, colors, stageCount: 3, status: 'passed' });
    } catch(error) {
      await page.screenshot({ path: resolve(reportRoot, `failed-${spec.language}-${spec.width}.png`), fullPage: true });
      throw error;
    } finally { await context.close(); }
  }
  await writeFile(resolve(reportRoot, 'result.json'), JSON.stringify({ source:process.env.CLEARRA_SOURCE_COMMIT, cases:results }, null, 2)+'\n');
  console.log('recovery_editor_acceptance=passed cases='+results.length);
} finally { await browser?.close(); }
