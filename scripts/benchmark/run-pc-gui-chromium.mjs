// Serve a complete production Pages export on the reserved benchmark port.
// clearra-manage runtime run --producer benchmark --profile benchmark-search --timeout 2100 -- \
//   node scripts/benchmark/run-pc-gui-chromium.mjs --site <pages> --base /Clearra --source <commit>
// Open /?tool=pc&mode=gui&queue=IIOOO or /?tool=pc&mode=gui&queue=P7P4&rule=srs-plus&all=1
// in a fresh local Chromium profile. Keep it in the foreground through the second page.
// /?tool=pc&mode=gui&queue=P7P3&rule=srs-plus&all=1 exercises exact supply consumption.
// /?tool=pc&mode=gui&queue=IIOOIIOOP3&rule=srs-plus exercises the smaller 4L control.
// Only for this control, append &download=1 to time a manual CTK3 download request.
// Keep the tab open and click the real download button when the probe asks. This
// requests a local file. The probe neither triggers the download nor checks disk I/O.
// /?mode=worker&workers=4 is a separate cold worker diagnostic without GUI rendering.
// The server logs one JSON record per run. It does not save or export solution files.
// Add --dry-run to validate the export, identities and probe without listening.
import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import { createReadStream } from 'node:fs';
import { realpath, readFile, readdir } from 'node:fs/promises';
import { createHash } from 'node:crypto';
import { stripTypeScriptTypes } from 'node:module';
import { extname, join, resolve, sep } from 'node:path';
import { parseArgs } from 'node:util';
import { Script } from 'node:vm';
import { expectedWasmProbeIdentity } from '../tools/wasm-product-terminal-contract.mjs';

const { values: options } = parseArgs({ options: {
  site: { type: 'string' }, source: { type: 'string' }, base: { type: 'string', default: '' },
  'dry-run': { type: 'boolean' }
}});
assert(options.site && options.source, '--site and --source are required');
const root = await realpath(resolve(options.site));
const base = options.base;
assert.match(base, /^(?:\/[\w-]+)?$/u);
const manifest = JSON.parse(await readFile(join(root, 'wasm/clearra_wasm.manifest.json'), 'utf8'));
const identity = expectedWasmProbeIdentity(manifest, options.source);
for (const entry of [manifest.bindings, manifest.wasm]) {
  assert.match(entry.path, /^clearra_wasm(?:_bg)?\.[a-f0-9]{24}\.(?:wasm|js)$/u);
  const hash = createHash('sha256');
  for await (const block of createReadStream(join(root, 'wasm', entry.path))) hash.update(block);
  assert.equal(hash.digest('hex'), entry.sha256);
}
const workers = (await readdir(join(root, '_app/immutable/workers')))
  .filter(name => /^clearraWorker-[a-zA-Z0-9_-]+\.js$/u.test(name));
assert.equal(workers.length, 1);
const fixtures = JSON.parse(await readFile(new URL('./fixtures/v081-accelerator-cases.json', import.meta.url), 'utf8'));
const oracles = Object.fromEntries(fixtures.cases
  .filter(test => test.id === 'pc-p7p4-' + test.profile)
  .map(({ profile, expected }) => [profile, {
    count: expected['summary.unique_solution_count'], hash: expected['summary.normalized_solution_set_hash']
  }]));
// v0.9.3 GUI: 8 fixed draws, then the ordered draws from a fresh bag, empty hold, oracle.
const control = {
  queue: 'IIOOIIOOP3', patterns: 7 * 6 * 5, covered: 62,
  counts: { srs: 10912, 'srs-plus': 10968, 'jstris-180': 10968, 'srs-x': 12147 }
};
// Pre-inventory product result at 88b8a48. This input uses all ten
// original draws. Check the union as well as the distinct solution set.
const bagCases = {
  P7P4: oracles,
  P7P3: { 'srs-plus': { count: 208437, hash: 'cts1:938c9254b965d33b', patterns: 5040 * 210 } }
};
const config = { identity, oracles, bagCases, control, worker: base + '/_app/immutable/workers/' + workers[0] };
const origin = 'http://127.0.0.1:4195';
// A worker started without a browser snapshot defaults to one logical processor.
// Use the same snapshot/authority code as the UI, with real browser capabilities.
const hostModule = stripTypeScriptTypes(await readFile(
  new URL('../../packages/clearra-ui/src/lib/wasm/hostCapabilitySnapshot.ts', import.meta.url), 'utf8'));
