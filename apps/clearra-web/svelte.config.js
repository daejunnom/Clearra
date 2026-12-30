import adapter from '@sveltejs/adapter-static';
import { vitePreprocess } from '@sveltejs/vite-plugin-svelte';
import { guiAssetAdapter } from '../../scripts/tools/clearra-gui-assets.mjs';
import { frontendConfigPaths } from '../../scripts/tools/clearra-frontend-paths.mjs';

const frontend = frontendConfigPaths('web');

const deploymentBase = process.env.CLEARRA_WEB_BASE_PATH || '';
if (
  deploymentBase !== '' &&
  (!deploymentBase.startsWith('/') || deploymentBase.endsWith('/') || deploymentBase.includes('..'))
) {
  throw new Error('CLEARRA_WEB_BASE_PATH must be empty or an absolute path without a trailing slash');
}

/** @type {import('@sveltejs/kit').Config} */
const config = {
  preprocess: vitePreprocess(),
  kit: {
    outDir: frontend.kitOutDir,
    ...(frontend.assetVersion ? { version: { name: frontend.assetVersion } } : {}),
    adapter: guiAssetAdapter(adapter({
      pages: frontend.compiledDir, assets: frontend.compiledDir, fallback: 'index.html'
    }), frontend),
    files: {
      assets: process.env.CLEARRA_WEB_PUBLIC_DIR || 'static'
    },
    paths: {
      base: deploymentBase,
      relative: deploymentBase === ''
    }
  }
};

export default config;
