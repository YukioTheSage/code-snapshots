# Releasing CodeLapse

Two things are released from this repository. Both hold the same program, built
from `native/codelapse`.

| Released | Made from | Where | Version in |
| --- | --- | --- | --- |
| Extension `vscode-snapshots` | repository root, `native/vsix` | VS Code Marketplace | `package.json` |
| `codelapse-cli` and one `codelapse-cli-<system>` for each system | `cli/` | npm | `cli/package.json` |

`codelapse-core` was the engine up to version 0.9.6. It has no new versions and
stays on npm for `codelapse-cli` 2.x.

## 1. Set the versions

- `cli/package.json`: `version`, and the same number for every entry of
  `optionalDependencies`. A test fails if they differ.
- `package.json` and `package-lock.json` for the extension.
- Move the notes under "Unreleased" in `CHANGELOG.md` to the new version.
- Update the versions in [SECURITY.md](../SECURITY.md#supported-versions). The guides on `main`
  describe the code on `main`, so release soon after a change to them is merged.

## 2. Run the checks

```bash
npm ci
npm run check-types && npm run lint && npm run format:check
npx jest --runInBand --ci --forceExit

cd native/codelapse
cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test
cargo build --release
cargo build --features crash-test --target-dir target/crash
CODELAPSE_TEST_BIN=target/crash/debug/codelapse node --test test/*.test.mjs
cd ../../cli && npm test
```

`--forceExit` is needed because the extension's connector never closes its server.

## 3. Make the packages

Run the "Native packages" workflow on GitHub. It builds and tests the program on
each system and keeps:

- `codelapse-cli-<system>-<version>.tgz` for npm
- `codelapse-cli-<version>.tgz` for npm, the package that people install
- `codelapse-<system>.tar.gz`, the program alone, for people without Node
- `codelapse-<system>-<version>.vsix` for the Marketplace

By hand, for one system:

```bash
node cli/pack.mjs linux-x64 path/to/codelapse
npm pack ./cli --pack-destination cli/out
node native/vsix/pack.mjs linux-x64 path/to/codelapse
```

A Linux program for others must be built without outside libraries, see
[its README](../native/codelapse/README.md#build). Look at what is in each
package before it is published: `tar -tzf` for npm and `npx vsce ls` or `unzip -l`
for the extension. It must hold nothing internal; `.vscodeignore` decides that,
not `.gitignore`.

## 4. Publish

The packages with the program come first, because `codelapse-cli` needs them.

```bash
for file in codelapse-cli-{win32,linux,darwin}-*.tgz; do npm publish "$file"; done
npm publish codelapse-cli-3.0.0.tgz
npx vsce publish --packagePath codelapse-*.vsix
```

- **npm** asks for a second factor (`tfa.mode = auth-and-writes`), so a person has
  to run this in a terminal. The first publish of a `codelapse-cli-<system>` name
  creates it. A granular token must allow writing to all these packages.
- **Marketplace** needs an Azure DevOps token in `VSCE_PAT`, with "All accessible
  organizations" and "Marketplace: Manage". A token for one organization is the
  usual reason for a failure. Check it with `npx vsce verify-pat YukioTheSage`.
- The root `package.json` refuses `npm publish`, so that the extension cannot end
  up on npm. `"private": true` alone would not stop it.

Then tag the commit, push the tag, and add the `codelapse-<system>.tar.gz` files
to a GitHub release.

## 5. Check what was published

```bash
npm view codelapse-cli version optionalDependencies
npx vsce show YukioTheSage.vscode-snapshots
cd "$(mktemp -d)" && npm init -y && npm install codelapse-cli && npx codelapse status
```
