import * as vscode from 'vscode';
import { CHANGE_SCHEME } from './snapshotRows';

const LOOKS: Record<string, [letter: string, color: string]> = {
  added: ['A', 'gitDecoration.addedResourceForeground'],
  modified: ['M', 'gitDecoration.modifiedResourceForeground'],
  deleted: ['D', 'gitDecoration.deletedResourceForeground'],
};

/** Gives the files of a snapshot the letters and colors of Source Control. */
export class ChangeDecorations implements vscode.FileDecorationProvider {
  provideFileDecoration(uri: vscode.Uri): vscode.FileDecoration | undefined {
    if (uri.scheme !== CHANGE_SCHEME || !(uri.query in LOOKS)) {
      return undefined;
    }
    const [letter, color] = LOOKS[uri.query];
    return new vscode.FileDecoration(
      letter,
      uri.query,
      new vscode.ThemeColor(color),
    );
  }
}
