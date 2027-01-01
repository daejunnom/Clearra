import { availableParallelism } from 'node:os';
import { resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { runIndependentChecks } from './run-independent-checks.mjs';

// Both controls and toolbar own the product-test port. Keep them ordered.
// The recovery fixtures use independent browser origins and report trees.
const lanes = [
  ['recovery-workspace', 'recovery-result'],
  ['workspace-controls', 'solution-toolbar', 'recovery-editor'],
];

export async function runBrowserChecks({ workers = availableParallelism(), execute, report = console.log } = {}) {
  const groups = workers > 1 ? lanes : [lanes.flat()];
  const runs = await Promise.all(groups.map((group, lane) => {
    const checks = group.map(name => [
      process.execPath, fileURLToPath(new URL(`../tools/${name}-browser-acceptance.mjs`, import.meta.url)),
    ]);
    return runIndependentChecks(checks, {
      execute,
      report(message) {
        // Independent children share stdout. GitHub group markers cannot nest.
        if (message.startsWith('::group::') || message === '::endgroup::') return;
        report(message.replace(/^independent_check=check-(\d+)/u,
          (_, n) => `independent_check=${group[Number(n) - 1]} lane=${lane + 1}`));
      },
    });
  }));
  if (runs.some(run => run.exitCode === 130)) return 130;
  return runs.some(run => run.exitCode !== 0) ? 1 : 0;
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  process.exitCode = await runBrowserChecks();
}
