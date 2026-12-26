import { count, icon, iconButton, make } from './dom';
import type {
  ConflictState,
  CopiesState,
  CopyDetailsState,
  CopyFileState,
  CopyState,
} from './messages';
import { fileRow } from './rows';

export type CopyDetails = CopyDetailsState | { error: string };

/** The part of the page with the copies in which agents work. */
export function copiesSection(
  { copyOf, copies }: CopiesState,
  isOpen: boolean,
  openCopies: ReadonlySet<string>,
  details: ReadonlyMap<string, CopyDetails>,
): HTMLElement[] {
  if (copyOf !== undefined) {
    return [
      make(
        'div',
        { class: 'copies-head', title: copyOf },
        make('span', { class: 'group-name' }, 'This folder is a copy'),
      ),
      ...copies.flatMap((copy) => copyParts(copy, openCopies, details)),
    ];
  }
  const hasSome = copies.length > 0;
  const title = [
    make('span', { class: 'group-name' }, 'Copies for Agents'),
    hasSome && make('span', { class: 'group-count' }, String(copies.length)),
  ];
  const head = make(
    'div',
    { class: 'copies-head' },
    hasSome
      ? make(
          'button',
          {
            type: 'button',
            class: 'copies-toggle',
            'data-action': 'toggleCopies',
            'aria-expanded': String(isOpen),
          },
          icon(isOpen ? 'chevron-down' : 'chevron-right'),
          ...title,
        )
      : make(
          'span',
          {
            class: 'copies-toggle',
            title:
              'Several agents can work at once, each in a copy of the project',
          },
          ...title,
        ),
    iconButton('add', 'New Copy for an Agent...', 'newCopy'),
  );
  return [
    head,
    ...(isOpen
      ? copies.flatMap((copy) => copyParts(copy, openCopies, details))
      : []),
  ];
}

function copyParts(
  copy: CopyState,
  openCopies: ReadonlySet<string>,
  details: ReadonlyMap<string, CopyDetails>,
): HTMLElement[] {
  const isOpen = openCopies.has(copy.name) && !copy.problem;
  return [
    copyRow(copy, isOpen),
    ...(isOpen ? [copyDetails(copy, details.get(copy.name))] : []),
  ];
}

function copyRow(copy: CopyState, isOpen: boolean): HTMLElement {
  const { name, problem, changed, newInProject, agents, doing } = copy;
  const conflicts = copy.conflicts.length;
  const words = [
    doing,
    !doing && agents.length > 0 && agents.join(', '),
    changed > 0 ? count(changed, 'file') : 'no changes',
    newInProject > 0 && `${newInProject.toLocaleString()} new in project`,
  ].filter((text): text is string => !!text);
  const facts = problem
    ? [make('span', { class: 'copy-words', title: problem }, problem)]
    : [
        conflicts > 0 &&
          make(
            'span',
            { class: 'pill damaged-pill' },
            icon('warning'),
            count(conflicts, 'conflict'),
          ),
        make(
          'span',
          { class: 'copy-words', title: words.join(' · ') },
          words.join(' · '),
        ),
      ];
  return make(
    'div',
    {
      class: `copy${isOpen ? ' open' : ''}`,
      role: 'button',
      tabindex: 0,
      'aria-expanded': problem ? undefined : String(isOpen),
      'aria-label': [
        `Copy ${name}`,
        problem,
        doing && 'an agent is at work',
        conflicts > 0 && count(conflicts, 'conflict'),
        ...(problem ? [] : words),
        copy.time && `last change ${copy.time}`,
      ]
        .filter(Boolean)
        .join(', '),
      'data-copy': name,
      'data-vscode-context': JSON.stringify({
        webviewSection: problem ? 'brokenCopy' : 'copy',
        copyName: name,
        preventDefaultContextMenuItems: true,
      }),
    },
    icon(
      problem ? 'warning' : doing ? 'loading' : 'files',
      doing && !problem ? 'spin' : '',
    ),
    make(
      'span',
      { class: 'text' },
      make(
        'span',
        { class: 'first-line' },
        make('span', { class: 'name', title: copy.path }, name),
        copy.time && make('span', { class: 'time' }, copy.time),
      ),
      make('span', { class: 'second-line' }, ...facts),
    ),
    make(
      'span',
      { class: 'actions' },
      !problem &&
        iconButton('diff-multiple', 'Show All Changes', 'compareCopy'),
      !problem && iconButton('git-merge', 'Merge into Project', 'mergeCopy'),
      iconButton('ellipsis', 'More Actions...', 'more'),
    ),
  );
}

