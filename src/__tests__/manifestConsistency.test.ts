import * as fs from 'fs';
import * as path from 'path';
import * as vscode from 'vscode';
import { registerCommands } from '../commands';
import { VIEW_ID } from '../ui/snapshotPanel';

const repoRoot = path.join(__dirname, '..', '..');
const srcRoot = path.join(repoRoot, 'src');

interface Manifest {
  contributes: {
    commands: Array<{ command: string }>;
    configuration: Array<{ properties: Record<string, unknown> }>;
    views: Record<string, Array<{ id: string }>>;
    menus: Record<string, Array<{ command?: string; when?: string }>>;
  };
}

function readManifest(): Manifest {
  return JSON.parse(
    fs.readFileSync(path.join(repoRoot, 'package.json'), 'utf8'),
  ) as Manifest;
}

function collectTsFiles(dir: string): string[] {
  const out: string[] = [];
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      out.push(...collectTsFiles(full));
    } else if (entry.name.endsWith('.ts') && !full.includes('__tests__')) {
      out.push(full);
    }
  }
  return out;
}

/** What the extension registers when it starts, and what it does itself. */
function registeredCommandIds(): Set<string> {
  const { registerCommand } = vscode.commands as unknown as {
    registerCommand: jest.Mock;
  };
  registerCommand.mockClear();
  registerCommands({ context: { subscriptions: [] } } as never);
  return new Set([
    ...registerCommand.mock.calls.map(([id]) => id as string),
    'vscode-snapshots.getApi',
    'vscode-snapshots.keepCopyVersion',
    'vscode-snapshots.keepProjectVersion',
    'vscode-snapshots.openCopyConflict',
    'vscode-snapshots.showCopyFileChange',
  ]);
}

/**
 * Keys read directly through `.get(...)` or through the shared-store resolver.
 *
 * `resolveSetting('key', fallback)` is the post-D1 read path for settings that
 * also live in `.vscode/codelapse.json`; it is just as much a read of the
 * declared setting as a literal `.get('key')`.
 */
