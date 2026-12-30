import assert from 'node:assert/strict';
import { compileControlsFixture } from './svelte-controls-fixture.mjs';

const fixture = `<script>
  import SearchControls from './packages/clearra-ui/src/lib/workspace/SearchControls.svelte';
  import { createDefaultWorkspaceRequest, buildWorkspaceCommandArguments }
    from './packages/clearra-ui/src/lib/workspace/solverWorkspaceModel';
  let request = { ...createDefaultWorkspaceRequest(), lines: 1, boardMask: 0x3f0n,
    holdEnabled: false, queue: 'I', workers: 1 };
  const authority = { snapshotId: 'pc-controls', reason: 'explicit-request',
    workersRequested: 1, workersEffective: 1 };
</script>
<button data-testid="extended" on:click={() => request = {
  ...request, lines: 7, boardMask: 0x3fdff7fdff3feffbfen, queue: 'II' }}>7L</button>
<SearchControls language="ko" {request} workerAuthority={authority}
  on:change={event => request = event.detail} />
<output hidden data-testid="args">{JSON.stringify(buildWorkspaceCommandArguments(request))}</output>`;

export async function checkPcControls(context) {
  const controls = await compileControlsFixture(fixture);
  const page = await context.newPage();
  const errors = [];
  page.on('pageerror', error => errors.push(error.message));
  page.setDefaultTimeout(10000);
  try {
    await page.setContent('<!doctype html><div id="app"></div>');
    await page.addScriptTag({ type: 'module', content: controls });
    const field = name => page.locator('[data-pc-control="' + name + '"]');
    const mode = field('result-mode');
    const b2b = page.locator('.b2b-preservation-control input');
    const argv = async () => JSON.parse(await page.getByTestId('args').textContent());
    const actions = [
      ['tiling', 'tiling'], ['path', 'path'], ['minimum-cover', 'minimals'], ['summary', 'score'],
      ['score-finder', 'score-finder'], ['score-minimals', 'score-minimals'],
      ['off', '--lines'], ['failed-queue', 'failed-queue'],
    ];
    for (const [action, token] of actions) {
      await mode.selectOption(action);
      const args = await argv();
      assert.equal(args[2], token, args.join(' '));
      assert.ok(!args.includes('--score'));
      assert.equal(await field('solution-probabilities').isEnabled(),
        action === 'off' || action === 'minimum-cover');
    }
    assert.ok(await b2b.isDisabled());
    assert.ok(await field('queue-visibility').isDisabled());
    await page.getByTestId('extended').click();
    assert.ok(await b2b.isEnabled());
    async function toggle(input, option) {
      await input.check();
      assert.ok((await argv()).includes(option), option);
      await input.uncheck();
      assert.ok(!(await argv()).includes(option), option);
    }
    await toggle(b2b, '--preserve-b2b');
    await mode.selectOption('off');
    await toggle(field('solution-probabilities'), '--solution-probabilities');
    await toggle(field('all-logical-processors'), '--use-all-cpu-threads');
    await field('queue-visibility').selectOption('visible-7');
    assert.ok((await argv()).includes('visible-7'));
    for (const action of ['minimum-cover', 'score-minimals', 'failed-queue']) {
      await mode.selectOption(action);
      assert.ok(await field('queue-visibility').isDisabled(), action);
      assert.equal(await field('queue-visibility').inputValue(), 'oracle', action);
      assert.ok(!(await argv()).includes('visible-7'), action);
      await mode.selectOption('off');
      assert.equal(await field('queue-visibility').inputValue(), 'visible-7', action);
      assert.ok((await argv()).includes('visible-7'), action);
    }
    assert.deepEqual(errors, []);
    console.log('chromium_pc_controls=passed modes=' + actions.length);
  } finally {
    await page.close();
  }
}
