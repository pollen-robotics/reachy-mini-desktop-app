import { afterEach, describe, expect, it, vi } from 'vitest';
import type {
  DaemonEventBusInstance,
  DaemonEventHandler,
} from '../../../../hooks/daemon/useDaemonEventBus';
import { waitForWakeUp } from '../waitForWakeUp';

const listeners = new Set<DaemonEventHandler>();
const events: DaemonEventBusInstance = {
  on: (_event, handler) => {
    listeners.add(handler);
    return () => listeners.delete(handler);
  },
  emit: (event, data) => {
    for (const listener of listeners) listener(data, { event, data, timestamp: Date.now() });
  },
};
const completed = (uuid: string) =>
  events.emit('robot:move:finished', { type: 'move_completed', uuid });
afterEach(() => {
  expect(listeners.size).toBe(0);
  vi.useRealTimers();
});

describe('wake-up confirmation', () => {
  it('accepts a completion from the existing movement stream before the POST returns its ID', async () => {
    await waitForWakeUp(
      events,
      async () => {
        completed('ours');
        return { uuid: 'ours' };
      },
      new AbortController().signal
    );
  });

  it('ignores another movement and reports the reason if our own move fails', async () => {
    const result = waitForWakeUp(
      events,
      async () => ({ uuid: 'ours' }),
      new AbortController().signal
    );
    await Promise.resolve();
    completed('someone-else');
    events.emit('robot:move:finished', {
      type: 'move_failed',
      uuid: 'ours',
      details: 'Motor fault',
    });
    await expect(result).rejects.toThrow('Motor fault');
  });

  it('reports an unconfirmed move when its completion never arrives', async () => {
    vi.useFakeTimers();
    const result = waitForWakeUp(
      events,
      async () => ({ uuid: 'ours' }),
      new AbortController().signal
    );
    const assertion = expect(result).rejects.toThrow(/confirm/i);
    await vi.runAllTimersAsync();
    await assertion;
  });

  it('releases the listener when the view closes', async () => {
    const controller = new AbortController();
    const result = waitForWakeUp(events, async () => ({ uuid: 'ours' }), controller.signal);
    controller.abort();
    await expect(result).rejects.toThrow();
  });
});
