import type { DaemonEventBusInstance } from '../../../hooks/daemon/useDaemonEventBus';
import type { MoveUpdate } from '../../../hooks/robot/useActiveMoves';

const CONFIRMATION_TIMEOUT_MS = 15000;

/** Move completion and state frames can arrive in either order. Keep the control pending until both arrive. */
export function waitForReportedMode(
  events: DaemonEventBusInstance,
  expected: string,
  signal: AbortSignal
): Promise<void> {
  signal.throwIfAborted();
  return new Promise((resolve, reject) => {
    const finish = (error?: Error) => {
      unsubscribe();
      clearTimeout(timeout);
      signal.removeEventListener('abort', abort);
      if (error) reject(error);
      else resolve();
    };
    const abort = () => finish(new Error('Motor state observation was cancelled.'));
    const unsubscribe = events.on('robot:state:updated', raw => {
      const { data } = raw as { data: { control_mode?: string } };
      if (data.control_mode === expected) finish();
    });
    const timeout = setTimeout(
      () => finish(new Error('No matching motor state received.')),
      CONFIRMATION_TIMEOUT_MS
    );
    signal.addEventListener('abort', abort, { once: true });
  });
}

/** Subscribe before posting. A move can finish before its HTTP response returns the UUID. */
export async function waitForPowerMove(
  events: DaemonEventBusInstance,
  startMove: () => Promise<{ uuid?: string }>,
  signal: AbortSignal
): Promise<void> {
  signal.throwIfAborted();
  let uuid: string | undefined;
  let finish!: (update?: MoveUpdate) => void;
  const finished = new Promise<MoveUpdate | undefined>(resolve => {
    finish = resolve;
  });
  const early = new Map<string, MoveUpdate>();
  const unsubscribe = events.on('robot:move:finished', raw => {
    const update = raw as MoveUpdate;
    if (!uuid) early.set(update.uuid, update);
    else if (update.uuid === uuid) finish(update);
  });
  const onAbort = () => finish();
  signal.addEventListener('abort', onAbort);
  let timer: ReturnType<typeof setTimeout> | undefined;
  try {
    ({ uuid } = await startMove());
    signal.throwIfAborted();
    if (!uuid) throw new Error('The daemon did not return a movement ID.');
    timer = setTimeout(onAbort, CONFIRMATION_TIMEOUT_MS);
    const result = early.get(uuid) ?? (await finished);
    signal.throwIfAborted();
    if (!result) throw new Error('The daemon did not confirm the movement.');
    if (result.type !== 'move_completed') {
      throw new Error(
        result.details ||
          (result.type === 'move_cancelled'
            ? 'The movement was cancelled.'
            : 'The movement failed.')
      );
    }
  } finally {
    clearTimeout(timer);
    unsubscribe();
    signal.removeEventListener('abort', onAbort);
  }
}
