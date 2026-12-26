# Maintainer guide

How to look after issues, pull requests and releases. For code, see [CONTRIBUTING.md](../CONTRIBUTING.md).

## Issues

1. Answer within two days. Thank the person, and ask for what is missing: steps, versions, the log.
2. Give it a label: `bug`, `enhancement`, `question` or `documentation`. Add `good first issue` or
   `help wanted` if somebody else could do it.
3. Try to repeat a bug with the newest version before you look for the cause.
4. When you close one without a change, say why and use `wontfix`, `duplicate` or `invalid`.

Lost or damaged files come before everything else. Ask the person to copy `.snapshots` before they try
anything.

If an issue describes a security problem, ask the person to use
[private reporting](../SECURITY.md#report-a-problem), and remove the details.

## Pull requests

Check that:

- [ ] it does one thing, and the description says what changes for users
- [ ] a test fails without the change
- [ ] nobody can lose files, and nothing new goes over the network
- [ ] older snapshots can still be read, and fields in the answers of commands keep their names
- [ ] the guides and the changelog are right
- [ ] it was tried on Windows if it is about paths, links, processes or locks

The checks on GitHub are in `.github/workflows`: `ci.yml` for the extension, the program on Linux and the npm
package, and `native.yml` for the program on Linux, Windows and macOS. A check that did not start says
nothing about the code. Run it on your own computer then.

## Releases

Follow [Releasing CodeLapse](../docs/RELEASING.md).

For an urgent fix, make a branch from the tag of the released version, change only what is needed, and
release from there. Then bring the fix to `main`.

## Security problems

1. Answer in private within 48 hours.
2. Write the fix in a private fork of the advisory, with a test.
3. Release it, then publish the advisory and thank the person who found it.
