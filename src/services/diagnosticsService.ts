import type { SnapshotManager } from '../snapshotManager';
import { clearLogEntries, getLogEntries } from '../logger';

export interface DiagnosticsCheck {
  name: string;
  ok: boolean;
  detail: string;
}

export interface SystemInfo {
  version: string;
  extensionVersion: string;
  workspace: string | null;
  snapshotLocation: string;
  totalSnapshots: number;
  diskUsage: string;
  gitRepository: boolean;
  gitBranch?: string;
  nodeVersion: string;
  platform: string;
  architecture: string;
}

export interface DiagnosticsRunResult {
  generatedAt: string;
  healthy: boolean;
  checks: DiagnosticsCheck[];
  integrity: {
    unrecoverableFileCount: number;
    brokenSnapshotIds: string[];
    perSnapshot: Record<string, string[]>;
  };
  store: { snapshotCount: number; totalBytes: number };
  config: { valid: boolean; errors: string[] };
  git: { available: boolean; branch?: string };
  version: string;
  diagnostics: Array<{
    category: string;
    level: 'info' | 'warning' | 'error';
    message: string;
    details?: Record<string, unknown>;
    timestamp: string;
  }>;
  systemInfo: SystemInfo;
  summary: { info: number; warnings: number; errors: number };
}

export interface HealthCheckResult {
  healthy: boolean;
  checks: DiagnosticsCheck[];
  score: number;
  issues: Array<{ message: string; suggestion?: string }>;
  health: Record<
    string,
    { healthy: boolean; message: string; details?: Record<string, unknown> }
  >;
}

/**
 * The program checks the store, the settings and git. This adds what only the
 * extension knows: its version, its log and its own use of memory.
 */
export class DiagnosticsService {
  constructor(
    private readonly snapshotManager: Pick<
      SnapshotManager,
      'ask' | 'setDamagedFiles'
    >,
    private readonly extensionVersion = process.env.npm_package_version ||
      '0.0.0',
  ) {}

  private withExtension(systemInfo: SystemInfo): SystemInfo {
    return {
      ...systemInfo,
      extensionVersion: this.extensionVersion,
      nodeVersion: process.version,
    };
  }

  public async getSystemInfo(): Promise<SystemInfo> {
    const { systemInfo } = await this.snapshotManager.ask<{
      systemInfo: SystemInfo;
    }>('getSystemInfo');
    return this.withExtension(systemInfo);
  }

  public async runDiagnostics(): Promise<DiagnosticsRunResult> {
    const report = await this.snapshotManager.ask<DiagnosticsRunResult>(
      'runDiagnostics',
    );
    this.snapshotManager.setDamagedFiles(report.integrity.perSnapshot);
    return { ...report, systemInfo: this.withExtension(report.systemInfo) };
  }

  public async healthCheck(): Promise<HealthCheckResult> {
    return await this.snapshotManager.ask<HealthCheckResult>('healthCheck');
  }

  public getLogs(options?: {
    lines?: number;
    level?: string;
    since?: string;
  }): { logs: ReturnType<typeof getLogEntries>['logs']; totalEntries: number } {
    return getLogEntries(options);
  }

  public clearLogs(options?: { olderThan?: string; level?: string }): {
    clearedEntries: number;
  } {
    return { clearedEntries: clearLogEntries(options) };
  }

  public async getPerformanceMetrics(): Promise<{
    metrics: {
      avgSnapshotTime: number;
      avgSearchTime: number;
      memoryUsage: number;
      cpuUsage: number;
      activeOperations: number;
    };
    history: Array<{
      timestamp: string;
      snapshotTime: number;
      searchTime: number;
    }>;
  }> {
    return {
      metrics: {
        avgSnapshotTime: 0,
        avgSearchTime: 0,
        memoryUsage: Math.round(process.memoryUsage().heapUsed / (1024 * 1024)),
        cpuUsage: 0,
        activeOperations: 0,
      },
      history: [],
    };
  }
}
