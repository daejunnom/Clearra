// Build the real controls for offline browser tests without starting Vite.
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { build } from 'esbuild';
import { compile, preprocess } from 'svelte/compiler';
import { vitePreprocess } from '@sveltejs/vite-plugin-svelte';

const root = resolve(dirname(fileURLToPath(import.meta.url)), '../..');

export async function compileControlsFixture(fixture) {
  const preprocessor = vitePreprocess();
  async function compileComponent(source, filename) {
    const processed = await preprocess(source, preprocessor, { filename });
    return { contents: compile(processed.code, { filename, generate: 'client', css: 'injected' }).js.code,
      loader: 'js', resolveDir: dirname(filename) };
  }
  const compiled = await build({
    absWorkingDir: root,
    stdin: { contents: "import { mount } from 'svelte'; import Fixture from 'clearra-controls-fixture'; mount(Fixture,{target:document.getElementById('app')});",
      resolveDir: root, sourcefile: 'control-acceptance-entry.js' },
    bundle: true, write: false, format: 'esm', platform: 'browser', target: 'es2022',
    conditions: ['browser'], mainFields: ['svelte', 'browser', 'module', 'main'],
    define: { 'process.env.NODE_ENV': '"production"', 'import.meta.env.MODE': '"production"' },
    plugins: [{ name: 'real-svelte-controls', setup(builder) {
      builder.onResolve({ filter: /^clearra-controls-fixture$/ }, () => ({ path: 'fixture', namespace: 'controls-fixture' }));
      builder.onLoad({ filter: /.*/, namespace: 'controls-fixture' }, () => compileComponent(fixture, resolve(root, 'controls-fixture.svelte')));
      builder.onLoad({ filter: /\.svelte$/ }, async ({ path }) => compileComponent(await readFile(path, 'utf8'), path));
    } }],
  });
  assert.equal(compiled.outputFiles.length, 1);
  return compiled.outputFiles[0].text;
}
