// The SvelteKit static adapter writes a private tree. Both ordinary builds
// and direct Vite release gates publish the UI by decoding this same pack.
import { createHash } from 'node:crypto';
import { mkdir, readdir, readFile, rename, rm, writeFile, copyFile } from 'node:fs/promises';
import { dirname, resolve } from 'node:path';
import { assertBuildPathWithin, assertNoBuildLinks } from './clearra-build-policy.mjs';

// CGUI, little-endian u32 version and manifest length, SHA-256 of the manifest
// and payload, then UTF-8 JSON {app,files:[[path,byteLength],...]}, then bytes.
// No file timestamps, host paths, process IDs or platform separators.
const HEADER_LENGTH = 44;
const VERSION = 1;
const digest = (header, body) => createHash('sha256').update(header.subarray(0, 12)).update(body).digest();
const external = name => /^(?:wasm|accel)(?:\/|$)/iu.test(name);

function checkName(name) {
  // The same archive may be staged on Linux, macOS, or Windows.
  if (typeof name !== 'string' || !name || name.split('/').some(part =>
    !part || part === '.' || /[. ]$/u.test(part) || /[<>:"\\|?*\u0000-\u001f]/u.test(part) ||
    /^(?:con|prn|aux|nul|com[1-9]|lpt[1-9])(?:\.|$)/iu.test(part))) {
    throw new Error('Invalid GUI asset path');
  }
}

function validateManifest({ app, files }, expectedApp) {
  if (!['web', 'desktop'].includes(app) || app !== expectedApp || !Array.isArray(files)) {
    throw new Error('Mismatched GUI asset target');
  }
  const names = new Set();
  let previous = '';
  for (const row of files) {
    if (!Array.isArray(row) || row.length !== 2) throw new Error('Malformed GUI asset entry');
    const [name, size] = row;
    checkName(name);
    const key = name.normalize('NFC').toLowerCase();
    if (external(name) || /\.(?:wasm|bin)$/iu.test(name) || !Number.isSafeInteger(size) || size < 0) {
      throw new Error('Non-UI payload or invalid GUI asset length');
    }
    if (name <= previous || names.has(key)) throw new Error('Duplicate or unordered GUI asset');
    previous = name;
    names.add(key);
  }
  for (const key of names) {
    let slash = key.indexOf('/');
    while (slash !== -1) {
      if (names.has(key.slice(0, slash))) throw new Error('Conflicting GUI asset paths');
      slash = key.indexOf('/', slash + 1);
    }
  }
  if (!files.some(([name, size]) => name === 'index.html' && size > 0)) {
    throw new Error('Missing GUI asset entry point');
  }
}

export function encodeGuiAssets(app, entries) {
  const ordered = [...entries].sort(([a], [b]) => a < b ? -1 : a > b ? 1 : 0);
  const manifest = { app, files: ordered.map(([name, bytes]) => [name, bytes.byteLength]) };
  validateManifest(manifest, app);
  const metadata = Buffer.from(JSON.stringify(manifest));
  const body = Buffer.concat([metadata, ...ordered.map(([, bytes]) => bytes)]);
  const header = Buffer.alloc(HEADER_LENGTH);
  header.write('CGUI');
  header.writeUInt32LE(VERSION, 4);
  header.writeUInt32LE(metadata.length, 8);
  digest(header, body).copy(header, 12);
  return Buffer.concat([header, body]);
}

export function decodeGuiAssets(bytes, app) {
  if (bytes.length < HEADER_LENGTH || bytes.toString('latin1', 0, 4) !== 'CGUI' ||
      bytes.readUInt32LE(4) !== VERSION) throw new Error('Unsupported GUI asset header');
  const body = bytes.subarray(HEADER_LENGTH);
  const metadataLength = bytes.readUInt32LE(8);
  if (metadataLength > body.length || !digest(bytes, body).equals(bytes.subarray(12, HEADER_LENGTH))) {
    throw new Error('Corrupted GUI asset pack');
  }
  const manifest = JSON.parse(new TextDecoder('utf-8', { fatal: true }).decode(body.subarray(0, metadataLength)));
  validateManifest(manifest, app);
  const entries = [];
  let offset = metadataLength;
  for (const [name, size] of manifest.files) {
    if (size > body.length - offset) throw new Error('Truncated GUI asset');
    entries.push([name, body.subarray(offset, offset + size)]);
    offset += size;
  }
  if (offset !== body.length) throw new Error('Trailing GUI asset bytes');
  return entries;
}

async function* filesUnder(root, prefix = '') {
  for (const file of await readdir(resolve(root, prefix), { withFileTypes: true })) {
    const name = prefix + file.name;
    checkName(name);
    if (file.isFile()) yield name;
    else if (file.isDirectory()) yield* filesUnder(root, name + '/');
    else throw new Error('Only regular GUI assets may be staged');
  }
}

async function readPack(paths) {
  assertNoBuildLinks(paths.guiAssetsPath);
  return decodeGuiAssets(await readFile(paths.guiAssetsPath), paths.app);
}

export async function publishGuiAssets(paths) {
  const { app, compiledDir, guiAssetsPath, exportDir } = paths;
  assertBuildPathWithin(compiledDir, paths.frontendRoot);
  assertBuildPathWithin(guiAssetsPath, paths.frontendRoot);
  if (exportDir !== resolve(paths.appRoot, 'build')) throw new Error('Invalid frontend export directory');
  for (const path of [compiledDir, guiAssetsPath, exportDir]) assertNoBuildLinks(path);
  const entries = [];
  const runtime = [];
  for await (const name of filesUnder(compiledDir)) {
    if (external(name)) {
      if (app !== 'web') throw new Error('Desktop UI must not contain web runtime files');
      runtime.push(name);
    } else {
      entries.push([name, await readFile(resolve(compiledDir, name))]);
    }
  }
  const pack = encodeGuiAssets(app, entries);
  const temporary = guiAssetsPath + '.partial';
  assertNoBuildLinks(temporary);
  await writeFile(temporary, pack, { flag: 'wx' });
  try {
    await rename(temporary, guiAssetsPath);
  } finally {
    await rm(temporary, { force: true });
  }

  // Read and verify the persisted artifact before replacing the existing export.
  const restored = await readPack(paths);
  await rm(exportDir, { recursive: true, force: true });
  for (const [name, bytes] of restored) {
    const destination = resolve(exportDir, name);
    await mkdir(dirname(destination), { recursive: true });
    await writeFile(destination, bytes, { flag: 'wx' });
  }
  // WASM and signed accelerator payloads retain their separate producers and
  // byte identities. The pack itself is never inside the published tree.
  for (const name of runtime) {
    const destination = resolve(exportDir, name);
    await mkdir(dirname(destination), { recursive: true });
    await copyFile(resolve(compiledDir, name), destination);
  }
  process.stdout.write('gui_assets_pack=' + guiAssetsPath + '\n');
}

export function guiAssetAdapter(staticAdapter, paths) {
  return {
    ...staticAdapter,
    async adapt(builder) {
      await staticAdapter.adapt(builder);
      await publishGuiAssets(paths);
    },
  };
}

export async function verifyGuiAssetExport(paths) {
  const entries = await readPack(paths);
  for (const [name, bytes] of entries) {
    const path = resolve(paths.exportDir, name);
    assertNoBuildLinks(path);
    if (!(await readFile(path)).equals(bytes)) throw new Error('Staged GUI asset differs from pack: ' + name);
  }
  return entries.length;
}
