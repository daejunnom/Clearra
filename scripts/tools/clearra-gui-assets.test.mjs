import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { mkdir, mkdtemp, readFile, readdir, rm, symlink, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { resolve } from 'node:path';
import test from 'node:test';
import { decodeGuiAssets, encodeGuiAssets, guiAssetAdapter, publishGuiAssets, verifyGuiAssetExport } from './clearra-gui-assets.mjs';

const index = ['index.html', Buffer.from('<html>Clearra</html>')];
const chunk = ['_app/immutable/entry.js', Buffer.from([0, 255, 33])];

test('the v1 pack is deterministic and checks target, version, lengths and content', () => {
  const bytes = encodeGuiAssets('desktop', [index, chunk]);
  assert.deepEqual(bytes, encodeGuiAssets('desktop', [chunk, index]));
  assert.deepEqual(decodeGuiAssets(bytes, 'desktop'), [chunk, index]);
  assert.throws(() => decodeGuiAssets(bytes, 'web'), /target/u);
  for (const position of [0, 4, 8, 12, 44, bytes.length - 1]) {
    const corrupt = Buffer.from(bytes);
    corrupt[position] ^= 1;
    assert.throws(() => decodeGuiAssets(corrupt, 'desktop'));
  }
  assert.throws(() => decodeGuiAssets(bytes.subarray(0, 43), 'desktop'));
  assert.throws(() => decodeGuiAssets(bytes.subarray(0, -1), 'desktop'));
});

// A valid checksum must never permit writing paths outside the export tree.
function alteredManifest(files) {
  const header = encodeGuiAssets('web', [index]).subarray(0, 44);
  const manifest = Buffer.from(JSON.stringify({ app: 'web', files }));
  const body = Buffer.concat([manifest, index[1]]);
  header.writeUInt32LE(manifest.length, 8);
  createHash('sha256').update(header.subarray(0, 12)).update(body).digest().copy(header, 12);
  return Buffer.concat([header, body]);
}

test('pack creation and extraction reject non-UI files, traversal and collisions', () => {
  const size = index[1].length;
  for (const path of ['../escape', '/absolute', 'a//b', 'x/../a', 'x/./a', 'x\\a', 'C:/x', 'x:y',
    'CON.txt', 'x.', 'x\u0000z', 'wasm/special.js', 'accel/a', 'module.wasm', 'clearra-gui-assets.bin',
    'index.html', 'INDEX.HTML', 'index.html/x']) {
    assert.throws(() => encodeGuiAssets('web', [index, [path, Buffer.alloc(0)]]), undefined, path);
    assert.throws(() => decodeGuiAssets(alteredManifest([['index.html', size], [path, 0]]), 'web'), undefined, path);
  }
  for (const length of [-1, size - 1, size + 1, '1', 1.5]) {
    assert.throws(() => decodeGuiAssets(alteredManifest([['index.html', length]]), 'web'));
  }
  assert.throws(() => encodeGuiAssets('web', [chunk]), /entry point/u);
});

for (const app of ['desktop', 'web']) {
  test(app + ' stages verified UI bytes and never ships a second copy of the pack', async t => {
    const root = await mkdtemp(resolve(tmpdir(), 'clearra-gui-assets-'));
    t.after(() => rm(root, { recursive: true, force: true }));
    const frontendRoot = resolve(root, 'frontend', app);
    const appRoot = resolve(root, 'app');
    const paths = {
      app, appRoot, frontendRoot, compiledDir: resolve(frontendRoot, 'compiled'),
      guiAssetsPath: resolve(frontendRoot, 'clearra-gui-assets.bin'), exportDir: resolve(appRoot, 'build')
    };
    const { compiledDir, exportDir, guiAssetsPath } = paths;
    await mkdir(exportDir, { recursive: true });
    await writeFile(resolve(exportDir, 'obsolete.js'), 'old');
    const adapter = guiAssetAdapter({
      async adapt() {
        await mkdir(resolve(compiledDir, '_app/immutable'), { recursive: true });
        for (const [name, bytes] of [index, chunk]) await writeFile(resolve(compiledDir, name), bytes);
        if (app === 'web') {
          for (const directory of ['wasm', 'accel']) {
            await mkdir(resolve(compiledDir, directory));
            await writeFile(resolve(compiledDir, directory, 'runtime.bin'), directory);
          }
        }
      },
    }, paths);
    await adapter.adapt();
    const packed = await readFile(guiAssetsPath);
    assert.deepEqual(decodeGuiAssets(packed, app), [chunk, index]);
    assert.equal(await verifyGuiAssetExport(paths), 2);
    const files = await readdir(exportDir);
    assert.ok(!files.includes('obsolete.js'));
    assert.ok(!files.includes('clearra-gui-assets.bin'));
    if (app === 'web') {
      for (const directory of ['wasm', 'accel']) {
        assert.equal(await readFile(resolve(exportDir, directory, 'runtime.bin'), 'utf8'), directory);
      }
    }
    await writeFile(resolve(exportDir, 'index.html'), 'changed');
    await assert.rejects(verifyGuiAssetExport(paths), /differs/u);
    await publishGuiAssets(paths);
    assert.deepEqual(await readFile(guiAssetsPath), packed);
    assert.equal(await verifyGuiAssetExport(paths), 2);
    if (process.platform !== 'win32') {
      await symlink(resolve(exportDir, 'index.html'), resolve(compiledDir, 'link'));
      await assert.rejects(publishGuiAssets(paths), /regular/u);
      assert.equal(await verifyGuiAssetExport(paths), 2);
    }
  });
}
