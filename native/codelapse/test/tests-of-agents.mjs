// Plays agents that run tests, and reads the notes that they get.

import assert from 'node:assert/strict';
import fs from 'node:fs';

/** The last run that passed, as it is remembered. */
export function lastPass(w) {
  const { runs } = JSON.parse(fs.readFileSync(w.path('.snapshots/store/last-check'), 'utf8'));
  return runs.findLast((run) => !run.failed);
}

/** Tells of a command as Claude Code 2.1 does, and returns the note. */
export function ran(agent, command, { fails, prints = '', during = () => {}, ...more } = {}) {
  const fields = {
    tool_name: 'Bash',
    tool_input: { command, ...more.input },
    tool_use_id: `${agent.session}-run-${++agent.count}`,
  };
  assert.equal(agent.tell('PreToolUse', fields), '');
  during();
  const response = { stdout: prints, stderr: '', interrupted: false, ...more.response };
  const heard = fails
    ? agent.tell('PostToolUseFailure', {
        ...fields,
        error: `Exit code ${more.code ?? 1}\n${prints}`,
        is_interrupt: false,
        ...more.said,
      })
    : agent.tell('PostToolUse', { ...fields, tool_response: response });
  return heard && JSON.parse(heard).hookSpecificOutput.additionalContext;
}

/** The parts of a note: each title, and what is under it. */
export function partsOf(note) {
  const parts = note.split(/^\d+\. /m).slice(1);
  return parts.map((part) => part.split('\n\n')[0]);
}

export const ask = (agent, turn, prompt) => {
  agent.turn = turn;
  agent.tell('UserPromptSubmit', { prompt });
};
export const stop = (agent) => agent.tell('Stop', { last_assistant_message: 'done' });

export function mulberry(seed) {
  let a = seed >>> 0;
  return () => {
    a |= 0;
    a = (a + 0x6d2b79f5) | 0;
    let t = Math.imul(a ^ (a >>> 15), 1 | a);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}
