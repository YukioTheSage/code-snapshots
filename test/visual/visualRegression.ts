import * as cp from 'child_process';
import * as fs from 'fs';
import * as os from 'os';
import * as path from 'path';
import { chromium, Browser, Frame, Page } from 'playwright-core';

// Declare DOM globals for page.evaluate closures
declare const document: any;
declare const window: any;

export interface VisualTestResult {
  name: string;
  passed: boolean;
  durationMs: number;
  screenshots: string[];
  assertions: string[];
  error?: string;
}

export class VisualRegressionRunner {
  private codeExe: string;
  private fixtureRoot: string;
  private userDataDir: string;
  private outDir: string;
  private childProcess: cp.ChildProcess | null = null;
  private browser: Browser | null = null;
  protected page: Page | null = null;
  private port = 9336;

  constructor() {
    this.codeExe = path.join(
      __dirname,
      '../../.vscode-test/vscode-win32-x64-archive-1.137.0/Code.exe'
    );
    this.fixtureRoot = fs.mkdtempSync(path.join(os.tmpdir(), 'codelapse-vis-fix-'));
    this.userDataDir = fs.mkdtempSync(path.join(os.tmpdir(), 'codelapse-vis-user-'));
    this.outDir = path.join(__dirname, '../../test-out/visual-evidence');
  }

  async setup(): Promise<void> {
    fs.mkdirSync(path.join(this.fixtureRoot, 'src'), { recursive: true });
    fs.mkdirSync(path.join(this.fixtureRoot, '.vscode'), { recursive: true });
    fs.mkdirSync(this.outDir, { recursive: true });

    // Seed fixture app.ts
    fs.writeFileSync(
      path.join(this.fixtureRoot, 'src', 'app.ts'),
      "// CodeLapse Visual Regression Fixture\nfunction hello(target: string): string {\n  return `Hello, ${target}!`;\n}\nconsole.log(hello('World'));\n"
    );

    const settings = {
      'vscode-snapshots.snapshotLocation': '.snapshots-test',
      'vscode-snapshots.maxSnapshots': 20,
      'vscode-snapshots.ux.confirmRestoreOperations': true,
      'vscode-snapshots.git.addCommitInfo': false,
      'vscode-snapshots.git.commitFromSnapshotEnabled': false,
      'vscode-snapshots.semanticSearch.enabled': false,
      'vscode-snapshots.autoSnapshotInterval': 0,
      'workbench.colorTheme': 'Default Dark Modern',
      'editor.glyphMargin': true,
      'files.autoSave': 'off',
      'window.restoreWindows': 'none',
      'workbench.startupEditor': 'none',
      'workbench.welcomePage.walkthroughs.openOnInstall': false,
      'workbench.experimental.onboardingExperience.enabled': false,
      'workbench.welcomePage.experimental.showWalkthrough': false,
      'workbench.tips.enabled': false,
      'window.dialogStyle': 'custom',
      'telemetry.telemetryLevel': 'off',
    };

    // Seed workspace settings
    fs.writeFileSync(
      path.join(this.fixtureRoot, '.vscode', 'settings.json'),
      JSON.stringify(settings, null, 2)
    );

    // Seed USER settings (critical for window.* settings like window.dialogStyle)
    const userSettingsDir = path.join(this.userDataDir, 'User');
    fs.mkdirSync(userSettingsDir, { recursive: true });
    fs.writeFileSync(
      path.join(userSettingsDir, 'settings.json'),
      JSON.stringify(settings, null, 2)
    );

    const extensionDevelopmentPath = path.resolve(__dirname, '../..');
    const appFile = path.join(this.fixtureRoot, 'src', 'app.ts');

    const args = [
      `--remote-debugging-port=${this.port}`,
      '--disable-extensions',
      `--extensionDevelopmentPath=${extensionDevelopmentPath}`,
      '--disable-workspace-trust',
      '--disable-gpu',
      `--user-data-dir=${this.userDataDir}`,
      this.fixtureRoot,
      appFile,
    ];

    console.log(`[Visual] Launching VS Code with remote debugging on port ${this.port}...`);
    this.childProcess = cp.spawn(this.codeExe, args, {
      stdio: ['ignore', 'pipe', 'pipe'],
      windowsHide: false,
      env: {
        ...process.env,
        // Ensure interactive UI is ENABLED
        CODELAPSE_DISABLE_INTERACTIVE_UI: '0',
        CODELAPSE_DISABLE_CREDENTIAL_PROMPTS: '0',
      },
    });

    this.childProcess.stdout?.on('data', (d) => {
      const line = d.toString().trim();
      if (line) console.log(`[CodeOut] ${line}`);
    });
    this.childProcess.stderr?.on('data', (d) => {
      const line = d.toString().trim();
      if (line) console.log(`[CodeErr] ${line}`);
    });

    console.log('[Visual] Connecting Playwright via CDP...');
    let connected = false;
    for (let i = 0; i < 40; i++) {
      try {
        this.browser = await chromium.connectOverCDP(`http://127.0.0.1:${this.port}`);
        connected = true;
        break;
      } catch {
        await new Promise((r) => setTimeout(r, 500));
      }
    }

    if (!connected || !this.browser) {
      throw new Error(`Failed to connect to VS Code on port ${this.port}`);
    }

    const pages = this.browser.contexts()[0].pages();
    this.page = pages.find((p) => p.url().includes('workbench.html')) || pages[0];

    await this.page.waitForSelector('.monaco-workbench', { timeout: 20000 });
    console.log('[Visual] Monaco workbench ready.');

    // Wait for active editor on app.ts
    await this.page.waitForSelector('.monaco-editor', { timeout: 15000 });
    console.log('[Visual] Monaco editor ready on app.ts.');
    await this.page.waitForTimeout(2000);

    await this.dismissOverlays();
    await this.focusEditor();
    await this.page.waitForTimeout(1000);
  }

