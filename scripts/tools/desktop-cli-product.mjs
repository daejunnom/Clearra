// Transfer only the rlibs and required proc macros Cargo actually selected for the shipping binary
// and its desktop adapter. Never upload a target directory or compiler cache.
import assert from 'node:assert/strict';
import childProcess from 'node:child_process';
import { createHash } from 'node:crypto';
import { copyFileSync, lstatSync, mkdirSync, readFileSync, readdirSync, writeFileSync } from 'node:fs';
import { basename, dirname, join, resolve } from 'node:path';
import { pathToFileURL } from 'node:url';

const entry = new Set(['clearra_cli', 'clearra_gui_host']);
const procMacro = /^(?:lib)?[a-zA-Z0-9_]+-[0-9a-f]+\.(?:dll|so|dylib)$/u;
const engines = ['clearra_inverse_search', 'clearra_forward_search'];
const digest = (bytes) => createHash('sha256').update(bytes).digest('hex');

function fileHash(path) {
  assert.ok(lstatSync(path).isFile(), 'expected regular file: ' + basename(path));
  return digest(readFileSync(path));
}

function identity(binary, env) {
  const { GITHUB_SHA: source, GITHUB_RUN_ID: run, GITHUB_RUN_ATTEMPT: attempt } = env;
  assert.match(source, /^[a-f0-9]{40}$/u);
  assert.match(run, /^[1-9][0-9]*$/u);
  assert.match(attempt, /^[1-9][0-9]*$/u);
  return {
    schema: 'clearra.desktop-cli-link.v1', source, run, attempt,
    rustc: childProcess.execFileSync('rustc', ['-vV'], { encoding: 'utf8' }).trim(),
    cli: fileHash(binary),
  };
}

function inventory(root) {
  const files = {};
  for (const sub of ['direct', 'deps']) {
    const dir = join(root, sub);
    assert.ok(lstatSync(dir).isDirectory());
    for (const name of readdirSync(dir).sort()) {
      if (sub !== 'deps' || !procMacro.test(name)) assert.match(name, /^lib[a-zA-Z0-9_]+(?:-[0-9a-f]+)?\.rlib$/u);
      files[sub + '/' + name] = fileHash(join(dir, name));
    }
  }
  for (const name of entry) assert.ok(files['direct/lib' + name + '.rlib'], 'missing ' + name);
  for (const name of engines) assert.ok(files['deps/lib' + name + '.rlib'], 'missing ' + name);
  return files;
}

export function seal(root, binary, messages, env = process.env) {
  const meta = identity(binary, env);
  const release = resolve(env.CARGO_TARGET_DIR, 'release');
  const artifacts = readFileSync(messages, 'utf8').trim().split(/\r?\n/u).map(line => JSON.parse(line));
  assert.deepEqual(artifacts.at(-1), { reason: 'build-finished', success: true });
  mkdirSync(root);
  for (const sub of ['direct', 'deps']) mkdirSync(join(root, sub));
  let matched = false;
  const products = new Set();
  for (const event of artifacts) {
    if (event.reason !== 'compiler-artifact') continue;
    const { target, filenames, features, executable } = event;
    if (target.name === 'clearra' && executable) {
      assert.equal(dirname(executable), release);
      assert.equal(fileHash(executable), meta.cli, 'CLI differs from the shipping executable');
      matched = true;
    }
    // rustc loads macro metadata even when the consuming shell does not
    // itself use a derive. These files are build inputs only.
    for (const path of filenames.filter(file => file.endsWith('.rlib') ||
        (target.kind?.includes('proc-macro') && procMacro.test(basename(file))))) {
      assert.ok([release, join(release, 'deps')].includes(dirname(path)));
      if (target.name.startsWith('clearra_')) {
        assert.ok(!products.has(target.name), 'duplicate product library ' + target.name);
        products.add(target.name);
      }
      if (target.name === 'clearra_cli') {
        assert.ok(features.includes('gui-only') && !features.includes('native-tools'));
      }
      if (target.name === 'clearra_gui_host') assert.ok(features.includes('wasm-cpu-runtime'));
      const sub = entry.has(target.name) ? 'direct' : 'deps';
      copyFileSync(path, join(root, sub, basename(path)));
    }
  }
  assert.ok(matched, 'missing shipping CLI');
  const manifest = JSON.stringify({ ...meta, files: inventory(root) });
  writeFileSync(join(root, 'manifest.json'), manifest);
  return digest(manifest);
}

export function verify(root, binary, expected, env = process.env) {
  assert.match(expected, /^[a-f0-9]{64}$/u);
  assert.ok(lstatSync(root).isDirectory());
  assert.deepEqual(readdirSync(root).sort(), ['deps', 'direct', 'manifest.json']);
  const path = join(root, 'manifest.json');
  assert.equal(fileHash(path), expected, 'unexpected CLI producer manifest');
  assert.deepEqual(JSON.parse(readFileSync(path, 'utf8')), {
    ...identity(binary, env), files: inventory(root),
  });
}

if (process.argv[1] && pathToFileURL(process.argv[1]).href === import.meta.url) {
  const [operation, root, binary, input, ...extra] = process.argv.slice(2);
  assert.equal(extra.length, 0);
  if (operation === 'seal') console.log(seal(root, binary, input));
  else {
    assert.equal(operation, 'verify');
    verify(root, binary, input);
  }
}
