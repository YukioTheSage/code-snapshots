import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';

/** Plays the part of an agent's program. */
export class Agent {
  constructor(w, name = 'claude', session = 's1') {
    this.w = w;
    this.name = name;
    this.session = session;
    this.turn = 'turn 1';
    this.count = 0;
  }

  /** Another one in the same folder. */
  other(session) {
    return new Agent(this.w, this.name, session);
  }

  tell(event, fields = {}, env = {}) {
    const [file, ...first] = this.w.engine.command;
    const said = {
      session_id: this.session,
      cwd: this.w.dir,
      hook_event_name: event,
      ...(this.turn && { prompt_id: this.turn }),
      ...fields,
    };
    const result = spawnSync(file, [...first, 'agent', 'hook', this.name], {
      ...this.w.options(env),
      input: JSON.stringify(said),
    });
    assert.equal(result.status, env.CODELAPSE_CRASH_AT ? result.status : 0);
    return result.stdout + result.stderr;
  }

  before(tool, input, id = `${this.session}-${++this.count}`) {
    const fields = { tool_name: tool, tool_input: input, tool_use_id: id };
    assert.equal(this.tell('PreToolUse', fields), '');
    return () => assert.equal(this.tell('PostToolUse', fields), '');
  }

  /** A command. */
  run(body, input = { command: 'make all' }) {
    const after = this.before('Bash', input);
    body(this.w);
    after();
    return this.last();
  }

  /** An edit of one file. */
  edit(file, content, during = () => {}) {
    const after = this.before('Edit', { file_path: this.w.path(file) });
    this.w.write(file, content);
    during();
    after();
    return this.last();
  }

  steps(...more) {
    return this.w.ok('agent', 'steps', ...more).steps;
  }

  last() {
    return this.steps().at(-1);
  }

  undo(id, ...more) {
    return this.w.ok('agent', 'undo', id, ...more);
  }
}
