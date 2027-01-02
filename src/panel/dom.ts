type Child = Node | string | false | undefined;

/**
 * Makes an element. All text goes in as text, never as HTML, because the names
 * of snapshots and files can hold anything.
 */
export function make<K extends keyof HTMLElementTagNameMap>(
  tag: K,
  attributes: Record<string, string | number | boolean | undefined> = {},
  ...children: Child[]
): HTMLElementTagNameMap[K] {
  const element = document.createElement(tag);
  for (const [name, value] of Object.entries(attributes)) {
    if (value !== undefined && value !== false) {
      element.setAttribute(name, value === true ? '' : String(value));
    }
  }
  element.append(
    ...children.filter((child): child is Node | string => !!child),
  );
  return element;
}

/** One of the icons of VS Code. The words for it are on the element around it. */
export function icon(name: string, more = ''): HTMLElement {
  return make('span', {
    class: `codicon codicon-${name} ${more}`.trim(),
    'aria-hidden': 'true',
  });
}

/** A button with only an icon. `action` is what a click on it does. */
export function iconButton(
  name: string,
  label: string,
  action: string,
  more: Record<string, string | boolean | undefined> = {},
): HTMLButtonElement {
  return make(
    'button',
    {
      type: 'button',
      class: 'icon-button',
      title: label,
      'aria-label': label,
      'data-action': action,
      ...more,
    },
    icon(name),
  );
}

export function count(amount: number, one: string): string {
  return `${amount.toLocaleString()} ${one}${amount === 1 ? '' : 's'}`;
}
