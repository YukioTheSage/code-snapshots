import type { ChangeSummary, Snapshot } from '../snapshotManager';

let formats: Record<
  'month' | 'time' | 'day' | 'dayAndTime' | 'full',
  Intl.DateTimeFormat
>;

/** Kept, because making one takes far longer than using it. */
function dateFormats(): typeof formats {
  const time = { hour: 'numeric', minute: '2-digit' } as const;
  return (formats ??= {
    month: new Intl.DateTimeFormat([], { month: 'long', year: 'numeric' }),
    time: new Intl.DateTimeFormat([], time),
    day: new Intl.DateTimeFormat([], { month: 'short', day: 'numeric' }),
    dayAndTime: new Intl.DateTimeFormat([], {
      month: 'short',
      day: 'numeric',
      ...time,
    }),
    full: new Intl.DateTimeFormat([], {
      dateStyle: 'full',
      timeStyle: 'medium',
    }),
  });
}

/** Today, Yesterday, This Week, Last Week, or the month. */
export function dayGroup(timestamp: number): string {
  const now = new Date();
  // The Date constructor goes back into the month before by itself.
  const daysAgo = (days: number) =>
    new Date(now.getFullYear(), now.getMonth(), now.getDate() - days).getTime();
  if (timestamp >= daysAgo(0)) return 'Today';
  if (timestamp >= daysAgo(1)) return 'Yesterday';
  if (timestamp >= daysAgo(now.getDay())) return 'This Week';
  if (timestamp >= daysAgo(now.getDay() + 7)) return 'Last Week';
  return dateFormats().month.format(timestamp);
}

/** Without the day where the name of the group already says it. */
export function shortTime(timestamp: number): string {
  const { time, dayAndTime } = dateFormats();
  return ['Today', 'Yesterday'].includes(dayGroup(timestamp))
    ? time.format(timestamp)
    : dayAndTime.format(timestamp);
}

/** The time today and yesterday, else the day: a row has little room. */
export function rowTime(timestamp: number): string {
  const { time, day } = dateFormats();
  return ['Today', 'Yesterday'].includes(dayGroup(timestamp))
    ? time.format(timestamp)
    : day.format(timestamp);
}

export function fullTime(timestamp: number): string {
  return dateFormats().full.format(timestamp);
}

export function timeAgo(timestamp: number): string {
  const minutes = Math.round((Date.now() - timestamp) / 60_000);
  if (minutes < 1) return 'now';
  if (minutes < 60) return `${minutes}m ago`;
  const hours = Math.round(minutes / 60);
  return hours < 24 ? `${hours}h ago` : `${Math.round(hours / 24)}d ago`;
}

/** What people call a snapshot: its description, or else its time. */
export function nameOf(
  snapshot: Pick<Snapshot, 'description' | 'timestamp'>,
): string {
  const firstLine = snapshot.description?.trim().split('\n')[0];
  return (
    firstLine ||
    `Snapshot of ${dateFormats().dayAndTime.format(snapshot.timestamp)}`
  );
}

export function count(amount: number, one: string, many = `${one}s`): string {
  return `${amount} ${amount === 1 ? one : many}`;
}

/** The day alone, for what happens weeks from now. */
export function dayOf(timestamp: number): string {
  return dateFormats().day.format(timestamp);
}

/** "120 MB". Nobody needs to know it more exactly. */
export function sizeInWords(bytes: number): string {
  const units = ['bytes', 'KB', 'MB', 'GB', 'TB'];
  let unit = 0;
  while (bytes >= 1000 && unit < units.length - 1) {
    bytes /= 1024;
    unit += 1;
  }
  return `${bytes < 10 && unit > 0 ? bytes.toFixed(1) : Math.round(bytes)} ${
    units[unit]
  }`;
}

/** "2 modified, 1 deleted", or nothing when nothing changed. */
export function changesInWords(summary: ChangeSummary): string {
  return (['added', 'modified', 'deleted'] as const)
    .filter((kind) => summary[kind] > 0)
    .map((kind) => `${summary[kind]} ${kind}`)
    .join(', ');
}

/**
 * Whether the extension made a snapshot rather than a person. Only tags decide:
 * a description can say "auto" about anything.
 */
export function isAutomatic(snapshot: Pick<Snapshot, 'tags'>): boolean {
  const automatic = [
    'auto',
    'timed',
    'scheduled',
    'rule-based',
    'time-triggered',
    'save-triggered',
  ];
  return snapshot.tags?.some((tag) => automatic.includes(tag)) ?? false;
}

/**
 * Text that shows as it is in Markdown with icons. `appendText` of VS Code also
 * does that, but its spaces keep a long line from wrapping.
 */
export function asMarkdown(text: string): string {
  return (
    text
      // An icon, as VS Code reads it. Any other "$(" shows as it is.
      .replace(/\$\([a-z0-9-]+(?:~[a-z]+)?\)/gi, '\\$&')
      .replace(/[\\`*_{}[\]()#+\-!~<>&|]/g, '\\$&')
      .replace(/\r?\n/g, '\n\n')
  );
}