  async dismissOverlays(): Promise<void> {
    if (!this.page) return;
    try {
      await this.page.evaluate(() => {
        document
          .querySelectorAll(
            '.onboarding-a-overlay, [aria-label*="Welcome to Visual Studio Code"], .monaco-modal-overlay'
          )
          .forEach((el: any) => el.remove());
      });
    } catch {}
    await this.page.keyboard.press('Escape');
  }

  async executeCommand(title: string): Promise<void> {
    if (!this.page) throw new Error('Page not initialized');
    await this.dismissOverlays();
    await this.page.waitForTimeout(200);

    const inputSelector = '.quick-input-widget input.input';
    let input = this.page.locator(inputSelector);
    if (!(await input.isVisible())) {
      await this.page.keyboard.press('F1');
      try {
        await this.page.waitForSelector(inputSelector, { state: 'visible', timeout: 3000 });
      } catch {
        await this.focusEditor();
        await this.page.keyboard.press('Control+Shift+P');
        await this.page.waitForSelector(inputSelector, { state: 'visible', timeout: 5000 });
      }
    }

    input = this.page.locator(inputSelector);
    const commandText = title.startsWith('>') ? title : `>${title}`;
    await input.fill(commandText);
    await this.page.waitForTimeout(800);

    // Use Enter rather than mouse click to avoid pointer event interception
    await this.page.keyboard.press('Enter');
    await this.page.waitForTimeout(1500);
  }

  async focusEditor(): Promise<void> {
    if (!this.page) throw new Error('Page not initialized');
    await this.page.keyboard.press('Escape');
    await this.page.waitForTimeout(200);
    const editor = this.page
      .locator(
        '.editor-instance .lines-content, .editor-container .lines-content, .monaco-editor .lines-content'
      )
      .first();
    await editor.click({ force: true });
    await this.page.waitForTimeout(300);
  }

  async takeSnapshotInteractive(description = 'visual-baseline'): Promise<void> {
    if (!this.page) throw new Error('Page not initialized');
    console.log(`[Action] Taking snapshot: "${description}"...`);
    await this.executeCommand('CodeLapse: Take Snapshot');
    await this.page.locator('.quick-input-widget:visible input.input').fill(description);
    await this.page.keyboard.press('Enter');
    await this.page
      .locator('.statusbar', { hasText: `Saved: ${description}` })
      .waitFor({ timeout: 15000 });
  }

