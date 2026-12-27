# CodeLapse API

The same work as the commands, asked for with JSON. A method has a name and takes
one JSON object as its data. Use it from a program that makes many calls. For a few,
the [commands](HELP.md) are easier.

## One call

```sh
codelapse api takeSnapshot --data '{"description":"Before refactoring","tags":["wip"]}'
```

```json
{ "success": true, "result": { "success": true, "snapshot": { "id": "snapshot-…" } } }
```

`result` is what the method gives. The outer `success` says that the call itself
worked, so also look at `result.success` where there is one.

If the call did not work, there is an `error` in place of the result, and the exit code is 1:

```json
{ "success": false, "error": "Snapshot zz not found" }
```

## A list of calls

`codelapse batch calls.json` runs the calls in a file, in order. The names are
checked before the first one starts. A call that fails does not stop the others,
but the answer then has `"success": false` and `failed` says how many did.

```json
[
  { "method": "takeSnapshot", "data": { "description": "Before" } },
  { "method": "getSnapshots", "data": { "limit": 10 } }
]
```

## Many calls to one program

`codelapse serve` reads one call a line and answers each with one line, in order,
until its input ends. The VS Code extension uses the program this way.

```text
{"id":1,"method":"getStatus"}
{"id":1,"success":true,"result":{"success":true,"mode":"standalone","totalSnapshots":3}}
```

A line that is not JSON gets an answer with `"id": null`. A call that fails has
`"success": false` and an `error`, and the program goes on with the next one.

`--workspace <folder>` uses exactly that folder. Without it, the project around
the current folder is used, as for all commands.

## Mode availability

| Commands | Without VS Code |
| --- | --- |
| `snapshot`, `files`, `filter`, `git`, `worktree`, `copy`, `rules`, `config`, `store`, `diagnostics`, `utility` | Yes |
| `status`, `watch`, `api`, `batch`, `serve`, `workspace info` | Yes |
| `search`, `search-enhanced` | Yes, except with options that judge code, such as `--quality-min` or `--patterns` |
| `analyze`, `chunk`, `workspace state`, `workspace files`, `diagnostics logs --follow` | No |

A command that needs VS Code fails with `"success": false` and says so when no
extension answers in the same folder. Three work without it but have little to say:
`diagnostics logs` and `diagnostics performance` are empty, and `search pattern` only
finds the name of the pattern as a word.

## Methods

`codelapse api --list` prints this list. Data in **bold** must be given.

<!-- Methods: written by docs.mjs from the program itself. -->