function keysReadFromConfig(): Set<string> {
  const keys = new Set<string>();
  const patterns = [
    /\.get(?:<[^>]*>)?\(\s*['"`]([A-Za-z0-9_.]+)['"`]/g,
    /resolveSetting(?:<[^>]*>)?\(\s*['"`]([A-Za-z0-9_.]+)['"`]/g,
  ];
  for (const file of collectTsFiles(srcRoot)) {
    const source = fs.readFileSync(file, 'utf8');
    for (const pattern of patterns) {
      let match: RegExpExecArray | null;
      while ((match = pattern.exec(source)) !== null) {
        keys.add(match[1]);
      }
    }
  }
  return keys;
}

/**
 * Sections read through a scoped `getConfiguration('vscode-snapshots.<x>')`.
 *
 * A key like `semanticSearch.chunkSize` is read as
 * `getConfiguration('vscode-snapshots.semanticSearch').get('chunkSize')`, so
 * matching the declared key against the `.get()` argument alone would report it
 * as unread.
 */
function scopedSectionNames(): Set<string> {
  const sections = new Set<string>();
  const pattern =
    /getConfiguration\(\s*['"`]vscode-snapshots\.([A-Za-z0-9_.]+)['"`]/g;
  for (const file of collectTsFiles(srcRoot)) {
    const source = fs.readFileSync(file, 'utf8');
    let match: RegExpExecArray | null;
    while ((match = pattern.exec(source)) !== null) {
      sections.add(match[1]);
    }
  }
  return sections;
}

describe('manifest consistency', () => {
  const manifest = readManifest();
  const contributed = manifest.contributes.commands.map((c) => c.command);
  const registered = registeredCommandIds();

  it('registers every contributed command', () => {
    const missing = contributed.filter((id) => !registered.has(id));
    // Contributed commands are palette-visible and error with "command not
    // found" if nothing registers them.
    expect(missing).toEqual([]);
  });

  it('contributes every registered user-facing command', () => {
    const internal = (id: string) => id.includes('.internal.');
    const missing = [...registered].filter(
      (id) => !contributed.includes(id) && !internal(id),
    );
    // A registered command that is not contributed cannot be discovered,
    // has no keybinding, and is unreachable from the UI.
    expect(missing.sort()).toEqual([]);
  });

  it('hides from the palette only what cannot ask for what it needs', () => {
    const hidden = (manifest.contributes.menus.commandPalette ?? [])
      .filter(({ when }) => when === 'false')
      .map(({ command }) => command);
    // The others let people pick a snapshot when there is no row.
    expect(hidden.sort()).toEqual([
      'vscode-snapshots.compareFileWithWorkspace',
      'vscode-snapshots.getApi',
      'vscode-snapshots.keepCopyVersion',
      'vscode-snapshots.keepProjectVersion',
      'vscode-snapshots.openCopyConflict',
      'vscode-snapshots.showCopyFileChange',
      'vscode-snapshots.showFileChange',
    ]);
  });

  it('has an entry in a menu only for commands that exist', () => {
    const used = Object.values(manifest.contributes.menus)
      .flat()
      .flatMap(({ command }) => command ?? []);
    expect(used.filter((id) => !contributed.includes(id))).toEqual([]);
  });

  it('links only to commands and views that exist', () => {
    const text = JSON.stringify(manifest.contributes);
    const links = [...text.matchAll(/command:(vscode-snapshots\.\w+)/g)];
    expect(links.length).toBeGreaterThan(0);
    for (const [, id] of links) {
      expect(contributed).toContain(id);
    }
    const [{ id: view }] = Object.values(manifest.contributes.views).flat();
    expect(view).toBe(VIEW_ID);
    for (const [, id] of text.matchAll(/view == (\w+)/g)) {
      expect(id).toBe(VIEW_ID);
    }
  });

  it('has the pictures of the walkthrough', () => {
    const text = JSON.stringify(manifest.contributes);
    const pictures = [...text.matchAll(/images\/walkthrough\/[\w.]+/g)];
    expect(pictures.length).toBeGreaterThan(0);
    for (const [picture] of pictures) {
      expect(fs.existsSync(path.join(repoRoot, picture))).toBe(true);
    }
  });

  it('reads every declared setting, so none is decorative', () => {
    const properties = manifest.contributes.configuration.flatMap((group) =>
      Object.keys(group.properties),
    );
    const readKeys = keysReadFromConfig();
    const sections = scopedSectionNames();

    // A declared setting that no `.get()` call mentions is inert no matter how
    // it is described, surfaced in the Settings tree, or documented. Matching
    // the whole key is not enough: a section-scoped read passes only the leaf.
    const unread = properties.filter((full) => {
      const key = full.replace(/^vscode-snapshots\./, '');
      if (readKeys.has(key)) {
        return false;
      }
      const parts = key.split('.');
      for (let i = 1; i < parts.length; i++) {
        const section = parts.slice(0, i).join('.');
        const suffix = parts.slice(i).join('.');
        if (sections.has(section) && readKeys.has(suffix)) {
          return false;
        }
      }
      return true;
    });

    expect(unread).toEqual([]);
  });

  it('shows each menu entry of the panel only on what it can work with', () => {
    // Anywhere else in the panel there is no snapshot for the actions.
    const entries = manifest.contributes.menus['webview/context'] ?? [];
    expect(entries.length).toBeGreaterThan(0);
    for (const { when = '' } of entries) {
      expect(when).toContain('webviewId == codelapseSnapshots');
      expect(when).toMatch(/webviewSection (== snapshot|== file|== copy|=~ )/);
    }
  });

  it('lets no project turn on sending code to Google', () => {
    const settings = readManifest().contributes.configuration.map(
      ({ properties }) => properties,
    );
    expect(
      Object.assign({}, ...settings)[
        'vscode-snapshots.semanticSearch.autoIndex'
      ],
    ).toMatchObject({ default: false, scope: 'application' });
  });
});