  /** The page in the sidebar. It is a frame of its own. */
  async panel(): Promise<Frame> {
    for (let i = 0; i < 40; i++) {
      for (const frame of this.page?.frames() ?? []) {
        if (await frame.locator('.composer').count().catch(() => 0)) {
          return frame;
        }
      }
      await new Promise((r) => setTimeout(r, 250));
    }
    throw new Error('The CodeLapse panel did not open');
  }

  /** The question in the middle of the window. */
  async dialog(): Promise<{ text: string; buttons: string[] }> {
    if (!this.page) throw new Error('Page not initialized');
    const box = this.page.locator('.monaco-dialog-box');
    await box.waitFor({ timeout: 8000 });
    return {
      text: (await box.textContent()) ?? '',
      buttons: await box.locator('.monaco-button').allTextContents(),
    };
  }

  async capture(name: string): Promise<string> {
    if (!this.page) throw new Error('Page not initialized');
    const filePath = path.join(this.outDir, `${name}.png`);
    await this.page.screenshot({ path: filePath });
    console.log(`[Screenshot] Saved ${name}.png`);
    return filePath;
  }

  // Suite 1: Gutter Decorations
  async testGutterDecorations(): Promise<VisualTestResult> {
    const start = Date.now();
    const result: VisualTestResult = {
      name: 'Gutter Decorations (editorDecorator.ts)',
      passed: false,
      durationMs: 0,
      screenshots: [],
      assertions: [],
    };

    try {
      if (!this.page) throw new Error('Page not initialized');

      // Step 1: Take initial baseline snapshot
      await this.takeSnapshotInteractive('gutter-baseline');

      // Step 2: Focus editor and insert new line at top
      await this.focusEditor();
      await this.page.keyboard.press('Control+Home');
      await this.page.keyboard.type('// newly added header line\n');

      // Debounce wait (500ms in editorDecorator.ts)
      await this.page.waitForTimeout(1200);

      const marks = this.page.locator('.monaco-editor .cgmr');
      result.assertions.push(`Marks next to the changed lines: ${await marks.count()}`);

      const shot1 = await this.capture('01-gutter-added-line');
      result.screenshots.push(shot1);

      // Step 3: Undo edit and assert cleared
      // Each word is a step of its own.
      for (let i = 0; i < 9; i++) {
        await this.page.keyboard.press('Control+z');
      }
      await this.page.waitForTimeout(1200);

      const shot2 = await this.capture('01-gutter-reverted');
      result.screenshots.push(shot2);

      result.passed = result.assertions[0] !== 'Marks next to the changed lines: 0' && (await marks.count()) === 0;
    } catch (err: any) {
      result.error = err.message;
    }

    result.durationMs = Date.now() - start;
    return result;
  }

  // Suite 2: Dialogs & Modals
  async testDialogsAndModals(): Promise<VisualTestResult> {
    const start = Date.now();
    const result: VisualTestResult = {
      name: 'Questions before a restore (commands/restore.ts)',
      passed: false,
      durationMs: 0,
      screenshots: [],
      assertions: [],
    };

    try {
      if (!this.page) throw new Error('Page not initialized');

      // Ensure app.ts is open and active
      await this.focusEditor();

      // Step 1: Make a saved change so the workspace differs from the snapshot (changes.length > 0)
      await this.page.keyboard.press('Control+End');
      await this.page.keyboard.type('\n// saved line to create difference from snapshot\n');
      await this.page.keyboard.press('Control+s');
      await this.page.waitForTimeout(800);

      // Step 2: Now add an unsaved edit so the editor buffer is dirty
      await this.page.keyboard.type('// unsaved dirty change for dialog test\n');
      await this.page.waitForTimeout(800);

      // Verify dirty tab
      const isDirty = await this.page.evaluate(() => {
        const dirtyTab = document.querySelector('.tab.dirty');
        const dirtyIcon = document.querySelector('.dirty');
        return dirtyTab !== null || dirtyIcon !== null;
      });
      result.assertions.push(`Editor tab is dirty: ${isDirty}`);

      // Step 3: Restore the only snapshot, which first asks about the files
      await this.executeCommand('CodeLapse: Restore Snapshot');
      await this.page.keyboard.press('Enter');
      const question = await this.dialog();
      result.assertions.push(`Asks: ${question.text}`);
      result.screenshots.push(await this.capture('02-dialog-restore'));
      await this.page.locator('.monaco-dialog-box .monaco-button', { hasText: /^Restore$/ }).click();
      await this.page.waitForTimeout(1000);

      // Step 4: ... and then about the unsaved edits. Cancel keeps them.
      const conflict = await this.dialog();
      result.assertions.push(`Then asks: ${conflict.text}`);
      result.screenshots.push(await this.capture('02-dialog-unsaved-edits'));
      await this.page.keyboard.press('Escape');
      await this.page.waitForTimeout(1000);
      const isKept = (await this.page.locator('.tab.dirty').count()) > 0;
      result.assertions.push(`Unsaved edits are still there: ${isKept}`);

      // Step 7: Clean up edits in app.ts
      await this.focusEditor();
      await this.page.keyboard.press('Control+z'); // undo unsaved line
      await this.page.waitForTimeout(300);
      await this.page.keyboard.press('Control+z'); // undo saved line
      await this.page.waitForTimeout(300);
      await this.page.keyboard.press('Control+s'); // save reverted
      await this.page.waitForTimeout(500);

      result.passed =
        question.buttons.includes('Restore') &&
        conflict.text.includes('unsaved edits') &&
        isKept;
    } catch (err: any) {
      result.error = err.message;
    }

    result.durationMs = Date.now() - start;
    return result;
  }

