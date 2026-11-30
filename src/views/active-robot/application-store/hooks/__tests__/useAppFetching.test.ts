import { describe, it, expect, vi, beforeEach } from 'vitest';

// Run the hook body outside React.
vi.mock('react', async orig => ({ ...(await orig<object>()), useCallback: (fn: unknown) => fn }));

const daemon = vi.hoisted(() => ({ fetchWithTimeout: vi.fn(), fetchExternal: vi.fn() }));
vi.mock('@config/daemon', () => ({
  DAEMON_CONFIG: { TIMEOUTS: { APPS_CATALOG: 1 } },
  buildApiUrl: (p: string) => p,
  fetchWithTimeout: daemon.fetchWithTimeout,
  fetchExternal: daemon.fetchExternal,
}));

import { useAppFetching } from '../useAppFetching';

function deferred<T>() {
  let resolve!: (v: T) => void;
  const promise = new Promise<T>(r => (resolve = r));
  return { promise, resolve };
}

const jsonResponse = (apps: unknown[]) =>
  ({ ok: true, status: 200, json: async () => apps, headers: new Headers() }) as Response;

const flush = () => new Promise(r => setTimeout(r, 0));

describe('fetchAppsFromWebsite', () => {
  beforeEach(() => vi.clearAllMocks());

  it('previews the website catalog before the slow daemon catalog lands', async () => {
    const daemonRes = deferred<Response>();
    daemon.fetchWithTimeout.mockReturnValue(daemonRes.promise);
    daemon.fetchExternal.mockResolvedValue(jsonResponse([{ id: 'pollen/web', name: 'web' }]));
    const onPreview = vi.fn();

    const result = useAppFetching().fetchAppsFromWebsite(onPreview);
    await flush();
    expect(onPreview).toHaveBeenCalledTimes(1);
    expect(onPreview.mock.calls[0][0].map((a: { name: string }) => a.name)).toEqual(['web']);

    daemonRes.resolve(jsonResponse([{ id: 'pollen/robot', name: 'robot' }]));
    const names = (await result).map(a => a.name).sort();
    expect(names).toEqual(['robot', 'web']);
  });

  it('falls back to the daemon catalog when the website fails first', async () => {
    const daemonRes = deferred<Response>();
    daemon.fetchWithTimeout.mockReturnValue(daemonRes.promise);
    daemon.fetchExternal.mockRejectedValue(
      Object.assign(new Error('blocked'), { name: 'TimeoutError' })
    );
    const onPreview = vi.fn();

    const result = useAppFetching().fetchAppsFromWebsite(onPreview);
    await flush();
    expect(onPreview).not.toHaveBeenCalled();

    daemonRes.resolve(jsonResponse([{ id: 'pollen/robot', name: 'robot' }]));
    expect((await result).map(a => a.name)).toEqual(['robot']);
    expect(onPreview).toHaveBeenCalledTimes(1);
  });

  it('throws a network error when both sources fail', async () => {
    daemon.fetchWithTimeout.mockRejectedValue(new Error('daemon down'));
    daemon.fetchExternal.mockRejectedValue(
      Object.assign(new Error('blocked'), { name: 'TimeoutError' })
    );

    await expect(useAppFetching().fetchAppsFromWebsite()).rejects.toMatchObject({
      name: 'NetworkError',
    });
  });
});
