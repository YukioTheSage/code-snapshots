import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';

/** What an agent hears of others in its folder, if it hears nothing else. */
export function heard(printed) {
  if (!printed) return '';
  const { hookSpecificOutput: said, ...more } = JSON.parse(printed);
  assert.deepEqual(more, {});
  assert.deepEqual(Object.keys(said), ['hookEventName', 'additionalContext']);
  assert.match(said.additionalContext, /^\[CodeLapse\] Others work in this folder/);
  return said.additionalContext;
}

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
    return () => heard(this.tell('PostToolUse', fields));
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

/** Plays the part of an agent's program, which does as the hooks say. */
export class Listener {
  constructor(w, name = 'claude', session = `s-${w.dir}`, worker) {
    Object.assign(this, { w, name, session, worker, count: 0, turn: 'p' });
  }

  tell(event, fields = {}) {
    const [file, ...first] = this.w.engine.command;
    const result = spawnSync(file, [...first, 'agent', 'hook', this.name], {
      ...this.w.options({}),
      input: JSON.stringify({
        session_id: this.session,
        cwd: this.w.dir,
        hook_event_name: event,
        prompt_id: this.turn,
        ...(this.worker && { agent_id: this.worker }),
        ...fields,
      }),
    });
    assert.equal(result.status, 0);
    assert.equal(result.stderr, '');
    if (!result.stdout) return {};
    const answer = JSON.parse(result.stdout);
    assert.equal(answer.systemMessage, undefined, answer.systemMessage);
    assert.equal(answer.hookSpecificOutput.hookEventName, event);
    return answer.hookSpecificOutput;
  }

  asked(prompt) {
    assert.deepEqual(this.tell('UserPromptSubmit', { prompt }), {});
    return this;
  }

  /** The user sends a message. Returns what the agent hears then. */
  ask(prompt, turn = 'p') {
    this.turn = turn;
    return this.tell('UserPromptSubmit', { prompt }).additionalContext;
  }

  stop() {
    assert.deepEqual(this.tell(this.worker ? 'SubagentStop' : 'Stop'), {});
  }

  /** One use of a tool. Returns what the agent hears, and whether the tool did not run. */
  use(tool, input, body = () => {}) {
    const fields = {
      tool_name: tool,
      tool_input: input,
      tool_use_id: `${this.session}-${++this.count}`,
    };
    const { permissionDecision, permissionDecisionReason } = this.tell('PreToolUse', fields);
    if (permissionDecision === 'deny') {
      return { held: permissionDecisionReason };
    }
    assert.equal(permissionDecision, undefined);
    body();
    return { note: this.tell('PostToolUse', fields).additionalContext };
  }

  read(file) {
    return this.use('Read', { file_path: this.w.path(file) });
  }

  edit(file, old, text) {
    const input = { file_path: this.w.path(file), old_string: old, new_string: text };
    return this.use('Edit', input, () =>
      this.w.write(file, this.w.read(file).replace(old, () => text)),
    );
  }

  create(file, content) {
    const input = { file_path: this.w.path(file), content };
    return this.use('Write', input, () => this.w.write(file, content));
  }

  run(command, body) {
    return this.use('Bash', { command }, body);
  }

  take(...name) {
    let out;
    const { note } = this.run('codelapse copy take', () => {
      out = this.w.ok('copy', 'take', ...name);
    });
    assert.equal(note, undefined);
    return out;
  }
}
