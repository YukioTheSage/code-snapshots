import * as vscode from 'vscode';
import { log } from '../logger';

/** The optional key for Gemini, which adds search by meaning. */
export class CredentialsManager {
  private static readonly GEMINI_API_KEY = 'gemini-api-key';
  /** Search kept its index at Pinecone before it had one of its own. */
  private static readonly UNUSED_KEY = 'pinecone-api-key';
  private readonly secretStorage: vscode.SecretStorage;

  constructor(context: vscode.ExtensionContext) {
    this.secretStorage = context.secrets;
  }

  async getGeminiApiKey(): Promise<string | undefined> {
    return this.secretStorage.get(CredentialsManager.GEMINI_API_KEY);
  }

  /** An empty key removes the one that is stored. */
  async setGeminiApiKey(apiKey: string): Promise<void> {
    const key = apiKey.trim();
    if (key) {
      await this.secretStorage.store(CredentialsManager.GEMINI_API_KEY, key);
    } else {
      await this.secretStorage.delete(CredentialsManager.GEMINI_API_KEY);
    }
    log(`Gemini API key ${key ? 'stored' : 'removed'}`);
  }

  async forgetUnusedKey(): Promise<void> {
    await this.secretStorage.delete(CredentialsManager.UNUSED_KEY);
  }
}
