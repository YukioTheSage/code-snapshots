const esbuild = require('esbuild');

const production = process.argv.includes('--production');
const watch = process.argv.includes('--watch');

/**
 * Libraries that only a dynamic import() loads. Each gets a file of its own, so
 * that VS Code does not have to read them all to start the extension.
 */
const LATER = {
  genai: '@google/genai',
  pinecone: '@pinecone-database/pinecone',
  'java-parser': 'java-parser',
};

async function main() {
  const shared = {
    bundle: true,
    minify: production,
    sourcemap: !production,
    sourcesContent: false,
    logLevel: 'warning',
  };
  const contexts = await Promise.all([
    esbuild.context({
      ...shared,
      entryPoints: { extension: 'src/extension.ts', ...LATER },
      format: 'cjs',
      platform: 'node',
      outdir: 'dist',
      // import() becomes require(), which finds the names a library exports.
      supported: { 'dynamic-import': false },
      external: ['vscode'],
      plugins: [ownFilePlugin, esbuildProblemMatcherPlugin]
    }),
    // The page in the sidebar runs in a browser, not in Node.
    esbuild.context({
      ...shared,
      entryPoints: ['src/panel/main.ts'],
      format: 'iife',
      platform: 'browser',
      outdir: 'dist/panel',
      loader: { '.ttf': 'file' },
      assetNames: '[name]',
      plugins: [esbuildProblemMatcherPlugin]
    })
  ]);
  for (const context of contexts) {
    if (watch) {
      await context.watch();
    } else {
      await context.rebuild();
      await context.dispose();
    }
  }
}

/** @type {import('esbuild').Plugin} */
const ownFilePlugin = {
  name: 'own-file',

  setup(build) {
    build.onResolve({ filter: /./ }, ({ path, kind }) => {
      const file = Object.keys(LATER).find((name) => LATER[name] === path);
      return file && kind === 'dynamic-import'
        ? { path: `./${file}.js`, external: true }
        : undefined;
    });
  }
};

/**
 * @type {import('esbuild').Plugin}
 */
const esbuildProblemMatcherPlugin = {
  name: 'esbuild-problem-matcher',

  setup(build) {
    build.onStart(() => {
      console.log('[watch] build started');
    });
    build.onEnd(result => {
      result.errors.forEach(({ text, location }) => {
        console.error(`✘ [ERROR] ${text}`);
        if (location == null) return;
        console.error(`    ${location.file}:${location.line}:${location.column}:`);
      });
      console.log('[watch] build finished');
    });
  }
};

main().catch(e => {
  console.error(e);
  process.exit(1);
});
