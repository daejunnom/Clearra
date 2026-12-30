import adapter from '@sveltejs/adapter-static';
import { vitePreprocess } from '@sveltejs/vite-plugin-svelte';
import { guiAssetAdapter } from '../../scripts/tools/clearra-gui-assets.mjs';
import { frontendConfigPaths } from '../../scripts/tools/clearra-frontend-paths.mjs';

const frontend = frontendConfigPaths('desktop');

/** @type {import('@sveltejs/kit').Config} */
const config = {
  preprocess: vitePreprocess(),
  kit: {
    outDir: frontend.kitOutDir,
    ...(frontend.assetVersion ? { version: { name: frontend.assetVersion } } : {}),
    adapter: guiAssetAdapter(adapter({
      pages: frontend.compiledDir, assets: frontend.compiledDir, fallback: 'index.html'
    }), frontend),
    paths: { relative: true }
  }
};

export default config;
