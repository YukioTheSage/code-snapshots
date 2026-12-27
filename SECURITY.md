# Security policy

## Report a problem

Please do **not** open a public issue. Use
[private reporting on GitHub](https://github.com/YukioTheSage/code-snapshots/security/advisories/new).
Only you and the maintainers see it.

Tell us what an attacker could do, the steps to repeat it, and the versions of CodeLapse, VS Code and
your system.

- You hear from us within 48 hours, and get a first assessment within a week.
- We work on a fix with you in private, and agree with you when to publish it.
- We name you in the advisory if you want that.

## Supported versions

| Part | Version | Gets security fixes |
| --- | --- | --- |
| VS Code extension | 0.10.x, 0.9.x | Yes |
| | 0.8.x | Only serious ones |
| | Before 0.8 | No |
| `codelapse-cli` on npm | 3.0.x | Yes, not published yet |
| | 2.x | Yes |
| | 1.x | No |
| `codelapse-core` on npm | 0.9.x | Only as a part of `codelapse-cli` 2.x |

## What CodeLapse does with your data

- **Snapshots stay in your project folder**, in `.snapshots`. They are compressed, not encrypted: who can
  read the folder can read them.
- **A secret in a saved file is in the snapshot too.** What Git ignores is left out, such as a `.env` that
  is in `.gitignore`. If a secret got into a snapshot, delete the snapshot and change the secret.
- **There is no telemetry.**
- **Two things use the network, and only after you turn them on.** One is search by meaning, with a Gemini
  API key. Then the text of
  your code goes to Google when you prepare it, and your questions when you ask them. Files that are there
  to hold secrets by their name, such as `.env`, private keys and `credentials.json`, are never sent. A
  password in other code is.
- **The other is a link between computers**, after `codelapse link create` or `join`. Each file is encrypted
  on your computer, with a key that only the linked computers have. The server cannot read names or
  content, and cannot change them unnoticed. It can hold something back or lose it. Whoever has the
  code of a link can read the project and send changes. Files that hold secrets by their name are not sent.
  The key of the link is in your user folder, and not in the project, readable only for you. A project that you have
  cloned cannot start a link.
- **The Gemini key** is in the secret storage of VS Code, not in a settings file.
- **`.vscode/codelapse-connection.json`** has a key that lets programs on your computer talk to the running
  extension. It is deleted when VS Code closes. Never commit it; if you did, reload VS Code to get a new one.

## How it protects your files

- It writes and deletes only inside the project folder. It does not follow links out of it, and refuses a
  snapshot store with links in it.
- A project you have cloned cannot turn on the sending of code. Only your own settings can.
- Before a restore, work that is in no snapshot is saved. A restore that stops halfway is undone.
- Every stored file has a checksum. `codelapse store verify` checks them all.

There are two exceptions to the first point, and both only happen when you ask for them: `codelapse
worktree` makes and removes the folders you name, and `git install-hooks` writes into the hooks folder of
your repository.

Snapshots are on the same drive as your project. They do not replace a backup.
