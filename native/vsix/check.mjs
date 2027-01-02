// Runs before vsce makes a package. Without the program inside, the extension
// can do nothing, so a plain `vsce package` or `vsce publish` stops here.

if (!process.env.CODELAPSE_PACK) {
  console.error(
    'This package would not have the CodeLapse program in it.\n' +
      'Use: node native/vsix/pack.mjs <system> <program>\n' +
      'To only check that packaging works, set CODELAPSE_PACK=none.',
  );
  process.exit(1);
}
