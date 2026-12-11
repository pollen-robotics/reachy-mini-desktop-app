import { describe, it, expect, vi } from 'vitest';

const invokeMock = vi.fn();
const fetchSpy = vi.fn();
vi.stubGlobal('fetch', fetchSpy);
vi.mock('@tauri-apps/api/core', () => ({ invoke: invokeMock }));

import { telemetry, isTelemetryEnabled, initTelemetry } from '../index';

describe('telemetry kill switch', () => {
  it('is permanently disabled', () => {
    expect(isTelemetryEnabled()).toBe(false);
  });

  it('sends nothing: no network or IPC calls from any tracking function', async () => {
    await initTelemetry({ appVersion: '1.0.0' });
    await telemetry.appStarted({ version: '1.0.0' });
    telemetry.appClosed();
    telemetry.robotConnected({ mode: 'usb' });
    telemetry.connectionError({ error_type: 'x' });
    telemetry.appCrash({ error_type: 'x' });
    telemetry.appCrashReport({ panic_info: 'x' });
    await new Promise(r => setTimeout(r, 0));
    expect(fetchSpy).not.toHaveBeenCalled();
    expect(invokeMock).not.toHaveBeenCalled();
  });
});
