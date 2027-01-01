import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { createRequire } from 'node:module';
import { mkdtemp, mkdir, readFile, rm, stat, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { createHash } from 'node:crypto';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import test from 'node:test';
import { frontendOptions, frontendPlan, executeFrontendPlan } from './build-clearra-frontend.mjs';
import { frontendDependencyPolicy } from './clearra-frontend-dependencies.mjs';
import { fetchQualifiedFrontendAccelerator, frontendAcceleratorAssets,
  frontendPaths, frontendUiSourceAliases, writeFrontendTypeForwarder } from './clearra-frontend-paths.mjs';
import { stagePagesAccelerators } from './stage-clearra-pages-accelerators.mjs';
import { validateManagedFrontendSource } from './validate-managed-frontend-source.mjs';

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..', '..');
const fakeSource = resolve(root, 'source-policy-fixture');
const cacheHome = resolve(root, 'cache-policy-fixture');
const environment = { LOCALAPPDATA: cacheHome, XDG_CACHE_HOME: cacheHome, HOME: cacheHome };
const transaction = resolve(cacheHome, 'Clearra/build/products/source-test-only');
const paths = frontendPaths('web', { sourceRoot: fakeSource,
  environment: { ...environment, CLEARRA_BUILD_SESSION_ID: 'fixture' },
  validateOwner: options => {
    assert.equal(options.sourceRoot, fakeSource);
    return { transaction };
  },
});

test('frontend compiler and cache paths are selected inside the validated transaction', () => {
  assert.equal(paths.kitOutDir, resolve(transaction, 'frontend/web/svelte-kit'));
  assert.equal(paths.viteCacheDir, resolve(transaction, 'frontend/web/vite-cache'));
  assert.equal(paths.compiledDir, resolve(transaction, 'frontend/web/compiled'));
  assert.equal(paths.guiAssetsPath, resolve(transaction, 'frontend/web/clearra-gui-assets.bin'));
  assert.equal(paths.publicDir, resolve(transaction, 'frontend/web/public'));
  assert.equal(paths.exportDir, resolve(fakeSource, 'apps/clearra-web/build'));
  const desktop = frontendPaths('desktop', { sourceRoot: fakeSource,
    environment: { ...environment, CLEARRA_BUILD_SESSION_ID: 'fixture' },
    validateOwner: () => ({ transaction }),
  });
  assert.notEqual(desktop.kitOutDir, paths.kitOutDir);
  assert.throws(() => frontendPaths('../escape', { environment }));
});

test('only a read-only editor view may select an unowned current path', () => {
  const editor = frontendPaths('web', { sourceRoot: fakeSource, environment });
  assert.match(editor.kitOutDir.replaceAll('\\', '/'), /\/experiments\/[a-f0-9]{24}\/current\/frontend\/web\/svelte-kit$/u);
  assert.throws(() => frontendPaths('web', { sourceRoot: fakeSource, environment, requireOwner: true }), /live Clearra build owner/);
  assert.throws(() => frontendPaths('web', { sourceRoot: fakeSource,
    environment: { ...environment, CLEARRA_BUILD_TRANSACTION_ROOT: transaction } }), /Incomplete/);
});

test('stale or mismatched owners are rejected before frontend path consumption', () => {
  for (const reason of ['stale', 'wrong source', 'wrong purpose', 'outside root']) {
    assert.throws(() => frontendPaths('web', { sourceRoot: fakeSource,
      environment: { ...environment, CLEARRA_BUILD_SESSION_ID: 'fixture' }, requireOwner: true,
      validateOwner: () => { throw new Error(reason); },
    }), new RegExp(reason));
  }
});

test('web build, WSL build, dev, sync and tests keep one ordered owner payload', () => {
  for (const task of ['build', 'dev']) {
    const options = frontendOptions(['--app', 'web', '--task', task, '--environment', 'wsl']);
    const plan = frontendPlan(options, paths);
    assert.deepEqual(plan.map(command => command.kind), task === 'build'
      ? ['sync', 'public-assets', 'accelerator-assets', 'wasm', 'vite', 'fallback', 'verify-gui-assets']
      : ['sync', 'public-assets', 'wasm', 'vite']);
    assert.deepEqual(plan.find(command => command.kind === 'wasm').arguments,
      ['--environment', 'wsl', '--destination', resolve(paths.publicDir, 'wasm')]);
    const vite = plan.find(command => command.kind === 'vite').arguments;
    assert.deepEqual(vite.slice(vite.indexOf('--configLoader'), vite.indexOf('--configLoader') + 2), ['--configLoader', 'runner']);
    if (task === 'dev') assert.deepEqual(vite.slice(-3), ['--port', '4194', '--strictPort']);
  }
  assert.deepEqual(frontendPlan(frontendOptions(['--app', 'web', '--task', 'test']), paths).map(command => command.kind),
    ['typecheck', 'contracts']);
  assert.deepEqual(frontendPlan(frontendOptions(['--app', 'web', '--task', 'sync']), paths).map(command => command.kind), ['sync']);
  assert.deepEqual(frontendPlan(frontendOptions(['--app', 'desktop']), paths).map(command => command.kind), ['sync', 'vite', 'verify-gui-assets']);
});

test('login recovery preserves published WASM and only starts the requested loopback listener', () => {
  const options = frontendOptions(['--app', 'web', '--task', 'dev', '--recovery', '--mode', 'local-recovery', '--port', '4194']);
  const plan = frontendPlan(options, paths);
  assert.deepEqual(plan.map(command => command.kind), ['sync', 'vite']);
  assert.ok(plan[1].arguments.includes('local-recovery'));
  for (const args of [
    ['--app', 'web', '--recovery'], ['--app', 'desktop', '--task', 'test'],
    ['--app', 'web', '--task', 'dev', '--host', '0.0.0.0'],
    ['--app', 'web', '--port', '65536'], ['--app', 'web', '--outDir', '/tmp/escape'],
  ]) assert.throws(() => frontendOptions(args));
});

test('the first audit page optimizes its linked-workspace runtime imports together', async () => {
  const vite = await readFile(resolve(root, 'apps/clearra-web/vite.config.ts'), 'utf8');
  const development = frontendDependencyPolicy('serve');
  const ui = createRequire(resolve(root, 'packages/clearra-ui/package.json'));
  assert.deepEqual(development.optimizeDeps.include, [
    '@clearra/ui > @lucide/svelte', '@clearra/ui > tetris-fumen', '@clearra/ui > @tauri-apps/api/core',
  ]);
  for (const dependency of development.optimizeDeps.include) {
    const [owner, entry] = dependency.split(' > ');
    assert.equal(owner, '@clearra/ui');
    assert.equal(typeof ui.resolve(entry), 'string', 'each nested dependency must resolve from its owner');
  }
  assert.equal(development.ssr.noExternal, undefined, 'development must use native CommonJS external loading');
  assert.equal(frontendDependencyPolicy('build').ssr.noExternal, true,
    'isolated production prerender output still needs its complete SSR bundle');
  assert.throws(() => frontendDependencyPolicy('unknown'), /Unknown/);
  assert.match(vite, /cacheDir: frontend\.viteCacheDir/u);
  assert.match(vite, /hmr: mode === 'local-recovery' \|\| mode === 'local-audit' \? false : undefined/u);
});

test('Pages mirrors only qualified profile assets and rejects changed Release bytes', async () => {
  const assets = await frontendAcceleratorAssets(root);
  assert.equal(assets.length, 10);
  for (const [product, pathnameProduct] of [
    ['exact-legal-board', 'lb'],
    ['board-conditioned-reachability', 'cr'],
  ]) {
    const selected = assets.filter(asset => asset.product === product);
    assert.deepEqual(new Set(selected.map(asset => asset.profile)),
      new Set(['srs', 'srs-plus', 'srs-x', 'jstris-180', 'no-kick']));
    assert.ok(selected.every(asset =>
      asset.pathname === `/accel/${pathnameProduct}/${asset.profile}/${asset.digest}.bin` &&
      asset.pathname.length < 98));
  }
  const bytes = new TextEncoder().encode('exact-release-bytes');
  const asset = { url: 'https://github.com/daejunnom/Clearra/releases/download/tag/asset.cllr',
    bytes: bytes.length, digest: createHash('sha256').update(bytes).digest('hex') };
  const fetcher = async () => new Response(bytes, { headers: { 'content-length': String(bytes.length) } });
  assert.deepEqual(await fetchQualifiedFrontendAccelerator(asset, fetcher), bytes);
  await assert.rejects(fetchQualifiedFrontendAccelerator({ ...asset, digest: '0'.repeat(64) }, fetcher),
    /differs from signed source catalog/u);
  await assert.rejects(fetchQualifiedFrontendAccelerator({ ...asset, bytes: bytes.length - 1 }, fetcher),
    /size or status differs/u);
});

test('Pages acceptance stages both immutable products once, repairs corruption and preserves accepted WASM', async () => {
  const directory = await mkdtemp(resolve(tmpdir(), 'clearra-pages-mirrors-'));
  const fixtureSource = resolve(directory, 'source');
  const owner = { transaction: resolve(directory, 'transaction') };
  const publicDir = resolve(owner.transaction, 'public');
  const configDir = resolve(fixtureSource, 'config');
  const payloads = new Map();
  const requests = [];
  const options = {
    sourceRoot: fixtureSource,
    validateOwner: ({ sourceRoot }) => { assert.equal(sourceRoot, fixtureSource); return owner; },
    fetcher: async url => {
      requests.push(url);
      return new Response(payloads.get(url));
    },
  };
  try {
    await mkdir(configDir, { recursive: true });
    for (const [product, file, extension] of [
      ['exact-legal-board', 'legal-board-product-catalog.v1.json', 'cllb'],
      ['board-conditioned-reachability', 'conditioned-reachability-product-catalog.v1.json', 'cllr'],
    ]) {
      const profiles = ['srs', 'srs-plus', 'srs-x', 'jstris-180', 'no-kick'].map(profile => {
        const bytes = new TextEncoder().encode(`${product}/${profile}`);
        const url = `https://github.com/daejunnom/Clearra/releases/download/fixture/${profile}.${extension}`;
        payloads.set(url, bytes);
        return { profile, status: 'qualified', metadata: {
          payload_bytes: String(bytes.byteLength),
          payload_identity: createHash('sha256').update(bytes).digest('hex'), url,
        } };
      });
      await writeFile(resolve(configDir, file), JSON.stringify({ product, profiles }));
    }
    const wasm = resolve(publicDir, 'wasm/accepted-producer-receipt.json');
    await mkdir(dirname(wasm), { recursive: true });
    await writeFile(wasm, 'unchanged accepted producer identity');
    const assets = await frontendAcceleratorAssets(fixtureSource);

    await stagePagesAccelerators(publicDir, options);
    assert.equal(requests.length, 10);
    for (const asset of assets) {
      assert.deepEqual(new Uint8Array(await readFile(resolve(publicDir, `.${asset.pathname}`))), payloads.get(asset.url));
    }
    await stagePagesAccelerators(publicDir, options);
    assert.equal(requests.length, 10, 'verified existing bytes must not be downloaded again');

    const first = assets[0];
    await writeFile(resolve(publicDir, `.${first.pathname}`), 'x'.repeat(first.bytes));
    await stagePagesAccelerators(publicDir, options);
    assert.equal(requests.length, 11, 'only the corrupt digest must be repaired');
    assert.equal(requests.at(-1), first.url);
    assert.deepEqual(new Uint8Array(await readFile(resolve(publicDir, `.${first.pathname}`))), payloads.get(first.url));

    await rm(resolve(publicDir, `.${first.pathname}`));
    await assert.rejects(stagePagesAccelerators(publicDir, {
      ...options, fetcher: async () => new Response(new Uint8Array(first.bytes)),
    }), /differs from signed source catalog/u);
    await assert.rejects(readFile(resolve(publicDir, `.${first.pathname}`)), { code: 'ENOENT' });
    assert.equal(await readFile(wasm, 'utf8'), 'unchanged accepted producer identity');

    const outside = resolve(directory, 'outside');
    await assert.rejects(stagePagesAccelerators(outside, options), /outside its selected root/u);
    await assert.rejects(stat(outside), { code: 'ENOENT' });
    await assert.rejects(stagePagesAccelerators(publicDir, {
      ...options, validateOwner: () => { throw new Error('expired build owner'); },
    }), /expired build owner/u);
  } finally {
    await rm(directory, { recursive: true, force: true });
  }
});

test('web and desktop bundle every declared UI export from original workspace source', async () => {
  const package_ = JSON.parse(await readFile(resolve(root, 'packages/clearra-ui/package.json'), 'utf8'));
  const aliases = frontendUiSourceAliases(root);
  assert.equal(aliases.length, Object.keys(package_.exports).length);
  for (const [subpath, target] of Object.entries(package_.exports)) {
    const specifier = `@clearra/ui${subpath === '.' ? '' : subpath.slice(1)}`;
    const alias = aliases.find(({ find }) => find.test(specifier));
    assert.ok(alias, `missing original-source alias for ${specifier}`);
    assert.equal(alias.replacement, resolve(root, 'packages/clearra-ui', target));
    assert.equal((await stat(alias.replacement)).isFile(), true);
    assert.equal(alias.find.test(`${specifier}/unexpected`), false);
  }
  for (const app of ['web', 'desktop']) {
    const vite = await readFile(resolve(root, `apps/clearra-${app}/vite.config.ts`), 'utf8');
    assert.match(vite, /resolve: \{ alias: frontendUiSourceAliases\(\) \}/u);
  }
});

test('type forwarding follows successful sync and every failed payload stops later work', async () => {
  const commands = frontendPlan(frontendOptions(['--app', 'web']), paths);
  const order = [];
  await executeFrontendPlan(commands, { run: async command => order.push(command.kind), afterSync: async () => order.push('types-forwarded') });
  assert.deepEqual(order, ['sync', 'types-forwarded', 'public-assets', 'accelerator-assets', 'wasm', 'vite', 'fallback', 'verify-gui-assets']);
  for (const failure of commands.map(command => command.kind)) {
    const seen = [];
    await assert.rejects(executeFrontendPlan(commands, {
      run: async command => { seen.push(command.kind); if (command.kind === failure) throw new Error(failure); },
      afterSync: async () => seen.push('types-forwarded'),
    }), new RegExp(failure));
    assert.equal(seen.at(-1), failure);
  }
});

test('both packages route lifecycle work through the owner and keep only final adapter exports local', async () => {
  for (const app of ['web', 'desktop']) {
    const package_ = JSON.parse(await readFile(resolve(root, `apps/clearra-${app}/package.json`), 'utf8'));
    for (const task of ['sync', 'dev', 'build']) assert.equal(package_.scripts[task],
      `node ../../scripts/tools/build-clearra-frontend.mjs --app ${app} --task ${task}`);
    for (const task of ['predev', 'prebuild', 'pretest']) assert.equal(package_.scripts[task], undefined);
    const svelte = await readFile(resolve(root, `apps/clearra-${app}/svelte.config.js`), 'utf8');
    assert.match(svelte, /outDir: frontend\.kitOutDir/u);
    assert.match(svelte, /adapter: guiAssetAdapter\(adapter\(/u);
    assert.match(svelte, /pages: frontend\.compiledDir, assets: frontend\.compiledDir/u);
    const vite = await readFile(resolve(root, `apps/clearra-${app}/vite.config.ts`), 'utf8');
    assert.match(vite, /requireOwner: true/u);
    assert.match(vite, /cacheDir: frontend\.viteCacheDir/u);
    assert.match(vite, /searchForWorkspaceRoot\(frontend\.appRoot\), frontend\.frontendRoot/u);
  }
  const helper = await readFile(new URL('./clearra-frontend-paths.mjs', import.meta.url), 'utf8');
  assert.match(helper, /JSON\.stringify\(\{ extends: resolve\(paths\.kitOutDir, 'tsconfig\.json'\) \}/u);
  assert.match(helper, /'git', \['-C', sourceRoot, 'ls-files', '-z'/u);
  const builder = await readFile(new URL('./build-clearra-frontend.mjs', import.meta.url), 'utf8');
  assert.match(builder, /enterManagedBuildOrRelaunch\(sourceRoot/u);
  assert.match(builder, /options\.task === 'dev' && purpose !== 'experiment'/u);
});

test('older snapshots fail closed before frontend compilation without source policy adoption', async () => {
  await validateManagedFrontendSource(root);
  for (const mutation of ['package', 'outDir', 'cacheDir', 'loader', 'launcher', 'missing']) {
    await assert.rejects(validateManagedFrontendSource(root, async path => {
      if (mutation === 'missing') throw Object.assign(new Error('missing'), { code: 'ENOENT' });
      let source = await readFile(resolve(root, path), 'utf8');
      if (mutation === 'package' && path.endsWith('package.json')) {
        const package_ = JSON.parse(source); package_.scripts.build = 'vite build'; source = JSON.stringify(package_);
      }
      if (mutation === 'outDir') source = source.replace('outDir: frontend.kitOutDir', "outDir: '.svelte-kit'");
      if (mutation === 'cacheDir') source = source.replace('cacheDir: frontend.viteCacheDir', "cacheDir: 'node_modules/.vite'");
      if (mutation === 'loader') source = source.replace("'--configLoader', 'runner'", "'--configLoader', 'bundle'");
      if (mutation === 'launcher') source = source.replace('Ensure-ClearraBuildArtifactCache -RepositoryRoot $source -Purpose $Purpose', '# missing snapshot owner');
      return source;
    }), /Unsupported frontend build policy snapshot/);
  }
  const workflow = await readFile(resolve(root, '.github/workflows/pages-rollback.yml'), 'utf8');
  const guard = workflow.indexOf('node authority-source/scripts/tools/validate-managed-frontend-source.mjs --source-root snapshot-source');
  assert.ok(guard > 0 && guard < workflow.indexOf('- name: Prepare Rust WASM toolchain'));
});


test('source-only worker checks never load Vite or generated Svelte/WASM configuration', async () => {
  const commands = frontendPlan(frontendOptions(['--app', 'web', '--task', 'test']), paths);
  const seen = [];
  await executeFrontendPlan(commands, {
    run: async command => seen.push(command.kind),
    afterSync: async () => assert.fail('source-only contracts must not synchronize Svelte'),
  });
  assert.deepEqual(seen, ['typecheck', 'contracts']);
  const config = JSON.parse(await readFile(resolve(root, 'apps/clearra-web/tsconfig.contract.json'), 'utf8'));
  assert.equal(config.extends, undefined);
  assert.equal(config.compilerOptions.strict, true);
  assert.equal(config.compilerOptions.noEmit, true);
  assert.deepEqual(config.files, ['../../scripts/types/node-contract-builtins.d.ts']);
  await assert.rejects(executeFrontendPlan(commands, {
    run: async command => {
      assert.equal(command.kind, 'typecheck');
      throw new Error('intentional typecheck failure');
    },
    afterSync: async () => assert.fail('unexpected Svelte synchronization'),
  }), /intentional typecheck failure/);
});

// Inspect TypeScript's actual input set, not include-array spelling. A future
// nested contract or exclusion must not silently disappear from typechecking.
test('standalone contract compiler inputs match every tracked UI and web contract', () => {
  for (const packagePath of ['packages/clearra-ui', 'apps/clearra-web']) {
    const packageRoot = resolve(root, packagePath);
    const require = createRequire(resolve(packageRoot, 'package.json'));
    const ts = require('typescript');
    const configPath = resolve(packageRoot, 'tsconfig.contract.json');
    const read = ts.readConfigFile(configPath, ts.sys.readFile);
    assert.equal(read.error, undefined, `${packagePath}: configuration must parse`);
    const parsed = ts.parseJsonConfigFileContent(read.config, ts.sys, packageRoot);
    assert.deepEqual(parsed.errors, [], `${packagePath}: compiler configuration must resolve`);
    assert.equal(parsed.options.noEmit, true);
    assert.equal(parsed.options.strict, true);
    for (const option of ['noCheck', 'noResolve', 'emitDeclarationOnly', 'incremental', 'composite']) {
      assert.notEqual(parsed.options[option], true, `${packagePath}: ${option}`);
    }
    const tracked = execFileSync('git', ['ls-files', '-z', '--',
      `:(glob)${packagePath}/test/**/*.contract.ts`], { cwd: root, encoding: 'utf8' })
      .split('\0').filter(Boolean).map(file => resolve(root, file)).sort();
    assert.ok(tracked.length > 0, `${packagePath}: empty contract inventory`);
    const actual = parsed.fileNames.filter(file => file.endsWith('.contract.ts')).map(file => resolve(file)).sort();
    assert.deepEqual(actual, tracked, `${packagePath}: TypeScript must include every tracked contract`);
    assert.ok(parsed.fileNames.map(file => resolve(file)).includes(
      resolve(root, 'scripts/types/node-contract-builtins.d.ts')));
  }
});


// Reproduce a clean checkout: no local .svelte-kit entry exists. A successful
// managed sync must create the real compiler input and only then its forwarder.
test('release frontend sync prepares resolvable TypeScript forwarding before Vite', async () => {
  const directory = await mkdtemp(resolve(tmpdir(), 'clearra-release-sync-'));
  const fixture = {
    appRoot: resolve(directory, 'web'),
    kitOutDir: resolve(directory, 'transaction/frontend/web/svelte-kit'),
  };
  const forwarder = resolve(fixture.appRoot, '.svelte-kit/tsconfig.json');
  const kitConfig = resolve(fixture.kitOutDir, 'tsconfig.json');
  try {
    await assert.rejects(readFile(forwarder), { code: 'ENOENT' });
    const plan = frontendPlan(frontendOptions(['--app', 'web', '--task', 'sync']), fixture);
    assert.deepEqual(plan.map(command => command.kind), ['sync']);
    const order = [];
    await executeFrontendPlan(plan, {
      run: async command => {
        order.push(command.kind);
        await mkdir(fixture.kitOutDir, { recursive: true });
        await writeFile(resolve(fixture.kitOutDir, 'input.ts'), 'export const value: number = 1;\n');
        await writeFile(kitConfig, JSON.stringify({
          compilerOptions: { noEmit: true, strict: true }, files: ['./input.ts'],
        }));
      },
      afterSync: async () => { await writeFrontendTypeForwarder(fixture); order.push('forwarder'); },
    });
    assert.deepEqual(order, ['sync', 'forwarder']);
    assert.deepEqual(JSON.parse(await readFile(forwarder, 'utf8')), { extends: kitConfig });
    const require = createRequire(resolve(root, 'apps/clearra-web/package.json'));
    const ts = require('typescript');
    const config = ts.readConfigFile(forwarder, ts.sys.readFile);
    assert.equal(config.error, undefined);
    const parsed = ts.parseJsonConfigFileContent(config.config, ts.sys, dirname(forwarder));
    assert.deepEqual(parsed.errors, []);
    assert.equal(parsed.options.noEmit, true);
    assert.equal(parsed.options.strict, true);
    assert.deepEqual(parsed.fileNames.map(path => resolve(path)), [resolve(fixture.kitOutDir, 'input.ts')]);
  } finally {
    await rm(directory, { recursive: true, force: true });
  }
});

test('Pages acceptance owns managed sync after verified WASM and before direct Vite', async () => {
  const gate = await readFile(resolve(root, 'scripts/lib/wasm-release-gate.ps1'), 'utf8');
  const leaf = gate.slice(gate.indexOf('function Invoke-WasmBuildTestGate'));
  const sourceTest = leaf.indexOf("'clearra-web worker contracts'");
  const probe = leaf.indexOf("'clearra-wasm exact worker probe'");
  const stage = leaf.indexOf('$env:CLEARRA_WEB_PUBLIC_DIR = $webPublicDir');
  const mirrors = leaf.indexOf("'scripts/tools/stage-clearra-pages-accelerators.mjs'");
  const sync = leaf.indexOf("'--filter', '@clearra/web', 'run', 'sync'");
  const vite = leaf.indexOf("'--filter', '@clearra/web', 'exec', 'vite', 'build', '--configLoader', 'runner'");
  const browser = leaf.indexOf("'clearra-browser operational acceptance'");
  assert.ok(sourceTest >= 0 && probe > sourceTest && stage > probe);
  assert.ok(mirrors > stage && sync > mirrors && vite > sync && browser > vite,
    'verified WASM and qualified mirrors must feed a successful managed sync before Vite/browser acceptance');
  assert.doesNotMatch(leaf.slice(stage, vite), /Invoke-WasmProductArtifactBuild/u,
    'frontend preparation must not recompile or relabel the accepted WASM');
});

test('explicit web engine input consumes an existing WASM producer and never calls Cargo', () => {
  const options = frontendOptions(['--app', 'web', '--task', 'build', '--prebuilt-wasm', 'producer']);
  const plan = frontendPlan(options, { publicDir: transaction });
  assert.equal(plan.some(command => command.kind === 'wasm'), false);
  assert.deepEqual(plan.find(command => command.kind === 'prebuilt-wasm').arguments,
    [resolve('producer'), resolve(transaction, 'wasm')]);
  assert.throws(() => frontendOptions(['--app','desktop','--prebuilt-wasm','foo']), /requires/);
  assert.throws(() => frontendOptions(['--app','web','--task','dev','--prebuilt-wasm','foo']), /requires/);
});
