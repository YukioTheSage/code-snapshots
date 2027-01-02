import * as path from 'path';
import type { ExtensionContext } from 'vscode';
import { findProgram, makeRunnable } from './engine';
import { log } from './logger';

/**
 * Lets `codelapse` be typed in the terminals of VS Code without installing
 * anything. It goes last in PATH, so one that was installed is still preferred.
 */
export function addCommandToTerminals(
  { environmentVariableCollection }: ExtensionContext,
  program: () => string = findProgram,
): void {
  // Kept by VS Code between sessions, when this can be a folder that is gone.
  environmentVariableCollection.clear();
  try {
    const file = program();
    makeRunnable(file);
    environmentVariableCollection.append(
      'PATH',
      path.delimiter + path.dirname(file),
    );
  } catch (error) {
    log(`No codelapse command in the terminals: ${error}`);
  }
}
