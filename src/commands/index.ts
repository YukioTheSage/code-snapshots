import { registerGitHooksCommands } from '../gitHooks';
import { registerCompareCommands } from './compare';
import type { CommandDependencies } from './context';
import { registerCopyCommands } from './copy';
import { registerEditCommands } from './edit';
import { registerFilterCommands } from './filter';
import { registerGitCommands } from './git';
import { registerHelpCommands } from './help';
import { registerRestoreCommands } from './restore';
import { registerSearchCommands } from './search';
import { registerTakeCommands } from './take';
import { registerWorktreeCommands } from './worktree';

export type { CommandDependencies } from './context';

export function registerCommands(deps: CommandDependencies): void {
  registerTakeCommands(deps);
  registerRestoreCommands(deps);
  registerCompareCommands(deps);
  registerEditCommands(deps);
  registerFilterCommands(deps);
  registerGitCommands(deps);
  registerGitHooksCommands(deps);
  registerCopyCommands(deps);
  registerWorktreeCommands(deps);
  registerSearchCommands(deps);
  registerHelpCommands(deps);
}
