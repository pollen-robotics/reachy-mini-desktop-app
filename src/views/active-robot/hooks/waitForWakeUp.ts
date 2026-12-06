import type { DaemonEventBusInstance } from '../../../hooks/daemon/useDaemonEventBus';
import type { MoveUpdate } from '../../../hooks/robot/useActiveMoves';

/** Subscribe before posting. A move can finish before its HTTP response returns the UUID. */
export async function waitForWakeUp(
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
    if (!uuid) throw new Error('The daemon did not return a wake-up movement ID.');
    timer = setTimeout(onAbort, 15000);
    const result = early.get(uuid) ?? (await finished);
    signal.throwIfAborted();
    if (!result) throw new Error('The daemon did not confirm wake up.');
    if (result.type !== 'move_completed') {
      throw new Error(
        result.details ||
          (result.type === 'move_cancelled'
            ? 'Wake up was cancelled.'
            : 'The wake-up movement failed.')
      );
    }
  } finally {
    clearTimeout(timer);
    unsubscribe();
    signal.removeEventListener('abort', onAbort);
  }
}
