// Uses the installed extension in a real VS Code, like a person would, and says
// what worked. It makes a project of its own in a temporary folder.
//
//   node native/vsix/pack.mjs <system> <codelapse>
//   code --extensions-dir <folder> --install-extension <package>
//   node test/visual/desktop.mjs <repo> <codelapse> <pictures> <Code.exe> <folder>
//
// With CODE_URL=1 it uses code-server instead: <Code.exe> is then its entry.js,
// <folder> the repository, and CHROME names the browser. The two checks of the
// search need the search that works without keys.

import cp from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { createRequire } from 'node:module';
const [repo, program, out, code, extension] = process.argv.slice(2);
const { chromium } = createRequire(
  path.join(path.resolve(repo), 'package.json'),
)('playwright-core');
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
fs.mkdirSync(out, { recursive: true });
const top = process.env.DESKTOP_TMP ?? os.tmpdir();
const base = fs.mkdtempSync(path.join(top, 'desk-'));
const root = path.join(base, 'shop');
fs.mkdirSync(path.join(root, 'src'), { recursive: true });
const write = (f, t) => fs.writeFileSync(path.join(root, f), t);
const cl = (...a) =>
  cp.execFileSync(program, a, { cwd: root, encoding: 'utf8' });
write('README.md', '# Shop\n');
write(
  'src/total.ts',
  'export function total(prices: number[]) {\n  return prices.reduce((sum, price) => sum + price, 0);\n}\n',
);
cl('snapshot', 'create', 'Add up prices', '--tags', 'release');
write(
  'src/coupon.ts',
  'export function applyCoupon(total: number, percent: number) {\n  return total * (1 - percent / 100);\n}\n',
);
cl('snapshot', 'create', 'Add coupons', '--tags', 'cart');
write('src/total.ts', 'export const total = 1;\n');
cl('snapshot', 'create', 'Auto-snapshot for src', '--tags', 'auto');
write('README.md', '# Shop two\n');
const data = path.join(base, 'user');
fs.mkdirSync(path.join(data, 'User'), { recursive: true });
fs.writeFileSync(
  path.join(data, 'User', 'settings.json'),
  JSON.stringify({
    'workbench.startupEditor': 'none',
    'window.dialogStyle': 'custom',
    'telemetry.telemetryLevel': 'off',
    'update.mode': 'none',
    'chat.commandCenter.enabled': false,
    'workbench.secondarySideBar.defaultVisibility': 'hidden',
    'workbench.colorTheme': 'Default Dark Modern',
    'security.workspace.trust.enabled': false,
  }),
);
let browser, page, child;
const results = [];
const check = async (name, run) => {
  const t = Date.now();
  try {
    const more = await run();
    results.push({ name, ok: true, ms: Date.now() - t, more });
  } catch (e) {
    results.push({ name, ok: false, error: String(e.message).slice(0, 400) });
    await shot('failed-' + results.length).catch(() => {});
  }
  console.log(JSON.stringify(results.at(-1)));
};
const shot = (n) => page.screenshot({ path: path.join(out, n + '.png') });
const must = (ok, text) => {
  if (!ok) throw Error(text);
};
const frame = async (sel) => {
  for (let i = 0; i < 80; i++) {
    for (const p of page.context().pages())
      for (const f of p.frames())
        if (
          await f
            .locator(sel)
            .count()
            .catch(() => 0)
        )
          return f;
    await sleep(250);
  }
  throw Error('no page with ' + sel);
};
const command = async (t) => {
  await page.keyboard.press('F1');
  await sleep(600);
  await page.keyboard.type(t, { delay: 15 });
  await sleep(1000);
  await page.keyboard.press('Enter');
  await sleep(1200);
};
try {
  if (process.env.CODE_URL) {
    browser = await chromium.launch({ executablePath: process.env.CHROME });
    page = await browser.newPage({ viewport: { width: 1280, height: 800 } });
    child = cp.spawn(
      'node',
      [
        code,
        '--auth',
        'none',
        '--bind-addr',
        '127.0.0.1:8140',
        '--user-data-dir',
        data,
        '--extensions-dir',
        data + '/ext',
        '--disable-workspace-trust',
        '--disable-telemetry',
        '--disable-update-check',
        root,
      ],
      {
        env: { ...process.env, CODELAPSE_BIN: program, VSCODE_PROXY_URI: '' },
        stdio: 'ignore',
      },
    );
    for (let i = 0; i < 100; i++) {
      try {
        await fetch('http://127.0.0.1:8140/healthz');
        break;
      } catch {
        await sleep(200);
      }
    }
    await page.goto(
      `http://127.0.0.1:8140/?folder=${encodeURIComponent(
        root,
      )}&payload=${encodeURIComponent(
        JSON.stringify([
          [
            'extensionDevelopmentPath',
            'vscode-remote://127.0.0.1:8140' + extension,
          ],
        ]),
      )}`,
    );
  } else {
    const env = { ...process.env };
    delete env.ELECTRON_RUN_AS_NODE;
    for (const k of Object.keys(env))
      if (k.startsWith('VSCODE_')) delete env[k];
    child = cp.spawn(
      code,
      [
        '--remote-debugging-port=9347',
        `--user-data-dir=${data}`,
        `--extensions-dir=${extension}`,
        '--disable-workspace-trust',
        '--skip-welcome',
        '--skip-release-notes',
        '--new-window',
        root,
      ],
      { env, stdio: 'ignore' },
    );
    for (let i = 0; i < 80 && !browser; i++) {
      try {
        browser = await chromium.connectOverCDP('http://127.0.0.1:9347');
      } catch {
        await sleep(500);
      }
    }
    for (let i = 0; i < 80 && !page; i++) {
      page = browser
        .contexts()[0]
        .pages()
        .find((p) => p.url().includes('workbench'));
      await sleep(250);
    }
  }
  await page.locator('.monaco-workbench').waitFor({ timeout: 40000 });
  await sleep(6000);
  let panel;
  await check('panel opens', async () => {
    const t = Date.now();
    await page
      .locator('.activitybar .action-label[aria-label*="odeLapse"]')
      .first()
      .click();
    panel = await frame('.composer');
    await panel.locator('.snapshot').first().waitFor({ timeout: 15000 });
    return Date.now() - t + ' ms';
  });
  await sleep(1500);
  await shot('1-panel');
  const row = (t) => panel.locator('.snapshot', { hasText: t }).first();
  await check('list, sizes and unsaved work', async () => {
    must((await panel.locator('.snapshot').count()) === 3, 'not 3 snapshots');
    must(
      /1 file changed/.test(await panel.locator('.pending').textContent()),
      'pending: ' + (await panel.locator('.pending').textContent()),
    );
    must((await panel.locator('.size').count()) >= 2, 'no sizes');
  });
  await check('open a snapshot and a file change', async () => {
    await row('Add coupons').click();
    const f = panel.locator('.details .file', { hasText: 'coupon.ts' });
    await f.click({ timeout: 8000 });
    await sleep(2000);
    must(
      /coupon\.ts/.test(
        await page.locator('.tab.active').first().textContent(),
      ),
      'no tab',
    );
  });
  await shot('2-file');
  await check('compare in one editor', async () => {
    await row('Add coupons').hover();
    await row('Add coupons').locator('[data-action=compare]').click();
    await sleep(2500);
    must(
      /Current Files/.test(
        await page.locator('.tab.active').first().textContent(),
      ),
      'no compare tab',
    );
    must((await page.locator('.multiDiffEntry').count()) >= 2, 'files missing');
  });
  await shot('3-compare');
  await check('menu of a row', async () => {
    await row('Add coupons').click({ button: 'right' });
    await sleep(800);
    await shot('4-menu');
    await page.keyboard.press('Escape');
    await sleep(300);
  });
  await check('save from the panel', async () => {
    await panel.locator('#draft').fill('From the panel #ui');
    await panel.locator('#draft').press('Enter');
    await row('From the panel').waitFor({ timeout: 10000 });
    await sleep(800);
    must(
      /Everything is in a snapshot/.test(
        await panel.locator('.pending').textContent(),
      ),
      'still pending',
    );
  });
  await shot('5-saved');
  await check('new file is noticed', async () => {
    write('src/late.ts', 'export {};\n');
    await panel.locator('.pending-toggle').waitFor({ timeout: 10000 });
    fs.rmSync(path.join(root, 'src/late.ts'));
    await panel.locator('.pending-none').waitFor({ timeout: 10000 });
  });
  await check('filter', async () => {
    await panel.locator('#filter').fill('#cart');
    await sleep(1000);
    must(
      (await panel.locator('.snapshot').count()) === 1,
      'filter shows ' + (await panel.locator('.snapshot').count()),
    );
    await panel.locator('[data-action=clearFilter]').first().click();
    await sleep(800);
    must((await panel.locator('.snapshot').count()) === 4, 'clear');
  });
  await check('keyboard', async () => {
    await panel.locator('.group').first().focus();
    await page.keyboard.press('ArrowDown');
    await page.keyboard.press('ArrowDown');
    await sleep(200);
    const at = await panel.evaluate(() =>
      document.activeElement.getAttribute('aria-label'),
    );
    must(/Auto-snapshot/.test(at), 'focus at ' + at);
  });
  await check('restore with undo', async () => {
    const first = fs.readFileSync(path.join(root, 'src/total.ts'), 'utf8');
    await row('Add up prices').hover();
    await row('Add up prices').locator('[data-action=restore]').click();
    const box = page.locator('.monaco-dialog-box');
    await box.waitFor({ timeout: 10000 });
    await shot('6-restore');
    await box.locator('.monaco-button', { hasText: /^Restore$/ }).click();
    await sleep(3500);
    must(
      /reduce/.test(fs.readFileSync(path.join(root, 'src/total.ts'), 'utf8')) &&
        !fs.existsSync(path.join(root, 'src/coupon.ts')),
      'files not restored',
    );
    await page
      .locator('.notifications-toasts .monaco-button', { hasText: 'Undo' })
      .first()
      .click();
    await sleep(3500);
    must(
      fs.readFileSync(path.join(root, 'src/total.ts'), 'utf8') === first &&
        fs.existsSync(path.join(root, 'src/coupon.ts')),
      'not undone',
    );
  });
  await check('take with the shortcut box', async () => {
    write('README.md', '# three\n');
    await command('CodeLapse: Take Snapshot');
    await page.keyboard.type('From the box');
    await page.keyboard.press('Enter');
    await row('From the box').waitFor({ timeout: 10000 });
  });
  let search;
  await check('search finds code', async () => {
    await command('CodeLapse: Search Code');
    search = await frame('#query');
    await search.locator('#query').fill('coupon percent');
    const t = Date.now();
    await search.locator('.result').first().waitFor({ timeout: 20000 });
    await sleep(500);
    must(
      /coupon/.test(await search.locator('.result').first().textContent()),
      'wrong result',
    );
    return Date.now() - t - 500 + ' ms';
  });
  await shot('7-search');
  await check('search opens and compares a file', async () => {
    await search.locator('.result [data-action=open]').first().click();
    await sleep(2500);
    must(
      /coupon\.ts/.test(
        (await page.locator('.tab.active').allTextContents()).join(),
      ),
      'file not open',
    );
  });
  await shot('8-search-open');
  await check('close leaves no key behind', async () => {
    if (process.env.CODE_URL) return 'only on the desktop';
    await page.keyboard.press('Control+Shift+w');
    for (
      let i = 0;
      i < 40 &&
      fs.existsSync(path.join(root, '.vscode/codelapse-connection.json'));
      i++
    )
      await sleep(250);
    must(
      !fs.existsSync(path.join(root, '.vscode/codelapse-connection.json')),
      'the connection file is still there',
    );
  });
} catch (e) {
  console.log('ENDED', e.stack);
}
fs.writeFileSync(
  path.join(out, 'results.json'),
  JSON.stringify(results, null, 1),
);
console.log(
  results.filter((r) => r.ok).length +
    ' ok, ' +
    results.filter((r) => !r.ok).length +
    ' failed; project ' +
    root,
);
await browser?.close().catch(() => {});
child?.kill();
process.exit(0);