  // Suite 3: Diff Editor
  async testDiffEditor(): Promise<VisualTestResult> {
    const start = Date.now();
    const result: VisualTestResult = {
      name: 'All differences (commands/compare.ts)',
      passed: false,
      durationMs: 0,
      screenshots: [],
      assertions: [],
    };

    try {
      if (!this.page) throw new Error('Page not initialized');

      // Make a permanent saved change to app.ts
      await this.focusEditor();
      await this.page.keyboard.press('Control+End');
      await this.page.keyboard.type('\n// permanently added diff test line\n');
      await this.page.keyboard.press('Control+s');
      await this.page.waitForTimeout(1000);

      // Rest the mouse on the snapshot in the list, and compare it
      await this.executeCommand('View: Show CodeLapse');
      const row = (await this.panel()).locator('.snapshot', { hasText: 'gutter-baseline' }).last();
      await row.hover();
      await row.locator('[aria-label^="Compare with Current Files"]').click();
      await this.page.waitForTimeout(2000);

      const title = (await this.page.locator('.tab.active').textContent())?.trim() ?? '';
      const files = await this.page.locator('.multiDiffEntry').count();
      result.assertions.push(`Active tab: "${title}"`, `Files in it: ${files}`);
      result.screenshots.push(await this.capture('03-all-changes'));
      await this.page.keyboard.press('Control+w');
      result.passed = title.includes('Current Files') && files > 0;
    } catch (err: any) {
      result.error = err.message;
    }

    result.durationMs = Date.now() - start;
    return result;
  }

  // Suite 4: Walkthrough
  async testWalkthrough(): Promise<VisualTestResult> {
    const start = Date.now();
    const result: VisualTestResult = {
      name: 'Walkthrough (package.json)',
      passed: false,
      durationMs: 0,
      screenshots: [],
      assertions: [],
    };

    try {
      if (!this.page) throw new Error('Page not initialized');
      await this.executeCommand('CodeLapse: Get Started');
      await this.page.waitForTimeout(2000);
      const page = this.page.locator('.gettingStartedContainer', { hasText: 'Get Started with CodeLapse' });
      const steps = await page.locator('.getting-started-step').count();
      result.assertions.push(`Steps: ${steps}`);
      result.screenshots.push(await this.capture('04-walkthrough'));
      result.passed = steps === 4;
    } catch (err: any) {
      result.error = err.message;
    }

    result.durationMs = Date.now() - start;
    return result;
  }