function copyDetails(
  { name, conflicts }: CopyState,
  details: CopyDetails | undefined,
): HTMLElement {
  const box = make('div', {
    class: 'copy-details',
    role: 'group',
    'aria-label': `Files changed in copy ${name}`,
    'data-copy': name,
  });
  box.append(...conflicts.map(conflictRow));
  const message = (...text: (string | Node)[]) =>
    make('div', { class: 'message' }, ...text);
  if (!details) {
    box.append(message('Reading the files...'));
    return box;
  }
  if ('error' in details) {
    box.append(
      message(icon('warning'), `Could not read the files: ${details.error}`),
    );
    return box;
  }
  const inConflict = new Set(conflicts.map(({ path }) => path));
  const files = details.files.filter(({ path }) => !inConflict.has(path));
  const agents = new Set(details.files.flatMap((file) => file.agents));
  box.append(...files.map((file) => copyFileRow(file, agents.size > 1)));
  if (details.total === 0 && conflicts.length === 0) {
    box.append(message('Nothing to merge'));
  }
  if (details.total > details.files.length) {
    const more = details.total - details.files.length;
    box.append(message(`And ${more.toLocaleString()} more files`));
  }
  return box;
}

/** `namesAgents` if there were several, so that it says something. */
function copyFileRow(file: CopyFileState, namesAgents: boolean): HTMLElement {
  const row = fileRow(file);
  row.dataset.action = 'openCopyFile';
  const also = file.alsoIn.length > 0 && `also in ${file.alsoIn.join(', ')}`;
  const by = namesAgents && file.agents.join(', ');
  const label = [row.getAttribute('aria-label'), by && `by ${by}`, also];
  row.setAttribute('aria-label', label.filter(Boolean).join(', '));
  row.title = [
    file.path,
    file.agents.length > 0 && `Changed by ${file.agents.join(', ')}`,
    also && `Changed ${also}`,
  ]
    .filter(Boolean)
    .join('\n');
  row
    .querySelector('.lines')
    ?.before(
      ...(by ? [make('span', { class: 'by' }, by)] : []),
      ...(also ? [make('span', { class: 'pill also' }, also)] : []),
    );
  return row;
}

function conflictRow({
  path,
  from,
  deletedIn,
  projectVersion,
}: ConflictState): HTMLElement {
  const other = from ? `copy ${from}` : 'the project';
  const reason = deletedIn
    ? deletedIn === 'copy'
      ? `Deleted in this copy, changed in ${other}`
      : `Deleted in ${other}, changed in this copy`
    : projectVersion
    ? 'Both changed it, and it is not text'
    : 'Both changed the same lines';
  const choice = (label: string, action: string, title: string) =>
    make(
      'button',
      { type: 'button', class: 'link', 'data-action': action, title },
      label,
    );
  const copy = 'keepCopyVersion';
  const project = 'keepProjectVersion';
  // Whoever deleted the file wants it gone.
  const choices = deletedIn
    ? [
        choice(
          'Keep file',
          deletedIn === 'copy' ? project : copy,
          `Keep ${path} as it was changed`,
        ),
        choice(
          'Delete file',
          deletedIn === 'copy' ? copy : project,
          `Delete ${path}`,
        ),
      ]
    : [
        choice(
          "Keep copy's",
          copy,
          'Where both changed the same, take what this copy has',
        ),
        choice(
          from ? `Take ${from}'s` : "Keep project's",
          project,
          `Where both changed the same, take what ${other} has`,
        ),
      ];
  return make(
    'div',
    { class: 'conflict', 'data-path': path },
    make(
      'div',
      {
        class: 'conflict-file',
        role: 'button',
        tabindex: 0,
        title: path,
        'aria-label': `Conflict in ${path}. ${reason}`,
        'data-action': 'openConflict',
      },
      icon('warning'),
      make('span', { class: 'name' }, path.slice(path.lastIndexOf('/') + 1)),
      make(
        'span',
        { class: 'folder' },
        path.slice(0, Math.max(path.lastIndexOf('/'), 0)),
      ),
    ),
    make(
      'div',
      { class: 'conflict-reason', 'data-action': 'openConflict' },
      reason,
    ),
    make('div', { class: 'conflict-choices' }, ...choices),
  );
}
