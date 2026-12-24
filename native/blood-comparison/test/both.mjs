#!/usr/bin/env node
// Stands in for one CodeLapse program: Blood does what it can, and the Rust
// program does the rest. With it the tests of the Rust version run against the
// Blood version, and both work on the same store in turn.
//
//   BLOOD_PROGRAM, RUST_PROGRAM   the two programs
//   CALL_LOG                      a file that gets a line for every call

import { spawnSync } from 'node:child_process';
import fs from 'node:fs';

const args = process.argv.slice(2);
const flags = args.filter((arg) => arg.startsWith('-'));
const words = args.filter((arg) => !arg.startsWith('-'));
const [group, command, ...rest] = words;
const only = (allowed) => flags.every((flag) => flag === allowed);

const forBlood =
  group === 'snapshot' &&
  ((command === 'create' && rest.length === 1 && only('--if-changed')) ||
    (command === 'list' && rest.length === 0 && only()) ||
    (command === 'restore' && rest.length === 1 && only('--dry-run')));

const { BLOOD_PROGRAM, RUST_PROGRAM, CALL_LOG } = process.env;
if (CALL_LOG) {
  fs.appendFileSync(CALL_LOG, forBlood ? 'blood\n' : 'rust\n');
}
const program = forBlood ? BLOOD_PROGRAM : RUST_PROGRAM;
const { status, error } = spawnSync(program, args, { stdio: 'inherit' });
if (error) {
  throw error;
}
process.exitCode = status ?? 1;