  async generateHtmlReport(results: VisualTestResult[]): Promise<string> {
    const reportPath = path.join(this.outDir, 'report.html');
    const html = `<!DOCTYPE html>
<html lang="en">
<head>
  <meta charset="UTF-8">
  <title>CodeLapse Visual Regression Test Report</title>
  <style>
    body { font-family: -apple-system, BlinkMacSystemFont, 'Segoe UI', Roboto, sans-serif; margin: 0; padding: 24px; background: #0f1117; color: #e1e4e8; }
    h1 { color: #58a6ff; border-bottom: 1px solid #30363d; padding-bottom: 12px; }
    .suite-card { background: #161b22; border: 1px solid #30363d; border-radius: 8px; margin-bottom: 24px; padding: 20px; }
    .suite-header { display: flex; justify-content: space-between; align-items: center; }
    .badge { padding: 4px 10px; border-radius: 12px; font-weight: 600; font-size: 13px; }
    .badge.passed { background: #238636; color: #fff; }
    .badge.failed { background: #da3633; color: #fff; }
    .assertions { background: #0d1117; padding: 12px; border-radius: 6px; margin: 12px 0; font-family: monospace; font-size: 13px; }
    .assertions li { margin-bottom: 4px; }
    .gallery { display: grid; grid-template-columns: repeat(auto-fill, minmax(360px, 1fr)); gap: 16px; margin-top: 16px; }
    .thumb { border: 1px solid #30363d; border-radius: 6px; overflow: hidden; background: #0d1117; }
    .thumb img { width: 100%; height: auto; display: block; border-bottom: 1px solid #30363d; }
    .thumb-title { padding: 8px 12px; font-size: 12px; color: #8b949e; }
  </style>
</head>
<body>
  <h1>CodeLapse Visual Regression Report</h1>
  <p>Generated: ${new Date().toLocaleString()} | Automation: Playwright Electron CDP</p>
  
  ${results
    .map(
      (r) => `
    <div class="suite-card">
      <div class="suite-header">
        <h2>${r.name}</h2>
        <span class="badge ${r.passed ? 'passed' : 'failed'}">${r.passed ? 'PASSED' : 'FAILED'} (${r.durationMs}ms)</span>
      </div>
      ${r.error ? `<p style="color: #f85149;">Error: ${r.error}</p>` : ''}
      <div class="assertions">
        <strong>Assertions & DOM Invariants:</strong>
        <ul>
          ${r.assertions.map((a) => `<li>${a}</li>`).join('')}
        </ul>
      </div>
      <div class="gallery">
        ${r.screenshots
          .map(
            (s) => `
          <div class="thumb">
            <img src="${path.basename(s)}" alt="${path.basename(s)}" />
            <div class="thumb-title">${path.basename(s)}</div>
          </div>
        `
          )
          .join('')}
      </div>
    </div>
  `
    )
    .join('')}
</body>
</html>`;

    fs.writeFileSync(reportPath, html);
    console.log(`[Report] Visual report generated at: ${reportPath}`);
    return reportPath;
  }

  async teardown(): Promise<void> {
    console.log('[Visual] Tearing down runner...');
    if (this.browser) {
      try {
        await this.browser.close();
      } catch {}
    }
    if (this.childProcess) {
      try {
        this.childProcess.kill();
      } catch {}
    }
    try {
      fs.rmSync(this.fixtureRoot, { recursive: true, force: true });
      fs.rmSync(this.userDataDir, { recursive: true, force: true });
    } catch {}
    console.log('[Visual] Teardown complete.');
  }
}

// Entrypoint
if (require.main === module) {
  (async () => {
    const runner = new VisualRegressionRunner();
    const results: VisualTestResult[] = [];

    try {
      await runner.setup();

      console.log('\n--- Running Test Suite 1: Gutter Decorations ---');
      results.push(await runner.testGutterDecorations());

      console.log('\n--- Running Test Suite 2: Dialogs & Modals ---');
      results.push(await runner.testDialogsAndModals());

      console.log('\n--- Running Test Suite 3: Diff Editor ---');
      results.push(await runner.testDiffEditor());

      console.log('\n--- Running Test Suite 4: Walkthrough ---');
      results.push(await runner.testWalkthrough());

      await runner.generateHtmlReport(results);
    } catch (err) {
      console.error('Test run failed fatally:', err);
    } finally {
      await runner.teardown();
    }

    const failedCount = results.filter((r) => !r.passed).length;
    console.log(`\nVisual Suite Completed: ${results.length - failedCount}/${results.length} passed.`);
    process.exit(failedCount > 0 ? 1 : 0);
  })();
}
