// Writes what the program says about itself into HELP.md and the list of
// methods in API.md. Run it after changing a command.
//
//   node cli/docs.mjs path/to/codelapse

import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const here = path.dirname(fileURLToPath(import.meta.url));
const program = process.argv[2];
if (!program) {
  console.error('Usage: docs.mjs <program>');
  process.exit(1);
}
const run = (...args) => execFileSync(program, args, { encoding: 'utf8' });

/** The commands under a heading of a help text. */
function listed(help, heading) {
  const start = help.indexOf(`\n${heading}`);
  if (start < 0) {
    return [];
  }
  const lines = help.slice(start + 1).split('\n');
  return lines.slice(1, lines.indexOf('')).map((line) => line.trim());
}

const COMMON = '\nOptions for every command:';
const help = run('--help');
const block = (text) => `\`\`\`text\n${text.trim()}\n\`\`\`\n`;
/** The help of one command, without the part that is the same for all. */
const helpOf = (...words) => run(...words, '--help').split(COMMON)[0];

const parts = [
  '# CodeLapse commands\n',
  '<!-- Written by docs.mjs from the program itself. Do not edit. -->\n',
  'This is what `codelapse --help` and `codelapse <command> --help` print. The',
  '[CLI Guide](README.md) explains how to use them.\n',
  block(help),
];
for (const line of listed(help, 'Commands:')) {
  const name = line.split(' ')[0];
  parts.push(`## ${name}\n`, block(helpOf(name)));
}
for (const line of listed(help, 'Groups,')) {
  const group = line.split(/[ ,]/)[0];
  parts.push(`## ${group}\n`);
  for (const command of listed(helpOf(group) + '\n', 'Commands:')) {
    const name = command.split(' ')[1];
    parts.push(`### ${group} ${name}\n`, block(helpOf(group, name)));
  }
}
fs.writeFileSync(path.join(here, 'HELP.md'), parts.join('\n'));

const { methods } = JSON.parse(run('api', '--list'));
const row = ({ name, command, data = [], needsExtension }) => {
  const fields = data.map(({ name: field, required }) =>
    required ? `**${field}**` : field,
  );
  const same = command ? `\`${command}\`` : '';
  const takes = needsExtension ? 'Answered by VS Code' : fields.join(', ');
  return `| \`${name}\` | ${same} | ${takes} |`;
};
const api = path.join(here, 'API.md');
const [intro] = fs.readFileSync(api, 'utf8').split('<!-- Methods');
fs.writeFileSync(
  api,
  `${intro}<!-- Methods: written by docs.mjs from the program itself. -->

| Method | Same as | Data |
| --- | --- | --- |
${methods.map(row).join('\n')}
`,
);
