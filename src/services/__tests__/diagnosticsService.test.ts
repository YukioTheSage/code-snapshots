import { DiagnosticsService } from '../diagnosticsService';

describe('DiagnosticsService', () => {
  const perSnapshot = { 'snapshot-1': ['src/app.ts'] };
  const ask = jest.fn(async (method: string) =>
    method === 'getSystemInfo'
      ? { systemInfo: { version: '3.0.0', platform: 'linux' } }
      : {
          healthy: false,
          integrity: { unrecoverableFileCount: 1, perSnapshot },
          systemInfo: { version: '3.0.0' },
        },
  );
  const setDamagedFiles = jest.fn();
  const service = new DiagnosticsService(
    { ask, setDamagedFiles } as never,
    '1.2.3',
  );

  it('passes on what the program found, and tells the views', async () => {
    const report = await service.runDiagnostics();
    expect(report.healthy).toBe(false);
    expect(setDamagedFiles).toHaveBeenCalledWith(perSnapshot);
  });

  it('adds the version of the extension', async () => {
    const expected = {
      version: '3.0.0',
      extensionVersion: '1.2.3',
      nodeVersion: process.version,
    };
    expect(await service.getSystemInfo()).toMatchObject(expected);
    expect((await service.runDiagnostics()).systemInfo).toMatchObject(expected);
  });
});