const script = 'const probe = ' + JSON.stringify(config) + ';\n' +
  await readFile(new URL('./pc-pages-probe.mjs', import.meta.url), 'utf8');
const instrument = '<script src="/__pc_probe.js"></script>';
const html = (await readFile(join(root, 'index.html'), 'utf8')).replace('<head>', '<head>' + instrument);
assert(html.includes(instrument));
assert(html.includes('"' + base + '/_app/immutable/entry/'), 'Unexpected Pages base path');
if (options['dry-run']) {
  new Script(script);
  assert.equal((100 * control.covered / control.patterns).toFixed(4), '29.5238');
  assert(Object.keys(control.counts).every(rule => Object.hasOwn(oracles, rule)));
  console.log(JSON.stringify({ source: identity.source_commit, wasm: manifest.wasm.sha256,
    worker: config.worker, rules: Object.keys(oracles), control, dryRun: true }));
  process.exit(0);
}
const mime = { '.html': 'text/html', '.js': 'text/javascript', '.css': 'text/css', '.wasm': 'application/wasm',
  '.svg': 'image/svg+xml', '.json': 'application/json' };

assert(process.env.CLEARRA_RUNTIME_SUPERVISED === '1' &&
  process.env.CLEARRA_RUNTIME_PROFILE === 'benchmark-search', 'Use the benchmark-search runtime profile');
const server = createServer(async (req, res) => {
  try {
    if (!['127.0.0.1:4195', 'localhost:4195'].includes(req.headers.host)) return res.writeHead(403).end();
    const url = new URL(req.url, origin);
    const path = decodeURIComponent(url.pathname);
    if (req.method === 'POST' && path === '/__result' && req.headers.origin === 'http://' + req.headers.host) {
      let body = '';
      req.setEncoding('utf8');
      for await (const block of req) {
        body += block;
        if (body.length > 32768) return res.writeHead(413).end();
      }
      const result = JSON.parse(body);
      if (result.source !== identity.source_commit) return res.writeHead(409).end();
      console.log(JSON.stringify(result));
      return res.writeHead(204).end();
    }
    if (req.method !== 'GET') return res.writeHead(405).end();
    if (path === '/__pc_probe.js') return res.writeHead(200, { 'Content-Type': 'text/javascript' }).end(script);
    if (path === '/__pc_host.js') return res.writeHead(200, { 'Content-Type': 'text/javascript' }).end(hostModule);
    if (path === '/' && base) return res.writeHead(302, { Location: base + '/' + url.search }).end();
    if (!path.startsWith(base + '/')) throw new Error('invalid path');
    if (path === base + '/') {
      const worker = url.searchParams.get('mode') === 'worker';
      return res.writeHead(200, { 'Content-Type': 'text/html; charset=utf-8' })
        .end(worker ? '<!doctype html><head>' + instrument + '</head><body></body>' : html);
    }
    const file = await realpath(join(root, path.slice(base.length + 1)));
    if (!file.startsWith(root + sep)) throw new Error('outside root');
    res.setHeader('Content-Type', mime[extname(file)] || 'application/octet-stream');
    createReadStream(file).on('error', () => res.destroy()).pipe(res);
  } catch {
    res.writeHead(404).end();
  }
});
server.listen(4195, '127.0.0.1', () => console.error('Clearra Pages benchmark ready at ' + origin));
