import assert from 'node:assert/strict';
import childProcess from 'node:child_process';
import { mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { test } from 'node:test';
import { seal, verify } from './desktop-cli-product.mjs';

test('the standalone desktop release can link the CLI ThinLTO archives', () => {
  for (const path of ['Cargo.toml', 'apps/clearra-desktop/src-tauri/Cargo.toml']) {
    const manifest = readFileSync(new URL('../../' + path, import.meta.url), 'utf8');
    const profile = manifest.split(/^\[profile\.release\]\s*$/mu)[1]?.split(/^\[/mu)[0];
    assert.match(profile ?? '', /^lto\s*=\s*"thin"\s*$/mu, path);
  }
});

test('Tauri consumes the verified CLI libraries without rebuilding the solver', () => {
  const workflow = readFileSync(new URL('../../.github/workflows/release-cli.yml', import.meta.url), 'utf8').replaceAll('\r\n', '\n');
  const producer = workflow.split('  windows-cli:\n')[1].split('  windows-gui:\n')[0];
  const consumer = workflow.split('  windows-gui:\n')[1].split('  canonical-evidence:\n')[0];
  assert.match(producer, /cargo build .*--package clearra-cli .*--package clearra-gui-host .*--message-format=json-render-diagnostics/u);
  assert.match(producer, /desktop-cli-product\.mjs seal/u);
  assert.match(consumer, /needs: \[metadata, windows-cli\]/u);
  assert.match(consumer, /needs\.windows-cli\.outputs\.desktop_link_sha256/u);
  assert.match(consumer, /desktop-cli-product\.mjs verify[\s\S]*tauri build --no-bundle --features prebuilt-cli -- --locked --no-default-features/u);
  assert.doesNotMatch(consumer, /cargo build|cargo rustc/u);
});

test('reject wrong CLI bytes, unlisted dependencies, changed archive, attempt or receipt', t => {
  let compiler = 'rustc synthetic-A';
  t.mock.method(childProcess, 'execFileSync', (file, args) => {
    assert.equal(file, 'rustc');
    assert.deepEqual(args, ['-vV']);
    return compiler;
  });
  const parent = resolve('build/research');
  mkdirSync(parent, {recursive:true});
  const dir = mkdtempSync(join(parent, 'desktop-link-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const root = join(dir, 'sealed');
  const env = { GITHUB_SHA: 'a'.repeat(40), GITHUB_RUN_ID: '101', GITHUB_RUN_ATTEMPT: '2', CARGO_TARGET_DIR: dir };
  const release = join(dir, 'release');
  const binary = join(release, 'clearra');
  const messages = join(dir, 'compiler.jsonl');
  mkdirSync(join(release, 'deps'), {recursive:true});
  writeFileSync(binary, 'shipping');
  const cargo = [{reason: 'compiler-artifact', target: {name: 'clearra'}, executable: binary, filenames:[binary]}];
  for (const [name, features] of [
    ['clearra_cli', ['gui-only']], ['clearra_gui_host', ['wasm-cpu-runtime']],
    ['clearra_inverse_search', []], ['clearra_forward_search', []],
  ]) {
    const file = join(release, 'lib' + name + '.rlib');
    writeFileSync(file, name);
    cargo.push({reason: 'compiler-artifact', target: {name}, filenames:[file], features});
  }
  const macro = join(release, 'deps', 'serde_derive-123abcd.dll');
  const other = join(release, 'deps', 'ordinary-123abcd.dll');
  writeFileSync(macro, 'macro');
  writeFileSync(other, 'unrelated');
  cargo.push({ reason: 'compiler-artifact', target: { name: 'serde_derive', kind: ['proc-macro'] }, filenames: [macro] });
  cargo.push({ reason: 'compiler-artifact', target: { name: 'ordinary', kind: ['dylib'] }, filenames: [other] });
  writeFileSync(join(release,'deps/libstale.rlib'), 'stale cache');
  cargo.push({reason:'build-finished',success:true});
  writeFileSync(messages, cargo.map(x => JSON.stringify(x)).join('\n'));
  const sha = seal(root,binary,messages,env);
  verify(root,binary,sha,env);
  compiler = 'rustc synthetic-B';
  assert.throws(() => verify(root,binary,sha,env));
  compiler = 'rustc synthetic-A';
  assert.deepEqual(readdirSync(join(root,'deps')).sort(), ['libclearra_forward_search.rlib','libclearra_inverse_search.rlib','serde_derive-123abcd.dll']);
  assert.throws(() => verify(root,binary,sha,{...env,GITHUB_RUN_ATTEMPT:'3'}));
  assert.throws(() => verify(root,binary,sha,{...env,GITHUB_SHA:'b'.repeat(40)}));
  assert.throws(() => verify(root,binary,'c'.repeat(64),env));
  writeFileSync(binary, 'different');
  assert.throws(() => verify(root,binary,sha,env));
  writeFileSync(binary, 'shipping');
  const extra = join(root,'deps/libunlisted.rlib');
  writeFileSync(extra, 'extra');
  assert.throws(() => verify(root,binary,sha,env));
  rmSync(extra);
  writeFileSync(join(root, 'deps', 'serde_derive-123abcd.dll'), 'changed');
  assert.throws(() => verify(root,binary,sha,env));
  writeFileSync(join(root, 'deps', 'serde_derive-123abcd.dll'), 'macro');
  writeFileSync(join(root,'deps/libclearra_inverse_search.rlib'), 'changed');
  assert.throws(() => verify(root,binary,sha,env));
});