| Method | Same as | Data |
| --- | --- | --- |
| `addAutoSnapshotRule` | `rules add` | **pattern**, **intervalMinutes**, description, tags, enabled |
| `analyzeChunk` |  | Answered by VS Code |
| `analyzeFile` |  | Answered by VS Code |
| `analyzeQuality` |  | Answered by VS Code |
| `addProjectCopy` | `copy add` | **name**, from, path, include, noPackages, noSetup |
| `autoSnapshotBeforeGitOperation` | `git auto-commit` | **operation**, description, includeUntracked |
| `batchAnalyze` |  | Answered by VS Code |
| `batchSearch` |  | Answered by VS Code |
| `chunkSnapshot` |  | Answered by VS Code |
| `cleanUpStore` | `store cleanup` | toLimit |
| `clearLogs` | `diagnostics clear-logs` | olderThan, level |
| `compareProjectCopy` | `copy compare` | name, includeContent |
| `compareSnapshotFile` | `files compare` | **snapshotId1**, **snapshotId2**, **filePath**, contextLines, ignoreWhitespace |
| `compareSnapshots` | `snapshot compare` | **snapshotId1**, **snapshotId2** |
| `compareSnapshotWithGitCommit` | `git compare` | **snapshotId**, **commitHash**, includeFileList |
| `createBranch` | `git branch` | **name**, checkout |
| `createGitCommitFromSnapshot` | `git commit` | **snapshotId**, commitMessage, createBranch, includeUntracked |
| `createWorktree` | `worktree add` | **path**, branch, from, detach, include, noPackages, noSetup |
| `deleteBranch` | `git delete-branch` | **name**, force |
| `deleteSnapshot` | `snapshot delete` | **id** |
| `editSnapshotNotes` | `filter edit-notes` | **id**, notes |
| `editSnapshotTags` | `filter edit-tags` | **id**, tags |
| `editTaskReference` | `filter edit-task` | **id**, taskReference |
| `enhancedChunkFile` |  | Answered by VS Code |
| `enhancedSearch` |  | **query**, snapshotIds, languages, limit, scoreThreshold, model, vector |
| `exportConfig` | `config export` | **filePath**, format |
| `exportSnapshot` | `utility export` | **id**, format, outputPath |
| `exportSnapshotFile` | `files export` | **snapshotId**, **filePath**, **outputPath**, format, includeMetadata |
| `explainLines` | `why` | **place** |
| `filterSnapshots` |  | tags, favorites, startDate, endDate, searchText, files, gitBranch, limit, offset |
| `forgetAgentRequest` | `agent forget` | **id** |
| `getAgentRequests` | `agent requests` | limit, filePath |
| `getAgentSteps` | `agent steps` | limit, session, filePath |
| `getAutoSnapshotRules` | `rules list` |  |
| `getChangeCounts` |  | ids |
| `getChunkContext` |  | Answered by VS Code |
| `getChunkDependencies` |  | Answered by VS Code |
| `getChunkMetadata` |  | Answered by VS Code |
| `getChangedLines` |  | **snapshotId**, **filePath**, **text** |
| `getConfig` | `config get` | key |
| `getConfigSchema` | `config list` |  |
| `getCurrentState` |  | Answered by VS Code |
| `getFileHistory` | `files history` | **filePath**, limit, since, includeContent, sortOrder |
| `getFileChanges` |  |  |
| `getGitBranchInfo` | `git info` |  |
| `getHistory` |  |  |
| `getLogs` | `diagnostics logs` | lines, level, since |
| `getPiecesWithoutVector` |  | **model**, snapshotIds, limit |
| `getPerformanceMetrics` | `diagnostics performance` | includeHistory, timeRange |
| `getSnapshot` | `snapshot show` | **id** |
| `getSnapshotChanges` |  | **id** |
| `getSnapshotFile` | `files show` | **snapshotId**, **filePath**, includeContent |
| `getSnapshotFileContent` |  | **snapshotId**, **filePath** |
| `getSnapshots` | `snapshot list` | tags, favorites, startDate, endDate, search, filePath, limit |
| `getStatus` | `status` |  |
| `getStoreStats` | `store stats` |  |
| `getSystemInfo` | `diagnostics system` |  |
| `getWorkspaceInfo` | `workspace info` |  |
| `healthCheck` | `diagnostics health` |  |
| `importConfig` | `config import` | **filePath**, merge |
| `indexSnapshots` |  | snapshotIds |
| `installGitHooks` | `git install-hooks` | upgrade |
| `listBranches` | `git branches` |  |
| `listChunks` |  | Answered by VS Code |
| `listProjectCopies` | `copy list` | details |
| `listSnapshotFiles` | `files list` | **snapshotId**, changedOnly, includeContent, pattern, sortBy, sortOrder |
| `listWorktrees` | `worktree list` | details |
| `mergeProjectCopy` | `copy merge` | name, dryRun |
| `navigateSnapshot` | `snapshot navigate` | **direction** |
| `prepareProjectCopies` | `copy prepare` | count, include, noPackages |
| `prepareWorktrees` | `worktree prepare` | count, include, noPackages |
| `prepareSearch` |  | snapshotIds |
| `previewRestore` |  | **id**, selectedFiles |
| `removeAutoSnapshotRule` | `rules remove` | **ruleId** |
| `removeProjectCopy` | `copy remove` | **name**, force, noBackup |
| `removeWorktree` | `worktree remove` | **path**, force, noBackup |
| `resetConfig` | `config reset` | key |
| `restoreProjectCopy` | `copy restore` | name, as, path |
| `restoreSnapshot` | `snapshot restore` | **id**, backup, selectedFiles |
| `restoreSnapshotFile` | `files restore` | **snapshotId**, **filePath**, targetPath, createBackup |
| `restoreWorktree` | `worktree restore` | removed, path |
| `runDiagnostics` | `diagnostics run` | includeSystemInfo, checkSnapshots, checkGit, checkConfiguration |
| `saveVectors` |  | **model**, keys, vectors |
| `searchCode` |  | **query**, snapshotIds, languages, limit, scoreThreshold, model, vector |
| `searchSnapshots` |  | **query**, snapshotIds, languages, limit, scoreThreshold, model, vector |
| `setConfig` | `config set` | **key**, **value** |
| `settleProjectCopy` | `copy settle` | **filePath**, name, keep |
| `streamLogs` |  |  |
| `switchBranch` | `git checkout` | **name** |
| `takeFromProjectCopy` | `copy take` | from, name, dryRun |
| `takeSnapshot` | `snapshot create` | description, tags, notes, taskReference, isFavorite, isSelective, selectedFiles, skipUnchanged |
| `testAutoSnapshotRule` | `rules test` | **pattern**, samplePaths, testPath |
| `toggleAutoSnapshotRule` | `rules toggle` | **ruleId**, enabled |
| `toggleFavoriteStatus` | `filter favorite` | **id**, isFavorite |
| `undoAgentStep` | `agent undo` | **id**, wholeTurn, dryRun, skipConflicts |
| `uninstallGitHooks` | `git uninstall-hooks` |  |
| `updateAutoSnapshotRule` | `rules update` | **ruleId**, pattern, intervalMinutes, description, tags, enabled |
| `updateProjectCopy` | `copy update` | name, dryRun |
| `updateSnapshotMetadata` | `snapshot edit` | **id**, description, tags, notes, taskReference, isFavorite |
| `validateConfig` | `config validate` |  |
| `validateSnapshot` | `utility validate` | **id** |
